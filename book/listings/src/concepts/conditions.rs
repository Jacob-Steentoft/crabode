//! The listings of "Conditions" (3.2).
#![allow(dead_code, clippy::unused_async)]

// ANCHOR: questions
use crabode::prelude::*;

use crate::generated::entities::{binary_sensor, input_select, light, person, sensor};

fn questions() -> Vec<Condition> {
    vec![
        binary_sensor::FRONT_DOOR.on(),
        sensor::LIVING_ROOM_TEMPERATURE.between(19.0, 23.0),
        sensor::OUTDOOR_TEMPERATURE.below(0.0),
        input_select::HOUSE_MODE.option_is("Night"),
        person::ALEX.home(),
        light::PORCH.is(|porch| porch.brightness_percent().is_some_and(|b| b > 80)),
    ]
}
// ANCHOR_END: questions

// ANCHOR: porch_questions
async fn porch_questions(ha: Ha) -> AutomationResult {
    let on = ha.holds(&light::PORCH.on());
    let off = ha.holds(&light::PORCH.off());
    let not_on = ha.holds(&not(light::PORCH.on()));
    let unavailable = ha.holds(&light::PORCH.unavailable());
    tracing::info!(on, off, not_on, unavailable, "the porch light");
    Ok(())
}
// ANCHOR_END: porch_questions

// ANCHOR: combine
use crate::generated::entities::cover;

async fn garage_watch(ha: Ha) -> AutomationResult {
    let nobody_home = all([person::ALEX, person::SAM].map(|person| person.is(|p| !p.is_home())));
    let left_open = cover::GARAGE_DOOR.open().and(nobody_home);
    loop {
        ha.wait_until(left_open.clone())
            .for_at_least(Duration::from_secs(600))
            .await;
        tracing::warn!("the garage is open and nobody is home");
        ha.wait_until(cover::GARAGE_DOOR.closed()).await;
    }
}
// ANCHOR_END: combine

// ANCHOR: lists
fn every_light_is_off() -> Condition {
    all([light::BEDROOM, light::KITCHEN, light::PORCH].map(Light::off))
}

fn any_door_is_open() -> Condition {
    any([binary_sensor::FRONT_DOOR, binary_sensor::BACK_DOOR].map(BinarySensor::on))
}
// ANCHOR_END: lists

// ANCHOR: closure
use crabode::condition::when;

fn warmer_inside() -> Condition {
    when(
        (sensor::LIVING_ROOM_TEMPERATURE, sensor::OUTDOOR_TEMPERATURE),
        |(inside, outside)| inside.is_and(|i| outside.is_and(|o| i.value() > o.value())),
    )
}
// ANCHOR_END: closure

// ANCHOR: comparison
async fn compare(ha: Ha) -> AutomationResult {
    tracing::info!(
        warmer = ha.holds(&warmer_inside()),
        "inside against outside"
    );
    Ok(())
}
// ANCHOR_END: comparison

#[cfg(test)]
mod tests {
    use crabode::testkit::{Level, Scenario, on, raw_state, reading, unavailable};

    use super::*;

    // ANCHOR: porch_questions_test
    #[tokio::test(start_paused = true)]
    async fn a_light_that_is_gone_is_neither_on_nor_off() {
        let run = Scenario::new()
            .state(light::PORCH, unavailable())
            .automation("porch_questions", porch_questions)
            .start()
            .await;
        run.expect_log(
            Level::INFO,
            ["on=false", "off=false", "not_on=true", "unavailable=true"],
        );
        run.finish().await;
    }
    // ANCHOR_END: porch_questions_test

    #[tokio::test(start_paused = true)]
    async fn a_light_that_is_on_is_on() {
        let run = Scenario::new()
            .state(light::PORCH, on())
            .automation("porch_questions", porch_questions)
            .start()
            .await;
        run.expect_log(
            Level::INFO,
            ["on=true", "off=false", "not_on=false", "unavailable=false"],
        );
        run.finish().await;
    }

    // ANCHOR: garage_watch_test
    #[tokio::test(start_paused = true)]
    async fn the_garage_is_reported_after_ten_minutes() {
        let run = Scenario::new()
            .state(cover::GARAGE_DOOR, raw_state("open"))
            .state(person::ALEX, raw_state("not_home"))
            .state(person::SAM, raw_state("home"))
            .automation("garage_watch", garage_watch)
            .start()
            .await;
        run.expect_nothing_for(Duration::from_secs(3600)).await;
        assert_eq!(run.log_count(Level::WARN, "nobody is home"), 0);

        run.set(person::SAM, raw_state("not_home")).await;
        run.advance(Duration::from_secs(599)).await;
        assert_eq!(run.log_count(Level::WARN, "nobody is home"), 0);
        run.advance(Duration::from_secs(2)).await;
        run.expect_warning("the garage is open and nobody is home");
        run.finish().await;
    }
    // ANCHOR_END: garage_watch_test

    #[tokio::test(start_paused = true)]
    async fn a_person_who_is_unavailable_is_not_away() {
        let run = Scenario::new()
            .state(cover::GARAGE_DOOR, raw_state("open"))
            .state(person::ALEX, raw_state("not_home"))
            .state(person::SAM, unavailable())
            .automation("garage_watch", garage_watch)
            .start()
            .await;
        run.expect_nothing_for(Duration::from_secs(3600)).await;
        assert_eq!(run.log_count(Level::WARN, "nobody is home"), 0);
        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_person_in_a_zone_is_not_home() {
        let run = Scenario::new()
            .state(cover::GARAGE_DOOR, raw_state("open"))
            .state(person::ALEX, raw_state("work"))
            .state(person::SAM, raw_state("not_home"))
            .automation("garage_watch", garage_watch)
            .start()
            .await;
        run.advance(Duration::from_secs(601)).await;
        run.expect_warning("the garage is open and nobody is home");
        run.finish().await;
    }

    #[test]
    fn the_questions_name_the_entities_they_read() {
        let asked: Vec<String> = questions().iter().map(ToString::to_string).collect();
        assert_eq!(asked[0], "on(binary_sensor.front_door)");
        assert_eq!(every_light_is_off().entities().len(), 3);
        assert_eq!(any_door_is_open().entities().len(), 2);
    }

    // ANCHOR: comparison_test
    #[tokio::test(start_paused = true)]
    async fn a_reading_that_is_missing_makes_the_comparison_false() {
        let run = Scenario::new()
            .state(sensor::LIVING_ROOM_TEMPERATURE, reading(21.0))
            .state(sensor::OUTDOOR_TEMPERATURE, reading(4.5))
            .automation("compare", compare)
            .start()
            .await;
        run.expect_log(Level::INFO, "warmer=true");
        run.finish().await;

        let run = Scenario::new()
            .state(sensor::LIVING_ROOM_TEMPERATURE, reading(21.0))
            .state(sensor::OUTDOOR_TEMPERATURE, unavailable())
            .automation("compare", compare)
            .start()
            .await;
        run.expect_log(Level::INFO, "warmer=false");
        run.finish().await;
    }
    // ANCHOR_END: comparison_test
}
