//! The listings of "Testing" (chapter 4).

#![cfg(test)]

use crabode::prelude::*;
use crabode::testkit::{
    Level, Scenario, call, off, on, raw_state, reading, thermostat, unavailable,
};

use crate::generated::entities::{
    binary_sensor, climate, input_boolean, input_select, light, person, sensor,
};
use crate::generated::prelude::*;
use crate::generated::services::notify::MobileAppAlexPhone;
use crate::generated::services::script::Goodnight;

const HALL_MOTION: BinarySensor = binary_sensor::HALL_MOTION;
const BACK_DOOR: BinarySensor = binary_sensor::BACK_DOOR;
const HALL: Light = light::HALL;
const KITCHEN: Light = light::KITCHEN;
const BEDROOM: Light = light::BEDROOM;

const fn minutes(count: u64) -> Duration {
    Duration::from_secs(60 * count)
}

// ANCHOR: hall_light
async fn hall_light(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(HALL_MOTION.on()).await;
        ha.call(&HALL.turn_on().brightness_pct(60)).await?;
        ha.wait_until(HALL_MOTION.off())
            .for_at_least(minutes(2))
            .await;
        ha.call(&HALL.turn_off()).await?;
    }
}
// ANCHOR_END: hall_light

// ANCHOR: first_test
#[tokio::test(start_paused = true)]
async fn the_hall_light_follows_the_motion() {
    // Given: the home, and the program.
    let run = Scenario::new()
        .state(HALL_MOTION, off())
        .state(HALL, off())
        .automation("hall_light", hall_light)
        .start()
        .await;

    // When: motion. `set` changes an entity and lets everything react.
    run.set(HALL_MOTION, on()).await;

    // Then: exactly this call.
    run.expect_call(&HALL.turn_on().brightness_pct(60));

    // When: the motion stops. Time passes only when the test says so.
    run.set(HALL_MOTION, off()).await;
    run.expect_nothing_for(Duration::from_secs(119)).await;
    run.advance(Duration::from_secs(2)).await;

    // Then: the light goes off, and `finish` finds nothing else.
    run.expect_call(&HALL.turn_off());
    run.finish().await;
}
// ANCHOR_END: first_test

// ANCHOR: obey
#[tokio::test(start_paused = true)]
async fn the_lamp_does_what_it_is_told() {
    let run = Scenario::new()
        .state(HALL_MOTION, off())
        .state(HALL, off())
        .devices_obey()
        .automation("hall_light", hall_light)
        .start()
        .await;

    run.set(HALL_MOTION, on()).await;
    run.expect_call(&HALL.turn_on().brightness_pct(60));
    assert_eq!(run.state(HALL), "on");

    run.stop_obeying(HALL);
    run.set(HALL_MOTION, off()).await;
    run.advance(minutes(3)).await;
    run.expect_call(&HALL.turn_off());
    assert_eq!(run.state(HALL), "on");
    run.finish().await;
}
// ANCHOR_END: obey

// ANCHOR: bedtime
async fn bedtime(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(BEDROOM.on()).for_at_least(minutes(20)).await;
        ha.call(&Goodnight::new()).await?;
        ha.wait_until(BEDROOM.off()).await;
    }
}
// ANCHOR_END: bedtime

// ANCHOR: home_rule
#[tokio::test(start_paused = true)]
async fn the_goodnight_script_turns_the_lights_downstairs_off() {
    use crabode::serde_json::json;
    use crabode::testing::CallReply;

    let run = Scenario::new()
        .state(BEDROOM, off())
        .state(KITCHEN, on())
        .state(HALL, on())
        .state(input_select::HOUSE_MODE, raw_state("Home"))
        .devices_obey()
        .home_reacts(|call, home| {
            if call.is("script", "goodnight") {
                home.set_state(KITCHEN, "off", json!({}));
                home.set_state(HALL, "off", json!({}));
                home.set_state(input_select::HOUSE_MODE, "Night", json!({}));
            }
            CallReply::Done
        })
        .automation("bedtime", bedtime)
        .start()
        .await;

    run.set(BEDROOM, on()).await;
    run.expect_nothing_for(minutes(19)).await;
    run.advance(minutes(2)).await;

    run.expect_call(&Goodnight::new());
    assert_eq!(run.state(KITCHEN), "off");
    assert_eq!(run.state(input_select::HOUSE_MODE), "Night");
    run.finish().await;
}
// ANCHOR_END: home_rule

