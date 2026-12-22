//! The wall clock of the runtime, and what waits on it: [`Clock`], [`next_occurrence`].
//!
//! An automation that acts "every day at 09:00" needs the date and time in Home
//! Assistant's time zone, and a wait that ends at an absolute point in time. They are
//! [`Ha::now`](crate::Ha::now), [`Ha::sleep_until`](crate::Ha::sleep_until) and
//! [`Ha::wait_for_time`](crate::Ha::wait_for_time); this module is what they stand on.
//!
//! # Times of day and durations: `jiff`
//!
//! The times these functions take and return are [`jiff`] types. The crate re-exports the
//! `jiff` it is built with as [`crabode_runtime::jiff`](crate::jiff), so an automation does not
//! need a dependency of its own, and cannot end up with another version whose types do not
//! match:
//!
//! ```
//! use crabode::jiff::civil::{Time, time};
//!
//! let nine: Time = time(9, 0, 0, 0);
//! assert_eq!(nine.to_string(), "09:00:00");
//! ```
//!
//! # Two clocks
//!
//! - The **system clock** ([`Clock::system`]) is what a real runtime uses.
//! - A **simulated clock** ([`Clock::simulated`]) starts at a date-time that a test
//!   chooses and moves with Tokio's clock, so on the paused clock
//!   (`#[tokio::test(start_paused = true)]`) a day takes no time. The fake Home Assistant
//!   (`FakeHa`, cargo feature `testing`) has one, which it also stamps the states it
//!   makes with, and its connector hands that very clock to the runtime: a test that
//!   connects a runtime to a `FakeHa` needs no code to get it. `FakeHa::set_time` picks
//!   the date.
//!
//! # Waiting for a point in time
//!
//! A wait for an absolute time is not one long sleep for the difference. The system clock
//! can be stepped (by NTP, or by someone) and the machine can be suspended, and a sleep
//! that was computed before would then end at the wrong time. So the wait looks at the
//! wall clock again at least every 60 seconds, and ends at the first look that finds the
//! time reached. A wait can therefore end up to a minute late after a suspend or a step
//! forward, never early, and it is exact (to Tokio's millisecond) on the simulated clock.
//!
//! ```
//! use crabode::clock::Clock;
//! use jiff::Timestamp;
//!
//! let start: Timestamp = "2026-03-28T08:00:00Z".parse()?;
//! let clock = Clock::simulated(start);
//! assert_eq!(clock.now(), start);
//! # Ok::<(), jiff::Error>(())
//! ```

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use jiff::civil::Time;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use tokio::time::Instant;

/// The longest a wait for a point in time sleeps before it looks at the wall clock again.
pub(crate) const RECHECK: Duration = Duration::from_mins(1);

/// A clock: what the date and time is.
///
/// Cloning is cheap, and every clone is the same clock: a simulated clock that is moved
/// is moved for all of its clones. See the [module documentation](self).
///
/// # Examples
///
/// ```
/// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use std::time::Duration;
///
/// use crabode::Clock;
///
/// let start = "2026-12-24T18:00:00Z".parse()?;
/// let clock = Clock::simulated(start);
/// assert_eq!(clock.now(), start);
/// // It moves with Tokio's clock, which a test with `start_paused` moves by hand.
/// tokio::time::advance(Duration::from_hours(1)).await;
/// assert_eq!(clock.now().as_second() - start.as_second(), 3600);
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Clock {
    repr: Repr,
}

#[derive(Clone)]
enum Repr {
    System,
    Simulated(Arc<Mutex<Simulated>>),
}

/// A simulated clock: a date, and the Tokio instant it was the date at.
struct Simulated {
    /// The Tokio instant that `start` belongs to. Not known until the clock is first read
    /// or set: that is when the clock begins to move, so that a clock made before the
    /// runtime exists does not mix up Tokio's real and paused time.
    origin: Option<Instant>,
    start: Timestamp,
}

impl Clock {
    /// The system clock.
    #[must_use]
    pub fn system() -> Self {
        Self { repr: Repr::System }
    }

    /// A clock that reads `start` now and moves with Tokio's clock from there: on the
    /// paused clock it moves only when Tokio's clock does.
    ///
    /// "Now" is when the clock is first read or set (`FakeHa::set_time`), not when it is
    /// made. Tokio's clock must be the one of the test (call it from inside the test).
    #[must_use]
    pub fn simulated(start: Timestamp) -> Self {
        Self {
            repr: Repr::Simulated(Arc::new(Mutex::new(Simulated {
                origin: None,
                start,
            }))),
        }
    }

    /// Whether this is a simulated clock.
    #[must_use]
    pub fn is_simulated(&self) -> bool {
        matches!(self.repr, Repr::Simulated(_))
    }

    /// The current time.
    #[must_use]
    pub fn now(&self) -> Timestamp {
        match &self.repr {
            Repr::System => Timestamp::now(),
            Repr::Simulated(simulated) => {
                let mut simulated = simulated.lock().unwrap_or_else(PoisonError::into_inner);
                let now = Instant::now();
                let origin = *simulated.origin.get_or_insert(now);
                let elapsed = now.saturating_duration_since(origin);
                let micros = i64::try_from(elapsed.as_micros()).unwrap_or(i64::MAX);
                // Out of range only a few hundred thousand years from the start.
                Timestamp::from_microsecond(simulated.start.as_microsecond().saturating_add(micros))
                    .unwrap_or(Timestamp::MAX)
            }
        }
    }

