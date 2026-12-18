//! Waiting for sunrise and sunset: [`SunWait`], from [`Ha::wait_for_sunrise`] and
//! [`Ha::wait_for_sunset`].
//!
//! The times come from the attributes `next_rising` and `next_setting` of `sun.sun`, in the
//! states the runtime already keeps, so nothing is calculated here and nothing is asked of
//! Home Assistant. Home Assistant moves the attribute to the following day at the moment of
//! the event, and again whenever it recalculates (a restart, a changed location). A wait
//! follows the attribute and is simply a wait on the clock, so on the paused clock of a test
//! a day takes no time.
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use crabode::Ha;
//! use crabode::entity::Light;
//! use crabode::runtime::BoxError;
//! use crabode::service::ServiceCall;
//!
//! const GARDEN: Light = Light::new("light.garden");
//!
//! /// The garden lights go on half an hour before sunset, every day.
//! async fn garden_lights(ha: Ha) -> Result<(), BoxError> {
//!     loop {
//!         ha.wait_for_sunset().offset_before(Duration::from_secs(30 * 60)).await;
//!         ha.call(&ServiceCall::new("light", "turn_on").target(GARDEN)).await?;
//!     }
//! }
//! ```
//!
//! # What it waits for
//!
//! The next moment `event + offset` that lies **in the future when the wait is made**. A
//! wait never ends at once for a moment that has passed. Two cases need care, and both are
//! handled:
//!
//! - **An offset before the event.** At 18:00, with sunset at 18:30, a wait for "30 minutes
//!   before sunset" cannot use today's sunset: 18:00 is not in the future any more, and
//!   `next_setting` still shows today's sunset until 18:30. The wait therefore waits for
//!   Home Assistant to move the attribute to tomorrow's, and ends at tomorrow's sunset
//!   minus 30 minutes.
//! - **An offset after the event.** The attribute moves to tomorrow at the event itself. A
//!   wait that has seen the event happen (it was made before it) remembers it and ends at
//!   `event + offset` of *that* event. A wait that is made after the event but before
//!   `event + offset` finds only tomorrow's event in the attribute (Home Assistant no
//!   longer says when today's was), so it waits for tomorrow's: the wait cannot know the
//!   moment it missed.
//!
//! # When the attribute is not there
//!
//! If `sun.sun` is missing (the integration is not set up, or not loaded yet), unavailable,
//! or has no usable `next_rising`/`next_setting`, the wait does not fail: like every wait on an
//! entity that is not there, it waits until the entity has a usable value. Without `sun`
//! in Home Assistant it therefore waits for good.
//!
//! # Cancelling, and the end of the generation
//!
//! Dropping the wait cancels it. Like the other waits, it never returns once the generation
//! has ended; the runtime cancels the automation there.

use std::future::{Future, IntoFuture};
use std::pin::Pin;
use std::time::Duration;

use jiff::{SignedDuration, Timestamp};

use crate::entity::Sun;
use crate::ha::Ha;
use crate::live::Watch;

/// Which event of the sun a wait is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SunEvent {
    Rising,
    Setting,
}

/// A wait for sunrise or sunset, with an offset if you like. Await it: it resolves to the
/// moment it waited for (the event plus the offset).
///
/// From [`Ha::wait_for_sunrise`] and [`Ha::wait_for_sunset`]; see the
/// [module documentation](self) for exactly what it waits for.
///
/// # Cancel safety
///
/// Cancel safe: it only waits, and dropping it changes nothing.
#[derive(Debug, Clone)]
#[must_use = "a wait does nothing unless it is awaited"]
pub struct SunWait<'a> {
    ha: &'a Ha,
    event: SunEvent,
    /// Positive: after the event. Negative: before it.
    offset: SignedDuration,
}

impl<'a> SunWait<'a> {
    pub(crate) fn new(ha: &'a Ha, event: SunEvent) -> Self {
        Self {
            ha,
            event,
            offset: SignedDuration::ZERO,
        }
    }

    /// Ends `before` ahead of the event. Called again (also with
    /// [`offset_after`](Self::offset_after)), the last call counts.
    ///
    /// # Cancel safety
    ///
    /// Awaiting the wait is cancel safe: it only waits, and dropping it changes nothing.
    pub fn offset_before(mut self, before: Duration) -> Self {
        self.offset = -signed(before);
        self
    }

    /// Ends `after` the event. Called again (also with
    /// [`offset_before`](Self::offset_before)), the last call counts.
    ///
    /// # Cancel safety
    ///
    /// Awaiting the wait is cancel safe: it only waits, and dropping it changes nothing.
    pub fn offset_after(mut self, after: Duration) -> Self {
        self.offset = signed(after);
        self
    }
}

fn signed(duration: Duration) -> SignedDuration {
    SignedDuration::try_from(duration).unwrap_or(SignedDuration::MAX)
}

impl<'a> IntoFuture for SunWait<'a> {
    type Output = Timestamp;
    type IntoFuture = Pin<Box<dyn Future<Output = Timestamp> + Send + 'a>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.run())
    }
}

impl SunWait<'_> {
    /// The event as `sun.sun` shows it in `watch`.
    fn read(&self, watch: &Watch) -> Option<Timestamp> {
        let state = watch.get(Sun::new("sun.sun"));
        let state = state.value()?;
        match self.event {
            SunEvent::Rising => state.next_rising(),
            SunEvent::Setting => state.next_setting(),
        }
    }

    async fn run(self) -> Timestamp {
        let ha = self.ha;
        let clock = ha.clock();
        let mut watch = ha.states().watch([Sun::new("sun.sun").id()]);
        let start = clock.now();
        // The event as the attribute shows it now, and the earliest event that has
        // happened while this wait existed and whose offset moment is still ahead (an
        // offset after the event: the attribute has moved on, the wait has not ended).
        let mut shown = self.read(&watch);
        let mut happened: Option<Timestamp> = None;
        loop {
            let target = [happened, shown]
                .into_iter()
                .flatten()
                .filter_map(|event| event.checked_add(self.offset).ok())
                .filter(|target| *target > start)
                .min();
            let outcome = match target {
                Some(target) => tokio::select! {
                    () = clock.sleep_until(target) => Err(target),
                    change = watch.next() => Ok(change),
                },
                None => Ok(watch.next().await),
            };
            match outcome {
                Err(target) => {
                    ha.never_after_the_generation().await;
                    return target;
                }
                // The feed ended: nothing will change, and the generation is over.
                Ok(None) => std::future::pending::<()>().await,
                Ok(Some(_)) => {
                    let Some(now_shown) = self.read(&watch) else {
                        continue;
                    };
                    if Some(now_shown) == shown {
                        continue;
                    }
                    // The old value was the event that has happened (Home Assistant moves
                    // the attribute at the event), or it was a revision of a time that is
                    // still ahead, which is then simply replaced.
                    if let Some(old) = shown
                        && old <= clock.now()
                    {
                        happened = Some(happened.map_or(old, |kept| kept.min(old)));
                    }
                    shown = Some(now_shown);
                }
            }
        }
    }
}
