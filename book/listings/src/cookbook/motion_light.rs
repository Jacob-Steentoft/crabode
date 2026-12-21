//! "A motion light with a manual override".

// ANCHOR: motion_light
use crabode::live::Watch;
use crabode::prelude::*;

use crate::generated::entities::{binary_sensor, light};
use crate::generated::prelude::*;

const HALL: Light = light::HALL;
const HALL_MOTION: BinarySensor = binary_sensor::HALL_MOTION;
const HOLD: Duration = Duration::from_secs(120);

async fn motion_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(HALL_MOTION.on()).await;
        ha.call(&HALL.turn_on().brightness_pct(80)).await?;

        let mut lamp = ha.watch([HALL.id()]);
        tokio::select! {
            () = ha.wait_until(HALL_MOTION.off()).for_at_least(HOLD) => {
                ha.call(&HALL.turn_off()).await?;
            }
            () = switched_by_hand(&ha, &mut lamp) => {
                tracing::info!("the hall light was switched by hand, leaving it alone");
                ha.wait_until(HALL_MOTION.off()).for_at_least(HOLD).await;
            }
        }
    }
}

async fn switched_by_hand(ha: &Ha, lamp: &mut Watch) {
    while let Some(next) = lamp.next().await {
        if let Ok(change) = next
            && change.state_changed()
            && !ha.caller().is_own_settled(&change).await
        {
            return;
        }
    }
    std::future::pending::<()>().await;
}
// ANCHOR_END: motion_light

#[cfg(test)]
mod tests {
    use crabode::testkit::{Level, Scenario, off, on};

    use super::*;

    fn scenario() -> Scenario {
        Scenario::new()
            .state(HALL, off())
            .state(HALL_MOTION, off())
            .devices_obey()
            .automation("motion_light", motion_light)
    }

    // ANCHOR: motion_light_test
    #[tokio::test(start_paused = true)]
    async fn the_light_follows_the_motion() {
        let run = scenario().start().await;

        run.set(HALL_MOTION, on()).await;
        run.expect_call(&HALL.turn_on().brightness_pct(80));

        run.set(HALL_MOTION, off()).await;
        run.expect_nothing_for(Duration::from_secs(119)).await;
        run.advance(Duration::from_secs(1)).await;
        run.expect_call(&HALL.turn_off());

        run.finish().await;
    }
    // ANCHOR_END: motion_light_test

    // ANCHOR: motion_light_override_test
    #[tokio::test(start_paused = true)]
    async fn a_light_switched_by_hand_is_left_alone() {
        let run = scenario().start().await;

        run.set(HALL_MOTION, on()).await;
        run.expect_call(&HALL.turn_on().brightness_pct(80));

        run.set(HALL, off()).await;
        run.expect_log(Level::INFO, "switched by hand");

        run.set(HALL, on()).await;
        run.set(HALL_MOTION, off()).await;
        run.expect_nothing_for(Duration::from_secs(600)).await;

        run.set(HALL_MOTION, on()).await;
        run.expect_call(&HALL.turn_on().brightness_pct(80));

        run.finish().await;
    }
    // ANCHOR_END: motion_light_override_test
}
