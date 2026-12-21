//! The triggers `FakeHa` fires by itself, as Home Assistant does: on a change of state, an event,
//! the clock, a webhook and an MQTT message. Each firing has the shape of the firings recorded
//! from real Home Assistant releases (`fixtures/triggers/`). Every entity and value is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use crabode_client::{Client, Subscription};
use crabode_runtime::entity::{BinarySensor, InputDatetime, InputNumber, Sensor};
use crabode_runtime::jiff::civil::{Weekday, date, time};
use crabode_runtime::testing::FakeHa;
use crabode_runtime::trigger::{
    At, EventTrigger, Firing, MqttTrigger, NumericStateTrigger, StateTrigger, TagTrigger,
    TemplateTrigger, TimePattern, TimePatternTrigger, TimeTrigger, Trigger, WebhookTrigger,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::{sleep, timeout};

const MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
const ATTIC: Sensor<f64> = Sensor::new("sensor.attic_temperature");
const LIMIT: InputNumber = InputNumber::new("input_number.attic_limit");
const WAKE_UP: InputDatetime = InputDatetime::new("input_datetime.wake_up");
const TOKEN: &str = "fake-trigger-token";

async fn connect(fake: &FakeHa) -> Client {
    fake.set_token(TOKEN);
    Client::connect_over(fake.open_stream(), TOKEN)
        .await
        .expect("connected")
}

async fn subscribe(client: &Client, trigger: impl Serialize) -> Subscription {
    client
        .subscribe(
            "subscribe_trigger",
            json!({"trigger": serde_json::to_value(trigger).unwrap()}),
        )
        .await
        .expect("subscribed")
}

/// The next firing, read as `Ha::triggers` reads it, with its event as it came. On the paused
/// clock a firing that is hours away comes at once.
async fn next(fired: &mut Subscription) -> (Firing, Value) {
    let event = timeout(Duration::from_secs(2 * 86_400), fired.next())
        .await
        .expect("a firing")
        .expect("open")
        .expect("not lagged");
    (Firing::new(event["variables"].clone(), None), event)
}

async fn nothing(fired: &mut Subscription) {
    if let Ok(event) = timeout(Duration::from_millis(50), fired.next()).await {
        panic!("fired: {event:?}");
    }
}

/// The keys and JSON types of a value, all the way down: what a fake firing must share with a
/// recorded one.
fn shape(value: &Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(key, value)| (key.clone(), shape(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(shape).collect()),
        Value::Null => json!("null"),
        Value::Bool(_) => json!("bool"),
        Value::Number(_) => json!("number"),
        Value::String(_) => json!("string"),
    }
}

/// Fails unless `event` has the shape of the firing `name` recorded from Home Assistant 2026.12.
/// `free` lists the paths whose shape may differ, such as the attributes of a state.
fn like_recorded(event: &Value, name: &str, free: &[&str]) {
    let path = format!(
        "{}/tests/fixtures/triggers/home-assistant-2026.12.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let recording: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut recorded = shape(&recording["firings"][name]);
    let mut ours = shape(event);
    for path in free {
        for value in [&mut recorded, &mut ours] {
            if let Some(found) = value.pointer_mut(path) {
                *found = json!("free");
            }
        }
    }
    let mut differences = Vec::new();
    differ("", &ours, &recorded, &mut differences);
    assert!(
        differences.is_empty(),
        "the shape of {name} differs at {differences:?}: {event:#}"
    );
}

/// The paths where two shapes differ. A `user_id` may be `null` or text: who made a change.
fn differ(path: &str, ours: &Value, recorded: &Value, out: &mut Vec<String>) {
    match (ours, recorded) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys().filter(|key| !a.contains_key(*key))) {
                let here = format!("{path}/{key}");
                match (a.get(key), b.get(key)) {
                    (Some(x), Some(y)) => differ(&here, x, y, out),
                    (Some(_), None) => out.push(format!("{here} (only ours)")),
                    _ => out.push(format!("{here} (only recorded)")),
                }
            }
        }
        _ if path.ends_with("/user_id") => {}
        (a, b) if a != b => out.push(format!("{path}: {a} against {b}")),
        _ => {}
    }
}

