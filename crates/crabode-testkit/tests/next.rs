//! The kit's second round: firing triggers and events, refusing calls, a connection that
//! stays broken, typed states for a media player and a timestamp sensor, many states at
//! once, and warnings in the middle of a test. A fictional home: porch, hall, kitchen, a
//! living room TV.

mod common;

use std::time::Duration;

use crabode_runtime::entity::{Light, MediaPlayer, Sensor};
use crabode_runtime::jiff::civil::date;
use crabode_runtime::runtime::BoxError;
use crabode_runtime::service::ServiceCall;
use crabode_runtime::{Ha, Timestamp};
use crabode_testkit::{
    Level, Media, Scenario, buffering, idle, off, on, paused, playing, standby, timestamp,
    unavailable, unknown,
};
use serde_json::json;

use common::*;

const PORCH: Light = Light::new("light.porch");
const KITCHEN: Light = Light::new("light.kitchen");
const TV: MediaPlayer = MediaPlayer::new("media_player.living_room_tv");
const WASHER_DONE: Sensor<Timestamp> = Sensor::new("sensor.washer_finish");

fn has(message: &str, needle: &str) {
    assert!(
        message.contains(needle),
        "the message should contain `{needle}`:\n{message}"
    );
}

fn turn_on(lamp: Light) -> ServiceCall {
    ServiceCall::new("light", "turn_on").target(lamp)
}

/// Waits for a doorbell trigger and a doorbell event; each lights a lamp.
fn doorbell(
    config: serde_json::Value,
) -> impl Fn(Ha) -> std::pin::Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>> {
    move |ha: Ha| {
        let config = config.clone();
        Box::pin(async move {
            let mut triggers = ha.triggers(config).await?;
            loop {
                let firing = triggers.next().await?;
                tracing::info!(description = firing.description(), "rung");
                ha.call(&turn_on(PORCH)).await?;
            }
        })
    }
}

fn bell_config() -> serde_json::Value {
    json!({"trigger": "device", "entity_id": "binary_sensor.porch_door", "type": "rang"})
}

// ---- 1. triggers and events ----

#[test]
fn a_trigger_is_delivered_and_settled() {
    passes(async {
        let run = Scenario::new()
            .automation("bell", doorbell(bell_config()))
            .waiting_for_triggers(1)
            .start()
            .await;
        run.fire_trigger(
            bell_config(),
            json!({"platform": "device", "description": "rang"}),
        )
        .await;
        run.expect_call(&turn_on(PORCH));
        let line = run.expect_log(Level::INFO, "rung");
        assert_eq!(line.field("description"), Some("rang"));
        assert!(run.timeline_text().contains("fire trigger"));
        run.finish().await;
    });
}

#[test]
fn a_trigger_for_all_subscribers_reaches_the_automation() {
    passes(async {
        let run = Scenario::new()
            .automation("bell", doorbell(bell_config()))
            .waiting_for_triggers(1)
            .start()
            .await;
        run.fire_trigger_at_all(json!({"platform": "device"})).await;
        run.expect_call(&turn_on(PORCH));
        run.finish().await;
    });
}

#[test]
fn a_trigger_that_reaches_nobody_lists_what_is_subscribed() {
    let message = failure_of(async {
        let run = Scenario::new()
            .automation("bell", doorbell(bell_config()))
            .waiting_for_triggers(1)
            .start()
            .await;
        run.fire_trigger(json!({"trigger": "state"}), json!({"platform": "state"}))
            .await;
        run.finish().await;
    });
    has(&message, "the trigger reached nobody");
    has(
        &message,
        "expected: an automation subscribed to the trigger {\"trigger\":\"state\"}",
    );
    has(&message, "happened: only these triggers are subscribed:");
    has(&message, "\"type\":\"rang\"");
    has(&message, "fire trigger");
}

#[test]
fn a_trigger_with_no_subscriptions_at_all_says_so() {
    let message = failure_of(async {
        let run = Scenario::new().start().await;
        run.fire_trigger_at_all(json!({})).await;
        run.finish().await;
    });
    has(&message, "the trigger reached nobody");
    has(&message, "no automation is subscribed to any trigger");
}

/// An automation that subscribes to one event type.
async fn event_listener(ha: Ha) -> Result<(), BoxError> {
    let mut events = ha
        .client()
        .subscribe("subscribe_events", json!({"event_type": "porch_doorbell"}))
        .await?;
    loop {
        let event = events.next().await.transpose()?;
        let times = event.as_ref().and_then(|e| e["data"]["times"].as_u64());
        tracing::info!(?times, "doorbell event");
        ha.call(&turn_on(PORCH)).await?;
    }
}

