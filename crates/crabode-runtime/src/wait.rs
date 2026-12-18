//! Waiting for a [`Condition`]: [`LiveStates::wait_until`],
//! [`LiveStates::wait_until_next`] and the future they return, [`Wait`].
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use crabode::LiveStates;
//! use crabode::entity::{BinarySensor, Light};
//! use crabode::live::FeedEnd;
//!
//! const PORCH: Light = Light::new("light.porch");
//! const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
//!
//! async fn porch_light(states: &LiveStates) -> Result<(), FeedEnd> {
//!     loop {
//!         // A level: returns at once if there is motion already.
//!         states.wait_until(PORCH_MOTION.on()).await?;
//!         // … turn the light on …
//!         states
//!             .wait_until(PORCH_MOTION.off())
//!             .for_at_least(Duration::from_secs(120))
//!             .await?;
//!         // … turn the light off …
//!     }
//! }
//! ```
//!
//! # How a wait sees the states
//!
//! A wait follows the entities of its condition with a [`Watch`], from the moment it is
//! made, and asks the condition again after every single change. Home Assistant sends
//! changes in bundles, and a button that went on and off again within one bundle is two
//! steps here: `wait_until(BUTTON.on())` sees the first and resolves, although the button
//! is off again by the time anyone could look. Nothing an entity did while the wait
//! existed is skipped.
//!
//! # Levels and edges
//!
//! [`wait_until`](LiveStates::wait_until) waits for a level: it resolves at once when the
//! condition holds already. That is what makes an automation safe to start again after a
//! reconnect: it looks at how things are, not at what it may have missed.
//!
//! [`wait_until_next`](LiveStates::wait_until_next) waits for an edge: the next time the
//! condition goes from false to true. That it may be true right now is ignored. This is
//! the trigger of an automation that acts on something happening (a doorbell, a button),
//! where "it is pressed right now" must not count twice.
//!
//! # Holding for a time
//!
//! [`for_at_least`](Wait::for_at_least) asks for the condition to stay true: the wait
//! resolves once it has seen the condition true for that long without a break. The time
//! runs on Tokio's clock (`tokio::time`), so a test with the clock paused does not wait.
//!
//! # When the feed ends
//!
//! A [`LiveStates`] belongs to one connection. When that ends, nothing will change any
//! more, and a wait resolves to `Err(`[`FeedEnd`]`)`: after the changes that came before the
//! end, which can still satisfy it. A wait that is made after the end resolves to the error
//! too, even when the condition holds in the last known states: they are no longer how
//! things are.
//!
//! Inside the runtime every task of a connection is cancelled when the connection ends,
//! and a `Result` at every wait would be noise. [`Wait::or_never`] turns a wait into one
//! that resolves to `()` and, when the feed ends, stays pending for good.
//!
//! # What does not compile
//!
//! A wait is given a [`Condition`], not a handle (E0308), and the hold is a
//! [`Duration`], not a number of seconds (E0308):
//!
//! ```
//! use std::time::Duration;
//!
//! use crabode::LiveStates;
//! use crabode::entity::Light;
//!
//! # async fn example(states: &LiveStates) {
//! const PORCH: Light = Light::new("light.porch");
//! let _ = states.wait_until(PORCH.off()).for_at_least(Duration::from_secs(120)).await;
//! # }
//! ```
//!
//! ```compile_fail,E0308
//! # use crabode::LiveStates;
//! # use crabode::entity::Light;
//! # async fn example(states: &LiveStates) {
//! const PORCH: Light = Light::new("light.porch");
//! let _ = states.wait_until(PORCH).await; // does not compile
//! # }
//! ```
//!
//! ```compile_fail,E0308
//! # use crabode::LiveStates;
//! # use crabode::entity::Light;
//! # async fn example(states: &LiveStates) {
//! const PORCH: Light = Light::new("light.porch");
//! let _ = states.wait_until(PORCH.off()).for_at_least(120).await; // does not compile
//! # }
//! ```
//!
//! The wait an automation gets from `Ha::wait_until` has no error, because it never returns
//! when the connection ends. There is nothing for `?` to take (E0277), and it is
//! `or_never` already (E0599: that is a method of the wait that has an error):
//!
//! ```compile_fail,E0277
//! # use crabode::Ha;
//! # use crabode::entity::Light;
//! # async fn example(ha: Ha) -> Result<(), Box<dyn std::error::Error>> {
//! const PORCH: Light = Light::new("light.porch");
//! ha.wait_until(PORCH.off()).await?; // does not compile
//! # Ok(())
//! # }
//! ```
//!
//! ```compile_fail,E0599
//! # use crabode::Ha;
//! # use crabode::entity::Light;
//! # async fn example(ha: Ha) {
//! const PORCH: Light = Light::new("light.porch");
//! ha.wait_until(PORCH.off()).or_never().await; // does not compile
//! # }
//! ```
//!
//! # Cancelling, and a time limit
//!
//! Dropping a wait cancels it: it stops following its entities and its timer is gone.
//! A wait is an ordinary future, so `tokio::time::timeout` gives it a time limit and
//! `tokio::select!` races it against something else:
//!
//! ```no_run
//! # use std::time::Duration;
//! # use crabode::LiveStates;
//! # use crabode::entity::Cover;
//! # const GARAGE_DOOR: Cover = Cover::new("cover.garage_door");
//! # async fn example(states: &LiveStates) {
//! let closing = states.wait_until(GARAGE_DOOR.closed());
//! match tokio::time::timeout(Duration::from_secs(30), closing).await {
//!     Ok(Ok(())) => { /* it closed */ }
//!     Ok(Err(_feed_end)) => { /* the connection ended first */ }
//!     Err(_elapsed) => { /* still not closed after 30 s */ }
//! }
//! # }
//! ```

