//! A [`StateCache`] kept up to date from one connection: [`LiveStates`].

use std::pin::Pin;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::task::{Context, Poll};

use futures_util::Stream;
use ha_client::{Client, CloseReason, Subscription};
use serde_json::Value;
use tokio::sync::{mpsc, watch};

use crate::Error;
use crate::cache::{CacheError, Change, StateCache};
use crate::entity::{Entity, EntityId};
use crate::state::{RawState, Reading};

/// Why the feed of a [`LiveStates`] ended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FeedEnd {
    /// The connection ended.
    #[error("the connection ended: {0}")]
    Closed(#[source] CloseReason),
    /// Home Assistant sent an event that the cache could not apply. The cache stopped at
    /// the state before that event, because after it the two may no longer agree.
    #[error("the state feed stopped at an event that could not be applied: {0}")]
    Malformed(#[source] CacheError),
}

/// The cache and its listeners, under one lock: a listener that is added sees exactly the
/// changes applied after it was added.
#[derive(Debug)]
struct Shared {
    cache: StateCache,
    listeners: Vec<mpsc::UnboundedSender<Change>>,
}

/// The states of every entity, live from one connection.
///
/// [`start`](Self::start) subscribes with `subscribe_entities`, waits for the full
/// snapshot, and then keeps a [`StateCache`] up to date in a background task. A
/// `LiveStates` is a handle: cloning it is cheap and every clone reads the same cache.
///
/// # When the feed ends
///
/// The feed ends when the connection ends (this type never reconnects) or when an event
/// cannot be applied. From then on the cache is frozen: reads still answer, with the last
/// state that was known, and [`is_stale`](Self::is_stale) says so. [`ended`](Self::ended)
/// waits for that moment, and every [`changes`](Self::changes) stream ends.
///
/// The background task also stops, and unsubscribes, when the last `LiveStates` and the
/// last [`Changes`] stream are dropped.
#[derive(Debug, Clone)]
pub struct LiveStates {
    shared: Arc<RwLock<Shared>>,
    end: watch::Receiver<Option<FeedEnd>>,
}

impl LiveStates {
    /// Subscribes to the states of every entity and returns once the full snapshot is in
    /// the cache. Later events are applied by a background task.
    ///
    /// There is no timeout: wrap the call in `tokio::time::timeout` to give up on a server
    /// that does not answer.
    ///
    /// Must be called from within a Tokio runtime.
    ///
    /// # Errors
    ///
    /// If the subscription is refused or the connection ends before the snapshot, or if the
    /// snapshot is malformed.
    pub async fn start(client: &Client) -> Result<Self, Error> {
        let mut events = client
            .subscribe("subscribe_entities", Value::Null)
            .await
            .map_err(Error::Subscribe)?;
        let Some(snapshot) = events.next().await else {
            return Err(Error::Closed(client.closed().await));
        };
        let mut cache = StateCache::new();
        cache.apply(&snapshot).map_err(Error::Snapshot)?;

        let shared = Arc::new(RwLock::new(Shared {
            cache,
            listeners: Vec::new(),
        }));
        let (end_tx, end) = watch::channel(None);
        tokio::spawn(feed(events, client.clone(), Arc::clone(&shared), end_tx));
        Ok(Self { shared, end })
    }

    /// Runs `f` on the cache and returns its result.
    ///
    /// `f` runs under a read lock, so keep it short: look things up, copy out what is
    /// needed, return. It is a plain closure, so it cannot wait on anything. It must not
    /// call back into this `LiveStates` (or a clone of it): that would take the same lock
    /// again, and can block for good.
    pub fn read<T>(&self, f: impl FnOnce(&StateCache) -> T) -> T {
        f(&read(&self.shared).cache)
    }

    /// Reads one entity through its typed view. See [`StateCache::get`].
    pub fn get<E: Entity>(&self, entity: E) -> Reading<E::State> {
        self.read(|cache| cache.get(entity))
    }

    /// The state of one entity as Home Assistant reported it. See [`StateCache::get_raw`].
    #[must_use]
    pub fn get_raw(&self, entity: EntityId) -> Option<Arc<RawState>> {
        self.read(|cache| cache.get_raw(entity).cloned())
    }

    /// Every change to the cache from now on, in the order it was applied.
    ///
    /// Each call returns an independent stream, and each stream sees every change that is
    /// applied after the call: none is skipped, whatever the other streams do. The stream
    /// ends when the feed ends.
    ///
    /// A change is whatever one step of an event did to one entity, including steps that
    /// only touched an attribute, a time or the context; [`Change`] has the predicates to
    /// tell them apart.
    ///
    /// # Buffering
    ///
    /// Changes wait in a buffer without limit until the stream is read. This is deliberate:
    /// a slow reader must not hold up the cache (and through it every other reader), and a
    /// bounded buffer would have to drop changes instead. A stream that is never read
    /// grows for as long as it lives, so read it or drop it.
    #[must_use]
    pub fn changes(&self) -> Changes {
        self.changes_with(|_| ()).1
    }

    /// Reads the cache and starts a [`changes`](Self::changes) stream at the same instant:
    /// the stream holds exactly the changes that `f` did not see yet.
    ///
    /// This is the building block for waiting on a condition without a gap: evaluate it in
    /// `f`, then re-evaluate on each change. `f` runs under the lock, as in
    /// [`read`](Self::read), and must not call back into this `LiveStates`.
    pub fn changes_with<T>(&self, f: impl FnOnce(&StateCache) -> T) -> (T, Changes) {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut shared = write(&self.shared);
        let result = f(&shared.cache);
        // Checked under the lock: the feed sets the end before it drops the listeners (also
        // under the lock), so a listener is never added after that. Without one, the stream
        // has no sender and ends at once.
        if self.end.borrow().is_none() {
            shared.listeners.push(sender);
        }
        drop(shared);
        let changes = Changes {
            receiver,
            _keep_feeding: self.end.clone(),
        };
        (result, changes)
    }

    /// Whether the feed has ended, so that reads return the last known state and not the
    /// current one.
    #[must_use]
    pub fn is_stale(&self) -> bool {
        self.end.borrow().is_some()
    }

    /// Why the feed ended, or `None` while it is live. Does not wait.
    #[must_use]
    pub fn end_reason(&self) -> Option<FeedEnd> {
        self.end.borrow().clone()
    }

    /// Waits until the feed has ended and says why. Resolves at once if it already has.
    pub async fn ended(&self) -> FeedEnd {
        let mut end = self.end.clone();
        let reason = match end.wait_for(Option::is_some).await {
            Ok(reason) => reason.clone(),
            Err(_) => None,
        };
        // Without a reason the task was torn down from outside (the runtime shut down).
        reason.unwrap_or_else(|| {
            FeedEnd::Closed(CloseReason::Io(
                "the state feed task was stopped".to_owned(),
            ))
        })
    }
}

/// A panic in a reader's closure must not take the cache away from everyone else: the
/// cache is only written by [`Shared::apply`], which leaves it whole.
fn read(shared: &RwLock<Shared>) -> RwLockReadGuard<'_, Shared> {
    shared.read().unwrap_or_else(PoisonError::into_inner)
}

