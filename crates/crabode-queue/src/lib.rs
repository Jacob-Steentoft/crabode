#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(test(attr(deny(warnings), allow(dead_code, unused_variables))))]
#![doc = include_str!("../README.md")]

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fmt;
use std::future::poll_fn;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker, ready};

use futures_core::Stream;

/// The limit that every queue of crabode has unless it is set otherwise: as many items as
/// Home Assistant itself keeps for one slow WebSocket client before it disconnects it.
pub const DEFAULT_LIMIT: NonZeroUsize = match NonZeroUsize::new(4096) {
    Some(limit) => limit,
    None => NonZeroUsize::MIN,
};

/// The reader fell behind by the queue's limit, and `missed` items were dropped at this
/// point of the stream. The items before it and after it are complete and in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[error("the reader fell behind and {missed} {} dropped", if *missed == 1 { "item was" } else { "items were" })]
pub struct Lagged {
    /// How many items were dropped. At least one.
    pub missed: u64,
}

/// The reader is gone: nothing sent can be read any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[error("the reader is gone")]
pub struct Closed;

/// A queue with room for `limit` items, as its two ends.
///
/// # Examples
///
/// ```
/// use std::num::NonZeroUsize;
/// use crabode_queue::channel;
///
/// let (sender, mut receiver) = channel(NonZeroUsize::new(8).unwrap());
/// sender.send("first")?;
/// assert_eq!(receiver.try_recv(), Some(Ok("first")));
/// # Ok::<(), crabode_queue::Closed>(())
/// ```
///
/// The limit is not a number that can be zero: the compiler refuses one.
///
/// ```compile_fail,E0308
/// let (sender, receiver) = crabode_queue::channel::<u8>(0);
/// ```
///
/// ```
/// let (sender, receiver) = crabode_queue::channel::<u8>(std::num::NonZeroUsize::MIN);
/// ```
#[must_use]
pub fn channel<T>(limit: NonZeroUsize) -> (Sender<T>, Receiver<T>) {
    let shared = Arc::new(Mutex::new(State {
        entries: VecDeque::new(),
        held: 0,
        limit: limit.get(),
        missed: 0,
        senders: 1,
        reader: true,
        waker: None,
        closed_wakers: Vec::new(),
    }));
    (
        Sender {
            shared: Arc::clone(&shared),
        },
        Receiver { shared },
    )
}

enum Entry<T> {
    Item { value: T, counted: bool },
    Lagged(u64),
}

struct State<T> {
    entries: VecDeque<Entry<T>>,
    /// The items in `entries` that count towards the limit.
    held: usize,
    limit: usize,
    /// Items dropped since the last one that was queued.
    missed: u64,
    senders: usize,
    reader: bool,
    waker: Option<Waker>,
    /// The senders waiting in [`Sender::closed`].
    closed_wakers: Vec<Waker>,
}

impl<T> State<T> {
    fn push(&mut self, value: T, counted: bool) -> Option<Waker> {
        if self.missed > 0 {
            self.entries.push_back(Entry::Lagged(self.missed));
            self.missed = 0;
        }
        self.entries.push_back(Entry::Item { value, counted });
        if counted {
            self.held += 1;
        }
        self.waker.take()
    }

    fn pop(&mut self) -> Option<Result<T, Lagged>> {
        match self.entries.pop_front() {
            Some(Entry::Item { value, counted }) => {
                if counted {
                    self.held -= 1;
                }
                Some(Ok(value))
            }
            Some(Entry::Lagged(missed)) => Some(Err(Lagged { missed })),
            None if self.missed > 0 => Some(Err(Lagged {
                missed: std::mem::take(&mut self.missed),
            })),
            None => None,
        }
    }
}

/// Nothing runs under the lock that can panic half-way through a change, so the state is
/// whole even when another thread panicked while holding it.
fn lock<T>(shared: &Mutex<State<T>>) -> MutexGuard<'_, State<T>> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The end that sends. Cloning it gives another end that sends into the same queue; the
/// reader sees the end of the queue when every one is gone.
pub struct Sender<T> {
    shared: Arc<Mutex<State<T>>>,
}

impl<T> Sender<T> {
    /// Queues `value`, or drops it and counts it as missed when the reader is `limit` items
    /// behind. Never waits.
    ///
    /// # Errors
    ///
    /// [`Closed`] when the reader is gone; `value` is dropped.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::num::NonZeroUsize;
    /// use crabode_queue::{Closed, channel};
    ///
    /// let (sender, receiver) = channel(NonZeroUsize::MIN);
    /// assert_eq!(sender.send(1), Ok(()));
    /// assert_eq!(sender.send(2), Ok(())); // over the limit: dropped and counted, not refused
    /// drop(receiver);
    /// assert_eq!(sender.send(3), Err(Closed));
    /// ```
    pub fn send(&self, value: T) -> Result<(), Closed> {
        let mut state = lock(&self.shared);
        if !state.reader {
            return Err(Closed);
        }
        if state.held >= state.limit {
            state.missed = state.missed.saturating_add(1);
            return Ok(());
        }
        let waker = state.push(value, true);
        drop(state);
        if let Some(waker) = waker {
            waker.wake();
        }
        Ok(())
    }