// ANCHOR: options
#[tokio::test(start_paused = true)]
async fn a_scenario_says_what_the_test_needs() {
    use crabode::jiff::civil::date;

    let run = Scenario::new()
        // Where and when the home is.
        .starting_at(date(2026, 3, 28).at(18, 0, 0, 0), "Europe/Berlin")
        // What it shows: one state each, or the same state for several.
        .state(sensor::OUTDOOR_TEMPERATURE, reading(4.5).unit("°C"))
        .state(
            climate::LIVING_ROOM,
            thermostat("heat").current(20.6).target(21.0),
        )
        .states([HALL, KITCHEN], off())
        // The services it has, and no others: a misspelt one fails the test.
        .only_services([("light", "turn_on"), ("light", "turn_off")])
        // What an automation kept in an earlier run.
        .remembers("back_door_open", "told", &false)
        .start()
        .await;

    assert_eq!(run.state(sensor::OUTDOOR_TEMPERATURE), "4.5");
    run.finish().await;
}
// ANCHOR_END: options

// ANCHOR: back_door_open
async fn back_door_open(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until(BACK_DOOR.on()).for_at_least(minutes(5)).await;
        if !ha.store().get::<bool>("told")?.unwrap_or(false) {
            tracing::warn!(minutes = 5, "the back door is still open");
            ha.call(&MobileAppAlexPhone::new("The back door is open."))
                .await?;
            ha.fire_event("back_door_reminder", ()).await?;
            ha.store().set("told", &true).await?;
        }
        ha.wait_until(BACK_DOOR.off()).await;
        ha.store().set("told", &false).await?;
    }
}
// ANCHOR_END: back_door_open

// ANCHOR: expectations
#[tokio::test(start_paused = true)]
async fn the_back_door_is_reported_once() {
    let run = Scenario::new()
        .state(BACK_DOOR, off())
        .automation("back_door_open", back_door_open)
        .start()
        .await;

    run.set(BACK_DOOR, on()).await;
    run.advance(minutes(5)).await;

    // A call: exactly the calls that are not checked yet.
    run.expect_call(&MobileAppAlexPhone::new("The back door is open."));
    // An event the program fired.
    run.expect_fired_event("back_door_reminder", crabode::serde_json::json!({}));
    // A log line: its level, and words that must all be in it.
    let line = run.expect_log(Level::WARN, ["back door", "minutes=5"]);
    assert_eq!(line.field("minutes"), Some("5"));

    // Nothing more, however long the door stays open.
    run.expect_nothing_for(minutes(60)).await;
    run.finish().await;
}
// ANCHOR_END: expectations

// ANCHOR: dry_run
#[tokio::test(start_paused = true)]
async fn a_dry_run_only_logs() {
    let run = Scenario::new()
        .state(BACK_DOOR, off())
        .dry_run()
        .automation("back_door_open", back_door_open)
        .start()
        .await;

    run.set(BACK_DOOR, on()).await;
    run.advance(minutes(5)).await;

    run.expect_only_dry_calls([call(&MobileAppAlexPhone::new("The back door is open."))]);
    run.expect_log(Level::WARN, "back door");
    run.expect_no_fired_events();
    run.finish().await;
}
// ANCHOR_END: dry_run

// ANCHOR: restarts
#[tokio::test(start_paused = true)]
async fn a_restart_does_not_tell_twice() {
    let run = Scenario::new()
        .state(BACK_DOOR, on())
        .automation("back_door_open", back_door_open)
        .start()
        .await;
    run.advance(minutes(5)).await;
    run.expect_call(&MobileAppAlexPhone::new("The back door is open."));
    run.expect_fired_event("back_door_reminder", crabode::serde_json::json!({}));
    run.expect_log(Level::WARN, "back door");

    // The connection to Home Assistant breaks and comes back.
    run.lose_connection().await;
    // Home Assistant restarts: its entities are unavailable until they load again.
    run.restart_home_assistant([BACK_DOOR]).await;
    run.home_assistant_running().await;
    run.integration_loaded(BACK_DOOR).await;
    // The program itself stops and starts again, with the same store.
    run.restart_program().await;

    run.expect_nothing_for(minutes(30)).await;
    assert_eq!(run.remembered::<bool>("back_door_open", "told"), Some(true));
    run.finish().await;
}
// ANCHOR_END: restarts

