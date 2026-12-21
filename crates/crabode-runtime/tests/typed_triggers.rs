//! The trigger builders write what Home Assistant reads, and the firing views read what it sends.
//!
//! The firings in `fixtures/triggers/` were recorded from real Home Assistant releases by the
//! ignored test `real_triggers` (with `CRABODE_TRIGGER_RECORD_DIR`); the real-world job uploads
//! a fresh recording on every run.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

use std::time::Duration;

use crabode_runtime::Timestamp;
use crabode_runtime::entity::{
    AlarmControlPanel, BinarySensor, Calendar, Climate, DeviceTracker, InputDatetime, InputNumber,
    Person, Sensor, Zone,
};
use crabode_runtime::jiff::SignedDuration;
use crabode_runtime::jiff::civil::{Weekday, time};
use crabode_runtime::state::{AlarmControlPanelStatus, HvacMode, OnOffState, SensorState};
use crabode_runtime::trigger::{
    At, CalendarTrigger, ConversationTrigger, EventTrigger, Firing, HomeAssistantTrigger, Limit,
    MqttTrigger, NotificationTrigger, NotificationUpdate, NumericStateTrigger, StateTrigger,
    SunTrigger, TagTrigger, TemplateTrigger, TimePattern, TimePatternTrigger, TimeTrigger, Trigger,
    WebhookMethod, WebhookTrigger, ZoneTrigger,
};
use serde_json::{Value, json};

const MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
const HALL_MOTION: BinarySensor = BinarySensor::new("binary_sensor.hall_motion");
const ALARM: AlarmControlPanel = AlarmControlPanel::new("alarm_control_panel.house");
const HALL: Climate = Climate::new("climate.hall");
const ATTIC: Sensor<f64> = Sensor::new("sensor.attic_temperature");
const LIMIT: InputNumber = InputNumber::new("input_number.attic_limit");
const WAKE_UP: InputDatetime = InputDatetime::new("input_datetime.wake_up");
const WASHER_DONE: Sensor<Timestamp> = Sensor::new("sensor.washer_finish");
const ALEX: Person = Person::new("person.alex");
const PHONE: DeviceTracker = DeviceTracker::new("device_tracker.phone");
const HOME: Zone = Zone::new("zone.home");
const BINS: Calendar = Calendar::new("calendar.bins");

fn written(trigger: impl serde::Serialize) -> Value {
    serde_json::to_value(trigger).unwrap()
}

#[test]
fn a_state_trigger_is_written_as_home_assistant_reads_it() {
    assert_eq!(
        written(StateTrigger::of(MOTION).to("on")),
        json!({"trigger": "state", "entity_id": "binary_sensor.porch_motion", "to": "on"})
    );
    assert_eq!(
        written(
            StateTrigger::of(MOTION)
                .or(HALL_MOTION)
                .from_any(["off", "unknown"])
                .not_to_any(["unavailable"])
                .for_at_least(Duration::from_millis(120_250))
                .id("still")
                .alias("Still")
        ),
        json!({"trigger": "state",
               "entity_id": ["binary_sensor.porch_motion", "binary_sensor.hall_motion"],
               "from": ["off", "unknown"], "not_to": ["unavailable"],
               "for": {"seconds": 120, "milliseconds": 250}, "id": "still", "alias": "Still"})
    );
    assert_eq!(
        written(StateTrigger::of(ALARM).to(AlarmControlPanelStatus::Triggered)),
        json!({"trigger": "state", "entity_id": "alarm_control_panel.house", "to": "triggered"})
    );
    assert_eq!(
        written(
            StateTrigger::of(HALL)
                .not_from(HvacMode::Off)
                .not_to("unavailable")
        ),
        json!({"trigger": "state", "entity_id": "climate.hall", "not_from": "off",
               "not_to": "unavailable"})
    );
}

