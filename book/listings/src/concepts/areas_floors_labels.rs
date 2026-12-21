//! The listings of "Areas, floors and labels" (3.6).

#![allow(dead_code)]

use crabode::entity::InputSelect;
use crabode::prelude::*;
use crabode::service::Target;

use crate::generated::entities::input_select;
use crate::generated::prelude::*;
use crate::generated::{areas, floors, labels, services};

const HOUSE_MODE: InputSelect = input_select::HOUSE_MODE;

// ANCHOR: two_ways
async fn hall_off(ha: &Ha) -> AutomationResult {
    // The lights that were in the hall when the code was generated: a typed list.
    ha.call(&areas::hall::light::ALL.turn_off()).await?;
    // Whatever Home Assistant has in the hall when the call arrives.
    ha.call(&services::light::TurnOff::new(areas::hall::AREA))
        .await?;
    Ok(())
}
// ANCHOR_END: two_ways

// ANCHOR: goodnight
async fn goodnight_lights(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(HOUSE_MODE.option_is("night")).await;
        let downstairs_and_bedroom = Target::new()
            .floor(floors::GROUND_FLOOR)
            .area(areas::bedroom::AREA);
        ha.call(&services::light::TurnOff::new(downstairs_and_bedroom))
            .await?;
        ha.call(&services::light::TurnOn::new(labels::NIGHT_LIGHTS).brightness_pct(10))
            .await?;
    }
}
// ANCHOR_END: goodnight

#[cfg(test)]
mod tests {
    use crabode::serde_json::json;
    use crabode::testkit::{Scenario, call, raw_state};

    use super::*;

    // ANCHOR: test_two_ways
    #[tokio::test(start_paused = true)]
    async fn the_hall_is_switched_off_by_list_and_by_area() {
        let run = Scenario::new()
            .automation("hall_off", |ha: Ha| async move { hall_off(&ha).await })
            .start()
            .await;

        run.expect_calls([
            call(&areas::hall::light::ALL.turn_off()),
            call(&services::light::TurnOff::new(areas::hall::AREA)),
        ]);

        run.finish().await;
    }
    // ANCHOR_END: test_two_ways

    // ANCHOR: test_goodnight
    #[tokio::test(start_paused = true)]
    async fn goodnight_leaves_the_night_lights_on_dimmed() {
        let run = Scenario::new()
            .state(HOUSE_MODE, raw_state("day"))
            .automation("goodnight_lights", goodnight_lights)
            .start()
            .await;

        run.set(HOUSE_MODE, raw_state("night")).await;

        let everything_else = Target::new()
            .floor(floors::GROUND_FLOOR)
            .area(areas::bedroom::AREA);
        run.expect_calls([
            call(&services::light::TurnOff::new(everything_else)),
            call(&services::light::TurnOn::new(labels::NIGHT_LIGHTS).brightness_pct(10)),
        ]);

        run.finish().await;
    }
    // ANCHOR_END: test_goodnight

    #[test]
    fn an_area_in_a_call_is_the_area_id() {
        let call = services::light::TurnOff::new(areas::hall::AREA);
        let command = ServiceCall::of(&call).to_command();
        assert_eq!(command["target"], json!({"area_id": ["hall"]}));
    }
}
