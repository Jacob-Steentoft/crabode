//! [`Cooldown`]: lets something happen, and then not again for a while.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

/// Lets something through, and then nothing for a period: for an action that must not be
/// repeated at once, such as a notification.
///
/// [`ready`](Self::ready) answers "may this happen now?" and, when it says yes, starts the
/// period in which it says no.
///
/// ```no_run
/// use std::time::Duration;
///
/// use crabode::entity::BinarySensor;
/// use crabode::live::FeedEnd;
/// use crabode::{Cooldown, LiveStates};
///
/// const DOORBELL: BinarySensor = BinarySensor::new("binary_sensor.doorbell");
///
/// async fn announce_visitors(states: &LiveStates, announced: Cooldown) -> Result<(), FeedEnd> {
///     loop {
///         states.wait_until_next(DOORBELL.on()).await?;
///         if announced.ready() {
///             // … at most one announcement a minute, however often the bell is rung.
///         }
///     }
/// }
/// # async fn start(states: &LiveStates) -> Result<(), FeedEnd> {
/// announce_visitors(states, Cooldown::new(Duration::from_secs(60))).await
/// # }
/// ```
///
/// A `Cooldown` is a handle: cloning it is cheap, and every clone shares the one period.
/// So a cooldown that is made outside an automation and cloned into each start of it
/// keeps counting when the automation is started again after a reconnect, where one that
/// is made inside the automation would start from nothing. It lives in memory: a restart
/// of the program forgets it.
///
/// The time is Tokio's (`tokio::time::Instant`), so a test with the clock paused can move
/// it.
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() {
/// use std::time::Duration;
///
/// use crabode::Cooldown;
///
/// let cooldown = Cooldown::new(Duration::from_secs(60));
/// assert!(cooldown.ready()); // the first one goes through and starts the period
/// assert!(!cooldown.ready());
/// tokio::time::advance(Duration::from_secs(61)).await;
/// assert!(cooldown.ready());
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct Cooldown {
    period: Duration,
    /// When the running period started. `None`: none has started yet, or it was reset.
    started: Arc<Mutex<Option<Instant>>>,
}

impl Cooldown {
    /// A cooldown that lets one thing through per `period`. Nothing is running at first:
    /// the first [`ready`](Self::ready) says yes.
    #[must_use]
    pub fn new(period: Duration) -> Self {
        Self {
            period,
            started: Arc::new(Mutex::new(None)),
        }
    }

    /// Whether the thing may happen now. If so, the period starts, and until it is over
    /// every call says no. A call that says no changes nothing: the period is not
    /// extended.
    ///
    /// The period is over exactly `period` after the call that started it.
    #[must_use = "the answer says whether to go on; use `reset` to only clear the period"]
    pub fn ready(&self) -> bool {
        let mut started = self.lock();
        let now = Instant::now();
        if Self::running(*started, self.period, now) {
            return false;
        }
        *started = Some(now);
        true
    }

    /// Whether a period is running: [`ready`](Self::ready) would say no. Starts nothing.
    #[must_use]
    pub fn is_cooling(&self) -> bool {
        self.remaining().is_some()
    }

    /// How long the running period still lasts. `None` if none is running.
    #[must_use]
    pub fn remaining(&self) -> Option<Duration> {
        let started = (*self.lock())?;
        let left = self.period.saturating_sub(started.elapsed());
        (!left.is_zero()).then_some(left)
    }

    /// Ends the running period, if there is one: the next [`ready`](Self::ready) says yes.
    pub fn reset(&self) {
        *self.lock() = None;
    }

    /// The period.
    #[must_use]
    pub fn period(&self) -> Duration {
        self.period
    }

    fn running(started: Option<Instant>, period: Duration, now: Instant) -> bool {
        started.is_some_and(|started| now.saturating_duration_since(started) < period)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Instant>> {
        // The lock is only held to read or replace the time: it cannot be left half-done.
        self.started.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
