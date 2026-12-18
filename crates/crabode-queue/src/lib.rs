#![cfg_attr(docsrs, feature(doc_cfg))]
#![doc(test(attr(deny(warnings), allow(dead_code, unused_variables))))]
#![doc = include_str!("../README.md")]

use std::collections::VecDeque;
use std::fmt;
use std::future::poll_fn;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

/// The limit that every queue of crabode has unless it is set otherwise: as many items as
/// Home Assistant itself keeps for one slow WebSocket client before it disconnects it.
pub const DEFAULT_LIMIT: NonZeroUsize = match NonZeroUsize::new(4096) {
    Some(limit) => limit,
    None => NonZeroUsize::MIN,
};

/// The reader fell behind by the queue's limit, and `missed` items were dropped at this
/// point of the stream. The items before it and after it are complete and in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[error("the reader fell behind and {missed} items were dropped")]
pub struct Lagged {
    /// How many items were dropped. At least one.
    pub missed: u64,
}

/// The reader is gone: nothing sent can be read any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[error("the reader is gone")]
pub struct Closed;

/// A queue with room for `limit` items, as its two ends.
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

    /// Waits until the reader is gone. Cancel-safe.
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

/// The end that reads.
pub struct Receiver<T> {
    shared: Arc<Mutex<State<T>>>,
}

impl<T> Receiver<T> {
    /// Waits for the next item: `Ok` with one, `Err` where items were dropped, and `None`
    /// once every sender is gone and everything queued has been read.
    ///
    /// Cancel-safe: a call that is dropped has taken nothing.
    pub async fn recv(&mut self) -> Option<Result<T, Lagged>> {
        poll_fn(|cx| self.poll_recv(cx)).await
    }

    /// [`recv`](Self::recv) as a poll, for a `Stream`.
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
    pub fn try_recv(&mut self) -> Option<Result<T, Lagged>> {
        lock(&self.shared).pop()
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

#[cfg(test)]
mod tests;
