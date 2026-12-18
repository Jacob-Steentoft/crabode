//! The typed WebSocket commands against a real Home Assistant: does it accept each request as
//! the types write it, and does each answer read into the types?
//!
//! `#[ignore]`d, and they do nothing unless `CRABODE_TEST_HA_URL` is set. Use a **throwaway**
//! Home Assistant with one `input_boolean.test_flag`, as for `real_home_assistant.rs`:
//!
//! ```text
//! CRABODE_TEST_HA_URL=http://127.0.0.1:18123 CRABODE_TEST_HA_TOKEN_FILE=/path/to/token-file \
//! cargo test -p crabode-runtime --all-features --test real_commands -- --ignored --test-threads=1
//! ```
//!
//! What they change (an exposure, the helper) they put back. The token is read from a file and
//! never printed; the address must be on `127.0.0.1` and not port 8123.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr
)]

use std::time::Duration;

use crabode_client::command::{
    Assistant, ConditionEvent, CurrentUser, EntityFilter, EntitySource, Exclusion, ExecuteScript,
    ExplainTarget, ExposeEntities, ExtractFromTarget, FireEvent, GetConditionsForTarget, GetConfig,
    GetPanels, GetServices, GetServicesForTarget, GetStates, GetTriggersForTarget,
    IntegrationDescriptions, IntegrationSetupInfo, IntegrationWait, ListEntitiesForDisplay,
    ListExposedEntities, ManifestGet, ManifestList, RenderTemplate, Slugify, SubscribeCondition,
    SubscribeEntities, SubscribeEvents, TargetSelector, TestCondition, ValidateConfig,
};
use crabode_client::{Client, ErrorCode};
use crabode_runtime::call::{CommandErrorKind, Mode};
use crabode_runtime::runtime::BoxError;
use crabode_runtime::{Caller, Ha, LiveStates, Runtime};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(20);
const FLAG: &str = "input_boolean.test_flag";
const FICTIONAL: &str = "light.crabode_fictional_porch";

struct Env {
    url: String,
    token: String,
}

fn env() -> Option<Env> {
    let url = std::env::var("CRABODE_TEST_HA_URL").ok()?;
    assert!(
        url.starts_with("http://127.0.0.1:") && !url.contains(":8123"),
        "refusing to use {url}: only a throwaway Home Assistant on 127.0.0.1, never port 8123"
    );
    let file = std::env::var("CRABODE_TEST_HA_TOKEN_FILE").expect("CRABODE_TEST_HA_TOKEN_FILE");
    let token = std::fs::read_to_string(file)
        .expect("the token file")
        .trim()
        .to_owned();
    Some(Env { url, token })
}

async fn connect(env: &Env) -> Client {
    Client::connect(&env.url, &env.token)
        .await
        .expect("connecting to the throwaway")
}