    /// Queues `value` whatever the limit: for the few items that say something about the
    /// stream itself and must not be lost. It takes no room from the others.
    ///
    /// # Errors
    ///
    /// [`Closed`] when the reader is gone; `value` is dropped.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::num::NonZeroUsize;
    /// use crabode_queue::{Lagged, channel};
    ///
    /// let (sender, mut receiver) = channel(NonZeroUsize::MIN);
    /// sender.send("event")?;
    /// sender.send("dropped")?;
    /// sender.send_unlimited("the stream ended")?;
    /// assert_eq!(receiver.try_recv(), Some(Ok("event")));
    /// assert_eq!(receiver.try_recv(), Some(Err(Lagged { missed: 1 })));
    /// assert_eq!(receiver.try_recv(), Some(Ok("the stream ended")));
    /// # Ok::<(), crabode_queue::Closed>(())
    /// ```
    pub fn send_unlimited(&self, value: T) -> Result<(), Closed> {
        let mut state = lock(&self.shared);
        if !state.reader {
            return Err(Closed);
        }
        let waker = state.push(value, false);
        drop(state);
        if let Some(waker) = waker {
            waker.wake();
        }
        Ok(())
    }

    /// Whether the reader is gone.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        !lock(&self.shared).reader
    }

    /// Waits until the reader is gone.
    ///
    /// The queue keeps one waker for each task that waits here, and frees them when the
    /// [`Receiver`] is dropped; they only add up when many different tasks call `closed` on one
    /// queue.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: nothing is lost when the future is dropped before it completes.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// use std::num::NonZeroUsize;
    ///
    /// let (sender, receiver) = crabode_queue::channel::<u8>(NonZeroUsize::MIN);
    /// drop(receiver);
    /// sender.closed().await;
    /// assert!(sender.is_closed());
    /// # }
    /// ```
    pub async fn closed(&self) {
        poll_fn(|cx| {
            let mut state = lock(&self.shared);
            if !state.reader {
                return Poll::Ready(());
            }
            if !state
                .closed_wakers
                .iter()
                .any(|waker| waker.will_wake(cx.waker()))
            {
                state.closed_wakers.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await;
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        lock(&self.shared).senders += 1;
        Self {
            shared: Arc::clone(&self.shared),
        }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let mut state = lock(&self.shared);
        state.senders -= 1;
        let waker = if state.senders == 0 {
            state.waker.take()
        } else {
            None
        };
        drop(state);
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> fmt::Debug for Sender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sender").finish_non_exhaustive()
    }
}

/// The end that reads: one reader per queue.
///
/// A `Receiver` cannot be cloned, and reading takes `&mut self`, so two readers cannot take
/// items from one queue.
///
/// ```compile_fail,E0599
/// use std::num::NonZeroUsize;
///
/// let (sender, receiver) = crabode_queue::channel::<u8>(NonZeroUsize::MIN);
/// let second_reader = receiver.clone();
/// ```
///
/// A [`Sender`] can be, and every clone sends into the same queue:
///
/// ```
/// use std::num::NonZeroUsize;
///
/// let (sender, receiver) = crabode_queue::channel::<u8>(NonZeroUsize::MIN);
/// let second_sender = sender.clone();
/// ```
pub struct Receiver<T> {
    shared: Arc<Mutex<State<T>>>,
}

impl<T> Receiver<T> {
    /// Waits for the next item: `Ok` with one, `Err` where items were dropped, and `None`
    /// once every sender is gone and everything queued has been read.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: a call that is dropped before it completes has taken nothing, and the next
    /// call gets the item.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread")] async fn main() {
    /// use std::num::NonZeroUsize;
    ///
    /// let (sender, mut receiver) = crabode_queue::channel(NonZeroUsize::MIN);
    /// sender.send("hello").unwrap();
    /// drop(sender);
    /// assert_eq!(receiver.recv().await, Some(Ok("hello")));
    /// assert_eq!(receiver.recv().await, None);
    /// # }
    /// ```
    pub async fn recv(&mut self) -> Option<Result<T, Lagged>> {
        poll_fn(|cx| self.poll_recv(cx)).await
    }

    /// [`recv`](Self::recv) as a poll, for a `Stream`.
    ///
    /// The same cancel safety as `recv`: a poll that returns `Pending` has taken nothing.
    pub fn poll_recv(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<T, Lagged>>> {
        let mut state = lock(&self.shared);
        if let Some(next) = state.pop() {
            return Poll::Ready(Some(next));
        }
        if state.senders == 0 {
            return Poll::Ready(None);
        }
        match &mut state.waker {
            Some(waker) if waker.will_wake(cx.waker()) => {}
            waker => *waker = Some(cx.waker().clone()),
        }
        Poll::Pending
    }

    /// The next item if there is one now, without waiting. `None` when there is nothing to
    /// read, whether or not more can come.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::num::NonZeroUsize;
    ///
    /// let (sender, mut receiver) = crabode_queue::channel(NonZeroUsize::MIN);
    /// assert_eq!(receiver.try_recv(), None);
    /// sender.send(1).unwrap();
    /// assert_eq!(receiver.try_recv(), Some(Ok(1)));
    /// ```
    pub fn try_recv(&mut self) -> Option<Result<T, Lagged>> {
        lock(&self.shared).pop()
    }
}

impl<T> Receiver<T> {
    /// This receiver as a stream of the items alone: a gap is logged as a warning, named
    /// `what`, and skipped. See [`SkipLagged`].
    pub fn skip_lagged(self, what: impl Into<Cow<'static, str>>) -> SkipLagged<Self> {
        SkipLagged::new(self, what)
    }
}

impl<T> Stream for Receiver<T> {
    type Item = Result<T, Lagged>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.get_mut().poll_recv(cx)
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        let mut state = lock(&self.shared);
        state.reader = false;
        state.waker = None;
        let entries = std::mem::take(&mut state.entries);
        state.held = 0;
        let waiting = std::mem::take(&mut state.closed_wakers);
        drop(state);
        // Outside the lock: an item's own drop may do anything.
        drop(entries);
        for waker in waiting {
            waker.wake();
        }
    }
}

impl<T> fmt::Debug for Receiver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Receiver").finish_non_exhaustive()
    }
}

