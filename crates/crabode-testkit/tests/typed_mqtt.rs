//! The program's own entities, addressed by handle and not by topic.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::{Arc, Mutex};

use crabode_mqtt::Refusal;
use crabode_mqtt::entities::{Device, InfraredEmitter, InfraredReceiver, Select, Sensor};
use crabode_runtime::Ha;
use crabode_runtime::runtime::BoxError;
use crabode_testkit::{Level, MqttPolicy, Scenario, off, on};

use common::*;

#[derive(Clone)]
struct Handles {
    mode: Select,
    reading: Sensor,
}

fn scenario_with(slot: &Arc<Mutex<Option<Handles>>>) -> Scenario {
    let slot = Arc::clone(slot);
    Scenario::new()
        .with_mqtt("hall-automations")
        .automation("hall", move |ha: Ha| {
            let slot = Arc::clone(&slot);
            async move {
                let entities = ha.mqtt()?;
                let mode = entities
                    .select("hall_mode", ["Auto", "Off"])
                    .declare()
                    .await?;
                let reading = entities.sensor("hall_reading").declare().await?;
                mode.set("Auto").await?;
                reading.set("21.5").await?;
                *slot.lock().unwrap() = Some(Handles {
                    mode: mode.clone(),
                    reading,
                });
                let chosen = mode.commands().next().await.ok_or("MQTT closed")??;
                mode.set(&chosen).await?;
                Ok::<(), BoxError>(())
            }
        })
}

#[test]
fn a_command_goes_to_the_handles_command_topic_and_the_state_is_read_from_its_state_topic() {
    passes(async {
        let slot = Arc::default();
        let run = scenario_with(&slot).start().await;
        let handles = slot.lock().unwrap().clone().unwrap();
        assert_eq!(run.mqtt().state_of(&handles.mode).as_deref(), Some("Auto"));
        assert_eq!(
            run.mqtt().state_of(&handles.reading).as_deref(),
            Some("21.5")
        );

        run.mqtt().command(&handles.mode, "Off").await;
        assert_eq!(run.mqtt().state_of(&handles.mode).as_deref(), Some("Off"));
        run.mqtt()
            .expect_published(handles.mode.state_topic(), "Off");
        run.finish().await;
    });
}

#[test]
fn the_discovery_config_is_read_by_handle_or_by_name() {
    passes(async {
        let slot = Arc::default();
        let run = scenario_with(&slot).start().await;
        let handles = slot.lock().unwrap().clone().unwrap();
        let config = run.mqtt().config_of(&handles.mode).unwrap();
        assert_eq!(config["options"][1], "Off");
        assert_eq!(run.mqtt().discovered("select", "hall_mode"), Some(config));
        assert_eq!(run.mqtt().discovered("select", "nothing"), None);
        run.finish().await;
    });
}

#[test]
fn a_sensor_takes_no_commands_and_the_failure_says_which_topics_it_has() {
    let message = failure_of(async {
        let slot = Arc::default();
        let run = scenario_with(&slot).start().await;
        let handles = slot.lock().unwrap().clone().unwrap();
        run.mqtt().command(&handles.reading, "1").await;
    });
    has(&message, "the entity has no such topic");
    has(
        &message,
        "`command_topic` in the config of sensor `hall_reading`",
    );
}

fn porch_scenario(policy: Option<MqttPolicy>) -> Scenario {
    let scenario = Scenario::new()
        .state(MOTION, off())
        .with_mqtt("hall-automations")
        .automation("porch", |ha: Ha| async move {
            ha.wait_until(MOTION.on()).await;
            ha.call(&turn(true, HALL)).await?;
            Ok::<(), BoxError>(())
        });
    match policy {
        Some(policy) => scenario.mqtt_policy(policy),
        None => scenario,
    }
}

async fn refuse_the_login(run: &crabode_testkit::Run) {
    let broker = run.mqtt().fake_broker();
    broker.refuse_logins_with(Some(Refusal::NotAuthorized));
    broker.drop_connection();
    run.advance(secs(5)).await;
}

#[test]
fn a_refused_login_under_optional_keeps_the_run_alive() {
    passes(async {
        let run = porch_scenario(Some(MqttPolicy::Optional)).start().await;
        refuse_the_login(&run).await;
        run.expect_log(Level::ERROR, "MQTT");
        run.take_warnings();
        run.set(MOTION, on()).await;
        run.expect_call(&turn(true, HALL));
        run.finish().await;
    });
}

#[test]
fn a_refused_login_under_the_default_ends_the_run() {
    let message = failure_of(async {
        let run = porch_scenario(None).start().await;
        refuse_the_login(&run).await;
        run.advance(secs(60)).await;
        run.finish().await;
    });
    has(&message, "MQTT");
}

fn modes_scenario(slot: &Arc<Mutex<Option<[Select; 3]>>>) -> Scenario {
    let slot = Arc::clone(slot);
    Scenario::new()
        .with_mqtt("house-automations")
        .automation("modes", move |ha: Ha| {
            let slot = Arc::clone(&slot);
            async move {
                let entities = ha.mqtt()?;
                let porch = entities.device("porch", Device::new("porch-device"))?;
                let hall = entities.device("hall", Device::new("hall-device"))?;
                let porch_mode = porch.select("mode", ["a", "b"]).declare().await?;
                let hall_mode = hall.select("mode", ["a", "b"]).declare().await?;
                let own_mode = entities.select("mode", ["a", "b"]).declare().await?;
                for select in [&porch_mode, &hall_mode, &own_mode] {
                    select.set("a").await?;
                }
                *slot.lock().unwrap() =
                    Some([porch_mode.clone(), hall_mode.clone(), own_mode.clone()]);
                let (porch_commands, hall_commands, own_commands) = (
                    porch_mode.commands(),
                    hall_mode.commands(),
                    own_mode.commands(),
                );
                loop {
                    tokio::select! {
                        Some(Ok(chosen)) = porch_commands.next() => porch_mode.set(&chosen).await?,
                        Some(Ok(chosen)) = hall_commands.next() => hall_mode.set(&chosen).await?,
                        Some(Ok(chosen)) = own_commands.next() => own_mode.set(&chosen).await?,
                        else => return Ok::<(), BoxError>(()),
                    }
                }
            }
        })
}

