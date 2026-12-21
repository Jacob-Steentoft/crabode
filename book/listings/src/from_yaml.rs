//! The listings of "Coming from YAML" (chapter 8).

#![allow(dead_code)]

// ANCHOR: names
use crabode::condition::when;
use crabode::jiff::civil::{Weekday, time};
use crabode::prelude::*;
use crabode::serde_json::json;
use crabode::state::OnOffState;
use crabode::trigger::{EventTrigger, StateTrigger, Trigger, WebhookTrigger};

use crate::generated::entities::{
    binary_sensor, cover, event, input_boolean, input_select, light, person, script, sensor, sun,
    zone,
};
use crate::generated::prelude::*;

const FRONT_DOOR: BinarySensor = binary_sensor::FRONT_DOOR;
const PORCH_MOTION: BinarySensor = binary_sensor::PORCH_MOTION;
const PORCH: Light = light::PORCH;
const LIVING_ROOM_TEMPERATURE: Sensor<f64> = sensor::LIVING_ROOM_TEMPERATURE;
// ANCHOR_END: names

// ANCHOR: triggers
async fn triggers(ha: Ha) -> AutomationResult {
    ha.wait_until_next(FRONT_DOOR.on()).await;
    ha.wait_until_next(FRONT_DOOR.on())
        .for_at_least(Duration::from_secs(300))
        .await;
    ha.wait_until_next(LIVING_ROOM_TEMPERATURE.above(28.0))
        .await;
    ha.wait_for_time(time(7, 0, 0, 0)).await;
    ha.wait_for_sunset()
        .offset_before(Duration::from_secs(1800))
        .await;
    ha.wait_for_sunrise()
        .offset_after(Duration::from_secs(1200))
        .await;
    ha.wait_until_next(person::ALEX.home()).await;

    let mut fired = ha.triggers(EventTrigger::of("doorbell_pressed")).await?;
    fired.next().await?;

    let mut fired = ha.triggers(WebhookTrigger::new("garden-gate")).await?;
    fired.next().await?;

    let mut fired = ha.triggers(StateTrigger::of(FRONT_DOOR).to("on")).await?;
    fired.next().await?;

    let device = json!({"trigger": "device", "domain": "mqtt", "device_id": "abc123"});
    let mut fired = ha.triggers(Trigger::json(device)).await?;
    fired.next().await?;

    let mut presses = ha.watch([event::HALL_BUTTON.id()]);
    presses.next().await;
    Ok(())
}
// ANCHOR_END: triggers

// ANCHOR: conditions
fn conditions(ha: &Ha) {
    let _ = PORCH.on();
    let _ = PORCH.off();
    let _ = input_select::HOUSE_MODE.option_is("Away");
    let _ = FRONT_DOOR.state_is("on");
    let _ = LIVING_ROOM_TEMPERATURE.above(20.0);
    let _ = LIVING_ROOM_TEMPERATURE.below(30.0);
    let _ = LIVING_ROOM_TEMPERATURE.between(20.0, 30.0);
    let _ = sun::SUN.below_horizon();
    let _ = person::ALEX.home();
    let _ = person::ALEX.in_zone(zone::HOME);
    let _ = all([PORCH.on(), FRONT_DOOR.off()]);
    let _ = PORCH.on().and(FRONT_DOOR.off());
    let _ = PORCH.on().or(FRONT_DOOR.on());
    let _ = any([PORCH.on(), FRONT_DOOR.on()]);
    let _ = not(PORCH.on());

    if ha.holds(&input_boolean::GUEST_MODE.off()) {
        let in_the_evening = ha.now().time() >= time(18, 0, 0, 0);
        let on_a_weekday = !matches!(ha.now().weekday(), Weekday::Saturday | Weekday::Sunday);
        tracing::info!(in_the_evening, on_a_weekday, "conditions of one run");
    }
}
// ANCHOR_END: conditions

// ANCHOR: template_condition
fn warmer_inside_than_out() -> Condition {
    when(
        (LIVING_ROOM_TEMPERATURE, sensor::OUTDOOR_TEMPERATURE),
        |(inside, outside)| match (inside.value(), outside.value()) {
            (Some(inside), Some(outside)) => inside.value() > outside.value(),
            _ => false,
        },
    )
}
// ANCHOR_END: template_condition