/// A stream of `Result<T, Lagged>` read as a stream of `T`: a gap is logged and skipped.
///
/// Where a reader only wants the items and cannot do anything about a gap, this is the one
/// place that says so: each [`Lagged`] is logged once, as a `tracing` warning with the
/// fields `what` and `missed`, and is not yielded. A reader that has to resynchronise after a
/// gap (re-read a state, subscribe again) reads the `Result`s itself instead.
///
/// Made by [`Receiver::skip_lagged`], or by `skip_lagged` on the streams of the crates that
/// use this queue. The wrapped stream must be [`Unpin`]; `Box::pin` one that is not.
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread")] async fn main() {
/// use std::num::NonZeroUsize;
/// use crabode_queue::channel;
///
/// let (sender, receiver) = channel(NonZeroUsize::MIN);
/// let mut doorbell = receiver.skip_lagged("doorbell presses");
/// sender.send(1).unwrap();
/// sender.send(2).unwrap(); // dropped: the reader is one behind
/// drop(sender);
/// assert_eq!(doorbell.next().await, Some(1));
/// assert_eq!(doorbell.next().await, None); // the gap was logged, not yielded
/// # }
/// ```
#[derive(Debug)]
#[must_use = "streams do nothing unless polled"]
pub struct SkipLagged<S> {
    stream: S,
    what: Cow<'static, str>,
}

impl<S> SkipLagged<S> {
    /// Reads `stream` without its gaps. `what` names what was being read, in the warning:
    /// `"states"`, `"doorbell presses"`.
    pub fn new(stream: S, what: impl Into<Cow<'static, str>>) -> Self {
        Self {
            stream,
            what: what.into(),
        }
    }

    /// The stream underneath.
    pub fn into_inner(self) -> S {
        self.stream
    }

    /// The stream underneath, for what it holds besides its items: the view of a `Watch`, for
    /// example.
    pub fn get_ref(&self) -> &S {
        &self.stream
    }

    /// The stream underneath, mutably.
    pub fn get_mut(&mut self) -> &mut S {
        &mut self.stream
    }
}

impl<S, T> SkipLagged<S>
where
    S: Stream<Item = Result<T, Lagged>> + Unpin,
{
    /// Waits for the next item, the same as `StreamExt::next` without the import: `None`
    /// when the stream has ended.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe when the stream's own poll is: a dropped call has taken no item (it may have
    /// logged a gap).
    pub async fn next(&mut self) -> Option<T> {
        poll_fn(|cx| Pin::new(&mut *self).poll_next(cx)).await
    }
}

impl<S, T> Stream for SkipLagged<S>
where
    S: Stream<Item = Result<T, Lagged>> + Unpin,
{
    type Item = T;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        loop {
            match ready!(Pin::new(&mut self.stream).poll_next(cx)) {
                Some(Ok(item)) => return Poll::Ready(Some(item)),
                Some(Err(lagged)) => {
                    tracing::warn!(
                        what = %self.what,
                        missed = lagged.missed,
                        "the reader fell behind and items were dropped"
                    );
                }
                None => return Poll::Ready(None),
            }
        }
    }
}

#[cfg(test)]
mod tests;