#[tokio::test(start_paused = true)]
async fn a_state_trigger_fires_on_the_change_it_names() {
    let fake = FakeHa::new();
    fake.set_state(MOTION, "off", json!({"device_class": "motion"}));
    let client = connect(&fake).await;
    let mut on = subscribe(&client, StateTrigger::of(MOTION).to("on")).await;
    let mut any = subscribe(&client, StateTrigger::of(MOTION)).await;
    let mut level = subscribe(&client, StateTrigger::of(MOTION).attribute("level").to(4)).await;

    fake.set_state(MOTION, "on", json!({"device_class": "motion"}));
    let (firing, event) = next(&mut on).await;
    let change = firing.state_change().unwrap();
    assert_eq!(change.entity_id(), Some("binary_sensor.porch_motion"));
    assert_eq!(
        (change.from().unwrap().state, change.to().unwrap().state),
        ("off".to_owned(), "on".to_owned())
    );
    assert_eq!((firing.id(), firing.index()), (Some("0"), Some(0)));
    assert!(
        event["context"]["id"].is_string(),
        "the context of the change"
    );
    like_recorded(&event, "state", &[]);
    next(&mut any).await;
    nothing(&mut level).await;

    // An attribute alone: the trigger without `to` or `from` fires, the one with `to` does not.
    fake.set_state(MOTION, "on", json!({"device_class": "motion", "level": 4}));
    nothing(&mut on).await;
    next(&mut any).await;
    let (firing, event) = next(&mut level).await;
    assert_eq!(firing.state_change().unwrap().attribute(), Some("level"));
    like_recorded(
        &event,
        "state_attribute",
        &["/variables/trigger/to_state/attributes"],
    );

    fake.update_state(MOTION, "off");
    nothing(&mut on).await;
    let mut gone = subscribe(&client, StateTrigger::of(MOTION).not_to_any(["on", "off"])).await;
    fake.remove(MOTION);
    let (firing, _) = next(&mut gone).await;
    assert!(firing.state_change().unwrap().to().is_none(), "removed");
}

#[tokio::test(start_paused = true)]
async fn a_state_trigger_with_for_fires_once_the_state_held() {
    let fake = FakeHa::new();
    fake.set_state(MOTION, "off", json!({}));
    let client = connect(&fake).await;
    let still = StateTrigger::of(MOTION)
        .to("on")
        .for_at_least(Duration::from_secs(90))
        .id("held")
        .alias("Motion held");
    let mut held = subscribe(&client, still).await;

    fake.update_state(MOTION, "on");
    sleep(Duration::from_secs(60)).await;
    fake.update_state(MOTION, "off");
    sleep(Duration::from_secs(120)).await;
    nothing(&mut held).await;

    fake.update_state(MOTION, "on");
    sleep(Duration::from_secs(30)).await;
    fake.set_state(MOTION, "on", json!({"battery": 80}));
    sleep(Duration::from_secs(59)).await;
    nothing(&mut held).await;
    sleep(Duration::from_secs(2)).await;
    let (firing, event) = next(&mut held).await;
    let change = firing.state_change().unwrap();
    assert_eq!(change.held_for(), Some(Duration::from_secs(90)));
    assert_eq!(
        (firing.id(), firing.alias()),
        (Some("held"), Some("Motion held"))
    );
    assert!(
        change.to().unwrap().attributes.is_empty(),
        "the state that started the wait"
    );
    like_recorded(
        &event,
        "state_for",
        &[
            "/variables/trigger/from_state/attributes",
            "/variables/trigger/to_state/attributes",
        ],
    );
}