// ANCHOR: actions
async fn actions(ha: Ha) -> AutomationResult {
    ha.call(&PORCH.turn_on().brightness_pct(50)).await?;
    ha.call(&ServiceCall::new("notify", "mobile_app_alex_phone").field("message", "Hello"))
        .await?;
    ha.call(&script::GOODNIGHT.turn_on()).await?;

    ha.sleep(Duration::from_secs(300)).await;

    ha.wait_until(FRONT_DOOR.off()).await;
    tokio::select! {
        () = ha.wait_until(FRONT_DOOR.off()) => {}
        () = ha.sleep(Duration::from_secs(60)) => {}
    }

    if ha.holds(&cover::GARAGE_DOOR.open()) {
        ha.call(&cover::GARAGE_DOOR.close_cover()).await?;
    } else if ha.holds(&PORCH.on()) {
        ha.call(&PORCH.turn_off()).await?;
    }

    for _ in 0..3 {
        ha.call(&PORCH.toggle()).await?;
        ha.sleep(Duration::from_secs(1)).await;
    }
    while ha.holds(&FRONT_DOOR.on()) {
        ha.sleep(Duration::from_secs(60)).await;
    }

    let brightness = 40;
    ha.call(&light::HALL.turn_on().brightness_pct(brightness))
        .await?;

    ha.fire_event("porch_done", json!({"by": "crabode"}))
        .await?;
    let rendered = ha
        .render_template("{{ states('sensor.outdoor_temperature') }}")
        .await?;
    tracing::info!(%rendered, "a template, rendered by Home Assistant");
    Ok(())
}
// ANCHOR_END: actions

// ANCHOR: mode_single
async fn mode_single(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(PORCH_MOTION.on()).await;
        ha.call(&PORCH.turn_on()).await?;
        ha.sleep(Duration::from_secs(60)).await;
        ha.call(&PORCH.turn_off()).await?;
    }
}
// ANCHOR_END: mode_single

// ANCHOR: mode_restart
async fn mode_restart(ha: Ha) -> AutomationResult {
    ha.wait_until_next(PORCH_MOTION.on()).await;
    loop {
        tokio::select! {
            done = porch_run(&ha) => {
                done?;
                ha.wait_until_next(PORCH_MOTION.on()).await;
            }
            () = ha.wait_until_next(PORCH_MOTION.on()) => {}
        }
    }
}

async fn porch_run(ha: &Ha) -> AutomationResult {
    ha.call(&PORCH.turn_on()).await?;
    ha.sleep(Duration::from_secs(60)).await;
    ha.call(&PORCH.turn_off()).await?;
    Ok(())
}
// ANCHOR_END: mode_restart

// ANCHOR: mode_queued
async fn mode_queued(ha: Ha) -> AutomationResult {
    let mut motion = ha.watch([PORCH_MOTION.id()]);
    while let Some(next) = motion.next().await {
        if next.is_ok_and(|change| change.state_changed())
            && motion.get(PORCH_MOTION).is_and(OnOffState::is_on)
        {
            porch_run(&ha).await?;
        }
    }
    Ok(())
}
// ANCHOR_END: mode_queued

// ANCHOR: mode_parallel
async fn mode_parallel(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(PORCH_MOTION.on()).await;
        ha.spawn({
            let ha = ha.clone();
            async move {
                if let Err(error) = porch_run(&ha).await {
                    tracing::error!(%error, "a run of the porch light failed");
                }
            }
        })
        .detach();
    }
}
// ANCHOR_END: mode_parallel

// ANCHOR: porch_light
async fn porch_light(ha: Ha) -> AutomationResult {
    ha.wait_until_next(PORCH_MOTION.on()).await;
    loop {
        tokio::select! {
            done = lit_while_there_is_motion(&ha) => {
                done?;
                ha.wait_until_next(PORCH_MOTION.on()).await;
            }
            () = ha.wait_until_next(PORCH_MOTION.on()) => {}
        }
    }
}

