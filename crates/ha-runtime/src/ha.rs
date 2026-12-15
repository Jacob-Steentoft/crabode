//! [`Ha`]: what an automation is given to work with.
//!
//! The [`Runtime`](crate::runtime::Runtime) calls the function of each automation with a
//! fresh `Ha` every time it starts the automation: once per generation (the lifetime of one
//! connection to Home Assistant), and again after the automation failed.
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use ha_runtime::Ha;
//! use ha_runtime::entity::{BinarySensor, Light};
//! use ha_runtime::runtime::BoxError;
//! use serde_json::json;
//!
//! const PORCH: Light = Light::new("light.porch");
//! const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
//!
//! /// Says so in the log whenever there is motion on the porch while its light is off.
//! async fn porch_watcher(ha: Ha) -> Result<(), BoxError> {
//!     let mut watch = ha.watch([PORCH.id(), PORCH_MOTION.id()]);
//!     // Until service calls have their own methods, the client is the way to send one.
//!     let client = ha.client().clone();
//!     loop {
//!         if watch.get(PORCH_MOTION).is_and(|motion| motion.is_on())
//!             && watch.get(PORCH).is_and(|porch| porch.is_off())
//!         {
//!             let fields = json!({
//!                 "domain": "logbook",
//!                 "service": "log",
//!                 "service_data": {"name": ha.name(), "message": "motion in the dark"},
//!             });
//!             client.call("call_service", fields).await?;
//!             ha.sleep(Duration::from_secs(60)).await;
//!         }
//!         if watch.next().await.is_none() {
//!             // The generation is over, and so is this start of the automation.
//!             return Ok(());
//!         }
//!     }
//! }
//! ```

// Where the next parts of the runtime plug in (see `docs/design.md`, "Runtime"):
//
// - Conditions and waits (`wait_until(cond).for_at_least(..)`): a method of `Ha` that
//   builds the wait from `self.states()` (a `Watch` on the entities of the condition).
//   Nothing else is needed from here: a wait is cancelled by dropping it, and the task
//   it runs in is cancelled with the generation.
// - Service calls: methods of `Ha` that send through `self.client()`. What they need per
//   generation (the remembered context ids, the dry-run switch) belongs in `Generation`
//   below, which is built in `runtime.rs` (`Runtime::generation`) once per connection.
// - The persistent store outlives generations: it belongs in the `Runtime` (set on the
//   `RuntimeBuilder`), with a handle to it in `Generation`, and a `store()` method here.

use std::fmt;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt;
use ha_client::Client;
use tokio::sync::oneshot;
use tokio::task::AbortHandle;
use tracing::Instrument;

use crate::entity::{Entity, EntityId};
use crate::live::{Changes, LiveStates, Watch};
use crate::state::{RawState, Reading};
use crate::tasks::{Run, Tasks};

/// What every [`Ha`] of one generation shares.
#[derive(Debug)]
pub(crate) struct Generation {
    /// Counts the generations of a runtime, from 1.
    pub(crate) number: u64,
    pub(crate) client: Client,
    pub(crate) states: LiveStates,
    pub(crate) tasks: Arc<Tasks>,
    /// The time zone Home Assistant is set to, from `get_config` when the generation began.
    pub(crate) time_zone: Option<String>,
}

/// The handle an automation works with: the states of Home Assistant, time, and tasks of
/// its own.
///
/// A `Ha` is cheap to clone, and every clone is the same handle. It belongs to **one start
/// of one automation in one generation**. When the connection to Home Assistant ends, the
/// runtime cancels the automation and every task it [spawned](Self::spawn), and calls the
/// automation's function again, with a new `Ha`, once it has reconnected. An automation
/// therefore never has to notice a reconnect: it is started fresh, reads the states as
/// they are now, and goes on from there.
///
/// A `Ha` that is kept beyond its time (in a thread, or a task started with
/// `tokio::spawn` instead of [`spawn`](Self::spawn)) still answers, with the last states
/// that were known ([`LiveStates::is_stale`] says so), cannot send anything (its connection
/// is closed) and cannot spawn.
#[derive(Clone)]
pub struct Ha {
    inner: Arc<Inner>,
}

struct Inner {
    name: Arc<str>,
    run: Run,
    generation: Arc<Generation>,
    /// The span of this run: the tasks it spawns log under it.
    span: tracing::Span,
}