fn write(shared: &RwLock<Shared>) -> RwLockWriteGuard<'_, Shared> {
    shared.write().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// Applies one event and hands its changes to every listener. Never waits.
    fn apply(&mut self, event: &Value) -> Result<(), CacheError> {
        let changes = self.cache.apply(event)?;
        self.listeners.retain(|listener| {
            changes
                .iter()
                .all(|change| listener.send(change.clone()).is_ok())
        });
        Ok(())
    }
}

/// The background task: applies every event until the feed ends or nobody listens.
async fn feed(
    mut events: Subscription,
    client: Client,
    shared: Arc<RwLock<Shared>>,
    end: watch::Sender<Option<FeedEnd>>,
) {
    let reason = loop {
        let event = tokio::select! {
            event = events.next() => event,
            // Every `LiveStates` and every `Changes` is gone: nobody can read the cache.
            () = end.closed() => return,
        };
        let Some(event) = event else {
            break FeedEnd::Closed(client.closed().await);
        };
        // The lock is taken and released inside this statement: nothing waits under it.
        let applied = write(&shared).apply(&event);
        if let Err(error) = applied {
            break FeedEnd::Malformed(error);
        }
    };
    // Stop listening to Home Assistant before telling anyone: nothing more is applied.
    drop(events);
    let mut shared = write(&shared);
    end.send_replace(Some(reason));
    // Dropping the senders ends every `Changes` stream, after the changes it still holds.
    shared.listeners.clear();
}

/// The changes to a [`LiveStates`] since [`LiveStates::changes`] was called, as a
/// [`Stream`]. See there for the guarantees and the buffering.
///
/// The stream ends when the feed ends, after the changes that were applied before that.
#[derive(Debug)]
pub struct Changes {
    receiver: mpsc::UnboundedReceiver<Change>,
    /// Keeps the background task feeding while only streams are left.
    _keep_feeding: watch::Receiver<Option<FeedEnd>>,
}

impl Changes {
    /// Waits for the next change. `None` when the feed has ended.
    ///
    /// The same as `StreamExt::next`, without the import. Cancel-safe.
    pub async fn next(&mut self) -> Option<Change> {
        self.receiver.recv().await
    }
}

impl Stream for Changes {
    type Item = Change;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Change>> {
        self.receiver.poll_recv(cx)
    }
}