#[test]
fn a_state_trigger_keeps_only_one_of_each_pair() {
    assert_eq!(
        written(
            StateTrigger::of(MOTION)
                .not_to("off")
                .to("on")
                .not_from("on")
                .from("off")
        ),
        json!({"trigger": "state", "entity_id": "binary_sensor.porch_motion", "to": "on",
               "from": "off"})
    );
    assert_eq!(
        written(StateTrigger::of(MOTION).to("on").state_changes_only()),
        json!({"trigger": "state", "entity_id": "binary_sensor.porch_motion", "to": null})
    );
    assert_eq!(
        written(
            StateTrigger::of(HALL)
                .to("heat")
                .attribute("hvac_action")
                .from("idle")
                .to("heating")
        ),
        json!({"trigger": "state", "entity_id": "climate.hall", "attribute": "hvac_action",
               "from": "idle", "to": "heating"})
    );
}

#[test]
fn a_numeric_state_trigger_takes_numbers_and_entities() {
    assert_eq!(
        written(NumericStateTrigger::above(ATTIC, 28.0).for_at_least(Duration::from_secs(600))),
        json!({"trigger": "numeric_state", "entity_id": "sensor.attic_temperature",
               "above": 28.0, "for": {"seconds": 600}})
    );
    assert_eq!(
        written(
            NumericStateTrigger::between(ATTIC, 18, Limit::entity(LIMIT))
                .attribute("feels_like")
                .value_template("{{ state | float }}")
        ),
        json!({"trigger": "numeric_state", "entity_id": "sensor.attic_temperature",
               "above": 18, "below": "input_number.attic_limit", "attribute": "feels_like",
               "value_template": "{{ state | float }}"})
    );
    assert_eq!(
        written(NumericStateTrigger::below(ATTIC, -2.5)),
        json!({"trigger": "numeric_state", "entity_id": "sensor.attic_temperature",
               "below": -2.5})
    );
}

#[test]
fn time_triggers_write_times_entities_and_offsets() {
    assert_eq!(
        written(
            TimeTrigger::at(time(6, 30, 0, 0))
                .or_at(WAKE_UP)
                .or_at(At::from(WASHER_DONE).offset_before(Duration::from_secs(300)))
                .on_weekdays([Weekday::Monday, Weekday::Sunday])
        ),
        json!({"trigger": "time",
               "at": ["06:30:00", "input_datetime.wake_up",
                      {"entity_id": "sensor.washer_finish", "offset": {"seconds": -300}}],
               "weekday": ["mon", "sun"]})
    );
    assert_eq!(
        written(TimeTrigger::at(
            At::from(time(7, 0, 0, 0)).offset_after(Duration::from_secs(5))
        )),
        json!({"trigger": "time", "at": "07:00:00"}),
        "a time of day has no offset"
    );
    assert_eq!(
        written(
            TimePatternTrigger::new()
                .hours(TimePattern::At(2))
                .minutes(TimePattern::Every(15))
                .seconds(TimePattern::Any)
        ),
        json!({"trigger": "time_pattern", "hours": 2, "minutes": "/15", "seconds": "*"})
    );
}

