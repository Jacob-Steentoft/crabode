//! The tasks of one generation: every one is listed here from before it starts until its
//! future has been dropped, so that "cancel them and wait until they are gone" is exact.
//!
//! Tokio can abort a task, and a `JoinHandle` tells when it has stopped, but a handle can
//! be awaited by one owner only, and the owner here can be cancelled itself (the supervisor
//! of an automation is a task of the same generation). So the list is kept the other way
//! round: a task takes itself off the list when its future is dropped, and anyone can wait
//! for the list to empty.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use tokio::sync::watch;
use tokio::task::AbortHandle;

/// One start of one automation: what the tasks it spawns belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    /// The position of the automation in the list it was registered in.
    pub(crate) automation: usize,
    /// Counts the starts of this automation within the generation, from 1.
    pub(crate) number: u64,
}

/// Where an automation stands within the generation.
#[derive(Debug, Clone, Copy, Default)]
struct RunState {
    /// The number of the latest run. 0: it has not been started yet.
    number: u64,
    /// Whether that run is still going, so that tasks can be spawned for it.
    open: bool,
}

/// Every task of one generation that is still alive.
#[derive(Debug)]
pub(crate) struct Tasks {
    inner: Mutex<Inner>,
    /// Told whenever a task has gone.
    gone: watch::Sender<()>,
}

#[derive(Debug)]
struct Inner {
    /// Set when the generation ends: nothing is spawned any more.
    closed: bool,
    next_id: u64,
    alive: HashMap<u64, Entry>,
    /// The latest run of each automation. A task can only be spawned for a run that is
    /// the latest and still open.
    runs: Vec<RunState>,
}

#[derive(Debug)]
struct Entry {
    abort: AbortHandle,
    /// The run that spawned it. `None`: a task of the runtime itself.
    run: Option<Run>,
}

impl Tasks {
    /// The list for a generation with this many automations.
    pub(crate) fn new(automations: usize) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner {
                closed: false,
                next_id: 0,
                alive: HashMap::new(),
                runs: vec![RunState::default(); automations],
            }),
            gone: watch::Sender::new(()),
        })
    }

    /// Starts `future` as a task of this generation. `run` is the automation run that it
    /// belongs to, or `None` for a task of the runtime itself.
    ///
    /// Returns `None`, without starting anything, when the generation has ended or `run`
    /// is no longer the current run of its automation.
    pub(crate) fn spawn<F>(self: &Arc<Self>, run: Option<Run>, future: F) -> Option<AbortHandle>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let mut inner = self.lock();
        if inner.closed {
            return None;
        }
        if let Some(run) = run {
            let current = inner.runs.get(run.automation)?;
            if !current.open || current.number != run.number {
                return None;
            }
        }
        let id = inner.next_id;
        inner.next_id += 1;
        // The task cannot take itself off the list before it is on it: that needs the lock.
        let abort = tokio::spawn(Listed {
            future: Box::pin(future),
            _listing: Listing {
                tasks: Arc::clone(self),
                id,
            },
        })
        .abort_handle();
        inner.alive.insert(
            id,
            Entry {
                abort: abort.clone(),
                run,
            },
        );
        Some(abort)
    }

    /// Begins the next run of an automation and returns it.
    pub(crate) fn begin_run(&self, automation: usize) -> Run {
        let mut inner = self.lock();
        let state = &mut inner.runs[automation];
        state.number += 1;
        state.open = true;
        Run {
            automation,
            number: state.number,
        }
    }

    /// Ends the current run of an automation: nothing can be spawned for it any more, the
    /// tasks it spawned are cancelled, and this returns when they are gone.
    ///
    /// The cancelling happens before the first wait. If this future is dropped half-way,
    /// the tasks are still listed, and [`gone`](Self::gone) waits for them.
    pub(crate) async fn end_run(&self, automation: usize) {
        let aborts: Vec<AbortHandle> = {
            let mut inner = self.lock();
            inner.runs[automation].open = false;
            inner
                .alive
                .values()
                .filter(|entry| entry.run.is_some_and(|run| run.automation == automation))
                .map(|entry| entry.abort.clone())
                .collect()
        };
        for abort in aborts {
            abort.abort();
        }
        self.wait_until(|inner| {
            !inner
                .alive
                .values()
                .any(|entry| entry.run.is_some_and(|run| run.automation == automation))
        })
        .await;
    }

    /// Ends the generation: nothing can be spawned any more, and every task is cancelled.
    /// Does not wait: see [`gone`](Self::gone).
    pub(crate) fn close(&self) {
        let aborts: Vec<AbortHandle> = {
            let mut inner = self.lock();
            inner.closed = true;
            inner
                .alive
                .values()
                .map(|entry| entry.abort.clone())
                .collect()
        };
        for abort in aborts {
            abort.abort();
        }
    }

    /// Waits until no task is left: the future of every one has been dropped.
    pub(crate) async fn gone(&self) {
        self.wait_until(|inner| inner.alive.is_empty()).await;
    }

    /// How many tasks are alive.
    pub(crate) fn alive(&self) -> usize {
        self.lock().alive.len()
    }

    async fn wait_until(&self, done: impl Fn(&Inner) -> bool) {
        // Subscribed before the first look: a task that goes after the look is not missed.
        let mut gone = self.gone.subscribe();
        loop {
            if done(&self.lock()) {
                return;
            }
            if gone.changed().await.is_err() {
                return;
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // The lock is never held across code that can panic on someone else's behalf.
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A future that is on the list of [`Tasks`] for as long as it exists.
struct Listed<F> {
    // The order matters: fields are dropped in this order, so the future, with everything
    // it owns, is gone before the task is taken off the list.
    future: Pin<Box<F>>,
    _listing: Listing,
}

impl<F: Future<Output = ()>> Future for Listed<F> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.future.as_mut().poll(cx)
    }
}

/// Takes a task off the list when it is dropped: when the task has finished, was
/// cancelled, panicked, or the Tokio runtime shut down.
struct Listing {
    tasks: Arc<Tasks>,
    id: u64,
}

impl Drop for Listing {
    fn drop(&mut self) {
        self.tasks.lock().alive.remove(&self.id);
        self.tasks.gone.send_replace(());
    }
}
