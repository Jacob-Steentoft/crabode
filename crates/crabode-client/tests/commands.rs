//! The typed commands against a scripted Home Assistant: the frames they send, the results and
//! events as Home Assistant 2025.12 and 2026.12 send them, and refusals. Every entity and value
//! is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use crabode_client::command::{
    Assistant, CallService, Command, ConditionEvent, CurrentUser, EntityFilter, EntitySource,
    Exclusion, ExecuteScript, ExplainTarget, ExposeEntities, ExtractFromTarget, FireEvent,
    FromEvent, GetConditionsForTarget, GetConfig, GetPanels, GetServices, GetServicesForTarget,
    GetStates, GetTriggersForTarget, HaEvent, IntegrationDescriptions, IntegrationSetupInfo,
    IntegrationWait, ListEntitiesForDisplay, ListExposedEntities, ManifestGet, ManifestList,
    RenderTemplate, Slugify, SubscribeCommand, SubscribeCondition, SubscribeEntities,
    SubscribeEvents, SubscribeTrigger, TargetSelector, TemplateEvent, TestCondition, TriggerEvent,
    ValidateConfig,
};
use crabode_client::{CallError, Client, ErrorCode, Refusal, Translation};
use futures_util::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::{Map, Value, json};
use tokio::io::DuplexStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

const TOKEN: &str = "test-token";
const LIMIT: Duration = Duration::from_secs(20);

struct Server {
    ws: WebSocketStream<DuplexStream>,
}

impl Server {
    async fn send(&mut self, frame: Value) {
        self.ws
            .send(Message::text(frame.to_string()))
            .await
            .unwrap();
    }

    async fn receive(&mut self) -> Value {
        loop {
            if let Message::Text(text) = self.ws.next().await.unwrap().unwrap() {
                return serde_json::from_str(text.as_str()).unwrap();
            }
        }
    }
}

async fn connect() -> (Client, Server) {
    let (client_end, server_end) = tokio::io::duplex(256 * 1024);
    let server = async {
        let mut server = Server {
            ws: tokio_tungstenite::accept_async(server_end).await.unwrap(),
        };
        server
            .send(json!({"type": "auth_required", "ha_version": "2026.12.2"}))
            .await;
        server.receive().await;
        server
            .send(json!({"type": "auth_ok", "ha_version": "2026.12.2"}))
            .await;
        let features = server.receive().await;
        assert_eq!(features["type"], "supported_features");
        server
            .send(json!({"id": 1, "type": "result", "success": true, "result": null}))
            .await;
        server
    };
    let (client, server) = tokio::join!(Client::connect_over(client_end, TOKEN), server);
    (client.unwrap(), server)
}

fn map(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        other => panic!("not an object: {other}"),
    }
}

/// The frame a command becomes, without the `id`.
fn frame<C: Serialize>(command_type: &str, command: &C) -> Value {
    let mut fields = match serde_json::to_value(command).unwrap() {
        Value::Null => Map::new(),
        Value::Object(fields) => fields,
        other => panic!("a command must be an object: {other}"),
    };
    fields.insert("type".to_owned(), command_type.into());
    Value::Object(fields)
}

fn command_frame<C: Command>(command: &C) -> Value {
    frame(C::TYPE, command)
}

fn subscribe_frame<C: SubscribeCommand>(command: &C) -> Value {
    frame(C::TYPE, command)
}

/// Sends `command`, checks that the server got `expected` (with an id), answers with `reply`
/// (the whole message but the id) and returns what the client made of it.
async fn exchange<C: Command>(
    client: &Client,
    server: &mut Server,
    command: &C,
    expected: Value,
    reply: Value,
) -> Result<C::Output, CallError> {
    tokio::time::timeout(LIMIT, async {
        let (result, ()) = tokio::join!(client.send(command), async {
            let mut got = server.receive().await;
            let id = got.as_object_mut().unwrap().remove("id").unwrap();
            assert_eq!(got, expected);
            let mut reply = map(reply);
            reply.insert("id".to_owned(), id);
            server.send(Value::Object(reply)).await;
        });
        result
    })
    .await
    .unwrap()
}

fn ok(result: &Value) -> Value {
    json!({"type": "result", "success": true, "result": result})
}

fn error(error: &Value) -> Value {
    json!({"type": "result", "success": false, "error": error})
}