#[tokio::test(start_paused = true)]
async fn a_numeric_state_trigger_fires_when_the_number_comes_into_range() {
    let fake = FakeHa::new();
    fake.set_state(ATTIC, "21.5", json!({"unit_of_measurement": "°C"}));
    fake.set_state(LIMIT, "28", json!({}));
    let client = connect(&fake).await;
    let mut hot = subscribe(&client, NumericStateTrigger::between(ATTIC, 4, 50.5)).await;
    let mut past_limit = subscribe(
        &client,
        NumericStateTrigger::above(ATTIC, crabode_runtime::trigger::Limit::entity(LIMIT)),
    )
    .await;

    // In range from the start: not armed until it leaves it.
    fake.update_state(ATTIC, "22");
    nothing(&mut hot).await;
    fake.update_state(ATTIC, "3");
    fake.update_state(ATTIC, "unknown");
    fake.update_state(ATTIC, "5.5");
    let (firing, event) = next(&mut hot).await;
    let change = firing.state_change().unwrap();
    assert_eq!((change.above(), change.below()), (Some(4.0), Some(50.5)));
    like_recorded(
        &event,
        "numeric_state",
        &[
            "/variables/trigger/to_state/attributes",
            "/variables/trigger/from_state/attributes",
        ],
    );
    fake.update_state(ATTIC, "6");
    nothing(&mut hot).await;

    fake.update_state(ATTIC, "29");
    let (firing, _) = next(&mut past_limit).await;
    assert_eq!(
        firing.get("above"),
        Some(&json!("input_number.attic_limit"))
    );
    // The limit is read when the temperature changes: 30 is below the new one, and arms it.
    fake.update_state(LIMIT, "35");
    nothing(&mut past_limit).await;
    fake.update_state(ATTIC, "30");
    nothing(&mut past_limit).await;
    fake.update_state(ATTIC, "36");
    next(&mut past_limit).await;

    let mut for_a_while = subscribe(
        &client,
        NumericStateTrigger::below(ATTIC, 10).for_at_least(Duration::from_secs(300)),
    )
    .await;
    fake.update_state(ATTIC, "8");
    sleep(Duration::from_secs(200)).await;
    fake.update_state(ATTIC, "9");
    sleep(Duration::from_secs(101)).await;
    let (firing, _) = next(&mut for_a_while).await;
    assert_eq!(
        firing.state_change().unwrap().held_for(),
        Some(Duration::from_secs(300))
    );
}

#[tokio::test(start_paused = true)]
async fn event_and_tag_triggers_fire_on_their_events() {
    let fake = FakeHa::new();
    let client = connect(&fake).await;
    let mut front = subscribe(
        &client,
        EventTrigger::of("doorbell").data("button", "front"),
    )
    .await;
    let mut listed = subscribe(
        &client,
        [
            Trigger::from(EventTrigger::of("other")),
            Trigger::from(EventTrigger::of("doorbell").id("second")),
        ],
    )
    .await;
    let mut tag = subscribe(&client, TagTrigger::of("8a3d").scanned_by("reader")).await;

    fake.fire_event("doorbell", json!({"button": "back"}));
    nothing(&mut front).await;
    let (firing, event) = next(&mut listed).await;
    assert_eq!((firing.index(), firing.id()), (Some(1), Some("second")));
    like_recorded(&event, "event_list", &["/variables/trigger/event/data"]);

    fake.fire_event("doorbell", json!({"button": "front", "pressed": 2}));
    let (firing, event) = next(&mut front).await;
    assert_eq!(firing.event().unwrap().data()["pressed"], 2);
    like_recorded(
        &event,
        "event",
        &[
            "/context/user_id",
            "/variables/trigger/event/context/user_id",
        ],
    );

    fake.fire_event(
        "tag_scanned",
        json!({"tag_id": "8a3d", "device_id": "elsewhere"}),
    );
    nothing(&mut tag).await;
    fake.fire_event(
        "tag_scanned",
        json!({"tag_id": "8a3d", "device_id": "reader"}),
    );
    let (firing, event) = next(&mut tag).await;
    assert_eq!(firing.tag().unwrap().device_id(), Some("reader"));
    like_recorded(
        &event,
        "tag",
        &[
            "/context/user_id",
            "/variables/trigger/event/context/user_id",
            "/variables/trigger/event/data/device_id",
        ],
    );

    let mut by_user = subscribe(&client, EventTrigger::of("doorbell").by_user("someone")).await;
    fake.fire_event("doorbell", json!({}));
    nothing(&mut by_user).await;
}

