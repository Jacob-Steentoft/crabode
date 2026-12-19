//! A [`StateCache`] kept up to date from one connection: [`LiveStates`], and the two ways to
//! follow it, [`Watch`] and [`Changes`].

use std::collections::BTreeSet;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::task::{Context, Poll};

use crabode_client::command::SubscribeEntities;
use crabode_client::{Client, CloseReason, Lagged, SkipLagged, Subscription};
use futures_core::Stream;
use serde_json::Value;
use tokio::sync::watch;

use crate::Error;
use crate::cache::{CacheError, Change, StateCache};
use crate::entity::{Entity, EntityId};
use crate::features::HasFeatures;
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
    /// The background task stopped without the feed ending: the Tokio runtime it ran on
    /// shut down, or the task panicked.
    #[error("the task that feeds the states stopped")]
    Stopped,
    /// The feed fell so far behind Home Assistant that events were dropped
    /// ([`ClientOptions::queue_limit`](crabode_client::ClientOptions::queue_limit)). The
    /// cache stopped at the state before the gap: it cannot be brought up to date from what
    /// is left, only by reading every state again, which a new connection does.
    #[error("the state feed fell behind and {} {} dropped", .0.missed, if .0.missed == 1 { "event was" } else { "events were" })]
    Lagged(#[source] Lagged),
}

/// One reader of the changes: a [`Watch`] or a [`Changes`] stream.
#[derive(Debug)]
struct Listener {
    /// The entities it wants to hear about. `None`: all of them.
    only: Option<BTreeSet<EntityId>>,
    sender: crabode_queue::Sender<Change>,
}

impl Listener {
    /// Hands over the changes it wants. False when its reader is gone.
    fn send(&self, changes: &[Change]) -> bool {
        let wanted = changes.iter().filter(|change| match &self.only {
            Some(only) => only.contains(&change.entity),
            None => true,
        });
        for change in wanted {
            if self.sender.send(change.clone()).is_err() {
                return false;
            }
        }
        // A reader that left is forgotten even if nothing it wanted ever changes again.
        !self.sender.is_closed()
    }
}

/// The cache and its listeners, under one lock: a listener that is added sees exactly the
/// changes applied after it was added.
#[derive(Debug)]
struct Shared {
    cache: StateCache,
    listeners: Vec<Listener>,
    /// The entities with a skipped change, each once, in the order they first came up.
    skipped: Vec<EntityId>,
}

/// The states of every entity, live from one connection.
///
/// [`start`](Self::start) subscribes with `subscribe_entities`, waits for the full
/// snapshot, and then keeps a [`StateCache`] up to date in a background task. A
/// `LiveStates` is a handle: cloning it is cheap and every clone reads the same cache.
///
/// # Reading now, and following along
///
/// [`get`](Self::get) and [`read`](Self::read) answer from the cache as it is at that
/// instant. That is the wrong thing to consult while working through changes one by one:
/// the cache may be several changes ahead of the one in hand (a switch that went on and
/// off again in one frame is off in the cache when the "on" change is read). To follow
/// entities, use a [`Watch`]: it carries its own view, which moves exactly one change at a
/// time.
///
/// # When the feed ends
///
/// The feed ends when the connection ends (this type never reconnects), when an event
/// cannot be applied, or when the background task is stopped. From then on the cache is
/// frozen: reads still answer, with the last state that was known, and
/// [`is_stale`](Self::is_stale) says so. [`ended`](Self::ended) waits for that moment, and
/// every [`Watch`] and [`Changes`] stream ends.
///
/// The background task also stops, and unsubscribes, when the last `LiveStates`, `Watch`
/// and `Changes` are dropped.
#[derive(Debug, Clone)]
pub struct LiveStates {
    shared: Arc<RwLock<Shared>>,
    end: watch::Receiver<Option<FeedEnd>>,
    selection: Option<Arc<Selection>>,
    /// How many changes a `Watch` or `Changes` holds for its reader.
    queue_limit: NonZeroUsize,
}

/// The entities a [`LiveStates`] was started for, when not all, and those outside it that were
/// read or watched, each warned about once.
#[derive(Debug)]
struct Selection {
    entities: SubscribeEntities,
    warned: Mutex<BTreeSet<EntityId>>,
}

