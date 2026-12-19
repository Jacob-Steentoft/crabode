//! The clock, [`settle`](Run::settle), and the timeline of what happened.
//!
//! # Only `advance` moves time
//!
//! The clock is Tokio's paused clock. [`advance`](Run::advance) lets a time pass and everything
//! that was waiting for it happen: every timer that ends within it goes off in the order of its
//! time, and the automations react to each before the clock moves on to the next one, so two timers
//! a millisecond apart are seen in their order. [`expect_nothing_for`](Run::expect_nothing_for) is
//! the same with a check that nothing was called. `Scenario::starting_at` sets the time of day;
//! `advance` moves it. [`now`](Run::now) is the time since the start.
//!
//! ```
//! use std::time::Duration;
//! use crabode_runtime::{Ha, entity::{BinarySensor, Light}, runtime::BoxError, service::ServiceCall};
//! use crabode::testkit::{Scenario, off, on};
//!
//! const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
//! const HALL: Light = Light::new("light.hall");
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new()
//!     .state(MOTION, on())
//!     .state(HALL, on())
//!     .automation("hall_light", |ha: Ha| async move {
//!         ha.wait_until(MOTION.off()).for_at_least(Duration::from_secs(120)).await;
//!         ha.call(&ServiceCall::new("light", "turn_off").target(HALL)).await?;
//!         Ok::<(), BoxError>(())
//!     })
//!     .start()
//!     .await;
//! run.set(MOTION, off()).await;
//! run.expect_nothing_for(Duration::from_secs(119)).await;
//! run.advance(Duration::from_secs(2)).await;
//! run.expect_call(&ServiceCall::new("light", "turn_off").target(HALL));
//! run.finish().await;
//! # });
//! ```
//!
//! # One settle
//!
//! [`settle`](Run::settle) is the one primitive for "has everything reacted?", and the same
//! promise as [`FakeHa::settle`](crabode_runtime::testing::FakeHa::settle) and
//! `FakeBroker::settle`: when it returns the clock has moved by 1 ms, every ready task has run until
//! it waits, and the tasks that the end of that millisecond woke have had eight turns of the
//! scheduler. Every method that makes something happen ends with it, so a test seldom calls it, and
//! never calls the fakes' own.
//!
//! # The timeline
//!
//! [`timeline`](Run::timeline) is the list of steps so far: what the test did, the calls that
//! arrived, the warnings and errors that were logged, each with its time.
//! [`timeline_text`](Run::timeline_text) is the same as text, for printing or for a snapshot test. A
//! failure message prints its tail.
//!
//! ```
//! use crabode::testkit::Scenario;
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new().start().await;
//! run.advance(std::time::Duration::from_secs(90)).await;
//! assert!(run.timeline_text().contains("advance 1m30s"));
//! run.finish().await;
//! # });
//! ```

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

use crate::format::elapsed;
use crate::run::Run;

/// One step of a scenario, as the failure messages list them. See [`Run::timeline`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Step {
    /// When it happened, counted from the start of the scenario on the paused clock.
    pub at: Duration,
    /// What happened, in words: `set sensor.x = 21`, `call  light.turn_on  light.porch`,
    /// `WARN  something`.
    pub text: String,
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:>9}  {}", elapsed(self.at), self.text)
    }
}

/// The steps so far, shared with the watchdog thread.
#[derive(Debug, Clone, Default)]
pub(crate) struct Journal(Arc<Mutex<Vec<Step>>>);

impl Journal {
    pub(crate) fn push(&self, at: Duration, text: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Step { at, text });
    }

    /// The steps in the order of their times (steps at the same time keep the order they were
    /// written in).
    pub(crate) fn steps(&self) -> Vec<Step> {
        let mut steps = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        steps.sort_by_key(|step| step.at);
        steps
    }

    pub(crate) fn tail_text(&self, count: usize) -> String {
        let steps = self.steps();
        let skipped = steps.len().saturating_sub(count);
        let mut text = String::new();
        if skipped > 0 {
            let _ = writeln!(text, "  ({skipped} earlier steps not shown)");
        }
        for step in steps.iter().skip(skipped) {
            let _ = writeln!(text, "  {step}");
        }
        text
    }
}

impl Run {
    /// The time since the scenario started, on the paused clock.
    #[must_use]
    pub fn now(&self) -> Duration {
        self.start.elapsed()
    }

    pub(crate) fn since_start(&self, at: Instant) -> Duration {
        at.saturating_duration_since(self.start)
    }

    /// Lets `time` pass, and everything that was waiting for it happen. This is the only
    /// way to move the clock.
    ///
    /// Every timer that ends within `time` goes off in the order of its time, and the
    /// automations react to each before the clock moves on to the next one (that is how the
    /// paused clock works: it only jumps when every task waits). The wait that ends exactly at
    /// `time` has ended when this returns, and the clock is then one millisecond past it
    /// (that is the settling). `advance(Duration::ZERO)` is a settle.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use crabode_runtime::{Ha, entity::{BinarySensor, Light}, runtime::BoxError, service::ServiceCall};
    /// # use crabode::testkit::{Scenario, off, on};
    /// # const MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
    /// # const HALL: Light = Light::new("light.hall");
    /// # async fn hall_light(ha: Ha) -> Result<(), BoxError> {
    /// #     ha.wait_until(MOTION.off()).for_at_least(Duration::from_secs(120)).await;
    /// #     ha.call(&ServiceCall::new("light", "turn_off").target(HALL)).await?;
    /// #     Ok(())
    /// # }
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .state(MOTION, on())
    ///     .state(HALL, on())
    ///     .automation("hall_light", hall_light)
    ///     .start()
    ///     .await;
    /// run.set(MOTION, off()).await;
    /// run.expect_nothing_for(Duration::from_secs(119)).await;
    /// run.advance(Duration::from_secs(2)).await;
    /// run.expect_call(&ServiceCall::new("light", "turn_off").target(HALL));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. If it is dropped while time passes, the clock stays where it had got to
    /// and the reactions so far are picked up by the next method that looks; nothing is lost,
    /// but the step is not settled.
    pub async fn advance(&self, time: Duration) {
        self.record(format!("advance {}", elapsed(time).trim_start_matches('+')));
        tokio::time::sleep(time).await;
        self.settle().await;
    }

    /// Lets everything react to what just happened: the fake Home Assistant, the broker and
    /// the automations. The other methods end with it, so a test rarely needs it.
    ///
    /// It is [`FakeHa::settle`](crabode_runtime::testing::FakeHa::settle) (the same guarantee
    /// as `FakeBroker::settle`), followed by moving what happened into the test's inbox: when
    /// it returns, the clock has moved by 1 ms and every call, event, message and log line
    /// that the reaction caused can be checked.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe. Nothing is lost: what happened but was not moved into the inbox is moved
    /// by the next method that looks.
    pub async fn settle(&self) {
        self.fake.settle().await;
        self.sync();
    }

    /// The steps so far: what the test did, the calls that arrived, and the warnings and
    /// errors that were logged, each with its time, in the order of their times. It is what
    /// a failure message prints.
    #[must_use]
    pub fn timeline(&self) -> Vec<Step> {
        self.sync();
        self.journal.steps()
    }

    /// [`timeline`](Self::timeline) as text, one step per line. For a test that prints it
    /// or compares it with a snapshot.
    #[must_use]
    pub fn timeline_text(&self) -> String {
        let mut text = String::new();
        for step in self.timeline() {
            let _ = writeln!(text, "{step}");
        }
        text
    }
}