#[tokio::test(start_paused = true)]
async fn time_triggers_fire_at_their_time_in_home_assistants_zone() {
    let fake = FakeHa::new();
    fake.set_time_zone("Europe/Berlin");
    // A Saturday.
    fake.set_local_time(date(2026, 3, 28).at(6, 0, 0, 0));
    let client = connect(&fake).await;
    let mut morning = subscribe(&client, TimeTrigger::at(time(6, 30, 0, 0))).await;
    let mut weekdays = subscribe(
        &client,
        TimeTrigger::at(time(6, 30, 0, 0)).on_weekdays([Weekday::Monday]),
    )
    .await;

    sleep(Duration::from_secs(29 * 60 + 59)).await;
    nothing(&mut morning).await;
    sleep(Duration::from_secs(1)).await;
    let (firing, event) = next(&mut morning).await;
    assert_eq!(
        firing.time().unwrap().at(),
        Some("2026-03-28T05:30:00Z".parse().unwrap())
    );
    assert_eq!(
        event["variables"]["trigger"]["now"],
        "2026-03-28T06:30:00+01:00"
    );
    like_recorded(&event, "time", &[]);
    nothing(&mut weekdays).await;

    // Over the change to summer time, to Monday morning.
    sleep(Duration::from_secs(47 * 3600)).await;
    let (firing, _) = next(&mut weekdays).await;
    assert_eq!(
        firing.time().unwrap().at(),
        Some("2026-03-30T04:30:00Z".parse().unwrap())
    );
    next(&mut morning).await;
    next(&mut morning).await;
}

#[tokio::test(start_paused = true)]
async fn a_time_trigger_follows_an_input_datetime() {
    let fake = FakeHa::new();
    fake.set_local_time(date(2026, 3, 28).at(6, 0, 0, 0));
    fake.set_state(
        WAKE_UP,
        "07:15:00",
        json!({"has_date": false, "has_time": true, "editable": true, "hour": 7, "minute": 15,
               "second": 0, "timestamp": 26100}),
    );
    let client = connect(&fake).await;
    let mut alarm = subscribe(
        &client,
        TimeTrigger::at(At::from(WAKE_UP).offset_before(Duration::from_secs(600))),
    )
    .await;
    sleep(Duration::from_secs(3600 + 4 * 60)).await;
    nothing(&mut alarm).await;
    // Moved to 06:40: ten minutes before is in 6 minutes.
    fake.set_state(
        WAKE_UP,
        "06:40:00",
        json!({"has_date": false, "has_time": true, "editable": true, "hour": 6, "minute": 40,
               "second": 0, "timestamp": 24000}),
    );
    nothing(&mut alarm).await;
    sleep(Duration::from_secs(60)).await;
    nothing(&mut alarm).await;
    fake.set_state(
        WAKE_UP,
        "07:20:00",
        json!({"has_date": false, "has_time": true, "editable": true, "hour": 7, "minute": 20,
               "second": 0, "timestamp": 26400}),
    );
    sleep(Duration::from_secs(4 * 60)).await;
    nothing(&mut alarm).await;
    let (firing, event) = next(&mut alarm).await;
    let fired = firing.time().unwrap();
    assert_eq!(fired.entity_id(), Some("input_datetime.wake_up"));
    assert_eq!(fired.at(), Some("2026-03-28T07:10:00Z".parse().unwrap()));
    like_recorded(&event, "time_entity", &[]);
}