use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use futures_core::Stream;
use tokio::time::{Instant, Sleep};

use crate::condition::Condition;
use crate::live::{FeedEnd, LiveStates, Watch};

impl LiveStates {
    /// Waits until `condition` holds. Resolves at once if it holds already.
    ///
    /// The returned [`Wait`] follows the entities of the condition from this call on, one
    /// change at a time; awaiting it is what makes it look at them. See the
    /// [module documentation](crate::wait) for what it sees, and [`Wait`] for what can be
    /// added: [`for_at_least`](Wait::for_at_least) and [`or_never`](Wait::or_never).
    ///
    /// It resolves to `Err` when the feed ends first.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, with one loss: the wait keeps what it has seen, so a wait that is awaited
    /// again (`&mut wait`) goes on where it was, and a dropped one takes nothing from the
    /// states. What it loses is a hold in progress (see [`for_at_least`](Wait::for_at_least)),
    /// which starts over in a new wait.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode::LiveStates;
    /// use crabode::entity::BinarySensor;
    /// use crabode::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
    ///
    /// let fake = FakeHa::new();
    /// fake.set_state(PORCH_MOTION, "on", json!({}));
    /// let client = fake.connect().await?;
    /// let states = LiveStates::start(&client).await?;
    ///
    /// // A level: there is motion already, so this returns at once.
    /// states.wait_until(PORCH_MOTION.on()).await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn wait_until(&self, condition: Condition) -> Wait {
        Wait::new(self, condition, Start::Level)
    }

    /// Waits until `condition` becomes true: the next step from false to true that
    /// happens after this call. That the condition may hold right now is ignored; it then
    /// has to turn false and true again.
    ///
    /// "False" is everything that is not true, so a light that is on, drops off and comes
    /// back on has become `on()` a second time.
    ///
    /// Only what happens while the `Wait` exists counts. In a loop that makes a new wait
    /// each time round, what happens between two waits is not seen:
    ///
    /// ```no_run
    /// # use crabode::LiveStates;
    /// # use crabode::entity::BinarySensor;
    /// # use crabode::live::FeedEnd;
    /// # const DOORBELL: BinarySensor = BinarySensor::new("binary_sensor.doorbell");
    /// # async fn example(states: &LiveStates) -> Result<(), FeedEnd> {
    /// loop {
    ///     states.wait_until_next(DOORBELL.on()).await?;
    ///     // … announce the visitor. A second ring while this runs is not waited for.
    /// }
    /// # }
    /// ```
    ///
    /// It resolves to `Err` when the feed ends first.
    ///
    /// # Cancel safety
    ///
    /// Cancel safe, but only what happens while the wait exists counts: a wait that is dropped
    /// and made again does not see a change in between. Await `&mut wait` in a `select!` to keep
    /// it. A hold in progress is lost with the wait.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[tokio::main(flavor = "current_thread", start_paused = true)] async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// use crabode::LiveStates;
    /// use crabode::entity::BinarySensor;
    /// use crabode::testing::FakeHa;
    /// use serde_json::json;
    ///
    /// const DOORBELL: BinarySensor = BinarySensor::new("binary_sensor.doorbell");
    ///
    /// let fake = FakeHa::new();
    /// fake.set_state(DOORBELL, "on", json!({}));
    /// let client = fake.connect().await?;
    /// let states = LiveStates::start(&client).await?;
    ///
    /// // An edge: the bell is pressed right now, which does not count. It has to be let go
    /// // and pressed again.
    /// let next_ring = states.wait_until_next(DOORBELL.on());
    /// fake.set_state(DOORBELL, "off", json!({}));
    /// fake.set_state(DOORBELL, "on", json!({}));
    /// next_ring.await?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn wait_until_next(&self, condition: Condition) -> Wait {
        Wait::new(self, condition, Start::Edge)
    }

    /// Whether `condition` is true in the states as they are right now. Does not wait.
    ///
    /// Once the feed has ended ([`is_stale`](Self::is_stale)), this answers from the last
    /// known states.
    #[must_use]
    pub fn holds(&self, condition: &Condition) -> bool {
        self.note_reads(condition.entities());
        self.read(|cache| condition.holds(cache))
    }
}

