//! A large automation with its own number entity, a write gate and read-back, tested with the
//! kit, on the fictional home of the generator's fixture.
//!
//! The automation: a number "Studio target" that Home Assistant can set. A value outside 5 to
//! 28 is refused (logged, and the real value is shown again). The thermostat is written at
//! most once every 30 s, and the last command wins. The number never shows what was asked
//! for, only what the thermostat says five seconds after a write (the read-back). A value
//! the thermostat already has (after rounding to half a degree) is not written.

#[path = "../../ha-codegen/tests/fixtures/generated/mod.rs"]
mod generated;

use std::time::Duration;

use generated::entities::climate;
use generated::prelude::*;
use ha_mqtt::entities::Number;
use ha_runtime::Ha;
use ha_runtime::entity::Climate;
use ha_runtime::runtime::BoxError;
use ha_testkit::{Level, Scenario, thermostat, unavailable};
use tokio::time::Instant;

const NAME: &str = "studio_heating";
const STUDIO: Climate = climate::STUDIO;
const GATE: Duration = Duration::from_secs(30);
const READ_BACK: Duration = Duration::from_secs(5);
const RANGE: std::ops::RangeInclusive<f64> = 5.0..=28.0;

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn half_degrees(value: f64) -> f64 {
    (value * 2.0).round() / 2.0
}

/// Shows what the thermostat says, even if that is what was shown last.
async fn show_real(ha: &Ha, number: &Number) -> Result<(), BoxError> {
    if let Some(target) = ha
        .get(STUDIO)
        .into_value()
        .and_then(|state| state.target_temperature())
    {
        number.set_forced(target).await?;
    }
    Ok(())
}

async fn accept(ha: &Ha, number: &Number, value: f64) -> Result<Option<f64>, BoxError> {
    if RANGE.contains(&value) {
        return Ok(Some(half_degrees(value)));
    }
    tracing::warn!(value, "a target outside 5 to 28 is refused");
    show_real(ha, number).await?;
    Ok(None)
}

async fn studio_heating(ha: Ha) -> Result<(), BoxError> {
    let number = ha
        .mqtt()?
        .number("studio_target")
        .min(*RANGE.start())
        .max(*RANGE.end())
        .step(0.5)
        .declare()
        .await?;
    show_real(&ha, &number).await?;
    let commands = number.commands();
    let mut last_write: Option<Instant> = None;
    loop {
        let raw = commands.next().await.ok_or("MQTT closed")?;
        let Some(mut wanted) = accept(&ha, &number, raw).await? else {
            continue;
        };
        if let Some(at) = last_write {
            // The gate is shut: the last command wins.
            loop {
                tokio::select! {
                    biased;
                    later = commands.next() => {
                        let later = later.ok_or("MQTT closed")?;
                        if let Some(value) = accept(&ha, &number, later).await? {
                            wanted = value;
                        }
                    }
                    () = tokio::time::sleep_until(at + GATE) => break,
                }
            }
        }
        let has = ha
            .get(STUDIO)
            .into_value()
            .and_then(|state| state.target_temperature());
        if has == Some(wanted) {
            continue;
        }
        ha.call(&STUDIO.set_temperature().temperature(wanted))
            .await?;
        last_write = Some(Instant::now());
        ha.sleep(READ_BACK).await;
        show_real(&ha, &number).await?;
    }
}

fn studio() -> Scenario {
    Scenario::new()
        .state(STUDIO, thermostat("heat").current(20.6).target(21.0))
        .devices_obey()
        .mqtt("studio-automations")
        .automation(NAME, studio_heating)
}

const SET: &str = "studio-automations/studio_target/set";
const SHOWN: &str = "studio-automations/studio_target/state";

fn write(celsius: f64) -> impl ha_runtime::call::ToServiceCall {
    STUDIO.set_temperature().temperature(celsius)
}

#[tokio::test(start_paused = true)]
async fn at_most_one_write_per_thirty_seconds_and_the_last_command_wins() {
    let run = studio().start().await;
    assert_eq!(run.mqtt().shown(SHOWN).as_deref(), Some("21"));

    run.mqtt().publish(SET, "22").await;
    run.expect_call(&write(22.0));
    assert_eq!(
        run.mqtt().shown(SHOWN).as_deref(),
        Some("21"),
        "not shown before the read-back"
    );
    run.advance(READ_BACK).await;
    assert_eq!(run.mqtt().shown(SHOWN).as_deref(), Some("22"));

    run.advance(secs(4)).await;
    run.mqtt().publish(SET, "23").await;
    run.advance(secs(4)).await;
    run.mqtt().publish(SET, "24").await;
    run.expect_nothing_for(secs(10)).await;
    run.advance(secs(20)).await;
    run.expect_call(&write(24.0));
    run.expect_nothing_for(secs(120)).await;
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_value_the_thermostat_has_is_not_written_and_the_rest_is_rounded_to_half_degrees() {
    let run = studio().start().await;
    run.mqtt().publish(SET, "21.2").await; // rounds to 21, which it has
    run.expect_nothing_for(secs(60)).await;
    run.mqtt().publish(SET, "21.3").await; // rounds to 21.5
    run.expect_call(&write(21.5));
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_value_out_of_range_is_refused_and_the_real_value_is_shown_again() {
    let run = studio().start().await;
    for bad in ["99", "4", "28.5"] {
        run.mqtt().take_published_topics();
        run.mqtt().publish(SET, bad).await;
        assert_eq!(
            run.mqtt().take_published_topics(),
            [SHOWN],
            "`{bad}` shows the real value"
        );
        run.expect_log(Level::WARN, "refused");
    }
    assert_eq!(run.mqtt().shown(SHOWN).as_deref(), Some("21"));
    run.expect_nothing_for(secs(120)).await;
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_thermostat_that_is_away_keeps_the_old_value_on_the_number() {
    let run = studio().start().await;
    run.set(STUDIO, unavailable()).await;
    run.mqtt().publish(SET, "23").await;
    // The call went out; the thermostat did not take it, so there is nothing to read back.
    run.expect_call(&write(23.0));
    run.advance(secs(10)).await;
    assert_eq!(run.mqtt().shown(SHOWN).as_deref(), Some("21"));
    run.finish().await;
}