#[tokio::test(start_paused = true)]
async fn a_time_pattern_fires_on_every_match() {
    let fake = FakeHa::new();
    fake.set_local_time(date(2026, 3, 28).at(6, 7, 30, 0));
    let client = connect(&fake).await;
    let mut quarters = subscribe(
        &client,
        TimePatternTrigger::new().minutes(TimePattern::Every(15)),
    )
    .await;
    let (firing, event) = next(&mut quarters).await;
    assert_eq!(
        firing.time().unwrap().at(),
        Some("2026-03-28T06:15:00Z".parse().unwrap())
    );
    like_recorded(&event, "time_pattern", &[]);
    let (firing, _) = next(&mut quarters).await;
    assert_eq!(
        firing.time().unwrap().at(),
        Some("2026-03-28T06:30:00Z".parse().unwrap())
    );
}

#[tokio::test(start_paused = true)]
async fn webhooks_and_mqtt_messages_come_from_the_test() {
    let fake = FakeHa::new();
    let client = connect(&fake).await;
    let mut gate = subscribe(&client, WebhookTrigger::new("garden-gate")).await;
    let mut get_only = subscribe(
        &client,
        WebhookTrigger::new("garden-gate").methods([crabode_runtime::trigger::WebhookMethod::Get]),
    )
    .await;
    assert_eq!(fake.receive_webhook("front-gate", &json!({})), 0);
    assert_eq!(
        fake.receive_webhook("garden-gate", &json!({"action": "open"})),
        1
    );
    let (firing, event) = next(&mut gate).await;
    assert_eq!(
        firing.webhook().unwrap().json(),
        Some(&json!({"action": "open"}))
    );
    like_recorded(&event, "webhook_json", &["/variables/trigger/json"]);
    nothing(&mut get_only).await;

    let mut button = subscribe(&client, MqttTrigger::topic("hall/+/action").qos(1)).await;
    let mut single = subscribe(&client, MqttTrigger::topic("hall/#").payload("single")).await;
    let mut templated = subscribe(
        &client,
        MqttTrigger::topic("hall/#")
            .payload("single")
            .value_template("{{ value_json.action }}"),
    )
    .await;
    assert_eq!(
        fake.receive_mqtt("hall/button/action", r#"{"action":"single"}"#),
        1
    );
    let (firing, event) = next(&mut button).await;
    let message = firing.mqtt().unwrap();
    assert_eq!(message.payload_json(), Some(&json!({"action": "single"})));
    assert_eq!(message.qos(), Some(1));
    like_recorded(&event, "mqtt", &["/variables/trigger/payload_json"]);
    assert_eq!(fake.receive_mqtt("hall/button/action", "single"), 2);
    next(&mut button).await;
    let (firing, event) = next(&mut single).await;
    assert_eq!(firing.mqtt().unwrap().payload_json(), None);
    like_recorded(&event, "mqtt_text", &[]);
    nothing(&mut templated).await;
    assert_eq!(fake.receive_mqtt("garden/button/action", "single"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_platform_the_fake_does_not_play_fires_only_by_hand() {
    let fake = FakeHa::new();
    fake.set_state(MOTION, "off", json!({}));
    let client = connect(&fake).await;
    let template = TemplateTrigger::new("{{ is_state('binary_sensor.porch_motion', 'on') }}");
    let mut fired = subscribe(&client, &template).await;
    fake.update_state(MOTION, "on");
    nothing(&mut fired).await;
    assert_eq!(
        fake.fire_trigger(&template, json!({"platform": "template"})),
        1
    );
    next(&mut fired).await;
}

#[tokio::test(start_paused = true)]
async fn an_unsubscribed_trigger_fires_no_more() {
    let fake = FakeHa::new();
    fake.set_state(MOTION, "off", json!({}));
    let client = connect(&fake).await;
    let fired = subscribe(&client, StateTrigger::of(MOTION).to("on")).await;
    drop(fired);
    sleep(Duration::from_millis(10)).await;
    assert_eq!(fake.trigger_subscriptions(), []);
    fake.update_state(MOTION, "on");
    sleep(Duration::from_millis(10)).await;
}
