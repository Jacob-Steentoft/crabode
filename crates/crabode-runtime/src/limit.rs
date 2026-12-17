//! A limit on how fast one automation may call services: [`CallLimit`].
//!
//! An automation that goes round its loop without ever waiting would call services as fast
//! as the connection takes them, for as long as nobody notices. This is the safety net: a
//! token bucket. The automation starts with a full bucket of [`burst`](CallLimit::burst)
//! calls, every call takes one out, and one comes back every
//! [`refill_every`](CallLimit::refill_every). A call that finds the bucket empty is **not
//! sent and not delayed**: it fails at once with
//! [`ServiceErrorKind::RateLimited`](crate::call::ServiceErrorKind::RateLimited), which says
//! that nothing was sent. The automation then ends with an error (as it does with `?`), and
//! the supervisor starts it again after its backoff.
//!
//! The default is a burst of 100 calls, refilled at one call per second: far above what an
//! automation does when it works (a scene of fifty lights is a burst), far below a loop.
//!
//! What the limit counts:
//!
//! - Every call that would be handed to the connection, in live mode **and in dry-run
//!   mode** (a dry-run automation that loops must show it), through
//!   [`call`](crate::call::Caller::call), [`call_for_response`](crate::call::Caller::call_for_response)
//!   and [`query`](crate::call::Caller::query).
//! - Not a call that is turned away before that, because a field is `null` or because its
//!   target is an empty list: nothing would have been sent, and such a call cannot flood
//!   Home Assistant.
//!
//! In a [`Runtime`](crate::Runtime) the bucket belongs to the automation's name for the whole
//! run of the program: the supervisor's restarts and the reconnects (new generations) share
//! it, so a restart does not refill it. The runtime's settings are
//! [`RuntimeBuilder::call_limit`](crate::runtime::RuntimeBuilder::call_limit) and
//! [`call_limit_for`](crate::runtime::RuntimeBuilder::call_limit_for). A
//! [`Caller`](crate::call::Caller) made by hand has no limit unless it is given one
//! ([`CallerOptions::with_limit`](crate::call::CallerOptions::with_limit)).
//!
//! Time is Tokio's clock, so a test on the paused clock sees the bucket refill as virtual
//! time passes.
//!
//! When calls are refused, one warning names the automation, and at most one more follows
//! every [ten seconds](WARN_EVERY) with the number refused in between, however many calls
//! are turned away.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

/// The least time between two warnings about refused calls.
pub const WARN_EVERY: Duration = Duration::from_secs(10);

/// How fast an automation may call services. See the [module documentation](self).
///
/// ```
/// use std::time::Duration;
///
/// use crabode_runtime::limit::CallLimit;
///
/// // The default: a burst of 100, then one call per second.
/// assert_eq!(CallLimit::default(), CallLimit::new(100, Duration::from_secs(1)));
/// assert!(CallLimit::unlimited().is_unlimited());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallLimit {
    /// `None`: no limit.
    bucket: Option<Bucket>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bucket {
    burst: u32,
    refill_every: Duration,
}

impl CallLimit {
    /// A bucket of `burst` calls that gets one call back every `refill_every`.
    ///
    /// The bucket never holds more than `burst`, so a burst of 0 refuses every call. A
    /// `refill_every` of zero gives a call back at once, which is no limit at all.
    #[must_use]
    pub const fn new(burst: u32, refill_every: Duration) -> Self {
        Self {
            bucket: Some(Bucket {
                burst,
                refill_every,
            }),
        }
    }

    /// No limit: nothing is counted and nothing is refused.
    #[must_use]
    pub const fn unlimited() -> Self {
        Self { bucket: None }
    }

    /// Whether there is no limit.
    #[must_use]
    pub const fn is_unlimited(&self) -> bool {
        match self.bucket {
            None => true,
            Some(bucket) => bucket.refill_every.is_zero(),
        }
    }

    /// How many calls may be made in a row from a full bucket. `None` without a limit.
    #[must_use]
    pub const fn burst(&self) -> Option<u32> {
        match self.bucket {
            Some(bucket) => Some(bucket.burst),
            None => None,
        }
    }

    /// How long it takes for one call to come back. `None` without a limit.
    #[must_use]
    pub const fn refill_every(&self) -> Option<Duration> {
        match self.bucket {
            Some(bucket) => Some(bucket.refill_every),
            None => None,
        }
    }
}

impl Default for CallLimit {
    /// A burst of 100 calls, one more call every second.
    fn default() -> Self {
        Self::new(100, Duration::from_secs(1))
    }
}