/// Whether a condition that holds when the wait is made counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    Level,
    Edge,
}

/// What a [`Wait`] does when the feed ends before the condition is met: the `End` of
/// `Wait<End>`. Either [`OrError`] or [`OrNever`].
pub trait AtFeedEnd: sealed::Sealed {
    /// What the wait resolves to.
    type Output;

    /// The output of a wait whose condition was met.
    #[doc(hidden)]
    fn met() -> Self::Output;

    /// The output of a wait whose feed ended, if it resolves then.
    #[doc(hidden)]
    fn ended(reason: &FeedEnd) -> Option<Self::Output>;
}

/// A [`Wait`] that resolves to `Result<(), FeedEnd>`: `Err` when the feed ends before the
/// condition is met. What [`LiveStates::wait_until`] returns.
#[derive(Debug, Clone, Copy)]
pub struct OrError(());

/// A [`Wait`] that resolves to `()` and stays pending for good when the feed ends. From
/// [`Wait::or_never`].
#[derive(Debug, Clone, Copy)]
pub struct OrNever(());

impl AtFeedEnd for OrError {
    type Output = Result<(), FeedEnd>;

    fn met() -> Self::Output {
        Ok(())
    }

    fn ended(reason: &FeedEnd) -> Option<Self::Output> {
        Some(Err(reason.clone()))
    }
}

impl AtFeedEnd for OrNever {
    type Output = ();

    fn met() -> Self::Output {}

    fn ended(_: &FeedEnd) -> Option<Self::Output> {
        None
    }
}

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::OrError {}
    impl Sealed for super::OrNever {}
}

/// A wait for a [`Condition`], from [`LiveStates::wait_until`] and
/// [`LiveStates::wait_until_next`]: a future, and the methods that say more about what to
/// wait for.
///
/// `Wait` (that is `Wait<OrError>`) resolves to `Result<(), FeedEnd>`; `Wait<OrNever>`,
/// from [`or_never`](Self::or_never), resolves to `()`. See the
/// [module documentation](crate::wait).
///
/// A wait follows its entities from the moment it is made, and keeps every change to them
/// until it is awaited: await it or drop it. It is `Unpin`, so `&mut wait` can be awaited
/// in a loop or a `select!` without losing its place.
///
/// # Cancel safety
///
/// Cancel safe: a dropped wait takes nothing from the states and loses only a hold in progress.
/// See [`wait_until`](LiveStates::wait_until) and
/// [`wait_until_next`](LiveStates::wait_until_next).
#[derive(Debug)]
#[must_use = "a wait does nothing unless it is awaited"]
pub struct Wait<End = OrError> {
    condition: Condition,
    watch: Watch,
    /// How long the condition has to stay true.
    hold: Duration,
    /// Whether the condition held after the last step (at first: when the wait was made).
    held: bool,
    /// Since when the condition has been true without a break, as far as it counts: the
    /// time of the step that made it true, or of the making of the wait. `None` while it
    /// is false, and while it is true in a way that does not count (see [`Wait::new`]).
    since: Option<Instant>,
    /// The timer of the hold, while one is running.
    timer: Option<Pin<Box<Sleep>>>,
    /// Why the feed ended, once the watch has handed out its last change.
    ended: Option<FeedEnd>,
    end: PhantomData<fn() -> End>,
}

impl Wait {
    fn new(states: &LiveStates, condition: Condition, start: Start) -> Self {
        let watch = states.watch(condition.entities());
        let held = condition.holds(watch.view());
        // A condition that holds at the start counts for a level, and only if the view is
        // of a feed that is alive: after its end the view is old, and nothing follows
        // from it. (If the feed ended in this very moment the view may have been current.
        // That is not told apart: the wait then reports the end.)
        let counts = held && start == Start::Level && watch.end_reason().is_none();
        Self {
            condition,
            watch,
            hold: Duration::ZERO,
            held,
            since: counts.then(Instant::now),
            timer: None,
            ended: None,
            end: PhantomData,
        }
    }

