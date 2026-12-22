//! Typed WebSocket commands through a `Caller` and an `Ha`, against a `FakeHa` that answers them
//! as Home Assistant does. Every entity, area and value is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::assert_matches;
use std::future::Future;
use std::time::Duration;

use crabode_client::command::Exclusion;
use crabode_client::command::{
    Assistant, ConditionEvent, CurrentUser, EntityFilter, ExecuteScript, ExplainTarget,
    ExposeEntities, ExtractFromTarget, FireEvent, GetConfig, GetPanels, GetServices,
    GetServicesForTarget, ListEntitiesForDisplay, ListExposedEntities, ManifestList,
    RenderTemplate, Slugify, SubscribeCondition, SubscribeEntities, SubscribeEvents,
    TargetSelector, TestCondition, ValidateConfig,
};
use crabode_client::{CallError, ErrorCode};
use crabode_runtime::call::{CommandErrorKind, CommandOutcome, Mode};
use crabode_runtime::entity::{BinarySensor, Light, Sensor};
use crabode_runtime::runtime::BoxError;
use crabode_runtime::testing::FakeHa;
use crabode_runtime::{Caller, Ha, LiveStates, Runtime};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

const PORCH: Light = Light::new("light.porch");
const GARDEN: Light = Light::new("light.garden");
const DOOR: BinarySensor = BinarySensor::new("binary_sensor.front_door");
const STUDIO_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.studio_temperature");

const LIMIT: Duration = Duration::from_hours(24);

async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

fn home() -> FakeHa {
    let fake = FakeHa::new();
    fake.set_state(PORCH, "off", json!({"friendly_name": "Porch"}));
    fake.set_state(GARDEN, "on", json!({}));
    fake.set_state(DOOR, "off", json!({}));
    fake.set_state(STUDIO_TEMPERATURE, "19.5", json!({}));
    fake
}

async fn caller(fake: &FakeHa, mode: Mode) -> Caller {
    Caller::new(fake.connect().await.expect("connecting"), mode)
}