/// The bucket of one automation (or one [`Caller`](crate::call::Caller) made by hand),
/// shared by every clone and, in the runtime, by every generation and restart.
pub(crate) struct Limiter {
    /// For the warning. `None` for a caller made by hand.
    name: Option<Arc<str>>,
    limit: CallLimit,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// `None` until the first call: the bucket starts full, whenever that is.
    tokens: Option<f64>,
    updated: Option<Instant>,
    /// Refused since the last warning.
    refused: u64,
    warned: Option<Instant>,
}

impl Limiter {
    pub(crate) fn new(name: Option<Arc<str>>, limit: CallLimit) -> Arc<Self> {
        Arc::new(Self {
            name,
            limit,
            state: Mutex::new(State::default()),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // Whole after every statement: a panic while it was locked broke nothing.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Takes one call out of the bucket. `false`: it is empty, and the call must not be
    /// sent. Logs the warning.
    pub(crate) fn admit(&self) -> bool {
        let Some(bucket) = self.limit.bucket else {
            return true;
        };
        if bucket.refill_every.is_zero() {
            return true;
        }
        let now = Instant::now();
        let mut state = self.state();
        let full = f64::from(bucket.burst);
        let mut tokens = state.tokens.unwrap_or(full);
        if let Some(updated) = state.updated {
            let back = now.saturating_duration_since(updated).as_secs_f64()
                / bucket.refill_every.as_secs_f64();
            tokens = (tokens + back).min(full);
        }
        state.updated = Some(now);
        if tokens >= 1.0 {
            state.tokens = Some(tokens - 1.0);
            return true;
        }
        state.tokens = Some(tokens);
        state.refused += 1;
        let due = state
            .warned
            .is_none_or(|warned| now.saturating_duration_since(warned) >= WARN_EVERY);
        if due {
            let refused = std::mem::take(&mut state.refused);
            state.warned = Some(now);
            drop(state);
            tracing::warn!(
                automation = self.name.as_deref(),
                refused,
                burst = bucket.burst,
                refill_every = ?bucket.refill_every,
                "service calls are refused: the automation calls services faster than its limit allows (is a loop not waiting?)"
            );
        }
        false
    }
}

impl fmt::Debug for Limiter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Limiter")
            .field("name", &self.name)
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{CallLimit, Limiter};

    fn seconds(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[tokio::test(start_paused = true)]
    async fn the_bucket_empties_and_refills_with_time() {
        let limiter = Limiter::new(None, CallLimit::new(3, seconds(2)));
        assert!((0..3).all(|_| limiter.admit()));
        assert!(!limiter.admit());

        tokio::time::advance(seconds(1)).await;
        assert!(!limiter.admit(), "half a call is not a call");
        tokio::time::advance(seconds(1)).await;
        assert!(limiter.admit());
        assert!(!limiter.admit());

        // It never holds more than the burst.
        tokio::time::advance(seconds(3600)).await;
        assert!((0..3).all(|_| limiter.admit()));
        assert!(!limiter.admit());
    }

    /// What is not yet said in a warning is counted, and a warning is due every ten seconds
    /// at most, however many calls are refused.
    #[tokio::test(start_paused = true)]
    async fn refusals_are_summed_up_in_at_most_one_warning_per_interval() {
        let limiter = Limiter::new(None, CallLimit::new(1, seconds(3600)));
        assert!(limiter.admit());
        for _ in 0..1000 {
            assert!(!limiter.admit());
        }
        // The first refusal warned, and 999 wait for the next warning.
        assert_eq!(limiter.state().refused, 999);
        tokio::time::advance(
            super::WARN_EVERY
                .checked_sub(Duration::from_millis(1))
                .unwrap(),
        )
        .await;
        assert!(!limiter.admit());
        assert_eq!(limiter.state().refused, 1000);
        tokio::time::advance(Duration::from_millis(1)).await;
        assert!(!limiter.admit());
        assert_eq!(limiter.state().refused, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn without_a_limit_everything_passes() {
        for limit in [CallLimit::unlimited(), CallLimit::new(1, Duration::ZERO)] {
            assert!(limit.is_unlimited());
            let limiter = Limiter::new(None, limit);
            assert!((0..1000).all(|_| limiter.admit()));
        }
        assert!(!CallLimit::default().is_unlimited());
        assert!(!Limiter::new(None, CallLimit::new(0, seconds(1))).admit());
    }
}
