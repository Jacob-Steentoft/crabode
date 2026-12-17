//! A small automation and its tests, written with the kit, on the fictional home of the
//! generator's fixture (typed entities and services from generated code).
//!
//! The automation: the attic has been above 30 °C for two minutes: the warning light in the studio goes on and a
//! message is sent, once per hot spell. It says so in its store, so a lost connection or a
//! restart of the program does not send it twice.

#[path = "../../crabode-codegen/tests/fixtures/generated/mod.rs"]
mod generated;

use std::time::Duration;

use crabode_runtime::Ha;
use crabode_runtime::condition::not;
use crabode_runtime::entity::Sensor;
use crabode_runtime::runtime::BoxError;
use crabode_testkit::{Level, Scenario, call, reading, unavailable};
use generated::entities::{light, notify, sensor};
use generated::prelude::*;
use generated::services::notify::SendMessage;

const NAME: &str = "attic_hot";
const TEMPERATURE: Sensor<f64> = sensor::ATTIC_TEMPERATURE;
const WARNING_LIGHT: crabode_runtime::entity::Light = light::STUDIO_CEILING;
const PHONE: notify::Notify = notify::Notify::new("notify.phone");
const LIMIT: f64 = 30.0;
const HOLD: Duration = Duration::from_secs(120);
const TOLD: &str = "told";

async fn attic_hot(ha: Ha) -> Result<(), BoxError> {
    let store = ha.store();
    loop {
        if !store.get::<bool>(TOLD)?.unwrap_or(false) {
            ha.wait_until(TEMPERATURE.above(LIMIT))
                .for_at_least(HOLD)
                .await;
            let degrees = ha
                .get(TEMPERATURE)
                .into_value()
                .map_or_else(|| "?".to_owned(), |state| state.value().to_string());
            tracing::warn!(degrees, "the attic has been hot for two minutes");
            ha.call(&WARNING_LIGHT.turn_on().brightness_pct(100))
                .await?;
            ha.call(
                &SendMessage::new(PHONE, format!("Attic at {degrees} °C")).title("Attic is hot"),
            )
            .await?;
            store.set(TOLD, &true).await?;
        }
        ha.wait_until(TEMPERATURE.has_value().and(not(TEMPERATURE.above(LIMIT))))
            .await;
        store.remove(TOLD).await?;
    }
}

fn minutes(n: u64) -> Duration {
    Duration::from_secs(60 * n)
}

fn hot_message(degrees: &str) -> SendMessage {
    SendMessage::new(PHONE, format!("Attic at {degrees} °C")).title("Attic is hot")
}

fn attic(degrees: f64) -> Scenario {
    Scenario::new()
        .state(TEMPERATURE, reading(degrees).unit("°C"))
        .state(WARNING_LIGHT, crabode_testkit::off())
        .devices_obey()
        .automation(NAME, attic_hot)
}

#[tokio::test(start_paused = true)]
async fn two_minutes_above_the_limit_is_reported_once() {
    let run = attic(20.0).start().await;

    run.set(TEMPERATURE, reading(31.5)).await;
    run.expect_nothing_for(minutes(1)).await;
    run.advance(minutes(1) + Duration::from_secs(1)).await;
    run.expect_calls([
        call(&WARNING_LIGHT.turn_on().brightness_pct(100)),
        call(&hot_message("31.5")),
    ]);
    run.expect_log(Level::WARN, "the attic has been hot for two minutes");
    assert_eq!(run.state(WARNING_LIGHT), "on");

    // Still hot an hour later, and hotter: nothing more.
    run.set(TEMPERATURE, reading(35.0)).await;
    run.expect_nothing_for(minutes(60)).await;
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_short_peak_is_not_reported() {
    let run = attic(20.0).start().await;
    for degrees in [32.0, 28.0, 32.0] {
        run.set(TEMPERATURE, reading(degrees)).await;
        run.expect_nothing_for(minutes(1)).await;
    }
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_lost_connection_or_a_sensor_dropping_out_does_not_report_the_same_spell_twice() {
    let run = attic(33.0).start().await;
    run.advance(minutes(3)).await;
    run.expect_calls([
        call(&WARNING_LIGHT.turn_on().brightness_pct(100)),
        call(&hot_message("33")),
    ]);
    run.expect_log(Level::WARN, "hot for two minutes");

    run.lose_connection().await;
    run.expect_nothing_for(minutes(10)).await;

    run.set(TEMPERATURE, unavailable()).await;
    run.advance(minutes(1)).await;
    run.set(TEMPERATURE, reading(34.0)).await;
    run.expect_nothing_for(minutes(10)).await;
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_restart_of_the_program_remembers_that_it_has_told_us() {
    let run = attic(33.0).start().await;
    run.advance(minutes(3)).await;
    run.expect_calls([
        call(&WARNING_LIGHT.turn_on().brightness_pct(100)),
        call(&hot_message("33")),
    ]);
    run.expect_log(Level::WARN, "hot for two minutes");
    assert_eq!(run.remembered::<bool>(NAME, TOLD), Some(true));

    run.restart_program().await;
    run.expect_nothing_for(minutes(10)).await;

    // It cools down, the memory is cleared, and the next spell is reported again.
    run.set(TEMPERATURE, reading(25.0)).await;
    assert_eq!(run.remembered::<bool>(NAME, TOLD), None);
    run.set(TEMPERATURE, reading(36.0)).await;
    run.advance(minutes(3)).await;
    run.expect_calls([
        call(&WARNING_LIGHT.turn_on().brightness_pct(100)),
        call(&hot_message("36")),
    ]);
    run.expect_log(Level::WARN, "hot for two minutes");
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn in_dry_run_it_says_what_it_would_do_and_sends_nothing() {
    let run = attic(33.0).dry_run().start().await;
    run.advance(minutes(3)).await;
    run.expect_no_calls();
    run.expect_dry_call(&WARNING_LIGHT.turn_on().brightness_pct(100));
    run.expect_dry_call(&hot_message("33"));
    run.expect_log(Level::WARN, "hot for two minutes");
    assert_eq!(run.state(WARNING_LIGHT), "off");
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn generated_handles_of_on_off_domains_take_on_and_off() {
    // `humidifier` has no handle type in the runtime; the generator made one, marked `toggles`.
    let run = Scenario::new()
        .state(
            generated::entities::humidifier::CELLAR,
            crabode_testkit::on(),
        )
        .start()
        .await;
    assert_eq!(run.state(generated::entities::humidifier::CELLAR), "on");
    run.finish().await;
}