    #[cfg(feature = "testing")]
    /// Makes a simulated clock read `time` now, and move on from there. Nothing happens to
    /// a system clock.
    pub(crate) fn set(&self, time: Timestamp) {
        if let Repr::Simulated(simulated) = &self.repr {
            let mut simulated = simulated.lock().unwrap_or_else(PoisonError::into_inner);
            simulated.origin = Some(Instant::now());
            simulated.start = time;
        }
    }

    /// Waits until the clock reads `target` or later; returns at once if it already does.
    ///
    /// See the [module documentation](self) for how, and why not as one long sleep.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe: it only waits, and dropping it changes nothing.
    pub async fn sleep_until(&self, target: Timestamp) {
        loop {
            let now = self.now();
            if now >= target {
                return;
            }
            let remaining = Duration::try_from(now.duration_until(target)).unwrap_or(RECHECK);
            tokio::time::sleep(remaining.min(RECHECK)).await;
        }
    }
}

impl fmt::Debug for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.repr {
            Repr::System => f.write_str("Clock::System"),
            Repr::Simulated(_) => f.debug_tuple("Clock::Simulated").finish(),
        }
    }
}

impl Default for Clock {
    /// The system clock.
    fn default() -> Self {
        Self::system()
    }
}

/// The next time after `after` that the clock in `time_zone` reads `time`, or `None` if
/// there is none (a date beyond what can be represented).
///
/// It is **strictly** after `after`, so a loop that waits for a time and then acts, and
/// acts instantly, acts once a day. The rules for the days that have not 24 hours:
///
/// - A time that does not exist that day (02:30 when the clocks go forward from 02:00 to
///   03:00) is the same difference after the jump: 03:30. This is the "compatible" rule
///   of [`jiff`], and that of most calendar programs.
/// - A time that happens twice (the clocks go back) is the first of them. The second is
///   not an occurrence of its own, so it is not waited for.
///
/// ```
/// use crabode::clock::next_occurrence;
/// use jiff::civil::time;
/// use jiff::tz::TimeZone;
/// use jiff::Timestamp;
///
/// let berlin = TimeZone::get("Europe/Berlin")?;
/// let after: Timestamp = "2026-03-28T08:30:00Z".parse()?; // 09:30 in Berlin
/// let next = next_occurrence(after, &berlin, time(9, 0, 0, 0)).unwrap();
/// // The next day at 09:00, which is 07:00 UTC: Berlin has gone to summer time by then.
/// assert_eq!(next.timestamp().to_string(), "2026-03-29T07:00:00Z");
/// # Ok::<(), jiff::Error>(())
/// ```
#[must_use]
pub fn next_occurrence(
    after: Timestamp,
    time_zone: &TimeZone,
    time: Time,
) -> Option<ZonedDateTime> {
    // From yesterday: a time that does not exist today may be pushed past midnight, into
    // today.
    let mut date = time_zone.to_datetime(after).date().yesterday().ok()?;
    for _ in 0..4 {
        let candidate = date
            .to_datetime(time)
            .to_zoned_datetime(time_zone.clone())
            .ok()?;
        if candidate.timestamp() > after {
            return Some(candidate);
        }
        date = date.tomorrow().ok()?;
    }
    None
}

mod sealed {
    pub trait Sealed {}
}

/// A point in time that [`Ha::sleep_until`](crate::Ha::sleep_until) accepts: a
/// [`Timestamp`], or a [`ZonedDateTime`] (also by reference).
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a point in time",
    label = "neither a `Timestamp` nor a `ZonedDateTime`",
    note = "for the next time a clock shows a time of day use `ha.wait_for_time(time)`, and for \
            a length of time `ha.sleep(duration)`"
)]
pub trait AsTimestamp: sealed::Sealed {
    /// The point in time.
    fn as_timestamp(&self) -> Timestamp;
}

impl sealed::Sealed for Timestamp {}
impl AsTimestamp for Timestamp {
    fn as_timestamp(&self) -> Timestamp {
        *self
    }
}

impl sealed::Sealed for ZonedDateTime {}
impl AsTimestamp for ZonedDateTime {
    fn as_timestamp(&self) -> Timestamp {
        self.timestamp()
    }
}

impl<T: AsTimestamp + ?Sized> sealed::Sealed for &T {}
impl<T: AsTimestamp + ?Sized> AsTimestamp for &T {
    fn as_timestamp(&self) -> Timestamp {
        (**self).as_timestamp()
    }
}

/// Home Assistant's time zone, as a time zone of the database (`UTC` needs none). UTC, with
/// one warning in the log, if Home Assistant said none or one that the database does not have.
pub(crate) fn resolve_time_zone(name: Option<&str>) -> TimeZone {
    match name {
        Some("UTC") => TimeZone::UTC,
        None => {
            tracing::warn!("Home Assistant did not report a time zone: using UTC");
            TimeZone::UTC
        }
        Some(name) => TimeZone::get(name).unwrap_or_else(|error| {
            tracing::warn!(
                time_zone = name,
                %error,
                "the time zone of Home Assistant is not in the time zone database (a container may lack its tzdata package): using UTC",
            );
            TimeZone::UTC
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_is_utc_without_the_database() {
        assert_eq!(resolve_time_zone(Some("UTC")), TimeZone::UTC);
        assert_eq!(resolve_time_zone(None), TimeZone::UTC);
    }
}