impl LiveStates {
    /// Subscribes to the states of every entity and returns once the full snapshot is in
    /// the cache. Later events are applied by a background task.
    ///
    /// There is no timeout: wrap the call in `tokio::time::timeout` to give up on a server
    /// that does not answer.
    ///
    /// # Errors
    ///
    /// If the subscription is refused or the connection ends before the snapshot, or if the
    /// snapshot is malformed.
    ///
    /// # Panics
    ///
    /// If called outside a Tokio runtime (a task is spawned to feed the cache).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping it before it returns cancels the subscription it was making, and
    /// nothing is left behind.
    pub async fn start(client: &Client) -> Result<Self, Error> {
        Self::start_with(client, &SubscribeEntities::all()).await
    }

    /// Like [`start`](Self::start), for only some entities: those of
    /// [`SubscribeEntities::only`], or those a [filter](SubscribeEntities::filtered) lets
    /// through. The cache holds only those; every other entity reads as missing, a wait for it
    /// never ends, and the first read or watch of each such entity logs a warning (through
    /// [`get`](Self::get), [`get_raw`](Self::get_raw), [`watch`](Self::watch) and the waits;
    /// not through [`read`](Self::read)). Unlike
    /// [`RuntimeBuilder::entities`](crate::runtime::RuntimeBuilder::entities), this does not add
    /// `sun.sun`: the sun waits need it in the selection.
    ///
    /// # Errors
    ///
    /// As for [`start`](Self::start).
    ///
    /// # Panics
    ///
    /// If called outside a Tokio runtime (a task is spawned to feed the cache).
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: dropping it ends the subscription it was making, and nothing else changes.
    /// See [`start`](Self::start).
    pub async fn start_with(client: &Client, entities: &SubscribeEntities) -> Result<Self, Error> {
        let mut events = client
            .subscribe_to(entities)
            .await
            .map_err(Error::Subscribe)?
            .into_raw();
        // A queue never starts with a gap: the first item always fits.
        let Some(Ok(snapshot)) = events.next().await else {
            return Err(Error::Closed(client.closed().await));
        };
        let mut shared = Shared {
            cache: StateCache::new(),
            listeners: Vec::new(),
            skipped: Vec::new(),
        };
        shared.apply(&snapshot).map_err(Error::Snapshot)?;

        let shared = Arc::new(RwLock::new(shared));
        let (end_tx, end) = watch::channel(None);
        let guard = EndGuard {
            shared: Arc::clone(&shared),
            end: end_tx,
            reason: None,
        };
        tokio::spawn(feed(events, client.clone(), guard));
        let selection = (*entities != SubscribeEntities::all()).then(|| {
            Arc::new(Selection {
                entities: entities.clone(),
                warned: Mutex::new(BTreeSet::new()),
            })
        });
        Ok(Self {
            shared,
            end,
            selection,
            queue_limit: client.queue_limit(),
        })
    }

    /// Runs `f` on the cache and returns its result.
    ///
    /// `f` runs under a read lock, so keep it short: look things up, copy out what is
    /// needed, return. It is a plain closure, so it cannot wait on anything. It must not
    /// call back into this `LiveStates` (or a clone of it): that would take the same lock
    /// again, and can block for good.
    ///
    /// Unlike the other reads, it does not warn about an entity outside the selection of
    /// [`start_with`](Self::start_with): it cannot tell which entities `f` looks at.
    pub fn read<T>(&self, f: impl FnOnce(&StateCache) -> T) -> T {
        f(&read(&self.shared).cache)
    }

    /// Reads one entity through its typed view, as it is right now. See
    /// [`StateCache::get`].
    pub fn get<E: Entity>(&self, entity: E) -> Reading<E::State> {
        self.note_reads([entity.id()]);
        self.read(|cache| cache.get(entity))
    }

    /// What an entity can do, as it reports right now. See
    /// [`StateCache::supported_features`].
    #[must_use]
    pub fn supported_features<E: HasFeatures>(&self, entity: E) -> Option<E::Features> {
        self.note_reads([entity.id()]);
        self.read(|cache| cache.supported_features(entity))
    }

    /// The state of one entity as Home Assistant reported it, as it is right now. See
    /// [`StateCache::get_raw`].
    #[must_use]
    pub fn get_raw(&self, entity: EntityId) -> Option<Arc<RawState>> {
        self.note_reads([entity]);
        self.read(|cache| cache.get_raw(entity).cloned())
    }