#[test]
fn every_command_is_the_frame_home_assistant_expects() {
    let porch = TargetSelector::new().area("porch").entity("light.hall");
    let cases = [
        (command_frame(&GetConfig), json!({"type": "get_config"})),
        (command_frame(&GetStates), json!({"type": "get_states"})),
        (command_frame(&GetServices), json!({"type": "get_services"})),
        (command_frame(&GetPanels), json!({"type": "get_panels"})),
        (
            command_frame(&CurrentUser),
            json!({"type": "auth/current_user"}),
        ),
        (
            command_frame(&FireEvent::new("doorbell_pressed")),
            json!({"type": "fire_event", "event_type": "doorbell_pressed"}),
        ),
        (
            command_frame(&FireEvent::new("doorbell_pressed").data(map(json!({"times": 2})))),
            json!({"type": "fire_event", "event_type": "doorbell_pressed", "event_data": {"times": 2}}),
        ),
        (
            command_frame(&CallService::new("light", "turn_on")),
            json!({"type": "call_service", "domain": "light", "service": "turn_on"}),
        ),
        (
            command_frame(
                &CallService::new("weather", "get_forecasts")
                    .data(map(json!({"type": "daily"})))
                    .target(TargetSelector::entities(["weather.home"]))
                    .return_response(),
            ),
            json!({
                "type": "call_service",
                "domain": "weather",
                "service": "get_forecasts",
                "service_data": {"type": "daily"},
                "target": {"entity_id": ["weather.home"]},
                "return_response": true,
            }),
        ),
        (
            command_frame(
                &ExecuteScript::new(json!([{"action": "light.turn_on"}]))
                    .variables(map(json!({"level": 3}))),
            ),
            json!({
                "type": "execute_script",
                "sequence": [{"action": "light.turn_on"}],
                "variables": {"level": 3},
            }),
        ),
        (
            command_frame(&TestCondition::new(json!({"condition": "state"}))),
            json!({"type": "test_condition", "condition": {"condition": "state"}}),
        ),
        (
            command_frame(&ValidateConfig::triggers(json!({"trigger": "sun"}))),
            json!({"type": "validate_config", "triggers": {"trigger": "sun"}}),
        ),
        (
            command_frame(
                &ValidateConfig::conditions(json!([]))
                    .and_actions(json!({"delay": 1}))
                    .and_triggers(json!([])),
            ),
            json!({"type": "validate_config", "triggers": [], "conditions": [], "actions": {"delay": 1}}),
        ),
        (
            command_frame(&Slugify::new("Living Room")),
            json!({"type": "slugify", "text": "Living Room"}),
        ),
        (
            command_frame(&EntitySource),
            json!({"type": "entity/source"}),
        ),
        (
            command_frame(&ManifestList::loaded()),
            json!({"type": "manifest/list"}),
        ),
        (
            command_frame(&ManifestList::of(["hue", "mqtt"])),
            json!({"type": "manifest/list", "integrations": ["hue", "mqtt"]}),
        ),
        (
            command_frame(&ManifestGet::new("hue")),
            json!({"type": "manifest/get", "integration": "hue"}),
        ),
        (
            command_frame(&IntegrationSetupInfo),
            json!({"type": "integration/setup_info"}),
        ),
        (
            command_frame(&IntegrationWait::new("mqtt")),
            json!({"type": "integration/wait", "domain": "mqtt"}),
        ),
        (
            command_frame(&IntegrationDescriptions),
            json!({"type": "integration/descriptions"}),
        ),
        (
            command_frame(&ExtractFromTarget::new(porch.clone())),
            json!({"type": "extract_from_target", "target": {"entity_id": ["light.hall"], "area_id": ["porch"]}}),
        ),
        (
            command_frame(
                &ExtractFromTarget::new(porch.clone())
                    .expand_groups()
                    .with_secondary_entities(),
            ),
            json!({
                "type": "extract_from_target",
                "target": {"entity_id": ["light.hall"], "area_id": ["porch"]},
                "expand_group": true,
                "primary_entities_only": false,
            }),
        ),
        (
            command_frame(&ExplainTarget::new(
                TargetSelector::new()
                    .floor("upstairs")
                    .label("night")
                    .device("0123abcd")
                    .excluding(Exclusion::new().area("attic").entity("light.attic")),
            )),
            json!({
                "type": "explain_target",
                "target": {
                    "device_id": ["0123abcd"],
                    "floor_id": ["upstairs"],
                    "label_id": ["night"],
                    "exclude": {"entity_id": ["light.attic"], "area_id": ["attic"]},
                },
            }),
        ),
        (
            command_frame(&ExplainTarget::new(TargetSelector::new()).without_expanding_groups()),
            json!({"type": "explain_target", "target": {}, "expand_group": false}),
        ),
        (
            command_frame(&GetTriggersForTarget::new(porch.clone())),
            json!({"type": "get_triggers_for_target", "target": {"entity_id": ["light.hall"], "area_id": ["porch"]}}),
        ),
        (
            command_frame(&GetConditionsForTarget::new(porch.clone()).without_expanding_groups()),
            json!({
                "type": "get_conditions_for_target",
                "target": {"entity_id": ["light.hall"], "area_id": ["porch"]},
                "expand_group": false,
            }),
        ),
        (
            command_frame(&GetServicesForTarget::new(porch)),
            json!({"type": "get_services_for_target", "target": {"entity_id": ["light.hall"], "area_id": ["porch"]}}),
        ),
        (
            command_frame(&ListEntitiesForDisplay::all()),
            json!({"type": "config/entity_registry/list_for_display"}),
        ),
        (
            command_frame(
                &ListEntitiesForDisplay::only(["light.porch"])
                    .filtered(EntityFilter::new().exclude_domain("sensor")),
            ),
            json!({
                "type": "config/entity_registry/list_for_display",
                "entity_ids": ["light.porch"],
                "exclude": {"domains": ["sensor"]},
            }),
        ),
        (
            command_frame(&ListExposedEntities),
            json!({"type": "homeassistant/expose_entity/list"}),
        ),
        (
            command_frame(&ExposeEntities::expose(
                ["light.porch"],
                [Assistant::Conversation, Assistant::CloudAlexa],
            )),
            json!({
                "type": "homeassistant/expose_entity",
                "assistants": ["conversation", "cloud.alexa"],
                "entity_ids": ["light.porch"],
                "should_expose": true,
            }),
        ),
        (
            command_frame(&ExposeEntities::unexpose(
                ["light.porch"],
                [Assistant::CloudGoogleAssistant],
            )),
            json!({
                "type": "homeassistant/expose_entity",
                "assistants": ["cloud.google_assistant"],
                "entity_ids": ["light.porch"],
                "should_expose": false,
            }),
        ),
        (
            subscribe_frame(&SubscribeEvents::all()),
            json!({"type": "subscribe_events"}),
        ),
        (
            subscribe_frame(&SubscribeEvents::of("state_changed")),
            json!({"type": "subscribe_events", "event_type": "state_changed"}),
        ),
        (
            subscribe_frame(
                &SubscribeTrigger::new(json!({"trigger": "sun", "event": "sunset"}))
                    .variables(map(json!({"room": "porch"}))),
            ),
            json!({
                "type": "subscribe_trigger",
                "trigger": {"trigger": "sun", "event": "sunset"},
                "variables": {"room": "porch"},
            }),
        ),
        (
            subscribe_frame(&SubscribeEntities::all()),
            json!({"type": "subscribe_entities"}),
        ),
        (
            subscribe_frame(
                &SubscribeEntities::only(["light.porch", "light.hall"]).filtered(
                    EntityFilter::new()
                        .include_domain("light")
                        .include_glob("light.*_spot")
                        .include_entity("light.porch")
                        .exclude_entity("light.hall")
                        .exclude_glob("light.attic_*"),
                ),
            ),
            json!({
                "type": "subscribe_entities",
                "entity_ids": ["light.porch", "light.hall"],
                "include": {"domains": ["light"], "entity_globs": ["light.*_spot"], "entities": ["light.porch"]},
                "exclude": {"entity_globs": ["light.attic_*"], "entities": ["light.hall"]},
            }),
        ),
        (
            subscribe_frame(&RenderTemplate::new("{{ 1 + 1 }}")),
            json!({"type": "render_template", "template": "{{ 1 + 1 }}"}),
        ),
        (
            subscribe_frame(
                &RenderTemplate::new("{{ x }}")
                    .variables(map(json!({"x": 1})))
                    .timeout(Duration::from_millis(1500))
                    .strict()
                    .report_errors(),
            ),
            json!({
                "type": "render_template",
                "template": "{{ x }}",
                "variables": {"x": 1},
                "timeout": 1.5,
                "strict": true,
                "report_errors": true,
            }),
        ),
        (
            subscribe_frame(&SubscribeCondition::new(json!({"condition": "sun"}))),
            json!({"type": "subscribe_condition", "condition": {"condition": "sun"}}),
        ),
    ];
    for (got, expected) in cases {
        assert_eq!(got, expected);
    }
}