// ANCHOR: triggers
async fn doorbell(ha: Ha) -> AutomationResult {
    use crabode::trigger::WebhookTrigger;

    let mut rings = ha.triggers(WebhookTrigger::new("doorbell")).await?;
    loop {
        rings.next().await?;
        ha.call(&HALL.turn_on()).await?;
    }
}

async fn morning(ha: Ha) -> AutomationResult {
    use crabode::jiff::civil::time;
    use crabode::trigger::TimeTrigger;

    let mut mornings = ha.triggers(TimeTrigger::at(time(6, 30, 0, 0))).await?;
    loop {
        mornings.next().await?;
        ha.call(&KITCHEN.turn_on()).await?;
    }
}

#[tokio::test(start_paused = true)]
async fn triggers_fire_from_the_test_and_from_the_clock() {
    use crabode::jiff::civil::date;
    use crabode::serde_json::json;

    let run = Scenario::new()
        .starting_at(date(2026, 3, 27).at(22, 0, 0, 0), "Europe/Berlin")
        .automation("doorbell", doorbell)
        .automation("morning", morning)
        .waiting_for_triggers(2)
        .start()
        .await;

    // A request from outside.
    run.webhook("doorbell", json!({})).await;
    run.expect_call(&HALL.turn_on());

    // The fake fires the time trigger by itself when the clock gets there.
    run.advance(minutes(8 * 60 + 30)).await;
    run.expect_call(&KITCHEN.turn_on());
    run.finish().await;
}
// ANCHOR_END: triggers

// ANCHOR: other_triggers
async fn hall_button(ha: Ha) -> AutomationResult {
    use crabode::serde_json::json;

    let mut pressed = ha
        .triggers(
            json!({"trigger": "device", "device_id": "dev_hall_button", "type": "short_press"}),
        )
        .await?;
    loop {
        pressed.next().await?;
        ha.call(&HALL.toggle()).await?;
    }
}

#[tokio::test(start_paused = true)]
async fn a_trigger_the_fake_does_not_know_is_fired_by_hand() {
    use crabode::serde_json::json;

    let run = Scenario::new()
        .state(HALL, off())
        .automation("hall_button", hall_button)
        .waiting_for_triggers(1)
        .start()
        .await;

    let subscribed =
        json!({"trigger": "device", "device_id": "dev_hall_button", "type": "short_press"});
    run.fire_trigger(
        subscribed,
        json!({"platform": "device", "description": "short press"}),
    )
    .await;
    run.expect_call(&HALL.toggle());
    run.finish().await;
}
// ANCHOR_END: other_triggers