    /// Follows some entities: their states as they are now, and every change to them from
    /// now on. See [`Watch`].
    ///
    /// The view is taken and the watch is registered in one step, so there is no gap and
    /// no overlap: every change that the view does not have yet arrives through
    /// [`Watch::next`], and no other.
    ///
    /// Only changes to `entities` are queued for this watch, so one that follows two
    /// lights costs nothing while the rest of the house is busy. An entity that the cache
    /// does not have (yet) can be watched: it is missing from the view until it is added.
    #[must_use]
    pub fn watch(&self, entities: impl IntoIterator<Item = EntityId>) -> Watch {
        let entities: BTreeSet<EntityId> = entities.into_iter().collect();
        self.note_reads(entities.iter().copied());
        self.register(Some(entities))
    }

    /// Warns, once per entity, about a read or a watch of an entity that the selection this
    /// was started with leaves out: it always reads as missing.
    pub(crate) fn note_reads(&self, entities: impl IntoIterator<Item = EntityId>) {
        let Some(selection) = &self.selection else {
            return;
        };
        let mut warned = selection
            .warned
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for entity in entities {
            if !selection.entities.includes(entity.as_str()) && warned.insert(entity) {
                tracing::warn!(
                    entity = entity.as_str(),
                    "this entity is outside the entities the runtime follows: it reads as \
                     missing and a wait for it never ends"
                );
            }
        }
    }

    /// Follows every entity. Like [`watch`](Self::watch), with a view of everything.
    #[must_use]
    pub fn watch_all(&self) -> Watch {
        self.register(None)
    }

    /// Every change to the cache from now on, in the order it was applied, without a view.
    ///
    /// Each call returns an independent stream, and each stream sees every change that is
    /// applied after the call: none is skipped, whatever the other streams do. The stream
    /// ends when the feed ends.
    ///
    /// A change is whatever one step of an event did to one entity, including steps that
    /// only touched an attribute, a time or the context; [`Change`] has the predicates to
    /// tell them apart.
    ///
    /// A `Change` carries the state before and after, and that is all there is to go on
    /// here. To also ask how *other* entities stood at the moment of a change, use
    /// [`watch`](Self::watch) and its view; do not read this `LiveStates` for that, which
    /// may be further along.
    ///
    /// # A slow reader
    ///
    /// Changes wait until the stream is read, and the feed never waits for a reader: a slow
    /// one must not hold up the cache, and through it every other reader. They wait up to
    /// the [`queue_limit`](crabode_client::ClientOptions::queue_limit) of the connection.
    /// When a reader is that far behind, newer changes are dropped and counted, and after the
    /// changes it still has the stream yields one `Err(`[`Lagged`]`)` with their number,
    /// then the changes after them. A [`Watch`] does the same, and also moves its view to
    /// the cache as it is at that point.
    #[must_use]
    pub fn changes(&self) -> Changes {
        let (receiver, end) = self.listen(None, |_| ()).1;
        Changes { receiver, end }
    }

    /// How many changes were skipped because they were for an entity that the cache does
    /// not have. See [`StateCache::skipped_changes`] and
    /// [`skipped_entities`](Self::skipped_entities).
    #[must_use]
    pub fn skipped_changes(&self) -> u64 {
        self.read(StateCache::skipped_changes)
    }

    /// The entities that had a change skipped because the cache does not have them: each
    /// entity once, in the order they first came up. Normally empty.
    ///
    /// Home Assistant leaves a state that it cannot write as JSON out of the snapshot and
    /// still sends its changes. Such an entity reads as [`Reading::Missing`] for as long as
    /// the connection lasts, and this list is how to find out which ones they are.
    #[must_use]
    pub fn skipped_entities(&self) -> Vec<EntityId> {
        read(&self.shared).skipped.clone()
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
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing.
    pub async fn ended(&self) -> FeedEnd {
        let mut end = self.end.clone();
        let reason = match end.wait_for(Option::is_some).await {
            Ok(reason) => reason.clone(),
            Err(_) => None,
        };
        // The feed task records a reason before it lets go of the channel.
        reason.unwrap_or(FeedEnd::Stopped)
    }

    fn register(&self, only: Option<BTreeSet<EntityId>>) -> Watch {
        let seed = only.clone();
        let (view, (receiver, end)) =
            self.listen(only.clone(), |cache| seed_view(cache, seed.as_ref()));
        Watch {
            view,
            receiver,
            end,
            shared: Arc::clone(&self.shared),
            only,
        }
    }

    /// Adds a listener and, in the same step, lets `seed` look at the cache: the listener
    /// gets exactly the changes that `seed` did not see.
    fn listen<T>(
        &self,
        only: Option<BTreeSet<EntityId>>,
        seed: impl FnOnce(&StateCache) -> T,
    ) -> (T, (crabode_queue::Receiver<Change>, EndWatch)) {
        let (sender, receiver) = crabode_queue::channel(self.queue_limit);
        let mut shared = write(&self.shared);
        let seeded = seed(&shared.cache);
        // Checked under the lock: the feed sets the end before it drops the listeners (also
        // under the lock), so a listener is never added after that. Without one, the reader
        // has no sender and ends at once.
        if self.end.borrow().is_none() {
            shared.listeners.push(Listener { only, sender });
        }
        drop(shared);
        (seeded, (receiver, self.end.clone()))
    }
}

/// The view of a watch: the watched entities, or all of them.
fn seed_view(cache: &StateCache, only: Option<&BTreeSet<EntityId>>) -> StateCache {
    match only {
        Some(entities) => cache.subset(entities),
        None => cache.snapshot(),
    }
}

/// The receiving end of the feed's end. Holding one also keeps the feed task going.
type EndWatch = watch::Receiver<Option<FeedEnd>>;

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
        let applied = self.cache.apply(event)?;
        for entity in applied.skipped {
            if !self.skipped.contains(&entity) {
                self.skipped.push(entity);
            }
        }
        self.listeners
            .retain(|listener| listener.send(&applied.changes));
        Ok(())
    }
}