#[tokio::test]
async fn results_are_read_as_home_assistant_sends_them() {
    let (client, mut server) = connect().await;

    let config = exchange(
        &client,
        &mut server,
        &GetConfig,
        json!({"type": "get_config"}),
        ok(&json!({
            "allowlist_external_dirs": [], "components": ["light", "light.demo"],
            "config_dir": "/config", "country": "DE", "currency": "EUR", "debug": false,
            "elevation": 40, "external_url": null, "internal_url": null, "language": "en",
            "latitude": 52.5, "location_name": "Fictional home", "logging": {}, "longitude": 13.4,
            "radius": 100, "recovery_mode": false, "safe_mode": false, "state": "RUNNING",
            "time_zone": "Europe/Berlin", "unit_system": {"temperature": "°C", "length": "km"},
            "version": "2026.12.2", "whitelist_external_dirs": [],
        })),
    )
    .await
    .unwrap();
    assert_eq!(config.state.as_deref(), Some("RUNNING"));
    assert_eq!(config.time_zone.as_deref(), Some("Europe/Berlin"));
    assert_eq!(config.elevation, Some(40.0));
    assert_eq!(config.unit_system["temperature"], "°C");
    assert_eq!(config.components, ["light", "light.demo"]);
    assert_eq!(config.other["config_dir"], "/config");
    assert!(!config.other.contains_key("state"));

    let states = exchange(
        &client,
        &mut server,
        &GetStates,
        json!({"type": "get_states"}),
        ok(&json!([{
            "entity_id": "light.porch", "state": "on", "attributes": {"brightness": 128},
            "last_changed": "2026-12-01T10:00:00+00:00", "last_reported": "2026-12-01T10:00:00+00:00",
            "last_updated": "2026-12-01T10:00:00+00:00",
            "context": {"id": "01JFICTIONAL", "parent_id": null, "user_id": null},
        }])),
    )
    .await
    .unwrap();
    assert_eq!(states[0].entity_id, "light.porch");
    assert_eq!(states[0].attributes["brightness"], 128);
    assert_eq!(
        states[0].context.as_ref().unwrap().id.as_deref(),
        Some("01JFICTIONAL")
    );

    let panels = exchange(
        &client,
        &mut server,
        &GetPanels,
        json!({"type": "get_panels"}),
        ok(&json!({
            "lovelace": {
                "component_name": "lovelace", "icon": null, "title": null, "default_visible": true,
                "config": {"mode": "storage"}, "url_path": "lovelace", "require_admin": false,
                "config_panel_domain": null, "show_in_sidebar": true,
            },
        })),
    )
    .await
    .unwrap();
    assert_eq!(panels["lovelace"].url_path.as_deref(), Some("lovelace"));
    assert_eq!(panels["lovelace"].other["show_in_sidebar"], true);

    let user = exchange(
        &client,
        &mut server,
        &CurrentUser,
        json!({"type": "auth/current_user"}),
        ok(&json!({
            "id": "0123456789abcdef", "name": "Robin", "is_owner": false, "is_admin": true,
            "credentials": [{"auth_provider_type": "homeassistant", "auth_provider_id": null}],
            "mfa_modules": [{"id": "totp", "name": "Authenticator app", "enabled": false}],
        })),
    )
    .await
    .unwrap();
    assert!(user.is_admin);
    assert_eq!(
        user.credentials[0].auth_provider_type.as_deref(),
        Some("homeassistant")
    );
    assert!(!user.mfa_modules[0].enabled);

    let fired = exchange(
        &client,
        &mut server,
        &FireEvent::new("doorbell_pressed"),
        json!({"type": "fire_event", "event_type": "doorbell_pressed"}),
        ok(&json!({"context": {"id": "01JFIRED", "parent_id": null, "user_id": "0123"}})),
    )
    .await
    .unwrap();
    assert_eq!(fired.context.id.as_deref(), Some("01JFIRED"));
    assert_eq!(fired.context.user_id.as_deref(), Some("0123"));

    let script = exchange(
        &client,
        &mut server,
        &ExecuteScript::new(json!({"stop": "done", "response_variable": "r"})),
        json!({"type": "execute_script", "sequence": {"stop": "done", "response_variable": "r"}}),
        ok(&json!({"context": {"id": "01JSCRIPT"}, "response": {"level": 3}})),
    )
    .await
    .unwrap();
    assert_eq!(script.response, Some(json!({"level": 3})));

    // 2025.12 sends no `template_errors`; 2026.6 and later do.
    let tested = exchange(
        &client,
        &mut server,
        &TestCondition::new(json!({"condition": "state"})),
        json!({"type": "test_condition", "condition": {"condition": "state"}}),
        ok(&json!({"result": true})),
    )
    .await
    .unwrap();
    assert!(tested.result && tested.template_errors.is_empty());

    // 2025.12 sends no `errors`; 2026.12 does.
    let validated = exchange(
        &client,
        &mut server,
        &ValidateConfig::triggers(json!({"trigger": "nonsense"})).and_actions(json!([])),
        json!({"type": "validate_config", "triggers": {"trigger": "nonsense"}, "actions": []}),
        ok(&json!({
            "triggers": {
                "valid": false,
                "error": "Invalid trigger 'nonsense' specified",
                "errors": [{
                    "message": "Invalid trigger 'nonsense' specified", "path": [0, "trigger"],
                    "code": null, "translation_key": null, "translation_domain": null,
                    "translation_placeholders": {},
                }],
            },
            "actions": {"valid": true, "error": null},
        })),
    )
    .await
    .unwrap();
    let triggers = validated.triggers.unwrap();
    assert!(!triggers.valid);
    assert_eq!(triggers.errors[0].path, [json!(0), json!("trigger")]);
    assert!(validated.actions.unwrap().valid);
    assert!(validated.conditions.is_none());

    let extracted = exchange(
        &client,
        &mut server,
        &ExtractFromTarget::new(TargetSelector::new().area("porch").label("missing_label")),
        json!({"type": "extract_from_target", "target": {"area_id": ["porch"], "label_id": ["missing_label"]}}),
        ok(&json!({
            "referenced_entities": ["light.porch"], "referenced_devices": [],
            "referenced_areas": ["porch"], "missing_devices": [], "missing_areas": [],
            "missing_floors": [], "missing_labels": ["missing_label"],
        })),
    )
    .await
    .unwrap();
    assert_eq!(extracted.referenced_entities, ["light.porch"]);
    assert_eq!(extracted.missing_labels, ["missing_label"]);

    let explained = exchange(
        &client,
        &mut server,
        &ExplainTarget::new(TargetSelector::new().area("porch")),
        json!({"type": "explain_target", "target": {"area_id": ["porch"]}}),
        ok(&json!({
            "includes": [{
                "type": "area_id", "id": "porch", "entities": ["light.porch"],
                "referenced_areas": ["porch"], "referenced_devices": [],
            }],
            "excludes": [{
                "type": "entity_id", "id": "light.porch_spot",
                "removed": [{"type": "area_id", "id": "porch", "entities": ["light.porch_spot"]}],
            }],
        })),
    )
    .await
    .unwrap();
    assert_eq!(explained.includes[0].item.kind, "area_id");
    assert_eq!(explained.includes[0].item.entities, ["light.porch"]);
    assert_eq!(
        explained.excludes[0].removed[0].entities,
        ["light.porch_spot"]
    );

    let services = exchange(
        &client,
        &mut server,
        &GetServicesForTarget::new(TargetSelector::entities(["light.porch"])),
        json!({"type": "get_services_for_target", "target": {"entity_id": ["light.porch"]}}),
        ok(&json!(["light.toggle", "light.turn_off", "light.turn_on"])),
    )
    .await
    .unwrap();
    assert_eq!(services.len(), 3);

    let display = exchange(
        &client,
        &mut server,
        &ListEntitiesForDisplay::all(),
        json!({"type": "config/entity_registry/list_for_display"}),
        ok(&json!({
            "entity_categories": {"0": "config", "1": "diagnostic"},
            "entities": [
                {"ei": "light.porch", "pl": "demo", "lb": [], "ai": "porch", "np": "area", "en": "Porch"},
                {"ei": "sensor.porch_battery", "pl": "demo", "lb": ["night"], "ec": 1, "hb": true, "dp": 0, "hn": true},
            ],
        })),
    )
    .await
    .unwrap();
    assert_eq!(display.entities[0].area_id.as_deref(), Some("porch"));
    assert_eq!(display.category(&display.entities[0]), None);
    assert_eq!(display.category(&display.entities[1]), Some("diagnostic"));
    assert!(display.entities[1].hidden);
    assert_eq!(display.entities[0].next_name_part.as_deref(), Some("area"));
    assert_eq!(display.entities[1].next_name_part, None);
    assert_eq!(display.entities[1].other["hn"], true);

    let exposed = exchange(
        &client,
        &mut server,
        &ListExposedEntities,
        json!({"type": "homeassistant/expose_entity/list"}),
        ok(&json!({"exposed_entities": {"light.porch": {"conversation": true}}})),
    )
    .await
    .unwrap();
    assert!(exposed.is_exposed("light.porch", &Assistant::Conversation));
    assert!(!exposed.is_exposed("light.porch", &Assistant::CloudAlexa));
    assert!(!exposed.is_exposed("light.hall", &Assistant::Conversation));
    let by_name = Assistant::Other("conversation".to_owned());
    assert!(exposed.is_exposed("light.porch", &by_name));

    // 2026.11 and later say what changed; 2025.12 answers `null`.
    let expose = ExposeEntities::expose(["light.porch"], [Assistant::Conversation]);
    let expected = command_frame(&expose);
    let changed = exchange(
        &client,
        &mut server,
        &expose,
        expected.clone(),
        ok(&json!({"changed_entity_ids": ["light.porch"]})),
    )
    .await
    .unwrap();
    assert_eq!(changed.unwrap().changed_entity_ids, ["light.porch"]);
    let older = exchange(&client, &mut server, &expose, expected, ok(&Value::Null))
        .await
        .unwrap();
    assert_eq!(older, None);

    let slug = exchange(
        &client,
        &mut server,
        &Slugify::new("Living Room"),
        json!({"type": "slugify", "text": "Living Room"}),
        ok(&json!({"slug": "living_room"})),
    )
    .await
    .unwrap();
    assert_eq!(slug.slug, "living_room");

    let sources = exchange(
        &client,
        &mut server,
        &EntitySource,
        json!({"type": "entity/source"}),
        ok(&json!({"light.porch": {"domain": "demo"}})),
    )
    .await
    .unwrap();
    assert_eq!(sources["light.porch"].domain, "demo");

    let manifest = exchange(
        &client,
        &mut server,
        &ManifestGet::new("demo"),
        json!({"type": "manifest/get", "integration": "demo"}),
        ok(&json!({"domain": "demo", "name": "Demo", "codeowners": [], "is_built_in": true})),
    )
    .await
    .unwrap();
    assert_eq!(manifest.name.as_deref(), Some("Demo"));
    assert_eq!(manifest.other["codeowners"], json!([]));

    let waited = exchange(
        &client,
        &mut server,
        &IntegrationWait::new("mqtt"),
        json!({"type": "integration/wait", "domain": "mqtt"}),
        ok(&json!({"integration_loaded": true})),
    )
    .await
    .unwrap();
    assert!(waited.integration_loaded);

    let services = exchange(
        &client,
        &mut server,
        &GetServices,
        json!({"type": "get_services"}),
        ok(&json!({"light": {"turn_on": {
            "name": "Turn on", "description": "Turns lights on.", "fields": {"brightness": {}},
            "target": {"entity": [{"domain": ["light"]}]},
        }}})),
    )
    .await
    .unwrap();
    let turn_on = &services["light"]["turn_on"];
    assert_eq!(turn_on.name.as_deref(), Some("Turn on"));
    assert!(turn_on.target.is_some() && turn_on.response.is_none());
}

