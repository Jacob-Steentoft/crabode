use crate::generated;

// ANCHOR: porch_light
use crabode::prelude::*;
use generated::entities::{binary_sensor, light, sun};
use generated::prelude::*;

const PORCH: Light = light::PORCH;
const MOTION: BinarySensor = binary_sensor::PORCH_MOTION;

async fn porch_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(MOTION.on().and(sun::SUN.below_horizon()))
            .await;
        if ha.holds(&PORCH.on()) {
            ha.wait_until(MOTION.off()).await;
            continue;
        }
        ha.call(&PORCH.turn_on().brightness_pct(80)).await?;
        ha.wait_until(MOTION.off())
            .for_at_least(Duration::from_secs(120))
            .await;
        ha.call(&PORCH.turn_off()).await?;
        ha.sleep(Duration::from_secs(10)).await;
    }
}
// ANCHOR_END: porch_light

// ANCHOR: test
#[cfg(test)]
mod tests {
    use crabode::testkit::{Scenario, off, on, raw_state};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_light_that_was_switched_on_by_hand_is_left_alone() {
        let run = Scenario::new()
            .devices_obey()
            .state(MOTION, off())
            .state(PORCH, on())
            .state(sun::SUN, raw_state("below_horizon"))
            .automation("porch_light", porch_light)
            .start()
            .await;

        run.set(MOTION, on()).await;
        run.set(MOTION, off()).await;
        run.expect_nothing_for(Duration::from_secs(600)).await;

        run.set(PORCH, off()).await;
        run.set(MOTION, on()).await;
        run.expect_call(&PORCH.turn_on().brightness_pct(80));

        run.finish().await;
    }
}
// ANCHOR_END: test
