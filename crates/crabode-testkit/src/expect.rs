//! Typed expectations on what the program did: calls, events, dry-run calls and log lines.
//!
//! They are methods of [`Run`]; they do not settle, they look at what the last step
//! caused.
//!
//! # Service calls
//!
//! What was called and not yet checked is kept in order. [`expect_call`](Run::expect_call) means
//! "the unchecked calls are exactly this one"; two calls in a row are
//! [`expect_calls`](Run::expect_calls) of [`call`]s, or
//! [`expect_next_call`](Run::expect_next_call) followed by another when later calls should stay
//! unchecked. [`expect_calls_in_any_order`](Run::expect_calls_in_any_order) and
//! [`expect_no_calls`](Run::expect_no_calls) are what they say; [`take_next_call`](Run::take_next_call)
//! hands one over whole, for a test that wants to look at a field. They return when the call arrived,
//! counted from the start.
//!
//! Calls are compared as they were sent: the service, the entities as a set (order and repeats do not
//! matter), areas, devices, floors and labels as sets too, and the data exactly, except that `1` and
//! `1.0` are the same number. A data key that is missing is not the same as one that is `null`.
//!
//! ```
//! use crabode_runtime::{Ha, entity::Light, runtime::BoxError, service::ServiceCall};
//! use crabode::testkit::Scenario;
//!
//! const HALL: Light = Light::new("light.hall");
//! const KITCHEN: Light = Light::new("light.kitchen");
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new()
//!     .automation("both", |ha: Ha| async move {
//!         ha.call(&ServiceCall::new("light", "turn_on").target(HALL)).await?;
//!         ha.call(&ServiceCall::new("light", "turn_on").target(KITCHEN)).await?;
//!         Ok::<(), BoxError>(())
//!     })
//!     .start()
//!     .await;
//! let turn_on = |lamp: Light| ServiceCall::new("light", "turn_on").target(lamp);
//! run.expect_next_call(&turn_on(HALL));      // the kitchen call stays unchecked
//! run.expect_call(&turn_on(KITCHEN));        // exactly this one is left
//! run.finish().await;
//! # });
//! ```
//!
//! An expectation is built from a typed service of the generated code (`HALL.turn_on()`) or from a
//! [`ServiceCall`]; a bare string is not a call:
//!
//! ```compile_fail,E0277
//! use crabode::testkit::Run;
//!
//! fn check(run: &Run) {
//!     run.expect_call(&"light.turn_on");
//! }
//! ```
//!
//! ```
//! use crabode_runtime::{entity::Light, service::ServiceCall};
//! use crabode::testkit::Run;
//!
//! fn check(run: &Run) {
//!     run.expect_call(&ServiceCall::new("light", "turn_on").target(Light::new("light.hall")));
//! }
//! ```
//!
//! # Events the program fired
//!
//! An event that the program fires (`Ha::fire_event`, or an `event` action of a script it ran) is
//! checked like a call: [`expect_fired_event`](Run::expect_fired_event) takes the oldest one not yet
//! checked, [`take_next_fired_event`](Run::take_next_fired_event) hands it over whole, and
//! [`expect_no_fired_events`](Run::expect_no_fired_events) says there are none. In dry-run mode
//! nothing is fired.
//!
//! # The log
//!
//! [`expect_log`](Run::expect_log) takes one matching line, by level and by words (one `&str` or
//! several, all of which must be in the message or the fields; see [`Words`]). A
//! second identical line stays unchecked: that is how "said once" is written.
//! [`log_lines`](Run::log_lines), [`log_lines_with`](Run::log_lines_with) and
//! [`log_count`](Run::log_count) read without taking. Lines are structured: `line.field("room")`.
//! [`expect_warning`](Run::expect_warning), [`take_warnings`](Run::take_warnings) and
//! [`expect_no_warnings`](Run::expect_no_warnings) are the same for the WARN and ERROR lines that
//! `finish` is strict about; `expect_no_warnings` is that check at any point: "so far, nothing went
//! wrong".
//!
//! ```
//! use std::time::Duration;
//! use crabode_runtime::{Ha, runtime::BoxError};
//! use crabode::testkit::{Level, Scenario};
//!
//! # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
//! let run = Scenario::new()
//!     .automation("slow_lamp", |ha: Ha| async move {
//!         ha.sleep(Duration::from_secs(60)).await;
//!         tracing::warn!(room = "hall", "the lamp is slow");
//!         Ok::<(), BoxError>(())
//!     })
//!     .start()
//!     .await;
//! run.advance(Duration::from_secs(59)).await;
//! run.expect_no_warnings();
//! run.advance(Duration::from_secs(2)).await;
//! let line = run.expect_log(Level::WARN, ["slow", "room=hall"]);
//! assert_eq!(line.field("room"), Some("hall"));
//! run.expect_no_warnings();
//! run.finish().await;
//! # });
//! ```
//!
//! # Dry run
//!
//! With [`Scenario::dry_run`](crate::Scenario::dry_run) the automation logs what it would call.
//! [`expect_dry_call`](Run::expect_dry_call) checks one, [`expect_dry_calls`](Run::expect_dry_calls)
//! several in any order, and [`expect_only_dry_calls`](Run::expect_only_dry_calls) says that nothing
//! was sent and that these were all.

