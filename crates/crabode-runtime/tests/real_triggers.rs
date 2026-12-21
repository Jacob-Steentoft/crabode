//! The typed triggers against a real Home Assistant: does it accept what each builder writes, and
//! do the firings read as the views say?
//!
//! Each platform is subscribed to with `subscribe_trigger`, made to fire, and its firing read.
//! `#[ignore]`d, and does nothing unless `CRABODE_TEST_HA_URL` is set; it needs the same
//! **throwaway** Home Assistant as `real_platforms.rs`, on `127.0.0.1`, and cleans up what it
//! makes. With `CRABODE_TRIGGER_RECORD_DIR` set, the firings are also written there, as
//! `home-assistant-<release>.json`, the shape of the files in `tests/fixtures/triggers/`.
//!
//! ```text
//! CRABODE_TEST_HA_URL=http://127.0.0.1:18123 CRABODE_TEST_HA_TOKEN_FILE=/path/to/token-file \
//! cargo test -p crabode-runtime --all-features --test real_triggers -- --ignored --test-threads=1
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    clippy::float_cmp
)]

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crabode_client::Client as HaClient;
use crabode_runtime::entity::{
    BinarySensor, Calendar, DeviceTracker, EntityId, InputDatetime, Sensor, Zone,
};
use crabode_runtime::jiff::civil::Weekday;
use crabode_runtime::jiff::{SignedDuration, Timestamp};
use crabode_runtime::state::OnOffState;
use crabode_runtime::trigger::{
    At, CalendarTrigger, ConversationTrigger, EventTrigger, Firing, HomeAssistantTrigger, Limit,
    MqttTrigger, NotificationTrigger, NotificationUpdate, NumericStateTrigger, StateTrigger,
    SunTrigger, TagTrigger, TemplateTrigger, TimePattern, TimePatternTrigger, TimeTrigger, Trigger,
    WebhookMethod, WebhookTrigger, ZoneTrigger,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::time::{sleep, timeout};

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
    Some(Env {
        url,
        token: std::fs::read_to_string(file)
            .expect("the token file")
            .trim()
            .to_string(),
    })
}

const WAIT: Duration = Duration::from_secs(15);

