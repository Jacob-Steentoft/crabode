//! "Presence".

// ANCHOR: presence
use crabode::condition::when;
use crabode::prelude::*;

use crate::generated::entities::{device_tracker, input_select, light, person};
use crate::generated::prelude::*;

const NOBODY_HOME_FOR: Duration = Duration::from_secs(10 * 60);

fn somebody_is_home() -> Condition {
    any([
        person::ALEX.home(),
        person::SAM.home(),
        device_tracker::ALEX_PHONE.home(),
    ])
}

fn nobody_is_home() -> Condition {
    when(
        (person::ALEX, person::SAM, device_tracker::ALEX_PHONE),
        |(alex, sam, phone)| {
            alex.is_and(|alex| !alex.is_home())
                && sam.is_and(|sam| !sam.is_home())
                && phone.is_and(|phone| !phone.is_home())
        },
    )
}

async fn presence(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(nobody_is_home())
            .for_at_least(NOBODY_HOME_FOR)
            .await;
        ha.call(&light::ALL.turn_off()).await?;
        ha.call(&input_select::HOUSE_MODE.select_option("Away"))
            .await?;

        ha.wait_until(somebody_is_home()).await;
        ha.call(&input_select::HOUSE_MODE.select_option("Home"))
            .await?;
        ha.call(&light::HALL.turn_on()).await?;
    }
}
// ANCHOR_END: presence

#[cfg(test)]
mod tests {
    use crabode::testkit::{Scenario, call, off, raw_state, unavailable};

    use super::*;

    fn at_home() -> Scenario {
        Scenario::new()
            .state(person::ALEX, raw_state("home"))
            .state(person::SAM, raw_state("home"))
            .state(device_tracker::ALEX_PHONE, raw_state("home"))
            .state(input_select::HOUSE_MODE, raw_state("Home"))
            .states(light::ALL.iter().copied(), off())
            .automation("presence", presence)
    }

    // ANCHOR: presence_test
    #[tokio::test(start_paused = true)]
    async fn the_house_goes_away_when_everybody_has_left_and_wakes_for_the_first_one_home() {
        let run = at_home().start().await;

        run.set_all([
            (person::ALEX, raw_state("not_home")),
            (person::SAM, raw_state("not_home")),
        ])
        .await;
        run.set(device_tracker::ALEX_PHONE, raw_state("not_home"))
            .await;
        run.expect_nothing_for(Duration::from_secs(9 * 60)).await;
        run.advance(Duration::from_secs(60)).await;
        run.expect_calls([
            call(&light::ALL.turn_off()),
            call(&input_select::HOUSE_MODE.select_option("Away")),
        ]);

        run.set(person::SAM, raw_state("home")).await;
        run.expect_calls([
            call(&input_select::HOUSE_MODE.select_option("Home")),
            call(&light::HALL.turn_on()),
        ]);

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn somebody_back_within_ten_minutes_changes_nothing() {
        let run = at_home().start().await;

        run.set_all([
            (person::ALEX, raw_state("not_home")),
            (person::SAM, raw_state("not_home")),
        ])
        .await;
        run.set(device_tracker::ALEX_PHONE, raw_state("not_home"))
            .await;
        run.advance(Duration::from_secs(9 * 60)).await;
        run.set(person::SAM, raw_state("home")).await;
        run.expect_nothing_for(Duration::from_secs(3600)).await;

        run.finish().await;
    }
    #[tokio::test(start_paused = true)]
    async fn somebody_in_a_named_zone_is_not_home_and_an_offline_phone_is_not_away() {
        let run = at_home().start().await;

        run.set_all([
            (person::ALEX, raw_state("Work")),
            (person::SAM, raw_state("not_home")),
        ])
        .await;
        run.set(device_tracker::ALEX_PHONE, unavailable()).await;
        run.expect_nothing_for(Duration::from_secs(3600)).await;

        run.set(device_tracker::ALEX_PHONE, raw_state("not_home"))
            .await;
        run.advance(Duration::from_secs(10 * 60)).await;
        run.expect_calls([
            call(&light::ALL.turn_off()),
            call(&input_select::HOUSE_MODE.select_option("Away")),
        ]);

        run.finish().await;
    }
    // ANCHOR_END: presence_test
}