impl Ha {
    pub(crate) fn new(
        name: Arc<str>,
        run: Run,
        generation: Arc<Generation>,
        span: tracing::Span,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                name,
                run,
                generation,
                span,
            }),
        }
    }

    /// The name the automation was registered with.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.inner.name
    }

    /// The number of the generation this handle belongs to: 1 for the first connection of
    /// the runtime, one more for every connection after it.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.inner.generation.number
    }

    /// The version of Home Assistant, as it reported when this generation connected.
    #[must_use]
    pub fn ha_version(&self) -> &str {
        self.inner.generation.client.ha_version()
    }

    /// The time zone Home Assistant is set to (such as `Europe/Paris`), as `get_config`
    /// reported it when this generation began. `None` if it did not say.
    #[must_use]
    pub fn time_zone(&self) -> Option<&str> {
        self.inner.generation.time_zone.as_deref()
    }

    /// The connection of this generation: the way to send any command
    /// ([`Client::call`]) or subscribe to anything ([`Client::subscribe`]) that this
    /// handle has no method for.
    ///
    /// The runtime closes the connection when the generation ends. Do not close it from
    /// an automation: that ends the generation for every automation.
    #[must_use]
    pub fn client(&self) -> &Client {
        &self.inner.generation.client
    }

    /// The states of every entity, live for as long as this generation lasts.
    #[must_use]
    pub fn states(&self) -> &LiveStates {
        &self.inner.generation.states
    }

    /// Reads one entity through its typed view, as it is right now.
    ///
    /// An entity that Home Assistant has only restored from its registry, because its
    /// integration has not loaded (yet), reads as [`Reading::NotLoaded`], not as
    /// unavailable.
    pub fn get<E: Entity>(&self, entity: E) -> Reading<E::State> {
        self.states().get(entity)
    }

    /// The state of one entity as Home Assistant reported it, as it is right now. `None`
    /// if there is no such entity.
    #[must_use]
    pub fn get_raw(&self, entity: EntityId) -> Option<Arc<RawState>> {
        self.states().get_raw(entity)
    }

    /// Follows some entities: their states as they are now, and every change to them
    /// from now on, one at a time. See [`Watch`].
    ///
    /// A `Watch` is also the stream of the changes of these entities
    /// ([`Watch::next`], or as a `Stream`). Changes are edges, and only live ones: the
    /// states that were there when the generation began are in the view, and never
    /// arrive as a change. The stream ends when the generation does.
    #[must_use]
    pub fn watch(&self, entities: impl IntoIterator<Item = EntityId>) -> Watch {
        self.states().watch(entities)
    }

    /// Follows every entity. See [`watch`](Self::watch).
    #[must_use]
    pub fn watch_all(&self) -> Watch {
        self.states().watch_all()
    }

    /// Every change to any entity from now on, without a view. See
    /// [`LiveStates::changes`].
    #[must_use]
    pub fn changes(&self) -> Changes {
        self.states().changes()
    }

    /// Waits for `duration`.
    ///
    /// This is Tokio's clock, so a test on the paused clock does not wait. A sleep does
    /// not survive the generation: the automation is cancelled with it and starts over.
    pub async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }

    /// Runs `future` as a task of its own, next to the automation.
    ///
    /// The task belongs to this start of the automation. It is cancelled when the
    /// generation ends (the connection is lost), when the automation is restarted after an
    /// error or a panic, and when the runtime shuts down; the runtime waits until it is
    /// gone before it goes on. It is *not* cancelled when the automation returns
    /// `Ok(())`: an automation may start its tasks and return, and they run until the
    /// generation ends.
    ///
    /// A panic in the task is logged and ends that task only. Dropping the returned
    /// [`Task`] does nothing to the task; [`Task::abort`] cancels it.
    ///
    /// If this handle is no longer current (its generation has ended, or the automation
    /// has been restarted since), nothing is started and the returned `Task` is already
    /// finished.
    ///
    /// Cancelling takes effect when the task next waits for something. A task that never
    /// waits (a long computation, blocking I/O) cannot be cancelled and holds up the
    /// reconnect.
    ///
    /// Must be called from within a Tokio runtime.
    pub fn spawn<F>(&self, future: F) -> Task<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let (sender, result) = oneshot::channel();
        let name = Arc::clone(&self.inner.name);
        let task = async move {
            match AssertUnwindSafe(future).catch_unwind().await {
                // Nobody may be waiting for the output.
                Ok(output) => drop(sender.send(output)),
                Err(panic) => tracing::error!(
                    automation = %name,
                    panic = %panic_message(panic.as_ref()),
                    "a task spawned by the automation panicked",
                ),
            }
        }
        .instrument(self.inner.span.clone());
        let abort = self
            .inner
            .generation
            .tasks
            .spawn(Some(self.inner.run), task);
        Task { abort, result }
    }
}

impl fmt::Debug for Ha {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ha")
            .field("name", &self.name())
            .field("generation", &self.generation())
            .field("run", &self.inner.run.number)
            .finish_non_exhaustive()
    }
}

/// A task started with [`Ha::spawn`].
///
/// Dropping this does not cancel the task: it runs until it finishes or the runtime cancels
/// it (see [`Ha::spawn`]).
#[derive(Debug)]
pub struct Task<T> {
    /// `None`: the task was never started.
    abort: Option<AbortHandle>,
    result: oneshot::Receiver<T>,
}

impl<T> Task<T> {
    /// Cancels the task. It stops when it next waits for something; a task that has
    /// finished is not affected.
    pub fn abort(&self) {
        if let Some(abort) = &self.abort {
            abort.abort();
        }
    }

    /// Whether the task has ended: it finished, panicked, was cancelled, or was never
    /// started.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.abort.as_ref().is_none_or(AbortHandle::is_finished)
    }

    /// Waits for the task to end and returns its output. `None` if it was cancelled,
    /// panicked, or was never started.
    pub async fn join(self) -> Option<T> {
        self.result.await.ok()
    }
}

/// The message of a panic, as far as it can be read.
pub(crate) fn panic_message(panic: &(dyn std::any::Any + Send)) -> &str {
    if let Some(message) = panic.downcast_ref::<&'static str>() {
        message
    } else if let Some(message) = panic.downcast_ref::<String>() {
        message
    } else {
        "(a panic without a text message)"
    }
}