#[test]
fn entities_with_the_same_platform_and_id_are_told_apart_by_their_handle() {
    passes(async {
        let slot = Arc::default();
        let run = modes_scenario(&slot).start().await;
        let [porch, hall, own] = slot.lock().unwrap().clone().unwrap();

        run.mqtt().command(&porch, "b").await;
        assert_eq!(run.mqtt().state_of(&porch).as_deref(), Some("b"));
        assert_eq!(run.mqtt().state_of(&hall).as_deref(), Some("a"));
        assert_eq!(run.mqtt().state_of(&own).as_deref(), Some("a"));

        run.mqtt().command(&own, "b").await;
        run.mqtt().command(&hall, "b").await;
        for handle in [&porch, &hall, &own] {
            assert_eq!(run.mqtt().state_of(handle).as_deref(), Some("b"));
        }
        let configs = [&porch, &hall, &own].map(|handle| run.mqtt().config_of(handle).unwrap());
        assert_eq!(configs[0]["device"]["identifiers"][0], "porch-device");
        assert_eq!(configs[1]["device"]["identifiers"][0], "hall-device");
        assert!(configs[2].get("device").is_none());
        run.finish().await;
    });
}

#[test]
fn a_lookup_by_platform_and_id_refuses_to_guess_between_several() {
    let message = failure_of(async {
        let slot = Arc::default();
        let run = modes_scenario(&slot).start().await;
        let _ = run.mqtt().discovered("select", "mode");
    });
    has(&message, "several discovery configs match select `mode`");
    has(&message, "homeassistant/device/porch/config mode");
    has(&message, "homeassistant/select/mode/config");
}

#[test]
fn commands_and_states_by_platform_and_id_refuse_to_guess_between_several() {
    for which in ["command", "state"] {
        let message = failure_of(async move {
            let slot = Arc::default();
            let run = modes_scenario(&slot).start().await;
            if which == "command" {
                run.mqtt().command_by_id("select", "mode", "b").await;
            } else {
                let _ = run.mqtt().state_by_id("select", "mode");
            }
        });
        has(&message, "several discovery configs match select `mode`");
    }
}

#[test]
fn a_command_by_platform_and_id_reaches_an_entity_the_test_has_no_handle_for() {
    passes(async {
        let slot = Arc::default();
        let run = scenario_with(&slot).start().await;
        assert_eq!(
            run.mqtt().state_by_id("select", "hall_mode").as_deref(),
            Some("Auto")
        );
        assert_eq!(
            run.mqtt().state_by_id("sensor", "hall_reading").as_deref(),
            Some("21.5")
        );
        run.mqtt().command_by_id("select", "hall_mode", "Off").await;
        assert_eq!(
            run.mqtt().state_by_id("select", "hall_mode").as_deref(),
            Some("Off")
        );
        run.finish().await;
    });
}

#[test]
fn a_policy_without_a_broker_is_refused_wherever_it_is_set() {
    for scenario in [
        Scenario::new().mqtt_policy(MqttPolicy::Optional),
        Scenario::new()
            .mqtt_policy(MqttPolicy::Optional)
            .automation("idle", |_ha: Ha| async { Ok::<(), BoxError>(()) }),
    ] {
        let message = failure_of(async {
            let run = scenario.start().await;
            run.finish().await;
        });
        has(
            &message,
            "`mqtt_policy` was set on a scenario without a broker",
        );
    }
}

#[test]
fn a_policy_set_before_the_broker_is_applied() {
    passes(async {
        let run = Scenario::new()
            .mqtt_policy(MqttPolicy::Optional)
            .with_mqtt("early-policy")
            .start()
            .await;
        run.finish().await;
    });
}

#[test]
fn infrared_handles_are_addressed_like_the_others() {
    passes(async {
        let slot: Arc<Mutex<Option<(InfraredEmitter, InfraredReceiver)>>> = Arc::default();
        let kept = Arc::clone(&slot);
        let run = Scenario::new()
            .with_mqtt("remote-automations")
            .automation("remote", move |ha: Ha| {
                let kept = Arc::clone(&kept);
                async move {
                    let entities = ha.mqtt()?;
                    let emitter = entities.infrared_emitter("tv_emitter").declare().await?;
                    let receiver = entities.infrared_receiver("tv_receiver").declare().await?;
                    *kept.lock().unwrap() = Some((emitter, receiver));
                    std::future::pending::<()>().await;
                    Ok::<(), BoxError>(())
                }
            })
            .start()
            .await;
        let (emitter, receiver) = slot.lock().unwrap().clone().unwrap();
        assert!(
            run.mqtt()
                .config_of(&emitter)
                .unwrap()
                .get("command_topic")
                .is_some()
        );
        assert!(run.mqtt().config_of(&receiver).is_some());
        run.finish().await;
    });
}