#[tokio::test]
async fn a_refusal_keeps_the_code_the_message_and_the_translation() {
    let (client, mut server) = connect().await;
    let fire = FireEvent::new("doorbell_pressed");
    let expected = command_frame(&fire);

    let refused = exchange(
        &client,
        &mut server,
        &fire,
        expected.clone(),
        error(&json!({
            "code": "service_validation_error",
            "message": "Option 'custom' is not a supported mode.",
            "translation_key": "unsupported_mode",
            "translation_placeholders": {"mode": "custom"},
            "translation_domain": "kitchen_sink",
        })),
    )
    .await
    .unwrap_err();
    let refusal = refused.refusal().unwrap();
    assert_eq!(refusal.code, ErrorCode::ServiceValidationError);
    assert_eq!(refusal.message, "Option 'custom' is not a supported mode.");
    assert_eq!(
        refusal.translation,
        Some(Box::new(
            Translation::new("kitchen_sink", "unsupported_mode").placeholder("mode", "custom")
        ))
    );
    assert_eq!(refused.code(), Some(&ErrorCode::ServiceValidationError));
    assert_eq!(
        refused.to_string(),
        "Home Assistant refused the command: Option 'custom' is not a supported mode. \
         (service_validation_error)"
    );

    // Home Assistant may send `null` for the domain and the placeholders.
    let refused = exchange(
        &client,
        &mut server,
        &fire,
        expected.clone(),
        error(&json!({
            "code": "home_assistant_error", "message": "Failed",
            "translation_key": "failed", "translation_placeholders": null, "translation_domain": null,
        })),
    )
    .await
    .unwrap_err();
    let translation = refused.refusal().unwrap().translation.clone().unwrap();
    assert_eq!(translation.key, "failed");
    assert_eq!(translation.domain, None);
    assert!(translation.placeholders.is_empty());

    // Without a translation key there is no translation.
    let refused = exchange(
        &client,
        &mut server,
        &fire,
        expected,
        error(&json!({"code": "unauthorized", "message": "Unauthorized"})),
    )
    .await
    .unwrap_err();
    assert_eq!(
        refused,
        CallError::Refused(Refusal::new(ErrorCode::Unauthorized, "Unauthorized"))
    );
}