#[test]
fn the_other_platforms_are_written_as_home_assistant_reads_them() {
    let cases: Vec<(Trigger, Value)> = vec![
        (
            EventTrigger::of("doorbell")
                .or("chime")
                .data("button", "front")
                .by_user("u1")
                .into(),
            json!({"trigger": "event", "event_type": ["doorbell", "chime"],
                   "event_data": {"button": "front"}, "context": {"user_id": "u1"}}),
        ),
        (
            HomeAssistantTrigger::shutdown().into(),
            json!({"trigger": "homeassistant", "event": "shutdown"}),
        ),
        (
            SunTrigger::sunset()
                .offset_before(Duration::from_millis(1_800_500))
                .into(),
            json!({"trigger": "sun", "event": "sunset",
                   "offset": {"seconds": -1800, "milliseconds": -500}}),
        ),
        (
            SunTrigger::sunrise().into(),
            json!({"trigger": "sun", "event": "sunrise"}),
        ),
        (
            ZoneTrigger::enter(ALEX, HOME).into(),
            json!({"trigger": "zone", "entity_id": "person.alex", "zone": "zone.home",
                   "event": "enter"}),
        ),
        (
            ZoneTrigger::leave(PHONE, HOME)
                .or(DeviceTracker::new("device_tracker.tablet"))
                .into(),
            json!({"trigger": "zone", "entity_id": ["device_tracker.phone",
                   "device_tracker.tablet"], "zone": "zone.home", "event": "leave"}),
        ),
        (
            TemplateTrigger::new("{{ true }}")
                .for_at_least(Duration::from_secs(5))
                .into(),
            json!({"trigger": "template", "value_template": "{{ true }}",
                   "for": {"seconds": 5}}),
        ),
        (
            WebhookTrigger::new("gate")
                .methods([WebhookMethod::Get, WebhookMethod::Head])
                .local_only(false)
                .into(),
            json!({"trigger": "webhook", "webhook_id": "gate",
                   "allowed_methods": ["GET", "HEAD"], "local_only": false}),
        ),
        (
            MqttTrigger::topic("hall/button")
                .payload("single")
                .value_template("{{ value_json.action }}")
                .qos(1)
                .into(),
            json!({"trigger": "mqtt", "topic": "hall/button", "payload": "single",
                   "value_template": "{{ value_json.action }}", "qos": 1}),
        ),
        (
            TagTrigger::of("a").or("b").scanned_by("d1").into(),
            json!({"trigger": "tag", "tag_id": ["a", "b"], "device_id": "d1"}),
        ),
        (
            CalendarTrigger::start(BINS)
                .offset_before(Duration::from_secs(5 * 3600))
                .into(),
            json!({"trigger": "calendar", "entity_id": "calendar.bins", "event": "start",
                   "offset": {"seconds": -18000}}),
        ),
        (
            CalendarTrigger::end(BINS).into(),
            json!({"trigger": "calendar", "entity_id": "calendar.bins", "event": "end"}),
        ),
        (
            ConversationTrigger::new("movie night")
                .or("start the {film}")
                .into(),
            json!({"trigger": "conversation", "command": ["movie night", "start the {film}"]}),
        ),
        (
            NotificationTrigger::of("login")
                .updates([NotificationUpdate::Added, NotificationUpdate::Removed])
                .into(),
            json!({"trigger": "persistent_notification", "notification_id": "login",
                   "update_type": ["added", "removed"]}),
        ),
        (
            NotificationTrigger::any().into(),
            json!({"trigger": "persistent_notification"}),
        ),
    ];
    for (trigger, expected) in cases {
        assert_eq!(trigger.as_json(), &expected);
        assert_eq!(written(&trigger), expected);
    }
}

#[test]
fn a_list_of_triggers_is_a_list_and_json_stays_as_written() {
    let device = json!({"trigger": "device", "domain": "mqtt", "device_id": "d1",
                        "type": "action", "subtype": "single"});
    assert_eq!(
        written([
            Trigger::from(EventTrigger::of("doorbell")),
            Trigger::json(device.clone())
        ]),
        json!([{"trigger": "event", "event_type": "doorbell"}, device])
    );
    assert_eq!(
        StateTrigger::of(MOTION).to("on").to_json(),
        written(StateTrigger::of(MOTION).to("on"))
    );
}

// ---- the firings, as recorded ----

const RELEASES: [&str; 2] = ["2025.12", "2026.12"];

