//! "Acting on a button".

// ANCHOR: button_trigger
use crabode::Timestamp;
use crabode::prelude::*;

use crate::generated::entities::{event, light};
use crate::generated::prelude::*;

async fn hall_button(ha: Ha) -> AutomationResult {
    let mut presses = ha.watch([event::HALL_BUTTON.id()]);
    while let Some(next) = presses.next().await {
        let Ok(change) = next else { continue };
        let was_a_press = change
            .old
            .as_ref()
            .is_some_and(|old| old.state.parse::<Timestamp>().is_ok());
        if !change.state_changed() || !was_a_press {
            continue;
        }
        let press = presses.get(event::HALL_BUTTON).into_value();
        match press.as_ref().and_then(|press| press.event_type()) {
            Some("press") => {
                ha.call(&light::HALL.toggle()).await?;
            }
            Some("long_press") => {
                ha.call(&light::ALL.turn_off()).await?;
            }
            _ => {}
        }
    }
    Ok(())
}
// ANCHOR_END: button_trigger

#[cfg(test)]
mod tests {
    use crabode::testkit::{Scenario, off, raw_state, unavailable};

    use super::*;

    fn pressed(at: &str, kind: &str) -> crabode::testkit::show::Raw {
        raw_state(at).attr("event_type", kind)
    }

    // ANCHOR: button_trigger_test
    #[tokio::test(start_paused = true)]
    async fn a_press_toggles_the_hall_and_a_long_press_turns_everything_off() {
        let run = Scenario::new()
            .state(
                event::HALL_BUTTON,
                pressed("2026-12-20T07:00:00.000+00:00", "press"),
            )
            .states(light::ALL.iter().copied(), off())
            .automation("hall_button", hall_button)
            .start()
            .await;

        run.set(
            event::HALL_BUTTON,
            pressed("2026-12-21T07:00:00.000+00:00", "press"),
        )
        .await;
        run.expect_call(&light::HALL.toggle());

        run.set(
            event::HALL_BUTTON,
            pressed("2026-12-21T07:00:05.000+00:00", "press"),
        )
        .await;
        run.expect_call(&light::HALL.toggle());

        run.set(
            event::HALL_BUTTON,
            pressed("2026-12-21T07:01:00.000+00:00", "long_press"),
        )
        .await;
        run.expect_call(&light::ALL.turn_off());

        run.set(event::HALL_BUTTON, unavailable()).await;
        run.set(
            event::HALL_BUTTON,
            pressed("2026-12-21T07:02:00.000+00:00", "press"),
        )
        .await;
        run.expect_no_calls();

        run.finish().await;
    }
    // ANCHOR_END: button_trigger_test
}
