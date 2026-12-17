//! A medium automation with an entity of its own over MQTT, tested with the kit, on the
//! fictional home of the generator's fixture.
//!
//! The automation: a select "Porch mode" (Auto, Bright, Dim, Off). A chosen mode is applied
//! at once and once more two seconds later (a lamp that was busy misses the first), shown on
//! the select and remembered in the store. If the lamp has not followed after ten seconds,
//! the lamps decide: the select goes back to Auto and says so in the log. After a restart of
//! the program the remembered mode is shown again.

#![cfg(feature = "mqtt")]

#[path = "../../crabode-codegen/tests/fixtures/generated/mod.rs"]
mod generated;

use std::time::Duration;

use crabode_runtime::Ha;
use crabode_runtime::entity::Light;
use crabode_runtime::runtime::BoxError;
use crabode_testkit::{Level, Scenario, call, off, on};
use generated::entities::light;
use generated::prelude::*;

const NAME: &str = "porch_modes";
const PORCH: Light = light::PORCH;
const MODES: [&str; 4] = ["Auto", "Bright", "Dim", "Off"];

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The brightness each mode asks for; `None` is "off".
fn level(mode: &str) -> Option<u32> {
    match mode {
        "Bright" => Some(100),
        "Dim" => Some(25),
        _ => None,
    }
}

async fn apply(ha: &Ha, mode: &str) -> Result<(), BoxError> {
    match level(mode) {
        Some(percent) => {
            ha.call(&PORCH.turn_on().brightness_pct(percent).transition(1))
                .await?;
        }
        None if mode == "Off" => {
            ha.call(&PORCH.turn_off().transition(1)).await?;
        }
        None => {}
    }
    Ok(())
}

async fn porch_modes(ha: Ha) -> Result<(), BoxError> {
    let select = ha
        .mqtt()?
        .select("porch_mode", MODES)
        .name("Porch mode")
        .declare()
        .await?;
    let store = ha.store();
    let first = store
        .get::<String>("mode")?
        .unwrap_or_else(|| "Auto".to_owned());
    select.set(&first).await?;
    let commands = select.commands();
    loop {
        let chosen = commands.next().await.ok_or("MQTT closed")??;
        apply(&ha, &chosen).await?;
        select.set(&chosen).await?;
        store.set("mode", &chosen).await?;
        ha.sleep(Duration::from_secs(2)).await;
        apply(&ha, &chosen).await?;
        ha.sleep(Duration::from_secs(8)).await;
        let followed = match chosen.as_str() {
            "Auto" => true,
            "Off" => ha.holds(&PORCH.off()),
            _ => ha.holds(&PORCH.on()),
        };
        if !followed {
            tracing::warn!(chosen, "the porch lamp did not follow: back to Auto");
            select.set("Auto").await?;
            store.set("mode", "Auto").await?;
        }
    }
}

fn porch() -> Scenario {
    Scenario::new()
        .state(PORCH, off())
        .devices_obey()
        .with_mqtt("porch-automations")
        .automation(NAME, porch_modes)
}

const SET: &str = "porch-automations/porch_mode/set";
const SHOWN: &str = "porch-automations/porch_mode/state";

#[tokio::test(start_paused = true)]
async fn every_mode_is_applied_twice_shown_and_remembered() {
    let run = porch().start().await;
    assert_eq!(run.mqtt().retained(SHOWN).as_deref(), Some("Auto"));
    run.expect_no_calls();

    for (mode, percent) in [("Bright", 100), ("Dim", 25)] {
        run.mqtt().publish(SET, mode).await;
        let turn_on = PORCH.turn_on().brightness_pct(percent).transition(1);
        run.expect_call(&turn_on);
        assert_eq!(run.mqtt().retained(SHOWN).as_deref(), Some(mode));
        assert_eq!(
            run.remembered::<String>(NAME, "mode").as_deref(),
            Some(mode)
        );

        // The same call once more after 2 s, and not before.
        run.expect_nothing_for(secs(1)).await;
        run.advance(secs(2)).await;
        run.expect_call(&turn_on);

        // And it stays so.
        run.expect_nothing_for(secs(60)).await;
        assert_eq!(run.mqtt().retained(SHOWN).as_deref(), Some(mode));
    }

    run.mqtt().publish(SET, "Off").await;
    run.expect_call(&PORCH.turn_off().transition(1));
    run.advance(secs(3)).await;
    run.expect_call(&PORCH.turn_off().transition(1));
    run.expect_nothing_for(secs(60)).await;
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_lamp_that_does_not_follow_gets_ten_seconds_and_then_the_lamps_decide() {
    let run = porch().start().await;
    run.stop_obeying(PORCH);

    run.mqtt().publish(SET, "Bright").await;
    run.expect_call(&PORCH.turn_on().brightness_pct(100).transition(1));
    run.advance(secs(8)).await;
    run.expect_call(&PORCH.turn_on().brightness_pct(100).transition(1));
    assert_eq!(
        run.mqtt().retained(SHOWN).as_deref(),
        Some("Bright"),
        "within the 10 s"
    );

    run.advance(secs(3)).await;
    assert_eq!(run.mqtt().retained(SHOWN).as_deref(), Some("Auto"));
    assert_eq!(
        run.remembered::<String>(NAME, "mode").as_deref(),
        Some("Auto")
    );
    run.expect_log(Level::WARN, "the porch lamp did not follow");
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_restart_of_the_program_shows_the_remembered_mode_and_applies_nothing() {
    let run = porch().start().await;
    run.mqtt().publish(SET, "Dim").await;
    run.advance(secs(15)).await;
    run.expect_calls([
        call(&PORCH.turn_on().brightness_pct(25).transition(1)),
        call(&PORCH.turn_on().brightness_pct(25).transition(1)),
    ]);

    run.restart_program().await;
    assert_eq!(run.mqtt().retained(SHOWN).as_deref(), Some("Dim"));
    run.expect_nothing_for(secs(60)).await;
    assert_eq!(run.state(PORCH), "on");

    // Somebody turns the lamp off by hand: nothing is forced.
    run.set(PORCH, off()).await;
    run.expect_nothing_for(secs(60)).await;
    run.set(PORCH, on()).await;
    run.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_new_generation_after_a_lost_connection_still_takes_commands() {
    let run = porch().start().await;
    run.lose_connection().await;
    run.mqtt().publish(SET, "Bright").await;
    run.advance(secs(1)).await;
    run.expect_call(&PORCH.turn_on().brightness_pct(100).transition(1));
    run.advance(secs(20)).await;
    run.expect_call(&PORCH.turn_on().brightness_pct(100).transition(1));
    run.finish().await;
}