use std::time::Duration;

use crabode_runtime::call::ToServiceCall;
use crabode_runtime::service::ServiceCall;
use crabode_runtime::testing::{FiredEvent, RecordedCall};
use serde_json::Value;
use tracing::Level;

use crate::format::{Shape, elapsed};
use crate::log::{Line, Words};
use crate::run::{DRY_RUN_MESSAGE, Run};

/// A typed service as a call, to put in a list for [`Run::expect_calls`].
#[must_use]
pub fn call(service: &impl ToServiceCall) -> ServiceCall {
    service.to_service_call()
}

impl Run {
    /// The calls not yet checked are exactly these, in this order. Returns when the first
    /// arrived (time since the start).
    ///
    /// ```text
    /// the calls are not what the scenario expected (+2m01s into the scenario)
    ///   expected (in this order):
    ///     1. light.turn_off  light.porch
    ///   happened (calls not yet checked):
    ///     1. light.turn_off  light.porch, light.studio_ceiling   (at +2m00s)
    ///   difference in call 1: target: expected light.porch, got light.porch, light.studio_ceiling
    /// ```
    ///
    /// # Panics
    ///
    /// When the unchecked calls are not exactly `expected`, in this order.
    #[track_caller]
    pub fn expect_calls(&self, expected: impl IntoIterator<Item = ServiceCall>) -> Duration {
        self.check_calls(&expected.into_iter().collect::<Vec<_>>(), true)
    }

    /// Like [`expect_calls`](Self::expect_calls), in any order.
    ///
    /// # Panics
    ///
    /// When the unchecked calls are not exactly `expected`.
    #[track_caller]
    pub fn expect_calls_in_any_order(&self, expected: impl IntoIterator<Item = ServiceCall>) {
        self.check_calls(&expected.into_iter().collect::<Vec<_>>(), false);
    }

    /// Exactly this one call, and nothing else unchecked. See
    /// [`expect_calls`](Self::expect_calls).
    ///
    /// # Panics
    ///
    /// When the unchecked calls are not exactly this one.
    #[track_caller]
    pub fn expect_call(&self, expected: &impl ToServiceCall) -> Duration {
        self.check_calls(&[expected.to_service_call()], true)
    }

    /// The oldest unchecked call is this one. Later calls stay unchecked, for the next
    /// `expect_next_call` or `expect_call`. Returns when it arrived.
    ///
    /// # Panics
    ///
    /// When there is no unchecked call, or the oldest one is another.
    #[track_caller]
    pub fn expect_next_call(&self, expected: &impl ToServiceCall) -> Duration {
        self.sync();
        let want = Shape::of_expected(&expected.to_service_call());
        let first = self
            .inbox
            .borrow()
            .front()
            .map(|call| (Shape::of_recorded(call), self.since_start(call.at)));
        let later = self.inbox.borrow().len().saturating_sub(1);
        match first {
            Some((have, at)) if want.matches(&have) => {
                self.inbox.borrow_mut().pop_front();
                at
            }
            Some((have, at)) => self.fail(
                "the next call is not what the scenario expected",
                vec![
                    format!("expected (the next call): {want}"),
                    format!("happened (the next call): {have}   (at {})", elapsed(at)),
                    format!("difference: {}", want.differences(&have).join("; ")),
                    format!("calls after it, not yet checked: {later}"),
                ],
            ),
            None => self.fail(
                "the next call is not what the scenario expected",
                vec![
                    format!("expected (the next call): {want}"),
                    "happened: no call has arrived that was not checked".to_owned(),
                ],
            ),
        }
    }