/// Records why the feed ended and ends every reader, when the feed task is done with it:
/// at its end, and also if the task is dropped half-way (the runtime shut down) or
/// unwinds from a panic. Without it, such an end would leave `is_stale` false and every
/// reader waiting for good.
struct EndGuard {
    shared: Arc<RwLock<Shared>>,
    end: watch::Sender<Option<FeedEnd>>,
    /// Why the feed ended, once the task knows. `None` until then.
    reason: Option<FeedEnd>,
}

impl Drop for EndGuard {
    fn drop(&mut self) {
        let reason = self.reason.take().unwrap_or(FeedEnd::Stopped);
        let mut shared = write(&self.shared);
        self.end.send_replace(Some(reason));
        // Dropping the senders ends every reader, after the changes it still holds.
        shared.listeners.clear();
    }
}

/// The background task: applies every event until the feed ends or nobody listens.
async fn feed(mut events: Subscription, client: Client, mut guard: EndGuard) {
    loop {
        let event = tokio::select! {
            event = events.next() => event,
            // Every `LiveStates`, `Watch` and `Changes` is gone: nobody can read the cache.
            () = guard.end.closed() => break,
        };
        let event = match event {
            Some(Ok(event)) => event,
            Some(Err(lagged)) => {
                guard.reason = Some(FeedEnd::Lagged(lagged));
                break;
            }
            None => {
                guard.reason = Some(FeedEnd::Closed(client.closed().await));
                break;
            }
        };
        // The lock is taken and released inside this statement: nothing waits under it.
        let applied = write(&guard.shared).apply(&event);
        if let Err(error) = applied {
            guard.reason = Some(FeedEnd::Malformed(error));
            break;
        }
    }
    // Stop listening to Home Assistant before telling anyone: nothing more is applied.
    drop(events);
    drop(guard);
}

/// Some entities followed one change at a time, with a view that is always consistent
/// with the change in hand. From [`LiveStates::watch`] and [`LiveStates::watch_all`].
///
/// A `Watch` owns a private [view](Self::view) of its entities. [`next`](Self::next) takes
/// the next change, applies it to the view, and returns it. So after `next` has returned a
/// change, the view is the world exactly as it was right after that change: never further
/// along, however far the live cache has moved in the meantime. Two changes that arrive
/// together (on, then off, in one frame) are two steps, and the view shows each.
///
/// This is what waiting for a condition is built on: evaluate the condition on the view,
/// and again after each `next`.
///
/// ```no_run
/// use crabode::LiveStates;
/// use crabode::entity::{BinarySensor, Light};
///
/// const PORCH: Light = Light::new("light.porch");
/// const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
///
/// /// Waits until there is motion on the porch while its light is off.
/// /// False if the feed ended first.
/// async fn dark_motion(states: &LiveStates) -> bool {
///     let mut watch = states.watch([PORCH.id(), PORCH_MOTION.id()]);
///     loop {
///         let view = watch.view();
///         if view.get(PORCH_MOTION).is_and(|motion| motion.is_on())
///             && view.get(PORCH).is_and(|porch| porch.is_off())
///         {
///             return true;
///         }
///         if watch.next().await.is_none() {
///             return false;
///         }
///     }
/// }
/// ```
///
/// Changes wait until they are read, up to a limit: see "A slow reader" under
/// [`LiveStates::changes`]. Only changes to the watched entities are queued.
#[derive(Debug)]
pub struct Watch {
    view: StateCache,
    receiver: crabode_queue::Receiver<Change>,
    end: EndWatch,
    /// The cache, to take the view again after a gap.
    shared: Arc<RwLock<Shared>>,
    only: Option<BTreeSet<EntityId>>,
}