fn unique() -> String {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!(
        "tr{}x{}n{}",
        std::process::id(),
        nanos % 100_000,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

struct Rig {
    env: Env,
    ha: HaClient,
    run: String,
    recorded: Mutex<BTreeMap<String, Value>>,
}

impl Rig {
    async fn new() -> Option<Self> {
        let env = env()?;
        let ha = timeout(WAIT, HaClient::connect(&env.url, &env.token))
            .await
            .expect("connecting to Home Assistant in time")
            .expect("Home Assistant accepts the token");
        Some(Self {
            env,
            ha,
            run: unique(),
            recorded: Mutex::new(BTreeMap::new()),
        })
    }

    async fn ws(&self, command: &str, fields: Value) -> Value {
        self.ha
            .call(command, fields)
            .await
            .unwrap_or_else(|error| panic!("{command}: {error}"))
    }

    async fn service(&self, domain: &str, service: &str, data: Value) {
        self.ws(
            "call_service",
            json!({"domain": domain, "service": service, "service_data": data}),
        )
        .await;
    }

    /// Sets a state through the REST API, as an integration of its own would.
    async fn set(&self, entity_id: &str, state: &str, attributes: Value) {
        http(
            self,
            "POST",
            &format!("/api/states/{entity_id}"),
            "application/json",
            &json!({"state": state, "attributes": attributes}).to_string(),
            true,
        )
        .await;
    }

    async fn forget(&self, entity_id: &str) {
        http(
            self,
            "DELETE",
            &format!("/api/states/{entity_id}"),
            "application/json",
            "",
            true,
        )
        .await;
    }

    /// Subscribes to `trigger`, lets `provoke` make it fire (again every second while
    /// `repeat`), keeps the event under `name` and returns it read as a firing.
    async fn fire<F, Fut>(
        &self,
        name: &str,
        trigger: impl Serialize,
        repeat: bool,
        provoke: F,
    ) -> Firing
    where
        F: Fn() -> Fut,
        Fut: Future<Output = ()>,
    {
        let config = serde_json::to_value(trigger).unwrap();
        let mut fired = self
            .ha
            .subscribe("subscribe_trigger", json!({"trigger": config}))
            .await
            .unwrap_or_else(|error| panic!("{name}: {config} refused: {error}"));
        let event = timeout(WAIT, async {
            loop {
                provoke().await;
                let wait = if repeat { Duration::from_secs(1) } else { WAIT };
                if let Ok(event) = timeout(wait, fired.next()).await {
                    return event.expect("open").expect("not lagged");
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{name}: {config} did not fire"));
        let kept = serde_json::from_str(&event.to_string().replace(&self.run, "rec")).unwrap();
        self.recorded.lock().unwrap().insert(name.to_owned(), kept);
        Firing::new(event["variables"].clone(), None)
    }

    /// Subscribes to `trigger`, which must be accepted, and unsubscribes.
    async fn accepts(&self, trigger: impl Serialize) {
        let config = serde_json::to_value(trigger).unwrap();
        if let Err(error) = self
            .ha
            .subscribe("subscribe_trigger", json!({"trigger": config}))
            .await
        {
            panic!("{config} refused: {error}");
        }
    }

    /// Writes the firings to `CRABODE_TRIGGER_RECORD_DIR`, if it is set.
    fn write_recording(&self) {
        let Ok(dir) = std::env::var("CRABODE_TRIGGER_RECORD_DIR") else {
            return;
        };
        let version = self.ha.ha_version();
        let release: Vec<&str> = version.split('.').take(2).collect();
        let path =
            std::path::Path::new(&dir).join(format!("home-assistant-{}.json", release.join(".")));
        let mut firings: BTreeMap<String, Value> = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|earlier| serde_json::from_value(earlier["firings"].clone()).ok())
            .unwrap_or_default();
        firings.extend(self.recorded.lock().unwrap().clone());
        let recorded = json!({"ha_version": version, "firings": firings});
        std::fs::write(&path, format!("{recorded:#}\n")).unwrap();
        eprintln!("wrote {}", path.display());
    }
}

async fn http(
    rig: &Rig,
    method: &str,
    path: &str,
    content_type: &str,
    body: &str,
    authorised: bool,
) -> Vec<u8> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let address = rig
        .env
        .url
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let mut stream = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect to Home Assistant");
    let authorisation = if authorised {
        format!("Authorization: Bearer {}\r\n", rig.env.token)
    } else {
        String::new()
    };
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\n{authorisation}\
         Content-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("send the request");
    let mut response = Vec::new();
    timeout(WAIT, stream.read_to_end(&mut response))
        .await
        .expect("an answer in time")
        .expect("read the answer");
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("headers");
    let head = String::from_utf8_lossy(&response[..split]).to_string();
    assert!(head.starts_with("HTTP/1.1 2"), "{method} {path}: {head}");
    response[split + 4..].to_vec()
}

fn soon(seconds: i64) -> Timestamp {
    Timestamp::now()
        .checked_add(SignedDuration::from_secs(seconds))
        .expect("a time")
}

/// The time of day of `at` in Home Assistant's time zone.
async fn time_of_day(rig: &Rig, at: Timestamp) -> jiff::civil::Time {
    let config = rig.ws("get_config", Value::Null).await;
    let zone = config["time_zone"].as_str().expect("a time zone");
    jiff::tz::TimeZone::get(zone)
        .expect("a known time zone")
        .to_datetime(at)
        .time()
}

fn near_now(at: Option<Timestamp>) -> bool {
    at.is_some_and(|at| at.duration_until(Timestamp::now()).abs() < SignedDuration::from_secs(30))
}

fn id(text: &str) -> EntityId {
    EntityId::parse(text).expect("an entity id")
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn states_templates_and_numbers() {
    let Some(rig) = Rig::new().await else { return };
    let motion_id = format!("binary_sensor.{}_motion", rig.run);
    let motion = BinarySensor::from_id(id(&motion_id)).unwrap();
    rig.set(&motion_id, "off", json!({"device_class": "motion"}))
        .await;

    let firing = rig
        .fire("state", StateTrigger::of(motion).to("on"), false, || {
            rig.set(&motion_id, "on", json!({"device_class": "motion"}))
        })
        .await;
    assert_eq!(firing.platform(), Some("state"));
    let change = firing.state_change().expect("a change of state");
    assert_eq!(change.entity_id(), Some(motion_id.as_str()));
    assert_eq!(
        change.from().map(|state| state.state),
        Some("off".to_owned())
    );
    assert_eq!(change.to().map(|state| state.state), Some("on".to_owned()));
    assert!(
        change
            .to_as::<OnOffState>()
            .value()
            .is_some_and(OnOffState::is_on)
    );
    assert_eq!(change.held_for(), None);
    assert_eq!(change.attribute(), None);
    assert!(firing.event().is_none() && firing.time().is_none());

    rig.set(&motion_id, "off", json!({"device_class": "motion"}))
        .await;
    let firing = rig
        .fire(
            "state_for",
            StateTrigger::of(motion)
                .to("on")
                .for_at_least(Duration::from_millis(1500))
                .id("held")
                .alias("Motion held"),
            false,
            || rig.set(&motion_id, "on", json!({"device_class": "motion"})),
        )
        .await;
    assert_eq!(
        (firing.id(), firing.alias(), firing.index()),
        (Some("held"), Some("Motion held"), Some(0))
    );
    let change = firing.state_change().unwrap();
    assert_eq!(change.held_for(), Some(Duration::from_millis(1500)));

    let firing = rig
        .fire(
            "state_attribute",
            StateTrigger::of(motion).attribute("level").to(4),
            false,
            || {
                rig.set(
                    &motion_id,
                    "on",
                    json!({"device_class": "motion", "level": 4}),
                )
            },
        )
        .await;
    let change = firing.state_change().unwrap();
    assert_eq!(change.attribute(), Some("level"));
    assert_eq!(change.to().unwrap().attributes["level"], 4);

    rig.set(&motion_id, "off", json!({})).await;
    let template = format!("{{{{ is_state('{motion_id}', 'on') }}}}");
    let firing = rig
        .fire("template", TemplateTrigger::new(template), false, || {
            rig.set(&motion_id, "on", json!({}))
        })
        .await;
    let change = firing.state_change().expect("the change that made it true");
    assert_eq!(change.entity_id(), Some(motion_id.as_str()));
    assert_eq!(change.to().unwrap().state, "on");
    rig.forget(&motion_id).await;

    let level_id = format!("sensor.{}_level", rig.run);
    let level = Sensor::<f64>::from_id(id(&level_id)).unwrap();
    rig.set(&level_id, "3", json!({"unit_of_measurement": "%"}))
        .await;
    let firing = rig
        .fire(
            "numeric_state",
            NumericStateTrigger::between(level, 4, 50.5),
            false,
            || rig.set(&level_id, "5.5", json!({"unit_of_measurement": "%"})),
        )
        .await;
    let change = firing.state_change().unwrap();
    assert_eq!((change.above(), change.below()), (Some(4.0), Some(50.5)));
    assert_eq!(change.to().unwrap().state, "5.5");
    rig.forget(&level_id).await;

    // Only accepted: the other forms the builders write.
    rig.accepts(
        StateTrigger::of(motion)
            .or(BinarySensor::new("binary_sensor.elsewhere"))
            .from_any(["off", "unknown"])
            .not_to_any(["unavailable", "unknown"]),
    )
    .await;
    rig.accepts(
        StateTrigger::of(motion)
            .not_from("unavailable")
            .state_changes_only(),
    )
    .await;
    rig.accepts(
        StateTrigger::of(motion)
            .attribute("level")
            .from(3)
            .for_at_least(Duration::from_secs(2)),
    )
    .await;
    rig.accepts(
        NumericStateTrigger::above(level, Limit::entity(id("input_number.limit")))
            .and_below(-2.5)
            .attribute("battery")
            .value_template("{{ state.attributes.battery | float(0) }}")
            .for_at_least(Duration::from_secs(90)),
    )
    .await;
    rig.accepts(TemplateTrigger::new("{{ true }}").for_at_least(Duration::from_secs(5)))
        .await;
    rig.write_recording();
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn events_tags_and_notifications() {
    let Some(rig) = Rig::new().await else { return };
    let event_type = format!("{}_ring", rig.run);
    let firing = rig
        .fire(
            "event",
            EventTrigger::of(&event_type).data("button", "front"),
            false,
            || async {
                rig.ws(
                    "fire_event",
                    json!({"event_type": event_type,
                           "event_data": {"button": "front", "pressed": 2}}),
                )
                .await;
            },
        )
        .await;
    let event = firing.event().expect("an event");
    assert_eq!(event.event_type(), Some(event_type.as_str()));
    assert_eq!(event.data()["pressed"], 2);
    assert_eq!(event.origin(), Some("LOCAL"));
    assert!(near_now(event.time_fired()));
    assert!(
        event
            .context()
            .and_then(|context| context.user_id)
            .is_some()
    );

    let firing = rig
        .fire(
            "event_list",
            [
                Trigger::from(EventTrigger::of(format!("{}_other", rig.run))),
                Trigger::from(EventTrigger::of(&event_type).id("second")),
            ],
            false,
            || async {
                rig.ws("fire_event", json!({"event_type": event_type}))
                    .await;
            },
        )
        .await;
    assert_eq!((firing.index(), firing.id()), (Some(1), Some("second")));
    assert_eq!(firing.event().unwrap().data(), &json!({}));

    let tag = format!("{}_tag", rig.run);
    let firing = rig
        .fire("tag", TagTrigger::of(&tag), false, || async {
            rig.ws(
                "fire_event",
                json!({"event_type": "tag_scanned",
                       "event_data": {"tag_id": tag, "device_id": null}}),
            )
            .await;
        })
        .await;
    let scanned = firing.tag().expect("a tag");
    assert_eq!(scanned.tag_id(), Some(tag.as_str()));
    assert_eq!(scanned.device_id(), None);
    assert_eq!(scanned.event().event_type(), Some("tag_scanned"));

    let note = format!("{}_note", rig.run);
    let firing = rig
        .fire(
            "persistent_notification",
            NotificationTrigger::of(&note),
            false,
            || {
                rig.service(
                    "persistent_notification",
                    "create",
                    json!({"notification_id": note, "title": "Bins",
                           "message": "Put the bins out"}),
                )
            },
        )
        .await;
    let notification = firing.notification().expect("a notification");
    assert_eq!(notification.update(), Some(NotificationUpdate::Added));
    assert_eq!(notification.notification_id(), Some(note.as_str()));
    assert_eq!(
        (notification.title(), notification.message()),
        (Some("Bins"), Some("Put the bins out"))
    );
    assert!(near_now(notification.created_at()));
    let firing = rig
        .fire(
            "persistent_notification_removed",
            NotificationTrigger::of(&note).updates([NotificationUpdate::Removed]),
            false,
            || {
                rig.service(
                    "persistent_notification",
                    "dismiss",
                    json!({"notification_id": note}),
                )
            },
        )
        .await;
    assert_eq!(
        firing.notification().unwrap().update(),
        Some(NotificationUpdate::Removed)
    );

    rig.accepts(
        EventTrigger::of("one")
            .or("two")
            .data("count", 3)
            .by_user("0123456789abcdef0123456789abcdef"),
    )
    .await;
    rig.accepts(
        TagTrigger::of("a")
            .or("b")
            .scanned_by("d1")
            .scanned_by("d2"),
    )
    .await;
    rig.accepts(NotificationTrigger::any().updates([
        NotificationUpdate::Added,
        NotificationUpdate::Updated,
        NotificationUpdate::Current,
    ]))
    .await;
    rig.accepts(HomeAssistantTrigger::start()).await;
    rig.accepts(HomeAssistantTrigger::shutdown()).await;
    rig.write_recording();
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn times_and_the_sun() {
    let Some(rig) = Rig::new().await else { return };
    let firing = rig
        .fire(
            "time_pattern",
            TimePatternTrigger::new().seconds(TimePattern::Every(1)),
            false,
            || async {},
        )
        .await;
    let tick = firing.time().expect("a time");
    assert!(near_now(tick.at()));
    assert_eq!(tick.entity_id(), None);

    let at = time_of_day(&rig, soon(3)).await;
    let firing = rig
        .fire(
            "time",
            TimeTrigger::at(at).on_weekdays([
                Weekday::Monday,
                Weekday::Tuesday,
                Weekday::Wednesday,
                Weekday::Thursday,
                Weekday::Friday,
                Weekday::Saturday,
                Weekday::Sunday,
            ]),
            false,
            || async {},
        )
        .await;
    assert!(near_now(firing.time().unwrap().at()));

    let alarm = InputDatetime::new("input_datetime.test_time");
    let alarm_at = time_of_day(&rig, soon(5)).await;
    rig.ws(
        "call_service",
        json!({"domain": "input_datetime", "service": "set_datetime",
               "service_data": {"time": alarm_at.strftime("%H:%M:%S").to_string()},
               "target": {"entity_id": alarm.id().as_str()}}),
    )
    .await;
    let firing = rig
        .fire(
            "time_entity",
            TimeTrigger::at(At::from(alarm).offset_before(Duration::from_secs(2))),
            false,
            || async {},
        )
        .await;
    let fired = firing.time().unwrap();
    assert_eq!(fired.entity_id(), Some(alarm.id().as_str()));
    assert!(near_now(fired.at()));

    rig.accepts(
        TimeTrigger::at(alarm)
            .or_at(Sensor::<Timestamp>::new("sensor.washer_finish"))
            .or_at(At::from(alarm).offset_after(Duration::from_millis(1500))),
    )
    .await;
    rig.accepts(
        TimePatternTrigger::new()
            .hours(TimePattern::At(2))
            .minutes(TimePattern::Every(15))
            .seconds(TimePattern::Any),
    )
    .await;
    rig.accepts(SunTrigger::sunset().offset_before(Duration::from_secs(3600)))
        .await;
    rig.accepts(SunTrigger::sunrise().offset_after(Duration::from_millis(90_500)))
        .await;
    rig.write_recording();
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn zones_webhooks_mqtt_and_assist() {
    let Some(rig) = Rig::new().await else { return };
    let tracker_id = format!("device_tracker.{}_phone", rig.run);
    let tracker = DeviceTracker::from_id(id(&tracker_id)).unwrap();
    let zone = Zone::new("zone.test_zone");
    let away = json!({"latitude": 10.0, "longitude": 10.0, "gps_accuracy": 5,
                      "source_type": "gps"});
    let near = json!({"latitude": 1.0, "longitude": 1.0, "gps_accuracy": 5,
                      "source_type": "gps"});
    rig.set(&tracker_id, "not_home", away.clone()).await;
    let firing = rig
        .fire("zone", ZoneTrigger::enter(tracker, zone), false, || {
            rig.set(&tracker_id, "Test zone", near.clone())
        })
        .await;
    let entered = firing.zone().expect("a zone firing");
    assert!(entered.entered() && !entered.left());
    assert_eq!(entered.entity_id(), Some(tracker_id.as_str()));
    assert_eq!(entered.zone_id(), Some("zone.test_zone"));
    assert_eq!(entered.zone().unwrap().friendly_name(), Some("Test zone"));
    assert_eq!(
        (entered.from().unwrap().state, entered.to().unwrap().state),
        ("not_home".to_owned(), "Test zone".to_owned())
    );
    rig.accepts(ZoneTrigger::leave(tracker, zone).or(DeviceTracker::new("device_tracker.other")))
        .await;
    rig.forget(&tracker_id).await;

    let hook = format!("{}_hook", rig.run);
    let firing = rig
        .fire(
            "webhook_json",
            WebhookTrigger::new(&hook).local_only(false),
            false,
            || async {
                http(
                    &rig,
                    "POST",
                    &format!("/api/webhook/{hook}?room=hall&room=porch&n=1"),
                    "application/json",
                    r#"{"action":"open","count":2}"#,
                    false,
                )
                .await;
            },
        )
        .await;
    let request = firing.webhook().expect("a webhook");
    assert_eq!(request.webhook_id(), Some(hook.as_str()));
    assert_eq!(request.json(), Some(&json!({"action": "open", "count": 2})));
    let firing = rig
        .fire(
            "webhook_form",
            WebhookTrigger::new(&hook)
                .local_only(false)
                .methods([WebhookMethod::Post, WebhookMethod::Put]),
            false,
            || async {
                http(
                    &rig,
                    "PUT",
                    &format!("/api/webhook/{hook}"),
                    "application/x-www-form-urlencoded",
                    "action=close&count=3",
                    false,
                )
                .await;
            },
        )
        .await;
    assert_eq!(firing.webhook().unwrap().json(), None);
    rig.accepts(
        WebhookTrigger::new(format!("{hook}_get"))
            .methods([WebhookMethod::Get, WebhookMethod::Head])
            .local_only(true),
    )
    .await;

    let topic = format!("crabode-test/{}/button", rig.run);
    let firing = rig
        .fire("mqtt", MqttTrigger::topic(&topic).qos(1), true, || {
            rig.service(
                "mqtt",
                "publish",
                json!({"topic": topic, "payload": r#"{"action":"single"}"#, "qos": 1}),
            )
        })
        .await;
    let message = firing.mqtt().expect("a message");
    assert_eq!(message.topic(), Some(topic.as_str()));
    assert_eq!(message.payload(), Some(r#"{"action":"single"}"#));
    assert_eq!(message.payload_json(), Some(&json!({"action": "single"})));
    assert!(message.qos().is_some());
    let firing = rig
        .fire(
            "mqtt_text",
            MqttTrigger::topic(format!("crabode-test/{}/+", rig.run)).payload("pressed"),
            true,
            || {
                rig.service(
                    "mqtt",
                    "publish",
                    json!({"topic": topic, "payload": "pressed"}),
                )
            },
        )
        .await;
    let message = firing.mqtt().unwrap();
    assert_eq!(message.payload(), Some("pressed"));
    assert_eq!(message.payload_json(), None);
    rig.accepts(MqttTrigger::topic("crabode-test/#").value_template("{{ value_json.action }}"))
        .await;

    let firing = rig
        .fire(
            "conversation",
            ConversationTrigger::new("crabode test {room}").or("crabode check [the] porch"),
            false,
            || async {
                let _ = rig
                    .ha
                    .call(
                        "conversation/process",
                        json!({"text": "crabode test kitchen", "language": "en"}),
                    )
                    .await;
            },
        )
        .await;
    let said = firing.conversation().expect("a sentence");
    assert_eq!(said.sentence(), Some("crabode test kitchen"));
    assert_eq!(said.slot("room"), Some(&json!("kitchen")));
    assert_eq!(said.language(), Some("en"));
    assert_eq!((said.device_id(), said.satellite_id()), (None, None));
    rig.write_recording();
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn calendar_events() {
    let Some(rig) = Rig::new().await else { return };
    let form: Value = serde_json::from_slice(
        &http(
            &rig,
            "POST",
            "/api/config/config_entries/flow",
            "application/json",
            &json!({"handler": "local_calendar"}).to_string(),
            true,
        )
        .await,
    )
    .unwrap();
    let flow = form["flow_id"].as_str().expect("a flow id");
    let done: Value = serde_json::from_slice(
        &http(
            &rig,
            "POST",
            &format!("/api/config/config_entries/flow/{flow}"),
            "application/json",
            &json!({"calendar_name": format!("Calendar {}", rig.run)}).to_string(),
            true,
        )
        .await,
    )
    .unwrap();
    let entry = done["result"]["entry_id"]
        .as_str()
        .expect("an entry id")
        .to_owned();
    let calendar_id = timeout(WAIT, async {
        loop {
            let registry = rig.ws("config/entity_registry/list", Value::Null).await;
            if let Some(id) = registry
                .as_array()
                .expect("a list")
                .iter()
                .find_map(|entity| {
                    (entity["config_entry_id"] == entry.as_str())
                        .then(|| entity["entity_id"].as_str().map(str::to_owned))
                        .flatten()
                })
            {
                return id;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the calendar entity");
    let calendar = Calendar::from_id(id(&calendar_id)).unwrap();
    rig.ws(
        "call_service",
        json!({"domain": "calendar", "service": "create_event",
               "service_data": {"summary": "Bins out", "location": "Kerb",
                                "description": "Blue bin",
                                "start_date_time": soon(4).to_string(),
                                "end_date_time": soon(120).to_string()},
               "target": {"entity_id": calendar_id}}),
    )
    .await;
    let firing = rig
        .fire(
            "calendar",
            CalendarTrigger::start(calendar).offset_before(Duration::from_secs(1)),
            false,
            || async {},
        )
        .await;
    let started = firing.calendar().expect("a calendar firing");
    assert!(started.is_start() && !started.is_end());
    assert_eq!(started.offset(), Some(SignedDuration::from_secs(-1)));
    let event = started.event().expect("the event");
    assert_eq!(event.summary(), "Bins out");
    assert_eq!(
        (event.location(), event.description()),
        (Some("Kerb"), Some("Blue bin"))
    );
    assert!(!event.is_all_day());
    rig.accepts(CalendarTrigger::end(calendar).offset_after(Duration::from_secs(600)))
        .await;

    http(
        &rig,
        "DELETE",
        &format!("/api/config/config_entries/entry/{entry}"),
        "application/json",
        "",
        true,
    )
    .await;
    rig.write_recording();
}