// ANCHOR: refused
async fn porch_notice(ha: Ha) -> AutomationResult {
    ha.wait_until(BACK_DOOR.on()).await;
    if let Err(error) = ha.call(&HALL.turn_on()).await {
        tracing::warn!(%error, "the hall light did not turn on");
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn a_lamp_that_is_unplugged_is_reported() {
    let run = Scenario::new()
        .state(BACK_DOOR, off())
        .state(HALL, off())
        .devices_obey()
        .automation("porch_notice", porch_notice)
        .start()
        .await;

    run.refuse_next_service_with(
        "light.turn_on",
        "home_assistant_error",
        "the lamp is unplugged",
    );
    run.set(BACK_DOOR, on()).await;

    // The refused call arrived, so it is expected like any other.
    run.expect_call(&HALL.turn_on());
    run.expect_warning("the lamp is unplugged");
    assert_eq!(run.state(HALL), "off");
    run.finish().await;
}
// ANCHOR_END: refused

// ANCHOR: lenient
#[tokio::test(start_paused = true)]
async fn a_test_about_something_else() {
    let run = Scenario::new()
        .state(HALL_MOTION, off())
        .state(HALL, off())
        .lenient()
        .automation("hall_light", hall_light)
        .start()
        .await;

    run.set(HALL_MOTION, on()).await;
    // No `expect_call`: the call goes unmentioned, and `finish` does not mind.
    assert_eq!(run.state(HALL_MOTION), "on");
    run.finish().await;
}
// ANCHOR_END: lenient

// ANCHOR: table
fn hall() -> Scenario {
    Scenario::new()
        .state(HALL_MOTION, off())
        .state(HALL, off())
        .automation("hall_light", hall_light)
}

#[tokio::test(start_paused = true)]
async fn a_pause_shorter_than_two_minutes_keeps_the_light_on() {
    for pause in [10, 60, 119] {
        let run = hall().start().await;
        run.set(HALL_MOTION, on()).await;
        run.expect_call(&HALL.turn_on().brightness_pct(60));

        run.set(HALL_MOTION, off()).await;
        run.advance(Duration::from_secs(pause)).await;
        run.set(HALL_MOTION, on()).await;
        run.expect_nothing_for(minutes(10)).await;
        run.finish().await;
    }
}
// ANCHOR_END: table

// ANCHOR: timeline
#[tokio::test(start_paused = true)]
async fn the_timeline_says_what_happened() {
    let run = hall().start().await;
    run.set(HALL_MOTION, on()).await;
    run.expect_call(&HALL.turn_on().brightness_pct(60));

    let text = run.timeline_text();
    assert!(text.contains("set binary_sensor.hall_motion = on"));
    assert!(text.contains("light.turn_on"));
    run.finish().await;
}
// ANCHOR_END: timeline

// ANCHOR: values
#[tokio::test(start_paused = true)]
async fn guest_mode_and_the_hall_are_typed() {
    let run = Scenario::new()
        .state(input_boolean::GUEST_MODE, off())
        .state(HALL, on().brightness_pct(60))
        .state(sensor::OUTDOOR_TEMPERATURE, reading(4.5).unit("°C"))
        .state(person::ALEX, raw_state("home"))
        .start()
        .await;

    run.set(input_boolean::GUEST_MODE, on()).await;
    run.set(sensor::OUTDOOR_TEMPERATURE, reading(-2.0)).await;
    run.set(person::ALEX, raw_state("not_home")).await;
    run.set(HALL, unavailable()).await;

    assert_eq!(run.state(sensor::OUTDOOR_TEMPERATURE), "-2");
    assert_eq!(run.state(person::ALEX), "not_home");
    assert_eq!(run.state(HALL), "unavailable");
    run.finish().await;
}
// ANCHOR_END: values

// ANCHOR: house_mode_lights
async fn house_mode_lights(ha: Ha) -> AutomationResult {
    let mode = input_select::HOUSE_MODE;
    loop {
        ha.wait_until_next(mode.option_is("Away").or(mode.option_is("Night")))
            .await;
        let Some(chosen) = ha.get(mode).into_value().map(|s| s.option().to_owned()) else {
            continue;
        };
        if chosen == "Away" {
            ha.call(&[KITCHEN, HALL, BEDROOM].turn_off()).await?;
        } else {
            ha.call(&[KITCHEN, HALL].turn_off()).await?;
            ha.call(&BEDROOM.turn_on().brightness_pct(10)).await?;
        }
    }
}

#[tokio::test(start_paused = true)]
async fn the_house_mode_drives_the_lights() {
    let mode = input_select::HOUSE_MODE;
    let run = Scenario::new()
        .states([KITCHEN, HALL, BEDROOM], on())
        .state(mode, raw_state("Home"))
        .devices_obey()
        .automation("house_mode_lights", house_mode_lights)
        .start()
        .await;
    run.expect_no_calls();

    run.set(mode, raw_state("Night")).await;
    run.expect_calls([
        call(&[KITCHEN, HALL].turn_off()),
        call(&BEDROOM.turn_on().brightness_pct(10)),
    ]);
    assert_eq!(run.state(KITCHEN), "off");
    assert_eq!(run.state(BEDROOM), "on");

    run.set(mode, raw_state("Home")).await;
    run.expect_nothing_for(minutes(60)).await;

    run.set(mode, raw_state("Away")).await;
    run.expect_call(&[KITCHEN, HALL, BEDROOM].turn_off());
    assert_eq!(run.state(BEDROOM), "off");
    run.finish().await;
}
// ANCHOR_END: house_mode_lights