#[test]
fn an_event_is_delivered_and_settled() {
    passes(async {
        let run = Scenario::new()
            .automation("bell", event_listener)
            .start()
            .await;
        run.fire_event("porch_doorbell", json!({"times": 2})).await;
        run.expect_call(&turn_on(PORCH));
        run.expect_log(Level::INFO, "times=Some(2)");
        // Another event type is not the automation's business.
        run.fire_event("garden_gate", json!({})).await;
        run.expect_no_calls();
        run.finish().await;
    });
}

// ---- 2. refused calls ----

/// Motion: the porch lamp goes on; a refusal is logged with its code and message.
async fn porch(ha: Ha) -> Result<(), BoxError> {
    loop {
        ha.wait_until_next(MOTION.on()).await;
        if let Err(error) = ha.call(&turn_on(PORCH)).await {
            tracing::warn!(%error, "the porch lamp did not turn on");
        }
        ha.wait_until_next(MOTION.off()).await;
    }
}

fn porch_scenario() -> Scenario {
    Scenario::new()
        .state(MOTION, off())
        .state(PORCH, off())
        .devices_obey()
        .automation("porch", porch)
}

#[test]
fn the_next_call_is_refused_once() {
    passes(async {
        let run = porch_scenario().start().await;
        run.refuse_next_call();
        run.set(MOTION, on()).await;
        // The refused call arrived and must be expected; the lamp did not change.
        run.expect_call(&turn_on(PORCH));
        assert_eq!(run.state(PORCH), "off");
        let warning = run.expect_warning("did not turn on");
        assert!(
            warning.text().contains("home_assistant_error"),
            "{}",
            warning.text()
        );
        assert!(run.timeline_text().contains("refused  light.turn_on"));
        // The next one goes through.
        run.set(MOTION, off()).await;
        run.set(MOTION, on()).await;
        run.expect_call(&turn_on(PORCH));
        assert_eq!(run.state(PORCH), "on");
        run.finish().await;
    });
}

#[test]
fn a_refusal_can_carry_its_own_code_and_message() {
    passes(async {
        let run = porch_scenario().start().await;
        run.refuse_next_call_with("service_validation_error", "the lamp is unplugged");
        run.set(MOTION, on()).await;
        run.expect_call(&turn_on(PORCH));
        let text = run.expect_warning("did not turn on").text();
        has(&text, "service_validation_error");
        has(&text, "the lamp is unplugged");
        run.finish().await;
    });
}