    #[track_caller]
    fn check_calls(&self, expected: &[ServiceCall], ordered: bool) -> Duration {
        self.sync();
        let shapes: Vec<Shape> = expected.iter().map(Shape::of_expected).collect();
        let got: Vec<(Shape, Duration)> = self
            .inbox
            .borrow()
            .iter()
            .map(|call| (Shape::of_recorded(call), self.since_start(call.at)))
            .collect();
        match compare(&shapes, &got, ordered) {
            Ok(()) => {
                let first = got.first().map_or(Duration::ZERO, |(_, at)| *at);
                self.inbox.borrow_mut().clear();
                first
            }
            Err(difference) => {
                let mut body = vec![if shapes.is_empty() {
                    "expected: no call".to_owned()
                } else if ordered {
                    "expected (in this order):".to_owned()
                } else {
                    "expected (in any order):".to_owned()
                }];
                body.extend(numbered(shapes.iter().map(ToString::to_string)));
                body.push(if got.is_empty() {
                    "happened: no call that was not checked".to_owned()
                } else {
                    "happened (calls not yet checked):".to_owned()
                });
                body.extend(numbered(
                    got.iter()
                        .map(|(shape, at)| format!("{shape}   (at {})", elapsed(*at))),
                ));
                body.push(difference);
                self.fail("the calls are not what the scenario expected", body)
            }
        }
    }

    /// No call is waiting to be checked.
    ///
    /// # Panics
    ///
    /// If one is.
    #[track_caller]
    pub fn expect_no_calls(&self) {
        self.check_calls(&[], true);
    }

    /// `time` passes and nothing is called: "and nothing else for an hour".
    ///
    /// # Panics
    ///
    /// If something is called.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe in the way [`advance`](Self::advance) is: the time that has passed stays
    /// passed, and nothing is checked if it is dropped before the end.
    pub async fn expect_nothing_for(&self, time: Duration) {
        self.advance(time).await;
        self.expect_no_calls();
    }

    /// The oldest unchecked call, whatever it is, taken out of the inbox. For a test that
    /// wants to look at one field.
    ///
    /// # Panics
    ///
    /// If there is none.
    #[track_caller]
    pub fn take_next_call(&self) -> RecordedCall {
        self.sync();
        let call = self.inbox.borrow_mut().pop_front();
        match call {
            Some(call) => call,
            None => self.fail(
                "there is no call to take",
                vec![
                    "expected: a call that was not checked".to_owned(),
                    "happened: none arrived".to_owned(),
                ],
            ),
        }
    }

