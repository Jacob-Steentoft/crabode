//! "House modes".

// ANCHOR: house_modes
use crabode::prelude::*;

use crate::generated::entities::input_select::{self, InputSelect};
use crate::generated::entities::{climate, light, script};
use crate::generated::prelude::*;

const HOUSE_MODE: InputSelect = input_select::HOUSE_MODE;

async fn house_modes(ha: Ha) -> AutomationResult {
    let mut modes = ha.watch([HOUSE_MODE.id()]);
    loop {
        if let Some(mode) = modes.get(HOUSE_MODE).into_value() {
            apply(&ha, mode.option()).await?;
        }
        if modes.next().await.is_none() {
            return Ok(());
        }
    }
}

async fn apply(ha: &Ha, mode: &str) -> AutomationResult {
    match mode {
        "Home" => {
            ha.call(&climate::LIVING_ROOM.set_temperature().temperature(21.0))
                .await?;
        }
        "Away" => {
            ha.call(&light::ALL.turn_off()).await?;
            ha.call(&climate::LIVING_ROOM.set_temperature().temperature(17.0))
                .await?;
        }
        "Night" => {
            ha.call(&script::GOODNIGHT.turn_on()).await?;
            ha.call(&climate::LIVING_ROOM.set_temperature().temperature(18.0))
                .await?;
        }
        other => tracing::warn!(mode = other, "a house mode this automation does not know"),
    }
    Ok(())
}
// ANCHOR_END: house_modes

#[cfg(test)]
mod tests {
    use crabode::features::ClimateFeatures;
    use crabode::testkit::{Scenario, call, off, raw_state, thermostat};

    use super::*;

    fn scenario(mode: &str) -> Scenario {
        Scenario::new()
            .state(HOUSE_MODE, raw_state(mode))
            .state(climate::LIVING_ROOM, thermostat("heat").target(20.0))
            .supports(climate::LIVING_ROOM, ClimateFeatures::TARGET_TEMPERATURE)
            .states(light::ALL.iter().copied(), off())
            .automation("house_modes", house_modes)
    }

    // ANCHOR: house_modes_test
    #[tokio::test(start_paused = true)]
    async fn every_mode_sets_the_house_the_way_it_says() {
        let run = scenario("Home").start().await;
        run.expect_call(&climate::LIVING_ROOM.set_temperature().temperature(21.0));

        run.set(HOUSE_MODE, raw_state("Away")).await;
        run.expect_calls([
            call(&light::ALL.turn_off()),
            call(&climate::LIVING_ROOM.set_temperature().temperature(17.0)),
        ]);

        run.set(HOUSE_MODE, raw_state("Night")).await;
        run.expect_calls([
            call(&script::GOODNIGHT.turn_on()),
            call(&climate::LIVING_ROOM.set_temperature().temperature(18.0)),
        ]);

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_mode_it_does_not_know_is_logged_and_changes_nothing() {
        let run = scenario("Home").start().await;
        run.expect_call(&climate::LIVING_ROOM.set_temperature().temperature(21.0));

        run.set(HOUSE_MODE, raw_state("Party")).await;
        run.expect_warning("does not know");
        run.expect_no_calls();

        run.finish().await;
    }
    // ANCHOR_END: house_modes_test
}