#[test]
fn error_codes_are_the_ones_of_home_assistant_and_any_other() {
    for code in [
        "id_reuse",
        "invalid_format",
        "not_allowed",
        "not_found",
        "not_supported",
        "home_assistant_error",
        "service_validation_error",
        "unknown_command",
        "unknown_error",
        "unauthorized",
        "timeout",
        "template_error",
    ] {
        let parsed = ErrorCode::from(code);
        assert!(!matches!(parsed, ErrorCode::Other(_)), "{code}");
        assert_eq!(parsed.as_str(), code);
        assert_eq!(parsed, code);
    }
    assert_eq!(
        ErrorCode::from("cloud_not_connected"),
        ErrorCode::Other("cloud_not_connected".to_owned())
    );
    assert_eq!(ErrorCode::from("").as_str(), "");
    let by_name = ErrorCode::Other("not_found".to_owned());
    assert_eq!(by_name, ErrorCode::NotFound);
    assert_eq!(
        std::collections::BTreeSet::from([by_name, ErrorCode::NotFound]).len(),
        1
    );
    assert_eq!(
        std::collections::HashSet::from([
            ErrorCode::Other("timeout".to_owned()),
            ErrorCode::Timeout
        ])
        .len(),
        1
    );
    assert_eq!(
        Assistant::Other("cloud.alexa".to_owned()),
        Assistant::CloudAlexa
    );

    let refusal = Refusal::new(ErrorCode::NotFound, "Service light.fly not found.")
        .with_translation(
            Translation::new("homeassistant", "service_not_found")
                .placeholder("domain", "light")
                .placeholder("service", "fly"),
        );
    assert_eq!(
        refusal.to_json(),
        json!({
            "code": "not_found",
            "message": "Service light.fly not found.",
            "translation_key": "service_not_found",
            "translation_domain": "homeassistant",
            "translation_placeholders": {"domain": "light", "service": "fly"},
        })
    );
}