async fn lit_while_there_is_motion(ha: &Ha) -> AutomationResult {
    ha.call(&PORCH.turn_on()).await?;
    ha.wait_until(PORCH_MOTION.off())
        .for_at_least(Duration::from_secs(120))
        .await;
    ha.call(&PORCH.turn_off()).await?;
    Ok(())
}
// ANCHOR_END: porch_light

// ANCHOR: hot_living_room
fn notify(message: &str) -> ServiceCall {
    ServiceCall::new("notify", "mobile_app_alex_phone").field("message", message)
}

async fn hot_living_room(ha: Ha) -> AutomationResult {
    loop {
        ha.wait_until_next(LIVING_ROOM_TEMPERATURE.above(28.0))
            .for_at_least(Duration::from_secs(600))
            .await;

        let now = ha.now().time();
        if now >= time(8, 0, 0, 0) && now < time(22, 0, 0, 0) {
            ha.call(&notify("The living room is hot")).await?;
        }
    }
}
// ANCHOR_END: hot_living_room

// ANCHOR: goodnight
const WEEKDAYS: [Weekday; 5] = [
    Weekday::Monday,
    Weekday::Tuesday,
    Weekday::Wednesday,
    Weekday::Thursday,
    Weekday::Friday,
];

async fn goodnight(ha: Ha) -> AutomationResult {
    loop {
        let moment = ha.wait_for_time(time(22, 30, 0, 0)).await;
        if !WEEKDAYS.contains(&moment.weekday()) || ha.holds(&input_boolean::GUEST_MODE.on()) {
            continue;
        }

        ha.call(&light::ALL.turn_off()).await?;
        if ha.holds(&cover::GARAGE_DOOR.open()) {
            ha.call(&cover::GARAGE_DOOR.close_cover()).await?;
        }
        ha.call(&script::GOODNIGHT.turn_on()).await?;
    }
}
// ANCHOR_END: goodnight

#[cfg(test)]
mod tests {
    use crabode::features::CoverFeatures;
    use crabode::jiff::civil::date;
    use crabode::testkit::{Scenario, call, off, on, raw_state, reading};

    use super::*;

    const SHORT: Duration = Duration::from_secs(60);

    fn motion(automation: &'static str) -> Scenario {
        let scenario = Scenario::new()
            .state(PORCH, off())
            .state(PORCH_MOTION, off())
            .devices_obey();
        match automation {
            "single" => scenario.automation(automation, mode_single),
            "restart" => scenario.automation(automation, mode_restart),
            "queued" => scenario.automation(automation, mode_queued),
            _ => scenario.automation(automation, mode_parallel),
        }
    }

    // ANCHOR: modes_test
    #[tokio::test(start_paused = true)]
    async fn single_ignores_a_trigger_while_it_runs() {
        let run = motion("single").start().await;

        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on());
        run.set(PORCH_MOTION, off()).await;
        run.advance(Duration::from_secs(30)).await;
        run.set(PORCH_MOTION, on()).await;