impl Watch {
    /// Waits for the next change to a watched entity, moves the view to it, and returns
    /// it. `None` when the feed has ended and every change before that has been handed
    /// out; the view then stays at the last one.
    ///
    /// `Err` when this watch fell so far behind that changes were dropped: the view has
    /// then moved to the cache as it is now, and the changes in between are not handed out.
    /// [`Lagged::missed`] counts them. The changes after that come one at a time again.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: a call that is dropped has taken no change.
    pub async fn next(&mut self) -> Option<Result<Change, Lagged>> {
        std::future::poll_fn(|cx| self.poll_change(cx)).await
    }

    fn poll_change(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<Change, Lagged>>> {
        let next = std::task::ready!(self.receiver.poll_recv(cx));
        Poll::Ready(next.map(|next| match next {
            Ok(change) => {
                self.view.apply_change(&change);
                Ok(change)
            }
            Err(lagged) => Err(self.catch_up(lagged)),
        }))
    }

    /// Takes the view again from the cache, and drops the changes it already holds. Under the
    /// lock the feed applies and queues under, so the changes queued after this are exactly
    /// those the new view does not have.
    fn catch_up(&mut self, lagged: Lagged) -> Lagged {
        let shared = read(&self.shared);
        let mut missed = lagged.missed;
        while let Some(skipped) = self.receiver.try_recv() {
            missed = missed.saturating_add(match skipped {
                Ok(_) => 1,
                Err(lagged) => lagged.missed,
            });
        }
        self.view = seed_view(&shared.cache, self.only.as_ref());
        Lagged { missed }
    }

    /// The watched entities as they were right after the change that [`next`](Self::next)
    /// returned last (or, before the first, when the watch was made).
    ///
    /// It is a [`StateCache`] that holds only the watched entities, and so a
    /// [`StateView`](crate::StateView). An entity that is not watched is missing from it.
    #[must_use]
    pub fn view(&self) -> &StateCache {
        &self.view
    }

    /// Reads one watched entity from the [view](Self::view).
    pub fn get<E: Entity>(&self, entity: E) -> Reading<E::State> {
        self.view.get(entity)
    }

    /// This watch without the gaps: a [`Lagged`] is logged as a warning that says `what` was
    /// missed, and skipped. The view has caught up by then, so it still shows the watched
    /// entities as they are; read it through [`SkipLagged::get_ref`]. See [`SkipLagged`].
    pub fn skip_lagged(self, what: impl Into<std::borrow::Cow<'static, str>>) -> SkipLagged<Self> {
        SkipLagged::new(self, what)
    }

    /// Why the feed ended, or `None` while it is live. Does not wait.
    ///
    /// The feed can have ended while changes from before the end are still waiting here:
    /// [`next`](Self::next) hands those out first.
    #[must_use]
    pub fn end_reason(&self) -> Option<FeedEnd> {
        self.end.borrow().clone()
    }
}

impl Stream for Watch {
    type Item = Result<Change, Lagged>;

    /// Like [`Watch::next`]: the view has moved to the change when it is yielded.
    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Change, Lagged>>> {
        self.poll_change(cx)
    }
}

/// The changes to a [`LiveStates`] since [`LiveStates::changes`] was called, as a
/// [`Stream`]. See there for the guarantees and for a slow reader.
///
/// The stream ends when the feed ends, after the changes that were applied before that.
#[derive(Debug)]
pub struct Changes {
    receiver: crabode_queue::Receiver<Change>,
    end: EndWatch,
}

impl Changes {
    /// Waits for the next change: `Err` where changes were dropped because this stream fell
    /// too far behind, `None` when the feed has ended.
    ///
    /// The same as `StreamExt::next`, without the import.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: a call that is dropped has taken no change.
    pub async fn next(&mut self) -> Option<Result<Change, Lagged>> {
        self.receiver.recv().await
    }