#[tokio::test]
async fn a_result_that_does_not_fit_is_reported_without_quoting_it() {
    let (client, mut server) = connect().await;
    let result = exchange(
        &client,
        &mut server,
        &Slugify::new("x"),
        json!({"type": "slugify", "text": "x"}),
        ok(&json!({"slug": {"private": "a secret value"}})),
    )
    .await;
    let Err(CallError::InvalidResult(reason)) = result else {
        panic!("{result:?}");
    };
    assert!(reason.contains("slugify"), "{reason}");
    assert!(!reason.contains("secret"), "{reason}");

    let result = exchange(
        &client,
        &mut server,
        &IntegrationSetupInfo,
        json!({"type": "integration/setup_info"}),
        ok(&json!([{"domain": "demo"}])),
    )
    .await;
    assert!(
        matches!(&result, Err(CallError::InvalidResult(reason)) if reason.contains("seconds")),
        "{result:?}"
    );
}

#[tokio::test]
async fn a_typed_subscription_reads_its_events_and_unsubscribes_when_dropped() {
    let (client, mut server) = connect().await;
    let command = RenderTemplate::new("{{ states('sensor.porch_temperature') }}").report_errors();
    let (rendered, id) = tokio::join!(client.subscribe_to(&command), async {
        let got = server.receive().await;
        assert_eq!(got["type"], "render_template");
        let id = got["id"].as_u64().unwrap();
        server
            .send(json!({"id": id, "type": "result", "success": true, "result": null}))
            .await;
        server
            .send(json!([
                {"id": id, "type": "event", "event": {
                    "result": 21.5,
                    "listeners": {"all": false, "entities": ["sensor.porch_temperature"], "domains": [], "time": false},
                }},
                {"id": id, "type": "event", "event": {"error": "'x' is undefined", "level": "WARNING"}},
                {"id": id, "type": "event", "event": {"something": "new"}},
            ]))
            .await;
        id
    });
    let mut rendered = rendered.unwrap();
    let TemplateEvent::Rendered { result, listeners } = rendered.next().await.unwrap().unwrap()
    else {
        panic!("not a rendering");
    };
    assert_eq!(result, json!(21.5));
    assert_eq!(listeners.entities, ["sensor.porch_temperature"]);
    assert_eq!(
        rendered.next().await.unwrap().unwrap(),
        TemplateEvent::Error {
            error: "'x' is undefined".to_owned(),
            level: Some("WARNING".to_owned()),
        }
    );
    assert_eq!(
        rendered.next().await.unwrap().unwrap(),
        TemplateEvent::Unknown(json!({"something": "new"}))
    );

    drop(rendered);
    let unsubscribe = server.receive().await;
    assert_eq!(unsubscribe["type"], "unsubscribe_events");
    assert_eq!(unsubscribe["subscription"], id);
}