fn recorded(release: &str, name: &str) -> Firing {
    let path = format!(
        "{}/tests/fixtures/triggers/home-assistant-{release}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let recording: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let event = &recording["firings"][name];
    assert!(event.is_object(), "{name} is not in {path}");
    Firing::new(event["variables"].clone(), None)
}

fn each(name: &str, check: impl Fn(&str, &Firing)) {
    for release in RELEASES {
        check(release, &recorded(release, name));
    }
}

#[test]
fn a_state_firing_reads_both_states() {
    each("state", |release, firing| {
        let change = firing.state_change().expect(release);
        assert_eq!(
            change.entity_id(),
            Some("binary_sensor.rec_motion"),
            "{release}"
        );
        let (from, to) = (change.from().unwrap(), change.to().unwrap());
        assert_eq!((from.state.as_str(), to.state.as_str()), ("off", "on"));
        assert_eq!(to.attributes["device_class"], "motion");
        assert!(to.last_changed > from.last_changed, "{release}");
        assert!(to.context.user_id.is_some(), "{release}");
        assert!(
            change
                .to_as::<OnOffState>()
                .value()
                .is_some_and(OnOffState::is_on)
        );
        assert!(
            change
                .from_as::<OnOffState>()
                .value()
                .is_some_and(|state| !state.is_on())
        );
        assert_eq!(change.held_for(), None);
        assert_eq!(
            (change.attribute(), change.above(), change.below()),
            (None, None, None)
        );
        assert_eq!(
            (firing.id(), firing.index(), firing.alias()),
            (Some("0"), Some(0), None)
        );
        assert!(firing.event().is_none() && firing.zone().is_none() && firing.mqtt().is_none());
    });
    each("state_for", |release, firing| {
        let change = firing.state_change().unwrap();
        assert_eq!(
            change.held_for(),
            Some(Duration::from_millis(1500)),
            "{release}"
        );
        assert_eq!(
            (firing.id(), firing.alias()),
            (Some("held"), Some("Motion held"))
        );
    });
    each("state_attribute", |release, firing| {
        let change = firing.state_change().unwrap();
        assert_eq!(change.attribute(), Some("level"), "{release}");
        assert_eq!(change.to().unwrap().attributes["level"], 4);
    });
    each("template", |release, firing| {
        assert_eq!(firing.platform(), Some("template"));
        let change = firing.state_change().expect(release);
        assert_eq!(change.to().unwrap().state, "on");
    });
    each("numeric_state", |release, firing| {
        let change = firing.state_change().expect(release);
        assert_eq!((change.above(), change.below()), (Some(4.0), Some(50.5)));
        let level = change.to_as::<SensorState<f64>>();
        assert_eq!(level.value().map(SensorState::value), Some(&5.5));
    });
}

#[test]
fn an_event_firing_reads_the_event() {
    each("event", |release, firing| {
        let event = firing.event().expect(release);
        assert_eq!(event.event_type(), Some("rec_ring"));
        assert_eq!(event.data(), &json!({"button": "front", "pressed": 2}));
        assert_eq!(event.origin(), Some("LOCAL"));
        assert!(event.time_fired().is_some());
        assert!(event.context().unwrap().user_id.is_some());
        assert_eq!(firing.description(), Some("event 'rec_ring'"));
    });
    each("event_list", |release, firing| {
        assert_eq!(
            (firing.id(), firing.index()),
            (Some("second"), Some(1)),
            "{release}"
        );
    });
    each("tag", |release, firing| {
        let tag = firing.tag().expect(release);
        assert_eq!((tag.tag_id(), tag.device_id()), (Some("rec_tag"), None));
        assert_eq!(tag.event().event_type(), Some("tag_scanned"));
        assert!(firing.event().is_none());
    });
}

#[test]
fn a_time_firing_reads_when() {
    for name in ["time", "time_pattern", "time_entity"] {
        each(name, |release, firing| {
            let time = firing.time().expect(release);
            assert!(time.at().is_some(), "{release} {name}");
        });
    }
    each("time_entity", |release, firing| {
        assert_eq!(
            firing.time().unwrap().entity_id(),
            Some("input_datetime.test_time"),
            "{release}"
        );
    });
    each("time", |_, firing| {
        assert_eq!(firing.time().unwrap().entity_id(), None);
    });
}

#[test]
fn a_zone_firing_reads_the_zone_and_the_states() {
    each("zone", |release, firing| {
        let zone = firing.zone().expect(release);
        assert!(zone.entered() && !zone.left());
        assert_eq!(zone.entity_id(), Some("device_tracker.rec_phone"));
        assert_eq!(zone.zone_id(), Some("zone.test_zone"));
        assert_eq!(zone.zone().unwrap().attributes["radius"], 1000.0);
        assert_eq!(zone.to().unwrap().state, "Test zone");
        assert_eq!(zone.from().unwrap().state, "not_home");
    });
}

#[test]
fn a_webhook_firing_reads_json_only() {
    each("webhook_json", |release, firing| {
        let hook = firing.webhook().expect(release);
        assert_eq!(hook.webhook_id(), Some("rec_hook"));
        assert_eq!(hook.json(), Some(&json!({"action": "open", "count": 2})));
        let query = firing.get("query").unwrap();
        assert!(
            query["repr"].as_str().unwrap().contains("'room': 'hall'"),
            "Home Assistant sends the query as Python text: {query}"
        );
    });
    each("webhook_form", |release, firing| {
        assert_eq!(firing.webhook().unwrap().json(), None, "{release}");
        assert!(
            firing.get("data").unwrap()["repr"]
                .as_str()
                .unwrap()
                .contains("'close'")
        );
    });
}

#[test]
fn an_mqtt_firing_reads_the_message() {
    each("mqtt", |release, firing| {
        let message = firing.mqtt().expect(release);
        assert_eq!(message.topic(), Some("crabode-test/rec/button"));
        assert_eq!(message.payload_json(), Some(&json!({"action": "single"})));
        assert!(message.qos().is_some());
    });
    each("mqtt_text", |release, firing| {
        let message = firing.mqtt().expect(release);
        assert_eq!(
            (message.payload(), message.payload_json()),
            (Some("pressed"), None)
        );
    });
}

#[test]
fn the_firings_of_assist_notifications_and_calendars() {
    each("conversation", |release, firing| {
        let said = firing.conversation().expect(release);
        assert_eq!(said.sentence(), Some("crabode test kitchen"));
        assert_eq!(said.slot("room"), Some(&json!("kitchen")));
        assert_eq!(said.slots().map(serde_json::Map::len), Some(1));
        assert_eq!(said.language(), Some("en"));
        assert_eq!((said.device_id(), said.satellite_id()), (None, None));
    });
    each("persistent_notification", |release, firing| {
        let note = firing.notification().expect(release);
        assert_eq!(note.update(), Some(NotificationUpdate::Added));
        assert_eq!(note.notification_id(), Some("rec_note"));
        assert_eq!(
            (note.title(), note.message()),
            (Some("Bins"), Some("Put the bins out"))
        );
        assert!(note.created_at().is_some());
    });
    each("persistent_notification_removed", |release, firing| {
        let removed = firing.notification().unwrap().update();
        assert_eq!(removed, Some(NotificationUpdate::Removed), "{release}");
    });
    each("calendar", |release, firing| {
        let calendar = firing.calendar().expect(release);
        assert!(calendar.is_start() && !calendar.is_end());
        assert_eq!(calendar.offset(), Some(SignedDuration::from_secs(-1)));
        let event = calendar.event().expect("the event");
        assert_eq!(event.summary(), "Bins out");
        assert_eq!(
            (event.location(), event.description()),
            (Some("Kerb"), Some("Blue bin"))
        );
        assert!(!event.is_all_day());
    });
}

/// Not recorded: the shape `sun/trigger.py` writes in 2025.12 and 2026.12, with the offset as the
/// WebSocket API writes a duration.
#[test]
fn a_sun_firing_reads_as_home_assistant_writes_it() {
    let firing = Firing::new(
        json!({"trigger": {"id": "0", "idx": "0", "alias": null, "platform": "sun",
                           "event": "sunset", "description": "sunset with offset",
                           "offset": {"__type": "<class 'datetime.timedelta'>",
                                      "total_seconds": -1800.0}}}),
        None,
    );
    let sun = firing.sun().expect("a sun firing");
    assert!(sun.is_sunset() && !sun.is_sunrise());
    assert_eq!(sun.offset(), Some(SignedDuration::from_secs(-1800)));
}

#[test]
fn a_firing_of_an_unexpected_shape_reads_as_nothing() {
    let firing = Firing::new(
        json!({"trigger": {"platform": "state", "from_state": {"state": 1}, "to_state": "on",
                           "for": "soon", "idx": "x"}}),
        None,
    );
    let change = firing.state_change().unwrap();
    assert_eq!(
        (change.from(), change.to(), change.held_for()),
        (None, None, None)
    );
    assert_eq!(firing.index(), None);
    assert!(Firing::new(Value::Null, None).state_change().is_none());
}