    /// These changes without the gaps: a [`Lagged`] is logged as a warning that says `what`
    /// was missed, and skipped. For a program that cannot do anything about a gap. See
    /// [`SkipLagged`]; the stream ends when the feed does.
    ///
    /// A [`Watch`] can be wrapped the same way ([`Watch::skip_lagged`]); its view is then read
    /// through [`SkipLagged::get_ref`].
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
    /// use crabode::entity::BinarySensor;
    /// use crabode::testing::FakeHa;
    ///
    /// const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
    ///
    /// let fake = FakeHa::new();
    /// fake.update_state(PORCH_MOTION, "off");
    /// let motion = fake.clone();
    /// let change = fake
    ///     .run_automation(|ha| async move {
    ///         let mut changes = ha.changes().skip_lagged("state changes");
    ///         // In a house, someone walks onto the porch.
    ///         motion.update_state(PORCH_MOTION, "on");
    ///         changes.next().await
    ///     })
    ///     .await;
    /// assert_eq!(change.map(|change| change.entity), Some(PORCH_MOTION.id()));
    /// # }
    /// ```
    pub fn skip_lagged(self, what: impl Into<std::borrow::Cow<'static, str>>) -> SkipLagged<Self> {
        SkipLagged::new(self, what)
    }

    /// Why the feed ended, or `None` while it is live. Does not wait.
    ///
    /// The feed can have ended while changes from before the end are still waiting here:
    /// [`next`](Self::next) hands those out first.
    #[must_use]
    pub fn end_reason(&self) -> Option<FeedEnd> {
        self.end.borrow().clone()
    }
}

impl Stream for Changes {
    type Item = Result<Change, Lagged>;

    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Change, Lagged>>> {
        self.receiver.poll_recv(cx)
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use crabode_client::command::SubscribeEntities;
    use serde_json::json;
    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::subscriber::Interest;
    use tracing::{Event, Level, Metadata, Subscriber};

    use super::LiveStates;
    use crate::entity::Light;
    use crate::testing::FakeHa;

    const PORCH: Light = Light::new("light.porch");
    const ATTIC: Light = Light::new("light.attic");
    const CELLAR: Light = Light::new("light.cellar");

    /// Counts the warnings about entities outside the selection.
    struct Warnings(Arc<AtomicUsize>);

    struct Message(bool);

    impl Visit for Message {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.0 |= format!("{value:?}").contains("outside the entities the runtime follows");
            }
        }
    }

    impl Subscriber for Warnings {
        fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
            Interest::sometimes()
        }
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            *metadata.level() == Level::WARN
        }
        fn new_span(&self, _: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }
        fn record(&self, _: &Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &Id, _: &Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut message = Message(false);
            event.record(&mut message);
            if message.0 {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        fn enter(&self, _: &Id) {}
        fn exit(&self, _: &Id) {}
    }

    #[tokio::test(start_paused = true)]
    async fn an_entity_outside_the_selection_is_warned_about_once() {
        let warnings = Arc::new(AtomicUsize::new(0));
        let _guard = tracing::subscriber::set_default(Warnings(Arc::clone(&warnings)));
        let count = || warnings.load(Ordering::SeqCst);
        let fake = FakeHa::new();
        for light in [PORCH, ATTIC, CELLAR] {
            fake.set_state(light, "on", json!({}));
        }
        let client = fake.connect().await.expect("connecting");
        let states = LiveStates::start_with(&client, &SubscribeEntities::only(["light.porch"]))
            .await
            .expect("the snapshot");

        assert!(states.get_raw(PORCH.id()).is_some());
        assert!(states.holds(&PORCH.on()));
        let _porch = states.watch([PORCH.id()]);
        assert_eq!(count(), 0);

        assert!(states.get_raw(ATTIC.id()).is_none());
        assert!(states.get_raw(ATTIC.id()).is_none());
        assert_eq!(count(), 1);
        let _attic = states.watch([PORCH.id(), ATTIC.id()]);
        assert!(!states.holds(&ATTIC.on()));
        assert_eq!(count(), 1);

        assert!(!states.holds(&CELLAR.on()));
        assert!(!states.holds(&CELLAR.on()));
        assert_eq!(count(), 2);

        states.read(|cache| assert!(cache.get_raw(CELLAR.id()).is_none()));
        let all = LiveStates::start(&client).await.expect("the snapshot");
        assert!(all.get_raw(ATTIC.id()).is_some());
        assert_eq!(count(), 2);
    }
}