fn refusal_code(kind: &CommandErrorKind) -> &str {
    match kind {
        CommandErrorKind::Refused(refusal) => refusal.code.as_str(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn the_config_has_every_key_of_home_assistant() {
    within(async {
        let fake = home();
        let caller = caller(&fake, Mode::Live).await;
        let config = caller.command(&GetConfig).await.expect("the config");
        assert_eq!(config.version.as_deref(), Some("2026.12.0"));
        assert_eq!(config.state.as_deref(), Some("RUNNING"));
        let raw = caller
            .client()
            .call("get_config", Value::Null)
            .await
            .expect("the raw config");
        for key in [
            "allowlist_external_dirs",
            "allowlist_external_urls",
            "components",
            "config_dir",
            "config_source",
            "country",
            "currency",
            "debug",
            "elevation",
            "external_url",
            "internal_url",
            "language",
            "latitude",
            "location_name",
            "longitude",
            "radius",
            "recovery_mode",
            "safe_mode",
            "state",
            "time_zone",
            "unit_system",
            "version",
            "whitelist_external_dirs",
        ] {
            assert!(raw.get(key).is_some(), "get_config lacks {key}");
        }
        assert!(
            raw["components"]
                .as_array()
                .unwrap()
                .contains(&json!("light"))
        );
    })
    .await;
}

/// A raw WebSocket connection, authenticated.
struct Raw {
    ws: WebSocketStream<tokio::io::DuplexStream>,
}

impl Raw {
    async fn connect(fake: &FakeHa) -> Self {
        let (ws, _response) =
            tokio_tungstenite::client_async("ws://localhost/api/websocket", fake.open_stream())
                .await
                .expect("the WebSocket handshake");
        let mut raw = Self { ws };
        assert_eq!(raw.frame().await["type"], "auth_required");
        raw.send(json!({"type": "auth", "access_token": "fake-token"}))
            .await;
        assert_eq!(raw.frame().await["type"], "auth_ok");
        raw
    }

    async fn send(&mut self, message: Value) {
        self.ws
            .send(Message::text(message.to_string()))
            .await
            .expect("sending to the fake");
    }

    async fn frame(&mut self) -> Value {
        loop {
            let frame = self.ws.next().await.expect("the fake hung up");
            if let Message::Text(text) = frame.expect("reading from the fake") {
                return serde_json::from_str(text.as_str()).expect("JSON from the fake");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_message_without_a_usable_id_is_refused_with_the_id_it_came_with() {
    within(async {
        let fake = FakeHa::new();
        let mut raw = Raw::connect(&fake).await;
        for (sent, id) in [
            (json!({"id": 0, "type": "ping"}), json!(0)),
            (json!({"id": -5, "type": "ping"}), json!(-5)),
            (json!({"type": "ping"}), Value::Null),
        ] {
            raw.send(sent).await;
            assert_eq!(
                raw.frame().await,
                json!({
                    "id": id, "type": "result", "success": false,
                    "error": {"code": "invalid_format", "message": "Message incorrectly formatted."},
                })
            );
        }
        raw.send(json!({"id": 1, "type": "ping"})).await;
        assert_eq!(raw.frame().await, json!({"id": 1, "type": "pong"}));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_service_the_fake_does_not_have_is_refused_only_when_the_test_asks() {
    within(async {
        let fake = home();
        let client = fake.connect().await.expect("connecting");
        let call = json!({"domain": "light", "service": "dance"});
        client
            .call("call_service", call.clone())
            .await
            .expect("any service, by default");
        fake.remove_service("light", "dance");
        fake.add_service("light", "turn_on");
        fake.add_service("light", "turn_off");
        client
            .call("call_service", call.clone())
            .await
            .expect("still any service: the list only describes");
        fake.take_calls();

        fake.refuse_unknown_services();
        client
            .call(
                "call_service",
                json!({"domain": "light", "service": "turn_on"}),
            )
            .await
            .expect("a service the fake has");
        fake.take_calls();
        let refused = client.call("call_service", call).await.unwrap_err();
        let refusal = refused.refusal().expect("a refusal");
        assert_eq!(refusal.code, ErrorCode::NotFound);
        assert_eq!(refusal.message, "Service light.dance not found.");
        let translation = refusal.translation.as_ref().expect("the translation");
        assert_eq!(translation.key, "service_not_found");
        assert_eq!(translation.domain.as_deref(), Some("homeassistant"));
        assert_eq!(translation.placeholders["service"], "dance");
        assert_eq!(fake.calls(), []);

        let services = client.send(&GetServices).await.expect("the services");
        assert_eq!(
            services["light"].keys().collect::<Vec<_>>(),
            ["turn_off", "turn_on"]
        );
        let for_porch = client
            .send(&GetServicesForTarget::new(
                TargetSelector::new().entity("light.porch"),
            ))
            .await
            .expect("the services of the porch");
        assert_eq!(for_porch, ["light.turn_off", "light.turn_on"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_user_who_is_not_an_administrator_is_refused_what_home_assistant_refuses() {
    within(async {
        let fake = home();
        fake.set_admin(false);
        let caller = caller(&fake, Mode::Live).await;

        let fired = caller.act(&FireEvent::new("doorbell_pressed")).await;
        assert_eq!(refusal_code(fired.unwrap_err().kind()), "unauthorized");
        let script = caller.act(&ExecuteScript::new(json!([]))).await;
        assert_eq!(refusal_code(script.unwrap_err().kind()), "unauthorized");
        let tested = caller
            .command(&TestCondition::new(json!({"condition": "state"})))
            .await;
        assert_eq!(refusal_code(tested.unwrap_err().kind()), "unauthorized");
        let triggers = caller
            .client()
            .subscribe(
                "subscribe_trigger",
                json!({"trigger": {"trigger": "event"}}),
            )
            .await;
        assert_eq!(triggers.unwrap_err().code(), Some(&ErrorCode::Unauthorized));

        caller
            .subscribe_to(&SubscribeEvents::of("state_changed"))
            .await
            .expect("an event of the allowlist");
        let other = caller
            .subscribe_to(&SubscribeEvents::of("doorbell_pressed"))
            .await;
        assert_eq!(refusal_code(other.unwrap_err().kind()), "unauthorized");
        let all = caller.subscribe_to(&SubscribeEvents::all()).await;
        assert_eq!(refusal_code(all.unwrap_err().kind()), "unauthorized");

        let user = caller.command(&CurrentUser).await.expect("the user");
        assert!(!user.is_admin);
        let panels = caller.command(&GetPanels).await.expect("the panels");
        assert!(panels.contains_key("lovelace"));
        assert!(!panels.contains_key("config"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_fired_event_reaches_subscribers_and_is_recorded_and_counts_as_own() {
    within(async {
        let fake = home();
        let caller = caller(&fake, Mode::Live).await;
        let mut events = caller
            .subscribe_to(&SubscribeEvents::of("doorbell_pressed"))
            .await
            .expect("subscribed");
        let mut data = serde_json::Map::new();
        data.insert("button".to_owned(), json!("front"));
        let outcome = caller
            .act(&FireEvent::new("doorbell_pressed").data(data))
            .await
            .expect("fired");
        let context = outcome.into_result().expect("sent").context;

        let event = events.next().await.expect("the event").expect("not lagged");
        assert_eq!(event.event_type, "doorbell_pressed");
        assert_eq!(event.data["button"], "front");
        let fired = fake.expect_fired_event("doorbell_pressed").await;
        assert_eq!(fired.data, json!({"button": "front"}));
        assert_eq!(context.id.as_ref(), Some(&fired.context_id));
        assert!(caller.is_own_context(&context));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn in_dry_run_mode_an_act_is_only_logged_and_a_command_is_sent() {
    within(async {
        let fake = home();
        let caller = caller(&fake, Mode::DryRun).await;
        let outcome = caller
            .act(&FireEvent::new("doorbell_pressed"))
            .await
            .expect("logged");
        assert_eq!(outcome, CommandOutcome::DryRun);
        assert_eq!(fake.received("fire_event"), 0);
        assert_eq!(fake.fired_events(), []);
        caller
            .command(&GetConfig)
            .await
            .expect("read in dry-run too");
        assert_eq!(fake.received("get_config"), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_script_runs_its_actions_and_answers_with_its_response() {
    within(async {
        let fake = home();
        fake.add_service("light", "turn_on");
        fake.refuse_unknown_services();
        let caller = caller(&fake, Mode::Live).await;
        let sequence = json!([
            {"event": "chime_fictional", "event_data": {"tone": 2}},
            {"action": "light.turn_on", "target": {"entity_id": "light.porch"}},
            {"variables": {"answer": {"porch": "lit"}}},
            {"stop": "done", "response_variable": "answer"},
            {"event": "never_fired"},
        ]);
        let run = caller
            .act(&ExecuteScript::new(sequence))
            .await
            .expect("the script")
            .into_result()
            .expect("sent");
        assert_eq!(run.response, Some(json!({"porch": "lit"})));
        let context = run.context;
        let fired = fake.expect_fired_event("chime_fictional").await;
        assert_eq!(context.id.as_ref(), Some(&fired.context_id));
        let call = fake.expect_call("light", "turn_on").await;
        assert_eq!(context.id.as_ref(), Some(&call.context_id));
        assert_eq!(fake.fired_events(), []);

        let failing = caller
            .act(&ExecuteScript::new(json!([{"action": "light.dance"}])))
            .await
            .unwrap_err();
        let refusal = failing.refusal().expect("a refusal");
        assert_eq!(refusal.code, ErrorCode::ServiceValidationError);
        assert_eq!(refusal.message, "Action light.dance not found");

        let stopped = caller
            .act(&ExecuteScript::new(json!([
                {"condition": "state", "entity_id": "light.porch", "state": "on"},
                {"event": "never_fired"},
            ])))
            .await
            .expect("a script that stops at its condition");
        assert_eq!(stopped.into_result().expect("sent").response, None);
        assert_eq!(fake.fired_events(), []);

        let invalid = caller
            .act(&ExecuteScript::new(json!("nonsense")))
            .await
            .unwrap_err();
        assert_eq!(refusal_code(invalid.kind()), "invalid_format");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_template_renders_as_scripted_and_a_failing_one_is_an_error() {
    within(async {
        let fake = home();
        let caller = caller(&fake, Mode::Live).await;
        let template = "{{ states('sensor.studio_temperature') | float + 1 }}";
        fake.render_template_as(template, json!(20.5));
        assert_eq!(
            caller
                .render_template(&template.into())
                .await
                .expect("rendered"),
            json!(20.5)
        );
        assert_eq!(
            caller
                .render_template(&"plain 42".into())
                .await
                .expect("plain text"),
            json!("plain 42")
        );
        let mut variables = serde_json::Map::new();
        variables.insert("visitor".to_owned(), json!("the cat"));
        let with_variables = RenderTemplate::new("{{ visitor }}").variables(variables);
        assert_eq!(
            caller
                .render_template(&with_variables)
                .await
                .expect("a variable"),
            json!("the cat")
        );

        let unknown = caller
            .render_template(&"{{ nothing_scripted }}".into())
            .await
            .unwrap_err();
        assert_eq!(refusal_code(unknown.kind()), "template_error");
        fake.fail_template("{{ broken }}", "TemplateSyntaxError: unexpected end");
        let broken = caller
            .render_template(&"{{ broken }}".into())
            .await
            .unwrap_err();
        assert_eq!(
            broken.refusal().map(|refusal| refusal.message.as_str()),
            Some("TemplateSyntaxError: unexpected end")
        );

        // A subscription without error reports hears nothing of the failure, and gets the
        // rendering once there is one.
        let mut rendered = caller
            .subscribe_to(&RenderTemplate::new("{{ broken }}"))
            .await
            .expect("subscribed");
        fake.render_template_as("{{ broken }}", json!("mended"));
        match rendered.next().await.transpose().expect("not lagged") {
            Some(crabode_client::command::TemplateEvent::Rendered { result, .. }) => {
                assert_eq!(result, "mended");
            }
            other => panic!("expected the rendering, got {other:?}"),
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn conditions_are_tested_and_followed() {
    within(async {
        let fake = home();
        let caller = caller(&fake, Mode::Live).await;
        let porch_on = json!({"condition": "state", "entity_id": "light.porch", "state": "on"});
        let tested = |condition: Value| {
            let caller = caller.clone();
            async move { caller.command(&TestCondition::new(condition)).await }
        };
        assert!(!tested(porch_on.clone()).await.expect("tested").result);
        assert!(
            tested(
                json!({"condition": "numeric_state", "entity_id": "sensor.studio_temperature",
                          "above": 18, "below": 20})
            )
            .await
            .expect("tested")
            .result
        );
        assert!(
            tested(json!({"condition": "or", "conditions": [porch_on.clone(),
                {"condition": "not", "conditions": [{"condition": "state",
                 "entity_id": "binary_sensor.front_door", "state": "on"}]}]}))
            .await
            .expect("tested")
            .result
        );
        let not_a_number = tested(json!({"condition": "numeric_state",
                                         "entity_id": "light.porch", "above": 1}))
        .await
        .unwrap_err();
        assert_eq!(refusal_code(not_a_number.kind()), "home_assistant_error");
        let invalid = tested(json!({"condition": "nonsense"})).await.unwrap_err();
        assert_eq!(
            invalid.refusal().map(|refusal| refusal.message.as_str()),
            Some("Invalid condition \"nonsense\" specified")
        );

        let mut followed = caller
            .subscribe_to(&SubscribeCondition::new(porch_on))
            .await
            .expect("subscribed");
        assert_matches!(
            followed.next().await.transpose().expect("not lagged"),
            Some(ConditionEvent::Result { holds: false, .. })
        );
        fake.update_state(PORCH, "on");
        assert_matches!(
            followed.next().await.transpose().expect("not lagged"),
            Some(ConditionEvent::Result { holds: true, .. })
        );
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_target_is_extracted_and_explained_with_the_areas_of_the_fake() {
    within(async {
        let fake = home();
        fake.place_in_area(PORCH, "front_yard");
        fake.place_in_area(DOOR, "front_yard");
        let caller = caller(&fake, Mode::Live).await;
        let target = TargetSelector::new()
            .area("front_yard")
            .area("nowhere")
            .entity("light.garden")
            .device("some_device");
        let extracted = caller
            .command(&ExtractFromTarget::new(target.clone()))
            .await
            .expect("extracted");
        assert_eq!(
            extracted.referenced_entities,
            ["light.garden", "binary_sensor.front_door", "light.porch"]
        );
        assert_eq!(extracted.missing_areas, ["nowhere"]);
        assert_eq!(extracted.missing_devices, ["some_device"]);

        let explained = caller
            .command(&ExplainTarget::new(
                target.excluding(Exclusion::new().entity("light.porch")),
            ))
            .await
            .expect("explained");
        let area = explained
            .includes
            .iter()
            .find(|item| item.item.id == "front_yard")
            .expect("the area");
        assert_eq!(area.item.kind, "area");
        assert_eq!(
            area.item.entities,
            ["binary_sensor.front_door", "light.porch"]
        );
        assert_eq!(explained.excludes[0].removed[0].id, "front_yard");
        assert_eq!(explained.excludes[0].removed[0].entities, ["light.porch"]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn exposure_validation_and_slugs_are_answered_as_home_assistant_does() {
    within(async {
        let fake = home();
        let caller = caller(&fake, Mode::Live).await;
        let changed = caller
            .client()
            .send(&ExposeEntities::expose(
                ["light.porch", "binary_sensor.front_door"],
                [Assistant::Conversation],
            ))
            .await
            .expect("exposed");
        assert_eq!(
            changed.expect("2026.11 answers").changed_entity_ids,
            ["binary_sensor.front_door"]
        );
        let list = caller
            .command(&ListExposedEntities)
            .await
            .expect("the list");
        assert!(list.is_exposed("light.porch", &Assistant::Conversation));
        assert!(!list.is_exposed("light.porch", &Assistant::CloudAlexa));
        assert!(fake.exposure(PORCH)["conversation"]);

        let validation = caller
            .command(
                &ValidateConfig::triggers(json!([{"trigger": "nonsense"}]))
                    .and_actions(json!([{"event": "fine"}])),
            )
            .await
            .expect("validated");
        let triggers = validation.triggers.expect("the triggers");
        assert!(!triggers.valid);
        assert_eq!(
            triggers.error.as_deref(),
            Some("Invalid trigger 'nonsense' specified at '[0]'")
        );
        assert!(validation.actions.expect("the actions").valid);

        let slug = caller
            .command(&Slugify::new("Back Porch: Ünïcode — 2!"))
            .await
            .expect("a slug");
        assert_eq!(slug.slug, "back_porch_unicode_2");
        fake.set_ha_version("2026.5.1");
        let older = caller.command(&Slugify::new("x")).await.unwrap_err();
        assert_eq!(refusal_code(older.kind()), "unknown_command");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn states_can_be_limited_to_some_entities_or_a_filter() {
    within(async {
        let fake = home();
        let client = fake.connect().await.expect("connecting");
        let listed = LiveStates::start_with(&client, &SubscribeEntities::only(["light.porch"]))
            .await
            .expect("the snapshot");
        assert!(listed.get_raw(PORCH.id()).is_some());
        assert!(listed.get_raw(GARDEN.id()).is_none());

        let filtered = LiveStates::start_with(
            &client,
            &SubscribeEntities::all().filtered(
                EntityFilter::new()
                    .include_domain("light")
                    .exclude_entity("light.garden"),
            ),
        )
        .await
        .expect("the snapshot");
        let mut lights = filtered.watch([PORCH.id(), GARDEN.id(), DOOR.id()]);
        assert!(filtered.get_raw(DOOR.id()).is_none());
        assert!(filtered.get_raw(GARDEN.id()).is_none());
        fake.update_state(DOOR, "on");
        fake.update_state(PORCH, "on");
        let change = lights.next().await.expect("a change").expect("not lagged");
        assert_eq!(change.entity, PORCH.id());

        let raw = client
            .call("subscribe_entities", json!({"entity_ids": "light.garden"}))
            .await;
        assert_eq!(raw, Ok(Value::Null));
        let refused = client
            .subscribe("subscribe_entities", json!({"entity_ids": 5}))
            .await;
        assert_matches!(refused, Err(CallError::Refused(_)));
    })
    .await;
}

async fn doorbell(ha: Ha) -> Result<(), BoxError> {
    ha.wait_until(DOOR.on()).await;
    ha.fire_event("doorbell_pressed", json!({"door": "front"}))
        .await?;
    let greeting = ha.render_template("{{ greeting }}").await?;
    ha.fire_event("greeted", json!({"with": greeting})).await?;
    std::future::pending::<()>().await;
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn an_automation_fires_events_and_renders_templates_through_its_handle() {
    within(async {
        let fake = home();
        fake.render_template_as("{{ greeting }}", json!("hello"));
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .entities(SubscribeEntities::only(["binary_sensor.front_door"]))
            .automation("doorbell", doorbell)
            .build()
            .expect("a runtime");
        let (stop, stopped) = oneshot::channel::<()>();
        let run = tokio::spawn(runtime.run_until(stopped));
        fake.wait_until_subscribed().await;
        fake.update_state(DOOR, "on");
        let pressed = fake.expect_fired_event("doorbell_pressed").await;
        assert_eq!(pressed.data, json!({"door": "front"}));
        let greeted = fake.expect_fired_event("greeted").await;
        assert_eq!(greeted.data, json!({"with": "hello"}));
        drop(stop);
        run.await.expect("the task").expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_dry_run_automation_fires_nothing() {
    within(async {
        let fake = home();
        fake.render_template_as("{{ greeting }}", json!("hello"));
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .dry_run(true)
            .automation("doorbell", doorbell)
            .build()
            .expect("a runtime");
        let (stop, stopped) = oneshot::channel::<()>();
        let run = tokio::spawn(runtime.run_until(stopped));
        fake.wait_until_subscribed().await;
        fake.update_state(DOOR, "on");
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(fake.fired_events(), []);
        assert_eq!(fake.received("render_template"), 1);
        drop(stop);
        run.await.expect("the task").expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_exclusion_is_taken_out_of_the_target_and_its_services() {
    within(async {
        let fake = home();
        fake.place_in_area(PORCH, "front_yard");
        fake.place_in_area(DOOR, "front_yard");
        fake.add_service("light", "turn_on");
        fake.add_service("binary_sensor", "fictional_reset");
        let caller = caller(&fake, Mode::Live).await;
        let target = TargetSelector::new()
            .area("front_yard")
            .entity("light.garden")
            .excluding(
                Exclusion::new()
                    .entity("light.porch")
                    .entity("light.garden"),
            );
        let extracted = caller
            .command(&ExtractFromTarget::new(target.clone()))
            .await
            .expect("extracted");
        assert_eq!(extracted.referenced_entities, ["binary_sensor.front_door"]);
        assert_eq!(extracted.referenced_areas, ["front_yard"]);
        let services = caller
            .command(&GetServicesForTarget::new(target))
            .await
            .expect("the services");
        assert_eq!(services, ["binary_sensor.fictional_reset"]);

        let whole_area = TargetSelector::new()
            .area("front_yard")
            .excluding(Exclusion::new().area("front_yard"));
        let extracted = caller
            .command(&ExtractFromTarget::new(whole_area))
            .await
            .expect("extracted");
        assert_eq!(extracted.referenced_entities, Vec::<String>::new());
        assert_eq!(extracted.referenced_areas, Vec::<String>::new());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_sub_condition_that_decides_wins_over_one_that_fails() {
    within(async {
        let fake = home();
        let caller = caller(&fake, Mode::Live).await;
        let failing = json!({"condition": "numeric_state", "entity_id": "light.porch", "above": 1});
        let off = json!({"condition": "state", "entity_id": "light.porch", "state": "off"});
        let on = json!({"condition": "state", "entity_id": "light.porch", "state": "on"});
        let test = |kind: &str, conditions: [&Value; 2]| {
            TestCondition::new(json!({"condition": kind, "conditions": conditions}))
        };
        for (kind, decider, holds) in [
            ("and", &on, false),
            ("or", &off, true),
            ("not", &off, false),
        ] {
            let answer = caller.command(&test(kind, [&failing, decider])).await;
            assert_eq!(answer.expect("decided").result, holds, "{kind}");
        }
        for (kind, other) in [("and", &off), ("or", &on), ("not", &on)] {
            let error = caller
                .command(&test(kind, [&failing, other]))
                .await
                .unwrap_err();
            assert_eq!(refusal_code(error.kind()), "home_assistant_error", "{kind}");
            assert_eq!(
                error.refusal().expect("a refusal").message,
                format!(
                    "In '{kind}' (item 1 of 2):\n  In 'numeric_state':\n    In 'numeric_state' \
                     condition: entity light.porch state 'off' cannot be processed as a number"
                ),
            );
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_display_list_and_the_manifests_are_answered_under_their_real_names() {
    within(async {
        let fake = home();
        fake.place_in_area(PORCH, "front_yard");
        let caller = caller(&fake, Mode::Live).await;
        let all = caller
            .command(&ListEntitiesForDisplay::all())
            .await
            .expect("the list");
        assert_eq!(all.entities.len(), 4);
        let porch = all
            .entities
            .iter()
            .find(|entity| entity.entity_id == "light.porch")
            .expect("the porch");
        assert_eq!(porch.area_id.as_deref(), Some("front_yard"));
        assert_eq!(porch.next_name_part.as_deref(), Some("area"));
        assert_eq!(porch.name.as_deref(), Some("Porch"));
        let lights = caller
            .command(
                &ListEntitiesForDisplay::all().filtered(
                    EntityFilter::new()
                        .include_domain("light")
                        .exclude_entity("light.garden"),
                ),
            )
            .await
            .expect("the lights");
        let ids: Vec<&str> = lights
            .entities
            .iter()
            .map(|entity| entity.entity_id.as_str())
            .collect();
        assert_eq!(ids, ["light.porch"]);
        let door = caller
            .command(&ListEntitiesForDisplay::only(["binary_sensor.front_door"]))
            .await
            .expect("the door");
        assert_eq!(door.entities.len(), 1);

        let every = caller.command(&ManifestList::loaded()).await.expect("all");
        let none_named = caller
            .command(&ManifestList::of(Vec::<String>::new()))
            .await
            .expect("an empty list");
        assert_eq!(every, none_named);
        assert!(every.iter().any(|manifest| manifest.domain == "light"));
    })
    .await;
}