#[test]
fn a_named_service_is_refused_and_the_others_are_not() {
    passes(async {
        let run = Scenario::new()
            .state(PORCH, off())
            .state(KITCHEN, off())
            .state(MOTION, off())
            .devices_obey()
            .automation("lamps", |ha: Ha| async move {
                ha.wait_until(MOTION.on()).await;
                let results = [
                    ha.call(&ServiceCall::new("switch", "turn_on").target(PLUG))
                        .await
                        .is_ok(),
                    ha.call(&turn_on(PORCH)).await.is_ok(),
                    ha.call(&turn_on(KITCHEN)).await.is_ok(),
                ];
                tracing::info!(?results, "results");
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        run.refuse_next_service("light.turn_on");
        run.set(MOTION, on()).await;
        run.expect_log(Level::INFO, "results=[true, false, true]");
        run.expect_calls([
            ServiceCall::new("switch", "turn_on").target(PLUG),
            turn_on(PORCH),
            turn_on(KITCHEN),
        ]);
        assert_eq!(run.state(PORCH), "off");
        assert_eq!(run.state(KITCHEN), "on");
        run.finish().await;
    });
}

#[test]
fn a_refused_call_still_has_to_be_expected() {
    let message = failure_of(async {
        let run = porch_scenario().start().await;
        run.refuse_next_call();
        run.set(MOTION, on()).await;
        run.expect_warning("did not turn on");
        run.finish().await;
    });
    has(
        &message,
        "1 service call(s) that no `expect_call` mentioned:",
    );
    has(&message, "light.turn_on  light.porch");
    has(&message, "refused  light.turn_on  (home_assistant_error)");
}

#[test]
fn a_refusal_that_no_call_used_is_reported_at_the_end() {
    let message = failure_of(async {
        let run = porch_scenario().start().await;
        run.refuse_next_service("climate.set_temperature");
        run.finish().await;
    });
    has(&message, "1 refusal(s) that no call used:");
    has(
        &message,
        "the next call of climate.set_temperature was to be refused (home_assistant_error)",
    );
    // A lenient scenario does not mind.
    passes(async {
        let run = porch_scenario().lenient().start().await;
        run.refuse_next_call();
        run.finish().await;
    });
}

#[test]
fn a_service_name_without_a_domain_is_refused_at_once() {
    let message = failure_of(async {
        let run = Scenario::new().start().await;
        run.refuse_next_service("turn_on");
        run.finish().await;
    });
    has(&message, "takes `domain.service`");
    has(&message, "got `turn_on`");
}

// ---- 3. a connection that stays broken ----

/// Counts its starts in the store, and wakes the porch lamp on every start.
async fn counting(ha: Ha) -> Result<(), BoxError> {
    let starts: u32 = ha.store().get("starts")?.unwrap_or(0);
    ha.store().set("starts", &(starts + 1)).await?;
    ha.wait_until(MOTION.on()).await;
    Ok(())
}

#[test]
fn the_connection_stays_broken_while_time_passes() {
    passes(async {
        let run = Scenario::new()
            .state(MOTION, off())
            .automation("counting", counting)
            .start()
            .await;
        let fake = run.fake_home_assistant().clone();
        let attempts = fake.connection_attempts();
        run.break_connection().await;
        assert_eq!(fake.connections(), 0);
        run.advance(Duration::from_secs(3600)).await;
        // Home Assistant is away: the program tried again and again, and got nowhere.
        assert_eq!(fake.connections(), 0);
        assert!(
            fake.connection_attempts() > attempts + 3,
            "{}",
            fake.connection_attempts()
        );
        assert_eq!(run.remembered::<u32>("counting", "starts"), Some(1));
        run.restore_connection().await;
        assert_eq!(fake.connections(), 1);
        assert_eq!(run.remembered::<u32>("counting", "starts"), Some(2));
        // The warnings of the outage are the kit's doing.
        run.expect_no_warnings();
        run.finish().await;
    });
}

#[test]
fn what_happens_while_home_assistant_is_away_is_seen_afterwards_as_a_level() {
    passes(async {
        let run = Scenario::new()
            .state(MOTION, off())
            .state(PORCH, off())
            .automation("porch_on_motion", |ha: Ha| async move {
                ha.wait_until(MOTION.on()).await;
                ha.call(&turn_on(PORCH)).await?;
                Ok::<(), BoxError>(())
            })
            .start()
            .await;
        run.break_connection().await;
        run.advance(Duration::from_secs(60)).await;
        run.expect_no_calls();
        // Motion while away: the fake home has it; the program learns it on reconnecting.
        run.set(MOTION, on()).await;
        run.expect_no_calls();
        run.restore_connection().await;
        run.expect_call(&turn_on(PORCH));
        run.finish().await;
    });
}

#[test]
fn triggers_are_subscribed_again_after_restoring() {
    passes(async {
        let run = Scenario::new()
            .automation("bell", doorbell(bell_config()))
            .waiting_for_triggers(1)
            .start()
            .await;
        run.break_connection().await;
        run.advance(Duration::from_secs(120)).await;
        run.restore_connection().await;
        run.fire_trigger(bell_config(), json!({"platform": "device"}))
            .await;
        run.expect_call(&turn_on(PORCH));
        run.finish().await;
    });
}

#[test]
fn finish_works_while_the_connection_is_still_broken() {
    passes(async {
        let run = Scenario::new()
            .automation("counting", counting)
            .start()
            .await;
        run.break_connection().await;
        run.advance(Duration::from_secs(45)).await;
        run.finish().await;
    });
}

#[test]
fn lose_connection_still_comes_back_by_itself() {
    passes(async {
        let run = Scenario::new()
            .automation("counting", counting)
            .start()
            .await;
        run.lose_connection().await;
        assert_eq!(run.remembered::<u32>("counting", "starts"), Some(2));
        run.finish().await;
    });
}

// ---- 4. typed states ----

#[test]
fn a_media_player_shows_its_state_and_attributes() {
    passes(async {
        let run = Scenario::new()
            .state(
                TV,
                playing()
                    .source("HDMI 1")
                    .volume(0.35)
                    .muted(false)
                    .title("News"),
            )
            .start()
            .await;
        assert_eq!(run.state(TV), "playing");
        assert_eq!(
            run.attribute::<String>(TV, "source").as_deref(),
            Some("HDMI 1")
        );
        assert_eq!(run.attribute::<f64>(TV, "volume_level"), Some(0.35));
        assert_eq!(run.attribute::<bool>(TV, "is_volume_muted"), Some(false));
        assert_eq!(
            run.attribute::<String>(TV, "media_title").as_deref(),
            Some("News")
        );
        for (shown, text) in [
            (paused(), "paused"),
            (idle(), "idle"),
            (standby(), "standby"),
            (buffering(), "buffering"),
            (Media::on(), "on"),
            (Media::off(), "off"),
        ] {
            run.set(TV, shown).await;
            assert_eq!(run.state(TV), text);
        }
        run.set(TV, unavailable()).await;
        assert_eq!(run.state(TV), "unavailable");
        run.set(TV, unknown()).await;
        assert_eq!(run.state(TV), "unknown");
        run.set(
            TV,
            crabode_testkit::raw_state("playing").attr("app_name", "Player"),
        )
        .await;
        run.finish().await;
    });
}

async fn tv_lamp(ha: Ha) -> Result<(), BoxError> {
    loop {
        ha.wait_until(TV.playing()).await;
        let tv = ha.get(TV);
        let source = tv.value().and_then(|tv| tv.source()).map(str::to_owned);
        tracing::info!(?source, "playing");
        ha.wait_until(TV.off()).await;
    }
}

#[test]
fn the_automation_reads_a_media_player_as_typed() {
    passes(async {
        let run = Scenario::new()
            .state(TV, standby())
            .automation("tv_lamp", tv_lamp)
            .start()
            .await;
        run.set(TV, playing().source("HDMI 2")).await;
        run.expect_log(Level::INFO, "source=Some(\"HDMI 2\")");
        run.finish().await;
    });
}

#[test]
fn a_timestamp_sensor_shows_a_moment() {
    passes(async {
        let at_utc = Timestamp::from_second(1_800_000_000).unwrap();
        let berlin = date(2026, 3, 28)
            .at(19, 30, 0, 0)
            .in_tz("Europe/Berlin")
            .unwrap();
        let run = Scenario::new()
            .state(WASHER_DONE, timestamp(at_utc))
            .start()
            .await;
        assert_eq!(run.state(WASHER_DONE), "2027-01-15T08:00:00+00:00");
        assert_eq!(
            run.attribute::<String>(WASHER_DONE, "device_class")
                .as_deref(),
            Some("timestamp")
        );
        run.set(WASHER_DONE, timestamp(&berlin)).await;
        assert_eq!(run.state(WASHER_DONE), "2026-03-28T19:30:00+01:00");
        // Both are what the runtime reads as a timestamp again.
        let parsed: Timestamp = run.state(WASHER_DONE).parse().unwrap();
        assert_eq!(parsed, berlin.timestamp());
        run.set(WASHER_DONE, unknown()).await;
        assert_eq!(run.state(WASHER_DONE), "unknown");
        run.set(WASHER_DONE, unavailable()).await;
        assert_eq!(run.state(WASHER_DONE), "unavailable");
        run.finish().await;
    });
}

async fn washer(ha: Ha) -> Result<(), BoxError> {
    loop {
        ha.wait_until(WASHER_DONE.has_value()).await;
        let at = ha.get(WASHER_DONE).value().map(|s| *s.value());
        tracing::info!(?at, "washer finishes");
        ha.wait_until(WASHER_DONE.unknown()).await;
    }
}

#[test]
fn the_automation_reads_a_timestamp_sensor() {
    passes(async {
        let run = Scenario::new()
            .state(WASHER_DONE, unknown())
            .automation("washer", washer)
            .start()
            .await;
        let at = Timestamp::from_second(1_800_000_000).unwrap();
        run.set(WASHER_DONE, timestamp(at)).await;
        run.expect_log(Level::INFO, "washer finishes");
        run.finish().await;
    });
}

// ---- 5. many states at once ----

/// Waits until the hall lamp is off, then looks at the kitchen lamp in the same moment.
async fn peeker(ha: Ha) -> Result<(), BoxError> {
    ha.wait_until(HALL.off()).await;
    let kitchen = ha.get(KITCHEN);
    let kitchen_on = kitchen
        .value()
        .is_some_and(crabode_runtime::state::LightState::is_on);
    tracing::info!(kitchen_on, "hall went off");
    Ok(())
}

fn peeking() -> Scenario {
    Scenario::new()
        .states_from([(HALL, on()), (KITCHEN, on())])
        .automation("peeker", peeker)
}

#[test]
fn many_entities_change_in_one_update() {
    passes(async {
        let run = peeking().start().await;
        run.set_all([(HALL, off()), (KITCHEN, off())]).await;
        run.expect_log(Level::INFO, "kitchen_on=false");
        run.finish().await;
    });
}

#[test]
fn one_by_one_the_automation_sees_the_steps_between() {
    passes(async {
        let run = peeking().start().await;
        run.set(HALL, off()).await;
        run.set(KITCHEN, off()).await;
        run.expect_log(Level::INFO, "kitchen_on=true");
        run.finish().await;
    });
}

#[test]
fn the_order_in_one_update_is_the_order_given() {
    passes(async {
        let run = peeking().start().await;
        // The same entity twice: the last one stays.
        run.set_all([(HALL, off()), (KITCHEN, off()), (HALL, on())])
            .await;
        assert_eq!(run.state(HALL), "on");
        assert_eq!(run.state(KITCHEN), "off");
        let steps = run.timeline_text();
        has(&steps, "set together:");
        has(&steps, "light.kitchen = off");
        run.finish().await;
    });
}

#[test]
fn set_all_mixes_with_other_entities_inside_set_together() {
    passes(async {
        let run = Scenario::new()
            .states_from([(HALL, off()), (KITCHEN, off())])
            .state(TV, standby())
            .start()
            .await;
        run.set_together(|home| {
            home.set_all([(HALL, on()), (KITCHEN, on())]);
            home.set(TV, playing());
        })
        .await;
        assert_eq!(run.state(KITCHEN), "on");
        assert_eq!(run.state(TV), "playing");
        // Nothing at all is fine too.
        run.set_all(Vec::<(Light, crabode_testkit::Power)>::new())
            .await;
        run.finish().await;
    });
}

// ---- 6. warnings in the middle of a test ----

/// Warns at 10 s and again at 20 s.
async fn nagging(ha: Ha) -> Result<(), BoxError> {
    ha.sleep(Duration::from_secs(10)).await;
    tracing::warn!("the lamp is slow");
    ha.sleep(Duration::from_secs(10)).await;
    tracing::error!("the lamp is gone");
    Ok(())
}

#[test]
fn no_warnings_so_far_passes_and_then_fails_when_there_is_one() {
    let message = failure_of(async {
        let run = Scenario::new().automation("nagging", nagging).start().await;
        run.advance(Duration::from_secs(5)).await;
        run.expect_no_warnings();
        run.advance(Duration::from_secs(6)).await;
        run.expect_no_warnings();
        run.finish().await;
    });
    has(&message, "a warning or error was logged (+");
    has(&message, "expected: no warning or error so far");
    has(&message, "happened: 1 line(s) that the test has not taken:");
    has(&message, "WARN  +10s  the lamp is slow");
    has(&message, "the lamp is slow");
    has(&message, "the scenario so far:");
}

#[test]
fn expect_warning_consumes_and_finish_complains_only_about_the_rest() {
    let message = failure_of(async {
        let run = Scenario::new().automation("nagging", nagging).start().await;
        run.advance(Duration::from_secs(11)).await;
        run.expect_warning("the lamp is slow");
        run.expect_no_warnings();
        run.advance(Duration::from_secs(10)).await;
        // The error is not taken.
        run.finish().await;
    });
    has(&message, "1 warning(s), error(s) or dry-run call(s)");
    has(&message, "the lamp is gone");
    has(&message, "ERROR +20s  the lamp is gone");
}

#[test]
fn everything_taken_leaves_finish_content() {
    passes(async {
        let run = Scenario::new().automation("nagging", nagging).start().await;
        run.advance(Duration::from_secs(11)).await;
        run.expect_warning("slow");
        run.advance(Duration::from_secs(10)).await;
        let rest = run.take_warnings();
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].level, Level::ERROR);
        run.expect_no_warnings();
        assert!(run.take_warnings().is_empty());
        run.finish().await;
    });
}

#[test]
fn a_warning_that_was_not_logged_says_which_warnings_there_are() {
    let message = failure_of(async {
        let run = Scenario::new().automation("nagging", nagging).start().await;
        run.advance(Duration::from_secs(11)).await;
        run.expect_warning("the window is open");
        run.finish().await;
    });
    has(&message, "a line was not logged");
    has(
        &message,
        "expected: a WARN line that contains `the window is open`",
    );
    has(&message, "the lamp is slow");
}