        run.advance(Duration::from_secs(30)).await;
        run.expect_call(&PORCH.turn_off());
        run.expect_nothing_for(Duration::from_secs(600)).await;

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn restart_starts_the_run_again() {
        let run = motion("restart").start().await;

        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on());
        run.set(PORCH_MOTION, off()).await;
        run.advance(Duration::from_secs(30)).await;
        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on());

        run.advance(Duration::from_secs(59)).await;
        run.expect_no_calls();
        run.advance(Duration::from_secs(1)).await;
        run.expect_call(&PORCH.turn_off());

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn queued_runs_one_after_the_other() {
        let run = motion("queued").start().await;

        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on());
        run.set(PORCH_MOTION, off()).await;
        run.set(PORCH_MOTION, on()).await;

        run.advance(SHORT).await;
        run.expect_calls([call(&PORCH.turn_off()), call(&PORCH.turn_on())]);
        run.advance(SHORT).await;
        run.expect_call(&PORCH.turn_off());

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn parallel_runs_at_the_same_time() {
        let run = motion("parallel").start().await;

        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on());
        run.set(PORCH_MOTION, off()).await;
        run.advance(Duration::from_secs(30)).await;
        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on());

        run.advance(Duration::from_secs(30)).await;
        run.expect_call(&PORCH.turn_off());
        run.advance(Duration::from_secs(30)).await;
        run.expect_call(&PORCH.turn_off());

        run.finish().await;
    }
    // ANCHOR_END: modes_test

    // ANCHOR: porch_light_test
    #[tokio::test(start_paused = true)]
    async fn the_porch_light_restarts_its_two_minutes_at_every_motion() {
        let run = Scenario::new()
            .state(PORCH, off())
            .state(PORCH_MOTION, off())
            .devices_obey()
            .automation("porch_light", porch_light)
            .start()
            .await;

        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on());
        run.set(PORCH_MOTION, off()).await;
        run.advance(Duration::from_secs(90)).await;
        run.set(PORCH_MOTION, on()).await;
        run.expect_call(&PORCH.turn_on());

        run.set(PORCH_MOTION, off()).await;
        run.expect_nothing_for(Duration::from_secs(119)).await;
        run.advance(Duration::from_secs(1)).await;
        run.expect_call(&PORCH.turn_off());

        run.finish().await;
    }
    // ANCHOR_END: porch_light_test

    // ANCHOR: hot_living_room_test
    #[tokio::test(start_paused = true)]
    async fn a_hot_afternoon_is_reported_and_a_hot_night_is_not() {
        let run = Scenario::new()
            .starting_at(date(2026, 7, 1).at(12, 0, 0, 0), "Europe/Berlin")
            .state(LIVING_ROOM_TEMPERATURE, reading(22.0))
            .automation("hot_living_room", hot_living_room)
            .start()
            .await;

        run.set(LIVING_ROOM_TEMPERATURE, reading(29.0)).await;
        run.advance(Duration::from_secs(599)).await;
        run.expect_no_calls();
        run.advance(Duration::from_secs(1)).await;
        run.expect_call(&notify("The living room is hot"));

        run.set(LIVING_ROOM_TEMPERATURE, reading(22.0)).await;
        run.advance(Duration::from_secs(11 * 3600)).await;
        run.set(LIVING_ROOM_TEMPERATURE, reading(29.0)).await;
        run.expect_nothing_for(Duration::from_secs(1200)).await;

        run.finish().await;
    }
    // ANCHOR_END: hot_living_room_test

    fn evening(day: crabode::jiff::civil::Date, guests: bool) -> Scenario {
        Scenario::new()
            .starting_at(day.at(22, 0, 0, 0), "Europe/Berlin")
            .state(input_boolean::GUEST_MODE, if guests { on() } else { off() })
            .state(cover::GARAGE_DOOR, raw_state("open"))
            .supports(
                cover::GARAGE_DOOR,
                CoverFeatures::OPEN | CoverFeatures::CLOSE,
            )
            .states(light::ALL.iter().copied(), on())
            .automation("goodnight", goodnight)
    }

    // ANCHOR: goodnight_test
    #[tokio::test(start_paused = true)]
    async fn goodnight_on_a_weekday_without_guests() {
        // Monday 2026-12-21.
        let run = evening(date(2026, 12, 21), false).start().await;

        run.advance(Duration::from_secs(30 * 60)).await;
        run.expect_calls([
            call(&light::ALL.turn_off()),
            call(&cover::GARAGE_DOOR.close_cover()),
            call(&script::GOODNIGHT.turn_on()),
        ]);

        run.finish().await;
    }

    #[tokio::test(start_paused = true)]
    async fn no_goodnight_with_guests_or_on_a_weekend() {
        let with_guests = evening(date(2026, 12, 21), true).start().await;
        with_guests
            .expect_nothing_for(Duration::from_secs(3600))
            .await;
        with_guests.finish().await;

        // Saturday 2026-12-26.
        let weekend = evening(date(2026, 12, 26), false).start().await;
        weekend.expect_nothing_for(Duration::from_secs(3600)).await;
        weekend.finish().await;
    }
    // ANCHOR_END: goodnight_test
}