fn code(kind: &CommandErrorKind) -> &str {
    match kind {
        CommandErrorKind::Refused(refusal) => refusal.code.as_str(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// Whether the Home Assistant behind the client is this release or a later one.
fn at_least(client: &Client, release: (u32, u32)) -> bool {
    let mut parts = client
        .ha_version()
        .split('.')
        .map(|part| part.parse::<u32>().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) >= release
}

async fn too_new(client: &Client, command: &(impl crabode_client::command::Command + ?Sized)) {
    let Err(refused) = client.send(command).await else {
        panic!("an older release refuses a newer command");
    };
    assert_eq!(refused.code(), Some(&ErrorCode::UnknownCommand));
}

async fn flag(client: &Client) -> String {
    let states = client.send(&GetStates).await.expect("the states");
    states
        .into_iter()
        .find(|state| state.entity_id == FLAG)
        .expect("the throwaway has input_boolean.test_flag")
        .state
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant, see the module documentation"]
async fn every_reading_command_reads_into_its_type() {
    let Some(env) = env() else { return };
    let client = connect(&env).await;
    let version = client.ha_version().to_owned();
    eprintln!("Home Assistant {version}");

    let config = client.send(&GetConfig).await.expect("get_config");
    assert_eq!(config.version.as_deref(), Some(version.as_str()));
    assert!(config.components.contains(&"input_boolean".to_owned()));
    let states = client.send(&GetStates).await.expect("get_states");
    assert_ne!(states.len(), 0);
    let services = client.send(&GetServices).await.expect("get_services");
    assert!(services["input_boolean"].contains_key("toggle"));
    let panels = client.send(&GetPanels).await.expect("get_panels");
    assert!(panels.contains_key("lovelace"));
    let user = client.send(&CurrentUser).await.expect("auth/current_user");
    assert!(user.is_admin);
    let sources = client.send(&EntitySource).await.expect("entity/source");
    assert_eq!(sources[FLAG].domain, "input_boolean");
    let manifests = client
        .send(&ManifestList::of(["input_boolean", "nothing_fictional"]))
        .await
        .expect("manifest/list");
    assert_eq!(manifests.len(), 1);
    assert_eq!(manifests[0].domain, "input_boolean");
    let loaded = client
        .send(&ManifestList::loaded())
        .await
        .expect("manifest/list");
    let none_named = client
        .send(&ManifestList::of(Vec::<String>::new()))
        .await
        .expect("manifest/list of none");
    assert_eq!(none_named.len(), loaded.len());
    let missing = client
        .send(&ManifestGet::new("nothing_fictional"))
        .await
        .unwrap_err();
    assert_eq!(missing.code(), Some(&ErrorCode::NotFound));
    let setup = client
        .send(&IntegrationSetupInfo)
        .await
        .expect("integration/setup_info");
    assert_ne!(setup.len(), 0);
    let waited = client
        .send(&IntegrationWait::new("nothing_fictional"))
        .await
        .expect("integration/wait");
    assert!(!waited.integration_loaded);
    client
        .send(&IntegrationDescriptions)
        .await
        .expect("integration/descriptions");
    let slugify = Slugify::new("Back Porch: Ünïcode — 2!");
    if at_least(&client, (2026, 8)) {
        let slug = client.send(&slugify).await.expect("slugify");
        assert_eq!(slug.slug, "back_porch_unicode_2");
    } else {
        too_new(&client, &slugify).await;
    }

    let validation = client
        .send(
            &ValidateConfig::triggers(json!([{"trigger": "nonsense"}]))
                .and_conditions(json!({"condition": "template", "value_template": "{{ true }}"}))
                .and_actions(json!([{"delay": "bad"}])),
        )
        .await
        .expect("validate_config");
    let triggers = validation.triggers.expect("triggers");
    assert!(!triggers.valid);
    if at_least(&client, (2026, 12)) {
        assert_eq!(triggers.errors[0].path, [json!(0)]);
    }
    assert!(validation.conditions.expect("conditions").valid);
    assert!(!validation.actions.expect("actions").valid);

    let tested = client
        .send(&TestCondition::new(
            json!({"condition": "state", "entity_id": FLAG, "state": flag(&client).await}),
        ))
        .await
        .expect("test_condition");
    assert!(tested.result);
    let invalid = client
        .send(&TestCondition::new(json!({"condition": "nonsense"})))
        .await
        .unwrap_err();
    assert_eq!(invalid.code(), Some(&ErrorCode::HomeAssistantError));
    let not_a_number = json!({"condition": "numeric_state", "entity_id": FLAG, "above": 1});
    let nonsense_state = json!({"condition": "state", "entity_id": FLAG, "state": "nonsense"});
    let decided = client
        .send(&TestCondition::new(
            json!({"condition": "and", "conditions": [&not_a_number, &nonsense_state]}),
        ))
        .await
        .expect("an and that a false condition decides");
    assert!(!decided.result);
    // Before 2026.6 Home Assistant never answers a condition that fails: its error handler raises.
    if at_least(&client, (2026, 6)) {
        let undecided = client
            .send(&TestCondition::new(
                json!({"condition": "or", "conditions": [&not_a_number, &nonsense_state]}),
            ))
            .await
            .unwrap_err();
        let message = &undecided.refusal().expect("a refusal").message;
        assert!(
            message.starts_with("In 'or' (item 1 of 2):\n  In 'numeric_state':\n    "),
            "{message}"
        );
    }

    let target = TargetSelector::new().entity(FLAG).area("nowhere_fictional");
    let extracted = client
        .send(&ExtractFromTarget::new(target.clone()))
        .await
        .expect("extract_from_target");
    assert_eq!(extracted.referenced_entities, [FLAG]);
    assert_eq!(extracted.missing_areas, ["nowhere_fictional"]);
    if at_least(&client, (2026, 11)) {
        let without_flag = client
            .send(&ExtractFromTarget::new(
                target.clone().excluding(Exclusion::new().entity(FLAG)),
            ))
            .await
            .expect("extract_from_target with an exclusion");
        assert_eq!(without_flag.referenced_entities, Vec::<String>::new());
        let explained = client
            .send(&ExplainTarget::new(target.clone()))
            .await
            .expect("explain_target");
        assert_eq!(explained.includes[0].item.kind, "entity");
        assert_eq!(explained.includes[0].item.entities, [FLAG]);
    } else {
        too_new(&client, &ExplainTarget::new(target.clone())).await;
    }
    let services = client
        .send(&GetServicesForTarget::new(target.clone()))
        .await
        .expect("get_services_for_target");
    assert!(services.contains(&"input_boolean.toggle".to_owned()));
    client
        .send(&GetTriggersForTarget::new(target.clone()))
        .await
        .expect("get_triggers_for_target");
    client
        .send(&GetConditionsForTarget::new(target))
        .await
        .expect("get_conditions_for_target");

    client
        .send(&ListExposedEntities)
        .await
        .expect("homeassistant/expose_entity/list");
    let display = client
        .send(&ListEntitiesForDisplay::all())
        .await
        .expect("config/entity_registry/list_for_display");
    let flag = display
        .entities
        .iter()
        .find(|entity| entity.entity_id == FLAG)
        .expect("the flag");
    assert_eq!(flag.platform.as_deref(), Some("input_boolean"));
    assert_eq!(flag.name.as_deref(), Some("Test flag"));
    if !at_least(&client, (2026, 12)) {
        return;
    }
    let only = client
        .send(&ListEntitiesForDisplay::only([FLAG]))
        .await
        .expect("list_for_display of one");
    assert_eq!(only.entities.len(), 1);
    let filtered = client
        .send(
            &ListEntitiesForDisplay::all()
                .filtered(EntityFilter::new().include_domain("input_boolean")),
        )
        .await
        .expect("list_for_display filtered");
    assert!(
        filtered
            .entities
            .iter()
            .all(|entity| entity.entity_id.starts_with("input_boolean."))
    );
    assert_ne!(filtered.entities.len(), 0);
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant, see the module documentation"]
async fn an_unknown_service_is_refused_with_its_translation() {
    let Some(env) = env() else { return };
    let client = connect(&env).await;
    let refused = client
        .call(
            "call_service",
            json!({"domain": "light", "service": "dance_fictional"}),
        )
        .await
        .unwrap_err();
    let refusal = refused.refusal().expect("a refusal");
    eprintln!("refusal: {refusal}");
    assert_eq!(refusal.code, ErrorCode::NotFound);
    assert_eq!(refusal.message, "Service light.dance_fictional not found.");
    let translation = refusal.translation.as_ref().expect("a translation");
    assert_eq!(translation.key, "service_not_found");
    assert_eq!(translation.domain.as_deref(), Some("homeassistant"));
    assert_eq!(translation.placeholders["service"], "dance_fictional");
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant, see the module documentation"]
async fn a_fired_event_and_a_script_carry_their_context() {
    let Some(env) = env() else { return };
    let caller = Caller::new(connect(&env).await, Mode::Live);
    let mut events = caller
        .subscribe_to(&SubscribeEvents::of("crabode_fictional_chime"))
        .await
        .expect("subscribed");
    let mut data = Map::new();
    data.insert("tone".to_owned(), json!(2));
    let fired = caller
        .act(&FireEvent::new("crabode_fictional_chime").data(data))
        .await
        .expect("fire_event")
        .into_result()
        .expect("sent");
    let event = timeout(WAIT, events.next())
        .await
        .expect("the event")
        .expect("an event")
        .expect("not lagged");
    assert_eq!(event.data["tone"], 2);
    assert!(fired.context.id.is_some());
    assert_eq!(event.context.map(|c| c.id), Some(fired.context.id));

    let run = caller
        .act(&ExecuteScript::new(json!([
            {"event": "crabode_fictional_chime", "event_data": {"tone": 3}},
            {"variables": {"answer": {"done": true}}},
            {"stop": "finished", "response_variable": "answer"},
        ])))
        .await
        .expect("execute_script")
        .into_result()
        .expect("sent");
    assert_eq!(run.response, Some(json!({"done": true})));
    let event = timeout(WAIT, events.next())
        .await
        .expect("the script's event")
        .expect("an event")
        .expect("not lagged");
    assert_eq!(event.data["tone"], 3);
    assert!(run.context.id.is_some());
    assert_eq!(event.context.map(|c| c.id), Some(run.context.id));

    let failing = caller
        .act(&ExecuteScript::new(
            json!([{"action": "light.dance_fictional"}]),
        ))
        .await
        .unwrap_err();
    assert_eq!(code(failing.kind()), "service_validation_error");
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant, see the module documentation"]
async fn a_template_renders_and_a_broken_one_is_an_error() {
    let Some(env) = env() else { return };
    let caller = Caller::new(connect(&env).await, Mode::Live);
    let client = caller.client().clone();
    let state = flag(&client).await;
    let rendered = caller
        .render_template(&format!("{{{{ states('{FLAG}') }}}}").as_str().into())
        .await
        .expect("render_template");
    assert_eq!(rendered, json!(state));
    assert_eq!(
        caller
            .render_template(&"{{ 20 + 1 }}".into())
            .await
            .expect("a number"),
        json!(21)
    );
    let broken = timeout(WAIT, caller.render_template(&"{{ 1 + }}".into()))
        .await
        .expect("an answer, not silence")
        .unwrap_err();
    eprintln!("broken: {broken}");
    assert_eq!(code(broken.kind()), "template_error");
    let strict = timeout(
        WAIT,
        caller.render_template(&RenderTemplate::new("{{ crabode_undefined }}").strict()),
    )
    .await
    .expect("an answer, not silence")
    .unwrap_err();
    assert_eq!(code(strict.kind()), "template_error");
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant, see the module documentation"]
async fn a_condition_is_followed_as_the_helper_changes() {
    let Some(env) = env() else { return };
    let client = connect(&env).await;
    let initial = flag(&client).await;
    if !at_least(&client, (2026, 6)) {
        let condition = json!({"condition": "state", "entity_id": FLAG, "state": "on"});
        let refused = client
            .subscribe_to(&SubscribeCondition::new(condition))
            .await
            .unwrap_err();
        assert_eq!(refused.code(), Some(&ErrorCode::UnknownCommand));
        return;
    }
    let mut followed = client
        .subscribe_to(&SubscribeCondition::new(
            json!({"condition": "state", "entity_id": FLAG, "state": "on"}),
        ))
        .await
        .expect("subscribe_condition");
    let first = timeout(WAIT, followed.next())
        .await
        .expect("the first answer")
        .transpose()
        .expect("not lagged");
    assert!(
        matches!(first, Some(ConditionEvent::Result { holds, .. }) if holds == (initial == "on")),
        "{first:?}"
    );
    let toggle = || {
        client.call(
            "call_service",
            json!({"domain": "input_boolean", "service": "toggle", "target": {"entity_id": FLAG}}),
        )
    };
    toggle().await.expect("toggled");
    let second = timeout(WAIT, followed.next())
        .await
        .expect("the change")
        .transpose()
        .expect("not lagged");
    assert!(
        matches!(second, Some(ConditionEvent::Result { holds, .. }) if holds != (initial == "on")),
        "{second:?}"
    );
    toggle().await.expect("toggled back");
    timeout(WAIT, followed.next()).await.expect("back again");
    assert_eq!(flag(&client).await, initial);
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant, see the module documentation"]
async fn an_entity_is_exposed_and_unexposed_again() {
    let Some(env) = env() else { return };
    let client = connect(&env).await;
    let before = client.send(&ListExposedEntities).await.expect("the list");
    let was_exposed = before.is_exposed(FICTIONAL, &Assistant::Conversation);
    let exposed = client
        .send(&ExposeEntities::expose(
            [FICTIONAL],
            [Assistant::Conversation],
        ))
        .await
        .expect("expose");
    let answers = at_least(&client, (2026, 11));
    if answers {
        let changed = exposed
            .expect("2026.11 and later answer")
            .changed_entity_ids;
        assert!(changed.iter().all(|id| id == FICTIONAL), "{changed:?}");
        if was_exposed {
            assert_eq!(changed, Vec::<String>::new());
        }
    } else {
        assert!(exposed.is_none());
    }
    let list = client.send(&ListExposedEntities).await.expect("the list");
    assert!(list.is_exposed(FICTIONAL, &Assistant::Conversation));
    let unexposed = client
        .send(&ExposeEntities::unexpose(
            [FICTIONAL],
            [Assistant::Conversation],
        ))
        .await
        .expect("unexpose");
    if answers {
        assert_eq!(
            unexposed
                .expect("2026.11 and later answer")
                .changed_entity_ids,
            [FICTIONAL]
        );
    } else {
        assert!(unexposed.is_none());
    }
    let list = client.send(&ListExposedEntities).await.expect("the list");
    assert!(!list.is_exposed(FICTIONAL, &Assistant::Conversation));
    if was_exposed {
        client
            .send(&ExposeEntities::expose(
                [FICTIONAL],
                [Assistant::Conversation],
            ))
            .await
            .expect("exposed as it was");
    }
    let refused = client
        .call(
            "homeassistant/expose_entity",
            json!({"assistants": ["nonsense"], "entity_ids": [FICTIONAL], "should_expose": true}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code(), Some(&ErrorCode::InvalidFormat));
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant, see the module documentation"]
async fn the_states_can_be_limited_to_some_entities() {
    let Some(env) = env() else { return };
    let client = connect(&env).await;
    let listed = LiveStates::start_with(&client, &SubscribeEntities::only([FLAG]))
        .await
        .expect("the snapshot");
    let count = listed.read(|cache| cache.iter().count());
    assert_eq!(count, 1);
    let filtered = LiveStates::start_with(
        &client,
        &SubscribeEntities::all().filtered(EntityFilter::new().include_domain("input_boolean")),
    )
    .await
    .expect("the snapshot");
    let ids: Vec<String> = filtered.read(|cache| {
        cache
            .iter()
            .map(|(entity, _)| entity.as_str().to_owned())
            .collect()
    });
    assert!(
        ids.iter().all(|id| id.starts_with("input_boolean.")),
        "{ids:?}"
    );
    let one = client
        .call("subscribe_entities", json!({"entity_ids": FLAG}))
        .await;
    assert_eq!(one, Ok(Value::Null));
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant, see the module documentation"]
async fn an_automation_fires_an_event_and_renders_a_template_through_its_handle() {
    let Some(env) = env() else { return };
    let listener = connect(&env).await;
    let mut events = listener
        .subscribe_to(&SubscribeEvents::of("crabode_fictional_greeting"))
        .await
        .expect("subscribed");
    let (done, mut done_rx) = mpsc::unbounded_channel::<()>();
    let (stop, stopped) = oneshot::channel::<()>();
    let runtime = Runtime::builder()
        .connect_to(env.url.clone(), env.token.clone())
        .entities(SubscribeEntities::only([FLAG]))
        .automation("greeter", move |ha: Ha| {
            let done = done.clone();
            async move {
                let greeting = ha.render_template("{{ 'hello' | upper }}").await?;
                ha.fire_event("crabode_fictional_greeting", json!({"greeting": greeting}))
                    .await?;
                done.send(()).ok();
                std::future::pending::<()>().await;
                Ok::<(), BoxError>(())
            }
        })
        .build()
        .expect("a runtime");
    let run = tokio::spawn(runtime.run_until(stopped));
    timeout(WAIT, done_rx.recv())
        .await
        .expect("the automation ran");
    let event = timeout(WAIT, events.next())
        .await
        .expect("the event")
        .expect("an event")
        .expect("not lagged");
    assert_eq!(event.data["greeting"], "HELLO");
    drop(stop);
    timeout(WAIT, run)
        .await
        .expect("ends")
        .unwrap()
        .expect("clean");
}