    /// The oldest event that the program fired (`Ha::fire_event`, or an `event` action of a
    /// script it ran) and that the test has not checked is `event_type`, with `data`. Later
    /// events stay unchecked. Returns when it was fired (time since the start).
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError, entity::BinarySensor};
    /// # use crabode::testkit::{Scenario, off, on};
    /// # use serde_json::json;
    /// # const BUTTON: BinarySensor = BinarySensor::new("binary_sensor.gate_button");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .state(BUTTON, off())
    ///     .automation("gate", |ha: Ha| async move {
    ///         ha.wait_until(BUTTON.on()).await;
    ///         ha.fire_event("gate_opened", json!({"by": "button"})).await?;
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.set(BUTTON, on()).await;
    /// run.expect_fired_event("gate_opened", json!({"by": "button"}));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// When there is no unchecked event, or the oldest one is of another type or has other data.
    #[track_caller]
    #[expect(clippy::needless_pass_by_value)]
    pub fn expect_fired_event(&self, event_type: &str, data: Value) -> Duration {
        let event = self.take_next_fired_event();
        if !event.is(event_type) || event.data != data {
            self.fail(
                "the fired event is not what the scenario expected",
                vec![
                    format!("expected: {event_type}  {data}"),
                    format!(
                        "happened: {}  {}   (at {})",
                        event.event_type,
                        event.data,
                        elapsed(self.since_start(event.at))
                    ),
                ],
            );
        }
        self.since_start(event.at)
    }

    /// The oldest event that the program fired and the test has not checked, whatever it is,
    /// taken out of the inbox.
    ///
    /// # Panics
    ///
    /// If there is none.
    #[track_caller]
    pub fn take_next_fired_event(&self) -> FiredEvent {
        self.sync();
        let event = self.fired.borrow_mut().pop_front();
        match event {
            Some(event) => event,
            None => self.fail(
                "there is no fired event to take",
                vec![
                    "expected: an event that the program fired".to_owned(),
                    "happened: none was fired".to_owned(),
                ],
            ),
        }
    }

    /// The program has fired no event that the test has not checked.
    ///
    /// # Panics
    ///
    /// If it has.
    #[track_caller]
    pub fn expect_no_fired_events(&self) {
        self.sync();
        let events: Vec<String> = self
            .fired
            .borrow()
            .iter()
            .map(|event| format!("{}  {}", event.event_type, event.data))
            .collect();
        if !events.is_empty() {
            let mut body = vec![
                "expected: no fired event".to_owned(),
                "happened:".to_owned(),
            ];
            body.extend(events.into_iter().map(|e| format!("    {e}")));
            self.fail("the program fired events", body);
        }
    }

    /// Every line logged so far at info or above, with the time.
    #[must_use]
    pub fn log_lines(&self) -> Vec<Line> {
        self.lines.with(|lines| lines.clone())
    }

    /// The lines logged so far that contain all of `words` (in the message or the fields), of
    /// any level, without taking them.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError};
    /// # use crabode::testkit::Scenario;
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .automation("noisy", |_ha: Ha| async {
    ///         tracing::info!(room = "hall", "lamp checked");
    ///         tracing::info!(room = "porch", "lamp checked");
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// assert_eq!(run.log_lines_with(["lamp", "room=porch"]).len(), 1);
    /// run.finish().await;
    /// # });
    /// ```
    #[must_use]
    pub fn log_lines_with(&self, words: impl Words) -> Vec<Line> {
        self.lines.matching(None, &words)
    }

    /// The lines logged so far at `level` that contain all of `words` (in the message or the
    /// fields), without taking them. [`log_count`](Self::log_count) counts the same lines.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError};
    /// # use crabode::testkit::{Level, Scenario};
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .automation("noisy", |_ha: Ha| async {
    ///         tracing::info!(room = "hall", "lamp checked");
    ///         tracing::warn!(room = "porch", "lamp checked");
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// let warnings = run.log_lines_at(Level::WARN, "lamp checked");
    /// assert_eq!(warnings.len(), 1);
    /// assert!(warnings[0].contains("room=porch"));
    /// run.expect_warning("lamp checked");
    /// run.finish().await;
    /// # });
    /// ```
    #[must_use]
    pub fn log_lines_at(&self, level: Level, words: impl Words) -> Vec<Line> {
        self.lines.matching(Some(level), &words)
    }

    /// How many lines at `level` contain all of `words` (in the message or the fields).
    #[must_use]
    pub fn log_count(&self, level: Level, words: impl Words) -> usize {
        self.lines.matching(Some(level), &words).len()
    }

    /// One line at `level` that contains all of `words` (a `&str`, or several in a slice or an array) was logged, and the test has now seen it.
    /// If it was logged twice, the second is still unchecked: that is how "said once" is
    /// written, and a repeated warning shows at [`finish`](Self::finish).
    ///
    /// ```
    /// # use crabode_runtime::{Ha, runtime::BoxError};
    /// # use crabode::testkit::{Level, Scenario};
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .automation("noisy", |_ha: Ha| async {
    ///         tracing::warn!(room = "hall", "the lamp is slow");
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// let line = run.expect_log(Level::WARN, "the lamp is slow");
    /// assert_eq!(line.field("room"), Some("hall"));
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// If there is none.
    #[track_caller]
    pub fn expect_log(&self, level: Level, words: impl Words) -> Line {
        self.sync();
        let found = self.lines.with(|lines| {
            let line = lines
                .iter_mut()
                .find(|line| !line.claimed && line.level == level && line.contains(&words))?;
            line.claimed = true;
            Some(line.clone())
        });
        if let Some(line) = found {
            return line;
        }
        let mut body = vec![format!(
            "expected: a {level} line that contains {}",
            words.describe()
        )];
        let same: Vec<String> = self.lines.with(|lines| {
            lines
                .iter()
                .filter(|line| line.level == level)
                .map(ToString::to_string)
                .collect()
        });
        if same.is_empty() {
            body.push(format!("happened: no {level} line was logged"));
        } else {
            let skipped = same.len().saturating_sub(8);
            body.push(format!(
                "happened: no such line; the {level} lines so far, the newest last{}:",
                if skipped > 0 {
                    format!(" ({skipped} earlier not shown)")
                } else {
                    String::new()
                }
            ));
            body.extend(same.into_iter().skip(skipped).map(|l| format!("    {l}")));
        }
        self.fail("a line was not logged", body)
    }

    /// The automation, in dry-run mode, would have made this call. Mentioned once, it is
    /// checked once.
    ///
    /// # Panics
    ///
    /// If it did not.
    #[track_caller]
    pub fn expect_dry_call(&self, expected: &impl ToServiceCall) {
        self.sync();
        let expected = Shape::of_expected(&expected.to_service_call());
        let mut seen = Vec::new();
        let found = self.lines.with(|lines| {
            for line in lines
                .iter_mut()
                .filter(|l| !l.claimed && l.message == DRY_RUN_MESSAGE)
            {
                let shape = dry_shape(line);
                if shape.matches(&expected) {
                    line.claimed = true;
                    return true;
                }
                seen.push(format!("{shape}   (at {})", elapsed(line.at)));
            }
            false
        });
        if !found {
            let mut body = vec![format!("expected: the dry-run call {expected}")];
            body.push(if seen.is_empty() {
                "happened: the automation logged no dry-run call that was not checked".to_owned()
            } else {
                "happened: other dry-run calls, not yet checked:".to_owned()
            });
            body.extend(numbered(seen.into_iter()));
            self.fail("the automation did not log that dry-run call", body);
        }
    }

    /// The automation, in dry-run mode, would have made each of these calls, in any order.
    /// Each is checked once, like [`expect_dry_call`](Self::expect_dry_call).
    ///
    /// # Panics
    ///
    /// If one of them was not logged.
    #[track_caller]
    pub fn expect_dry_calls(&self, expected: impl IntoIterator<Item = ServiceCall>) {
        for call in expected {
            self.expect_dry_call(&call);
        }
    }

    /// Nothing was sent, and the automation, in dry-run mode, would have made exactly these
    /// calls, in any order: [`expect_no_calls`](Self::expect_no_calls), then
    /// [`expect_dry_calls`](Self::expect_dry_calls), then that no other dry-run call is left.
    ///
    /// ```
    /// # use crabode_runtime::{Ha, entity::Light, runtime::BoxError, service::ServiceCall};
    /// # use crabode::testkit::Scenario;
    /// # const HALL: Light = Light::new("light.hall");
    /// # const PORCH: Light = Light::new("light.porch");
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let turn_on = |lamp: Light| ServiceCall::new("light", "turn_on").target(lamp);
    /// let run = Scenario::new()
    ///     .dry_run()
    ///     .automation("lamps", move |ha: Ha| async move {
    ///         ha.call(&turn_on(HALL)).await?;
    ///         ha.call(&turn_on(PORCH)).await?;
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.expect_only_dry_calls([turn_on(PORCH), turn_on(HALL)]);
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// If a call was sent, a listed one was not logged, or another one was.
    #[track_caller]
    pub fn expect_only_dry_calls(&self, expected: impl IntoIterator<Item = ServiceCall>) {
        self.expect_no_calls();
        self.expect_dry_calls(expected);
        let left: Vec<String> = self.lines.with(|lines| {
            lines
                .iter()
                .filter(|line| !line.claimed && line.message == DRY_RUN_MESSAGE)
                .map(|line| format!("{}   (at {})", dry_shape(line), elapsed(line.at)))
                .collect()
        });
        if !left.is_empty() {
            let mut body = vec!["expected: no other dry-run call".to_owned()];
            body.push("happened (not yet checked):".to_owned());
            body.extend(numbered(left.into_iter()));
            self.fail("the automation logged more dry-run calls", body);
        }
    }

    /// No warning or error has been logged that the test has not taken (with `expect_log`,
    /// `expect_warning`, `take_warnings`). The same check `finish` makes at the end, usable at
    /// any point: "so far, nothing went wrong". It takes nothing.
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use crabode_runtime::{Ha, runtime::BoxError};
    /// # use crabode::testkit::Scenario;
    /// # tokio::runtime::Builder::new_current_thread().enable_time().start_paused(true).build().unwrap().block_on(async {
    /// let run = Scenario::new()
    ///     .automation("slow_lamp", |ha: Ha| async move {
    ///         ha.sleep(Duration::from_secs(60)).await;
    ///         tracing::warn!("the lamp is slow");
    ///         Ok::<(), BoxError>(())
    ///     })
    ///     .start()
    ///     .await;
    /// run.advance(Duration::from_secs(59)).await;
    /// run.expect_no_warnings();                    // nothing yet
    /// run.advance(Duration::from_secs(2)).await;
    /// run.expect_warning("the lamp is slow");      // now it is said, and taken
    /// run.expect_no_warnings();
    /// run.finish().await;
    /// # });
    /// ```
    ///
    /// # Panics
    ///
    /// If one is left; the message lists them.
    #[track_caller]
    pub fn expect_no_warnings(&self) {
        self.sync();
        let left: Vec<String> = self.lines.with(|lines| {
            lines
                .iter()
                .filter(|line| !line.claimed && line.level <= Level::WARN)
                .map(ToString::to_string)
                .collect()
        });
        if left.is_empty() {
            return;
        }
        let mut body = vec!["expected: no warning or error so far".to_owned()];
        body.push(format!(
            "happened: {} line(s) that the test has not taken:",
            left.len()
        ));
        body.extend(left.into_iter().map(|line| format!("    {line}")));
        self.fail("a warning or error was logged", body);
    }

    /// One WARN line that contains `containing` was logged, and the test has now taken it:
    /// [`finish`](Self::finish) will not complain about it. Shorthand for
    /// `expect_log(Level::WARN, containing)`. Mentioned once, it takes one line.
    ///
    /// # Panics
    ///
    /// If there is none.
    #[track_caller]
    pub fn expect_warning(&self, containing: impl Words) -> Line {
        self.expect_log(Level::WARN, containing)
    }

    /// Takes every WARN and ERROR line that the test has not taken yet, and returns them, for
    /// a test that wants to look at all of them (or to say "whatever it said, start afresh").
    pub fn take_warnings(&self) -> Vec<Line> {
        self.sync();
        self.lines.with(|lines| {
            lines
                .iter_mut()
                .filter(|line| !line.claimed && line.level <= Level::WARN)
                .map(|line| {
                    line.claimed = true;
                    line.clone()
                })
                .collect()
        })
    }
}

pub(crate) fn numbered(items: impl Iterator<Item = String>) -> Vec<String> {
    items
        .enumerate()
        .map(|(index, item)| format!("  {}. {item}", index + 1))
        .collect()
}

/// `Ok` if the calls are the expected ones, else the first difference in words.
fn compare(expected: &[Shape], got: &[(Shape, Duration)], ordered: bool) -> Result<(), String> {
    if ordered {
        for (index, (want, (have, _))) in expected.iter().zip(got).enumerate() {
            if !want.matches(have) {
                let reasons = want.differences(have).join("; ");
                return Err(format!("difference in call {}: {reasons}", index + 1));
            }
        }
    } else {
        let mut remaining: Vec<&Shape> = got.iter().map(|(shape, _)| shape).collect();
        for want in expected {
            match remaining.iter().position(|have| want.matches(have)) {
                Some(index) => {
                    remaining.remove(index);
                }
                None => return Err(format!("no call matches: {want}")),
            }
        }
    }
    match expected.len().cmp(&got.len()) {
        std::cmp::Ordering::Equal => Ok(()),
        std::cmp::Ordering::Greater => Err(format!(
            "{} call(s) expected, only {} arrived",
            expected.len(),
            got.len()
        )),
        std::cmp::Ordering::Less => Err(format!(
            "{} call(s) expected, but {} arrived: the extra ones were not expected",
            expected.len(),
            got.len()
        )),
    }
}

pub(crate) fn dry_shape(line: &Line) -> Shape {
    let json = |key: &str| {
        line.field(key)
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .unwrap_or(Value::Null)
    };
    Shape::build(
        format!(
            "{}.{}",
            line.field("domain").unwrap_or("?"),
            line.field("service").unwrap_or("?")
        ),
        json("target"),
        json("data"),
    )
}