    /// Makes this a wait that resolves to `()` and never reports the end of the feed:
    /// when the feed ends before the condition is met, the wait stays pending for good.
    ///
    /// For tasks that are cancelled when the connection ends, as every automation of the
    /// runtime is. Anywhere else such a wait would hang, so keep the `Result`.
    ///
    /// # Cancel safety
    ///
    /// Awaiting the wait this returns is cancel safe in the way of
    /// [`wait_until`](LiveStates::wait_until): dropping it takes nothing from the states.
    pub fn or_never(self) -> Wait<OrNever> {
        Wait {
            condition: self.condition,
            watch: self.watch,
            hold: self.hold,
            held: self.held,
            since: self.since,
            timer: self.timer,
            ended: self.ended,
            end: PhantomData,
        }
    }
}

impl<End> Wait<End> {
    /// Waits until the condition has been true for `duration` without a break.
    ///
    /// What counts is what this wait has seen:
    ///
    /// - The time starts when the wait sees the condition true: when the wait is made, if
    ///   the condition holds then, and otherwise at the step that makes it true. How long
    ///   the condition had been true *before* the wait was made is not counted. (For
    ///   [`wait_until_next`](LiveStates::wait_until_next) the time starts when the
    ///   condition becomes true, never when the wait is made.)
    /// - Every step that makes the condition false starts the time over, also a step that
    ///   is undone within the same bundle of changes (on, off and on again at once).
    /// - A wait sees a change when it is polled. One that is made and awaited only later
    ///   counts from the making if nothing changed in between, and from the await for
    ///   what did.
    ///
    /// A hold does not outlast the connection: when the feed ends, the wait ends as
    /// described in the [module documentation](crate::wait#when-the-feed-ends), and the
    /// next one starts from nothing.
    ///
    /// The time runs on Tokio's clock, so the wait must be awaited on a Tokio runtime with
    /// the time driver (`enable_time`); a wait without `for_at_least` needs no timer. A
    /// `duration` of zero is the same as no hold. One that is too long to be a point in
    /// time (`Duration::MAX`) is never reached.
    ///
    /// Called again, the last duration is the one that counts.
    ///
    /// # Cancel safety
    ///
    /// Awaiting the wait this returns is cancel safe in the way of
    /// [`wait_until`](LiveStates::wait_until): a hold in progress is lost when the wait is
    /// dropped, and `&mut wait` goes on where it was.
    pub fn for_at_least(mut self, duration: Duration) -> Self {
        self.hold = duration;
        self.timer = None;
        self
    }

    /// The condition this wait is for.
    pub fn condition(&self) -> &Condition {
        &self.condition
    }

    /// Asks the condition again, after the view has moved by one change.
    fn step(&mut self) {
        let holds = self.condition.holds(self.watch.view());
        if !holds {
            self.since = None;
            self.timer = None;
        } else if !self.held {
            self.since = Some(Instant::now());
        }
        self.held = holds;
    }
}

impl<End: AtFeedEnd> Future for Wait<End> {
    type Output = End::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        // The changes first, one at a time: a step that made the condition true resolves a
        // wait without a hold before the next step can undo it, and a step that made it
        // false is seen before the timer is asked.
        while this.ended.is_none() {
            if this.since.is_some() && this.hold.is_zero() {
                return Poll::Ready(End::met());
            }
            match Pin::new(&mut this.watch).poll_next(cx) {
                // After a gap the view has caught up with the cache: judged again all the same.
                Poll::Ready(Some(_change_or_gap)) => this.step(),
                Poll::Ready(None) => {
                    // The reason is recorded before the watch is told.
                    this.ended = Some(this.watch.end_reason().unwrap_or(FeedEnd::Stopped));
                    this.timer = None;
                }
                Poll::Pending => break,
            }
        }
        if let Some(reason) = &this.ended {
            // Nothing can be seen any more, so a hold that was running cannot be finished.
            return match End::ended(reason) {
                Some(output) => Poll::Ready(output),
                None => Poll::Pending,
            };
        }
        let Some(since) = this.since else {
            return Poll::Pending;
        };
        // No point in time that far away: the hold is never over.
        let Some(deadline) = since.checked_add(this.hold) else {
            return Poll::Pending;
        };
        let timer = match &mut this.timer {
            Some(timer) if timer.deadline() == deadline => timer,
            timer => timer.insert(Box::pin(tokio::time::sleep_until(deadline))),
        };
        match timer.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(End::met()),
            Poll::Pending => Poll::Pending,
        }
    }
}