#[tokio::test]
async fn a_refused_subscription_carries_its_refusal() {
    let (client, mut server) = connect().await;
    let command = SubscribeEvents::of("call_service");
    let (subscribed, ()) = tokio::join!(client.subscribe_to(&command), async {
        let got = server.receive().await;
        let id = got["id"].clone();
        server
            .send(json!({"id": id, "type": "result", "success": false,
                    "error": {"code": "unauthorized", "message": "Unauthorized"}}))
            .await;
    });
    assert_eq!(
        subscribed.unwrap_err().code(),
        Some(&ErrorCode::Unauthorized)
    );
}

#[test]
fn events_of_every_shape_are_read_without_failing() {
    let event = HaEvent::from_event(json!({
        "event_type": "doorbell_pressed", "data": {"times": 2}, "origin": "LOCAL",
        "time_fired": "2026-12-01T10:00:00+00:00", "context": {"id": "01J", "parent_id": null, "user_id": null},
    }));
    assert_eq!(event.event_type, "doorbell_pressed");
    assert_eq!(event.data, json!({"times": 2}));
    assert_eq!(event.context.unwrap().id.as_deref(), Some("01J"));
    let odd = HaEvent::from_event(json!(["not", "an", "event"]));
    assert_eq!(odd.event_type, "");
    assert_eq!(odd.data, json!(["not", "an", "event"]));

    let fired = TriggerEvent::from_event(json!({
        "variables": {"trigger": {"platform": "sun"}}, "context": {"id": "01K"},
    }));
    assert_eq!(fired.variables["trigger"]["platform"], "sun");
    assert_eq!(fired.context.unwrap().id.as_deref(), Some("01K"));
    let bare = TriggerEvent::from_event(json!({"variables": {}, "context": null}));
    assert_eq!(bare.context, None);

    assert_eq!(
        ConditionEvent::from_event(json!({"result": false})),
        ConditionEvent::Result {
            holds: false,
            template_errors: Vec::new()
        }
    );
    assert_eq!(
        ConditionEvent::from_event(json!({"error": "no such entity", "template_errors": ["x"]})),
        ConditionEvent::Error {
            error: "no such entity".to_owned(),
            template_errors: vec![json!("x")]
        }
    );
    assert_eq!(
        ConditionEvent::from_event(Value::Null),
        ConditionEvent::Unknown(Value::Null)
    );
    assert_eq!(
        TemplateEvent::from_event(json!({"result": "on"})),
        TemplateEvent::Rendered {
            result: json!("on"),
            listeners: serde_json::from_value(json!({})).unwrap(),
        }
    );
}

#[test]
fn a_target_reads_one_id_or_a_list() {
    let target: TargetSelector = serde_json::from_value(json!({
        "entity_id": "light.porch", "area_id": ["porch", "hall"], "floor_id": null,
    }))
    .unwrap();
    assert_eq!(target.entity_id, ["light.porch"]);
    assert_eq!(target.area_id, ["porch", "hall"]);
    assert!(target.floor_id.is_empty() && !target.is_empty());
    assert!(TargetSelector::new().is_empty());
}
