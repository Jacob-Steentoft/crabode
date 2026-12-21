//! The typed view of each domain's state. Every entity and value is made up.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::float_cmp
)]

use crabode_runtime::StateCache;
use crabode_runtime::entity::{
    AlarmControlPanel, Automation, BinarySensor, Button, Calendar, Climate, Counter, Cover, Date,
    Datetime, DeviceTracker, Entity, EntityId, Event, Fan, GenericEntity, Humidifier, InputBoolean,
    InputButton, InputDatetime, InputNumber, InputSelect, InputText, LawnMower, Light, Lock,
    MediaPlayer, Number, Person, Remote, Scene, Schedule, Script, Select, Sensor, Sun, Switch,
    Text, Time, Timer, Todo, Update, Vacuum, WaterHeater, Weather, Zone,
};
use crabode_runtime::features::{
    AlarmControlPanelFeatures, CalendarFeatures, HumidifierFeatures, LawnMowerFeatures,
    TodoFeatures, WaterHeaterFeatures,
};
use crabode_runtime::state::{
    AlarmCodeFormat, AlarmControlPanelStatus, ColorMode, CoverStatus, HumidifierAction, HvacAction,
    HvacMode, LawnMowerActivity, LockStatus, MediaStatus, OnOffState, RawState, Reading, TextState,
    TimerStatus, VacuumStatus, WaterHeaterMode,
};
use jiff::Timestamp;
use jiff::civil;
use serde_json::{Value, json};

/// Reads `entity` from a cache that holds it with this state and these attributes.
fn read<E: Entity>(entity: E, state: &str, attributes: Value) -> Reading<E::State> {
    let mut cache = StateCache::new();
    cache
        .apply(&json!({"a": {entity.id().as_str(): {
            "s": state, "a": attributes, "c": "01JFAAAAAAAAAAAAAAAAAAAAAA", "lc": 1_797_500_000.0,
        }}}))
        .expect("a well-formed addition");
    cache.get(entity)
}

/// The value of a reading that must have one.
fn value<T: std::fmt::Debug>(reading: Reading<T>) -> T {
    match reading {
        Reading::Value(value) => value,
        other => panic!("expected a value, got {other:?}"),
    }
}

fn time(text: &str) -> Timestamp {
    text.parse().expect("a point in time")
}

// -----------------------------------------------------------------------------------------
// Availability, the same for every domain
// -----------------------------------------------------------------------------------------

/// The four ways to have no value, for one handle.
fn assert_availability<E: Entity>(entity: E)
where
    E::State: std::fmt::Debug,
{
    let name = entity.id();
    assert!(StateCache::new().get(entity).is_missing(), "{name}");

    let unavailable = read(entity, "unavailable", json!({"friendly_name": "Thing"}));
    assert!(unavailable.is_unavailable(), "{name}: {unavailable:?}");
    assert!(!unavailable.has_value() && unavailable.value().is_none());

    let unknown = read(entity, "unknown", json!({}));
    assert!(unknown.is_unknown(), "{name}: {unknown:?}");

    // Restored from the registry, integration not loaded: not the same as unavailable.
    let not_loaded = read(
        entity,
        "unavailable",
        json!({"restored": true, "supported_features": 0}),
    );
    assert!(not_loaded.is_not_loaded(), "{name}: {not_loaded:?}");
    assert!(!not_loaded.is_unavailable(), "{name}");
    assert!(!not_loaded.has_value(), "{name}");

    // Only `restored: true` with `unavailable` means that.
    assert!(read(entity, "unavailable", json!({"restored": false})).is_unavailable());
    assert!(read(entity, "unavailable", json!({"restored": "true"})).is_unavailable());
    assert!(!read(entity, "unknown", json!({"restored": true})).is_not_loaded());
}

#[test]
fn availability_is_the_same_for_every_handle() {
    assert_availability(Light::new("light.porch"));
    assert_availability(Switch::new("switch.cellar_pump"));
    assert_availability(BinarySensor::new("binary_sensor.porch_motion"));
    assert_availability(Sensor::<String>::new("sensor.washer_programme"));
    assert_availability(Sensor::<f64>::new("sensor.attic_temperature"));
    assert_availability(Sensor::<i64>::new("sensor.garage_door_openings"));
    assert_availability(Sensor::<bool>::new("sensor.studio_window"));
    assert_availability(Sensor::<Timestamp>::new("sensor.cellar_pump_last_run"));
    assert_availability(Climate::new("climate.studio"));
    assert_availability(MediaPlayer::new("media_player.studio_speaker"));
    assert_availability(Select::new("select.washer_programme"));
    assert_availability(InputSelect::new("input_select.house_mode"));
    assert_availability(InputBoolean::new("input_boolean.guest_mode"));
    assert_availability(InputNumber::new("input_number.attic_fan_threshold"));
    assert_availability(Number::new("number.studio_speaker_bass"));
    assert_availability(InputText::new("input_text.door_note"));
    assert_availability(Button::new("button.garage_door_identify"));
    assert_availability(InputButton::new("input_button.doorbell_test"));
    assert_availability(Event::new("event.studio_remote_button"));
    assert_availability(Person::new("person.resident_one"));
    assert_availability(DeviceTracker::new("device_tracker.resident_one_phone"));
    assert_availability(Vacuum::new("vacuum.cellar_robot"));
    assert_availability(AlarmControlPanel::new("alarm_control_panel.house"));
    assert_availability(WaterHeater::new("water_heater.boiler"));
    assert_availability(Humidifier::new("humidifier.cellar_dryer"));
    assert_availability(LawnMower::new("lawn_mower.garden"));
    assert_availability(Cover::new("cover.garage_door"));
    assert_availability(Fan::new("fan.attic"));
    assert_availability(Lock::new("lock.porch_door"));
    assert_availability(Scene::new("scene.studio_evening"));
    assert_availability(Script::new("script.goodnight"));
    assert_availability(Automation::new("automation.porch_light"));
    assert_availability(Sun::new("sun.sun"));
    assert_availability(Weather::new("weather.rooftop_station"));
    assert_availability(Timer::new("timer.laundry"));
    assert_availability(Remote::new("remote.studio_tv"));
    assert_availability(Update::new("update.garage_door_firmware"));
    assert_availability(Date::new("date.holiday_start"));
    assert_availability(Time::new("time.wake_up"));
    assert_availability(Datetime::new("datetime.next_service"));
    assert_availability(Text::new("text.display_message"));
    assert_availability(InputDatetime::new("input_datetime.guests_arrive"));
    assert_availability(Counter::new("counter.visitors"));
    assert_availability(Schedule::new("schedule.quiet_hours"));
    assert_availability(Zone::new("zone.allotment"));
    assert_availability(Calendar::new("calendar.bin_collection"));
    assert_availability(Todo::new("todo.shopping"));
    assert_availability(GenericEntity::new("valve.garden_sprinkler"));
    assert_availability(EntityId::new("valve.garden_sprinkler"));
}

#[test]
fn a_reading_has_helpers() {
    let on = read(Switch::new("switch.cellar_pump"), "on", json!({}));
    assert!(on.has_value());
    assert!(on.is_and(OnOffState::is_on));
    assert!(!on.is_and(OnOffState::is_off));
    assert_eq!(on.clone().map(|pump| pump.is_on()), Reading::Value(true));
    assert!(on.into_value().is_some());

    let gone = read(Switch::new("switch.cellar_pump"), "unavailable", json!({}));
    assert!(!gone.is_and(OnOffState::is_on));
    assert!(!gone.is_and(OnOffState::is_off));
    assert_eq!(gone.map(|pump| pump.is_on()), Reading::Unavailable);
}

#[test]
fn the_raw_state_is_always_at_hand() {
    let light = value(read(
        Light::new("light.porch"),
        "on",
        json!({"friendly_name": "Porch", "transition_ms": 400, "scenes": ["Dawn", "Dusk"], "nothing": null}),
    ));
    assert_eq!(light.raw().state, "on");
    assert_eq!(light.raw().friendly_name(), Some("Porch"));
    assert_eq!(light.raw().last_changed, time("2026-12-17T09:33:20Z"));
    assert_eq!(
        light.raw().context.id.as_deref(),
        Some("01JFAAAAAAAAAAAAAAAAAAAAAA")
    );
    assert_eq!(light.attr::<u32>("transition_ms"), Some(400));
    assert_eq!(light.attr::<f64>("transition_ms"), Some(400.0));
    assert_eq!(
        light.attr::<Vec<String>>("scenes"),
        Some(vec!["Dawn".to_owned(), "Dusk".to_owned()])
    );
    // Absent, null, and of another type are all `None`.
    assert_eq!(light.attr::<u32>("missing"), None);
    assert_eq!(light.attr::<u32>("nothing"), None);
    assert_eq!(light.attr::<Value>("nothing"), None);
    assert_eq!(light.attr::<u32>("friendly_name"), None);
    assert_eq!(light.attr::<String>("transition_ms"), None);
    assert_eq!(light.raw().attr_str("transition_ms"), None);

    // A raw state can be built by hand.
    let raw = RawState::new("idle")
        .with_attribute("volume", 3)
        .with_attribute("name", "Robot");
    assert_eq!(raw.attr::<u8>("volume"), Some(3));
    assert_eq!(raw.attr_str("name"), Some("Robot"));
    assert_eq!(raw.last_changed, Timestamp::UNIX_EPOCH);
    assert!(!raw.is_unavailable() && !raw.is_unknown() && !raw.is_not_loaded());
    assert!(RawState::new("unavailable").is_unavailable());
    assert!(RawState::new("unknown").is_unknown());
    let restored = RawState::new("unavailable").with_attribute("restored", true);
    assert!(restored.is_not_loaded() && !restored.is_unavailable());
}

// -----------------------------------------------------------------------------------------
// On/off domains
// -----------------------------------------------------------------------------------------

fn assert_on_off<E: Entity<State = OnOffState>>(entity: E) {
    let on = value(read(entity, "on", json!({"device_class": "motion"})));
    assert!(on.is_on() && !on.is_off());
    assert_eq!(on.device_class(), Some("motion"));
    let off = value(read(entity, "off", json!({"device_class": 7})));
    assert!(off.is_off() && !off.is_on());
    assert_eq!(off.device_class(), None);
    // Neither on nor off: there is a state, and it is not a value.
    assert!(read(entity, "", json!({})).is_malformed());
    assert!(read(entity, "On", json!({})).is_malformed());
    assert!(read(entity, "standby", json!({})).is_malformed());
}

#[test]
fn on_off_domains() {
    assert_on_off(Switch::new("switch.cellar_pump"));
    assert_on_off(BinarySensor::new("binary_sensor.porch_motion"));
    assert_on_off(InputBoolean::new("input_boolean.guest_mode"));
    assert_on_off(Script::new("script.goodnight"));
    assert_on_off(Automation::new("automation.porch_light"));
    assert_on_off(Remote::new("remote.studio_tv"));
    assert_on_off(Update::new("update.garage_door_firmware"));
}

#[test]
fn fan() {
    const ATTIC: Fan = Fan::new("fan.attic");
    let fan = value(read(
        ATTIC,
        "on",
        json!({"percentage": 66, "preset_mode": "breeze", "preset_modes": ["breeze", "night"]}),
    ));
    assert!(fan.is_on() && !fan.is_off());
    assert_eq!(fan.percentage(), Some(66));
    assert_eq!(fan.preset_mode(), Some("breeze"));
    assert_eq!(
        fan.attr::<Vec<String>>("preset_modes")
            .map(|modes| modes.len()),
        Some(2)
    );

    let fan = value(read(
        ATTIC,
        "off",
        json!({"percentage": 250, "preset_mode": null}),
    ));
    assert!(fan.is_off());
    assert_eq!(fan.percentage(), None);
    assert_eq!(fan.preset_mode(), None);
    let fan = value(read(ATTIC, "on", json!({"percentage": "fast"})));
    assert_eq!(fan.percentage(), None);
    assert!(read(ATTIC, "spinning", json!({})).is_malformed());
}

// -----------------------------------------------------------------------------------------
// Light
// -----------------------------------------------------------------------------------------

const PORCH: Light = Light::new("light.porch");

#[test]
fn a_light_that_is_on() {
    let light = value(read(
        PORCH,
        "on",
        json!({
            "brightness": 128,
            "color_mode": "color_temp",
            "color_temp_kelvin": 2700,
            "supported_color_modes": ["color_temp", "xy", "sparkle"],
            "rgb_color": [255, 167, 87],
            "hs_color": [28.4, 65.9],
            "xy_color": [0.526, 0.387],
            "effect": "candle",
            "friendly_name": "Porch",
        }),
    ));
    assert!(light.is_on() && !light.is_off());
    assert_eq!(light.brightness(), Some(128));
    assert_eq!(light.brightness_percent(), Some(50));
    assert_eq!(light.color_temp_kelvin(), Some(2700));
    assert_eq!(light.color_mode(), Some(ColorMode::ColorTemp));
    assert_eq!(
        light.supported_color_modes(),
        [
            ColorMode::ColorTemp,
            ColorMode::Xy,
            ColorMode::Other("sparkle".to_owned())
        ]
    );
    assert_eq!(light.rgb(), Some((255, 167, 87)));
    assert_eq!(light.hs(), Some((28.4, 65.9)));
    assert_eq!(light.xy(), Some((0.526, 0.387)));
    assert_eq!(light.effect(), Some("candle"));
    assert_eq!(light.members(), None);
    assert_eq!(ColorMode::Rgbww.as_str(), "rgbww");
    assert_eq!(ColorMode::from_text("onoff"), ColorMode::OnOff);
    assert_eq!(
        ColorMode::Other("sparkle".to_owned()).to_string(),
        "sparkle"
    );
}

#[test]
fn a_light_that_is_off_has_nulls() {
    let light = value(read(
        PORCH,
        "off",
        json!({
            "brightness": null,
            "color_mode": null,
            "color_temp_kelvin": null,
            "supported_color_modes": ["brightness"],
            "rgb_color": null,
            "hs_color": null,
            "xy_color": null,
            "effect": null,
        }),
    ));
    assert!(light.is_off());
    assert_eq!(light.brightness(), None);
    assert_eq!(light.brightness_percent(), None);
    assert_eq!(light.color_temp_kelvin(), None);
    assert_eq!(light.color_mode(), None);
    assert_eq!(light.supported_color_modes(), [ColorMode::Brightness]);
    assert_eq!(light.rgb(), None);
    assert_eq!(light.hs(), None);
    assert_eq!(light.xy(), None);
    assert_eq!(light.effect(), None);
}

#[test]
fn brightness_in_percent() {
    let percent = |brightness: Value| {
        value(read(PORCH, "on", json!({"brightness": brightness}))).brightness_percent()
    };
    assert_eq!(percent(json!(0)), Some(0));
    // A lit light is never at 0 %.
    assert_eq!(percent(json!(1)), Some(1));
    assert_eq!(percent(json!(3)), Some(1));
    assert_eq!(percent(json!(4)), Some(2));
    assert_eq!(percent(json!(127)), Some(50));
    assert_eq!(percent(json!(254)), Some(100));
    assert_eq!(percent(json!(255)), Some(100));
    // A float is rounded.
    assert_eq!(percent(json!(127.6)), Some(50));
    // Outside 0–255 there is no brightness.
    assert_eq!(percent(json!(256)), None);
    assert_eq!(percent(json!(-1)), None);
    assert_eq!(percent(json!(1e40)), None);
}

#[test]
fn a_light_with_attributes_of_the_wrong_type() {
    let light = value(read(
        PORCH,
        "on",
        json!({
            "brightness": "bright",
            "color_mode": 4,
            "color_temp_kelvin": -2700,
            "supported_color_modes": ["xy", 5],
            "rgb_color": [255, 167],
            "hs_color": "red",
            "xy_color": [0.5, 0.4, 0.3],
            "effect": {"name": "candle"},
            "entity_id": "light.garage",
        }),
    ));
    assert!(light.is_on());
    assert_eq!(light.brightness(), None);
    assert_eq!(light.brightness_percent(), None);
    assert_eq!(light.color_mode(), None);
    assert_eq!(light.color_temp_kelvin(), None);
    assert_eq!(light.supported_color_modes(), []);
    assert_eq!(light.rgb(), None);
    assert_eq!(light.hs(), None);
    assert_eq!(light.xy(), None);
    assert_eq!(light.effect(), None);
    assert_eq!(light.members(), None);

    let light = value(read(
        PORCH,
        "on",
        json!({"rgb_color": [255, 300, 0], "supported_color_modes": "xy"}),
    ));
    assert_eq!(light.rgb(), None);
    assert_eq!(light.supported_color_modes(), []);
    assert!(read(PORCH, "dim", json!({})).is_malformed());
}

#[test]
fn a_light_group_lists_its_members() {
    const STUDIO: Light = Light::new("light.studio");
    let group = value(read(
        STUDIO,
        "on",
        json!({"entity_id": ["light.studio_desk", "light.studio_shelf"], "brightness": 255}),
    ));
    let members = group.members().expect("a group");
    assert_eq!(
        members,
        [
            EntityId::new("light.studio_desk"),
            EntityId::new("light.studio_shelf")
        ]
    );
    assert_eq!(
        Light::from_id(members[0]),
        Ok(Light::new("light.studio_desk"))
    );

    let empty = value(read(STUDIO, "off", json!({"entity_id": []})));
    assert_eq!(empty.members(), Some(Vec::new()));
    // One element that is not an entity id: no member list at all.
    for bad in [
        json!(["light.studio_desk", 5]),
        json!(["light.studio_desk", "Studio Shelf"]),
    ] {
        let group = value(read(STUDIO, "on", json!({"entity_id": bad})));
        assert_eq!(group.members(), None);
    }
}

// -----------------------------------------------------------------------------------------
// Sensor
// -----------------------------------------------------------------------------------------

const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
const GARAGE_DOOR_OPENINGS: Sensor<i64> = Sensor::new("sensor.garage_door_openings");
const STUDIO_WINDOW: Sensor<bool> = Sensor::new("sensor.studio_window");
const CELLAR_PUMP_LAST_RUN: Sensor<Timestamp> = Sensor::new("sensor.cellar_pump_last_run");

/// The value of a sensor with this state and no attributes, if it has one.
fn sensor<T: crabode_runtime::state::SensorValue>(sensor: Sensor<T>, state: &str) -> Option<T> {
    let reading = read(sensor, state, json!({}));
    reading
        .into_value()
        .map(crabode_runtime::state::SensorState::into_value)
}

#[test]
fn a_sensor_reads_its_state_as_its_type() {
    let attributes = json!({
        "unit_of_measurement": "°C",
        "device_class": "temperature",
        "state_class": "measurement",
    });
    let attic = value(read(ATTIC_TEMPERATURE, "17.5", attributes.clone()));
    assert_eq!(*attic.value(), 17.5);
    assert_eq!(attic.unit(), Some("°C"));
    assert_eq!(attic.device_class(), Some("temperature"));
    assert_eq!(attic.state_class(), Some("measurement"));
    assert_eq!(attic.raw().state, "17.5");
    assert_eq!(
        attic.attr::<String>("state_class").as_deref(),
        Some("measurement")
    );
    assert_eq!(attic.into_value(), 17.5);

    // The same sensor, as text.
    let text = value(read(ATTIC_TEMPERATURE.cast::<String>(), "17.5", attributes));
    assert_eq!(text.value(), "17.5");

    assert_eq!(sensor(ATTIC_TEMPERATURE, "-3"), Some(-3.0));
    assert_eq!(sensor(ATTIC_TEMPERATURE, "1e3"), Some(1000.0));
    assert_eq!(sensor(GARAGE_DOOR_OPENINGS, "42"), Some(42));
    assert_eq!(sensor(GARAGE_DOOR_OPENINGS, "-7"), Some(-7));
    assert_eq!(sensor(STUDIO_WINDOW, "on"), Some(true));
    assert_eq!(sensor(STUDIO_WINDOW, "True"), Some(true));
    assert_eq!(sensor(STUDIO_WINDOW, "off"), Some(false));
    assert_eq!(sensor(STUDIO_WINDOW, "false"), Some(false));
    assert_eq!(
        sensor(CELLAR_PUMP_LAST_RUN, "2026-12-01T06:30:00+00:00"),
        Some(time("2026-12-01T06:30:00Z"))
    );
    assert_eq!(
        sensor(CELLAR_PUMP_LAST_RUN, "2026-12-01T07:30:00.250000+01:00"),
        Some(time("2026-12-01T06:30:00.25Z"))
    );
}

#[test]
fn a_sensor_that_does_not_parse_is_malformed_not_unknown() {
    for state in ["n/a", "", "17,5", "17.5 °C", "NaN", "inf", "-inf"] {
        let reading = read(ATTIC_TEMPERATURE, state, json!({}));
        assert!(reading.is_malformed(), "{state:?}: {reading:?}");
        assert!(!reading.is_unknown() && !reading.has_value(), "{state:?}");
    }
    // The words of Home Assistant keep their meaning for every type.
    assert!(read(ATTIC_TEMPERATURE, "unknown", json!({})).is_unknown());
    assert!(read(ATTIC_TEMPERATURE, "unavailable", json!({})).is_unavailable());

    for state in ["42.0", "many", "99999999999999999999"] {
        assert!(
            read(GARAGE_DOOR_OPENINGS, state, json!({})).is_malformed(),
            "{state:?}"
        );
    }
    for state in ["open", "1", ""] {
        assert!(
            read(STUDIO_WINDOW, state, json!({})).is_malformed(),
            "{state:?}"
        );
    }
    for state in ["yesterday", "2026-12-01", "2026-12-01T06:30:00"] {
        assert!(
            read(CELLAR_PUMP_LAST_RUN, state, json!({})).is_malformed(),
            "{state:?}"
        );
    }

    // Text always reads.
    let text = value(read(
        ATTIC_TEMPERATURE.cast::<String>(),
        "n/a",
        json!({"unit_of_measurement": 5, "device_class": null}),
    ));
    assert_eq!(text.value(), "n/a");
    assert_eq!(text.unit(), None);
    assert_eq!(text.device_class(), None);
    assert_eq!(text.state_class(), None);
}

// -----------------------------------------------------------------------------------------
// Climate, media player
// -----------------------------------------------------------------------------------------

#[test]
fn climate() {
    const STUDIO: Climate = Climate::new("climate.studio");
    let studio = value(read(
        STUDIO,
        "heat",
        json!({
            "hvac_modes": ["off", "heat"],
            "current_temperature": 19.5,
            "temperature": 21,
            "hvac_action": "heating",
            "preset_mode": "comfort",
            "min_temp": 5.0,
        }),
    ));
    assert_eq!(studio.hvac_mode(), &HvacMode::Heat);
    assert_eq!(studio.hvac_action(), Some(HvacAction::Heating));
    assert_eq!(studio.current_temperature(), Some(19.5));
    assert_eq!(studio.target_temperature(), Some(21.0));
    assert_eq!(studio.preset_mode(), Some("comfort"));
    assert_eq!(studio.attr::<f64>("min_temp"), Some(5.0));
    assert_eq!(
        studio
            .attr::<Vec<String>>("hvac_modes")
            .map(|modes| modes.len()),
        Some(2)
    );

    let studio = value(read(
        STUDIO,
        "turbo",
        json!({"current_temperature": null, "temperature": "warm", "hvac_action": 3}),
    ));
    assert_eq!(studio.hvac_mode(), &HvacMode::Other("turbo".to_owned()));
    assert_eq!(studio.hvac_action(), None);
    assert_eq!(studio.current_temperature(), None);
    assert_eq!(studio.target_temperature(), None);
    assert_eq!(studio.preset_mode(), None);

    for (text, mode) in [
        ("off", HvacMode::Off),
        ("cool", HvacMode::Cool),
        ("heat_cool", HvacMode::HeatCool),
        ("auto", HvacMode::Auto),
        ("dry", HvacMode::Dry),
        ("fan_only", HvacMode::FanOnly),
    ] {
        let climate = value(read(STUDIO, text, json!({"hvac_action": "idle"})));
        assert_eq!(climate.hvac_mode(), &mode);
        assert_eq!(mode.as_str(), text);
        assert_eq!(climate.hvac_action(), Some(HvacAction::Idle));
    }
    assert_eq!(
        HvacAction::from_text("blowing"),
        HvacAction::Other("blowing".to_owned())
    );
}

#[test]
fn media_player() {
    const SPEAKER: MediaPlayer = MediaPlayer::new("media_player.studio_speaker");
    let speaker = value(read(
        SPEAKER,
        "playing",
        json!({
            "source": "Line in",
            "source_list": ["Line in", "Radio"],
            "volume_level": 0.35,
            "is_volume_muted": false,
            "media_title": "A Made-Up Song",
        }),
    ));
    assert_eq!(speaker.status(), &MediaStatus::Playing);
    assert!(speaker.is_playing() && !speaker.is_off());
    assert_eq!(speaker.source(), Some("Line in"));
    assert_eq!(speaker.volume(), Some(0.35));
    assert_eq!(speaker.is_muted(), Some(false));
    assert_eq!(speaker.media_title(), Some("A Made-Up Song"));

    let speaker = value(read(
        SPEAKER,
        "off",
        json!({"source": 2, "volume_level": "loud", "is_volume_muted": "no", "media_title": null}),
    ));
    assert!(speaker.is_off() && !speaker.is_playing());
    assert_eq!(speaker.source(), None);
    assert_eq!(speaker.volume(), None);
    assert_eq!(speaker.is_muted(), None);
    assert_eq!(speaker.media_title(), None);

    for (text, status) in [
        ("on", MediaStatus::On),
        ("idle", MediaStatus::Idle),
        ("paused", MediaStatus::Paused),
        ("standby", MediaStatus::Standby),
        ("buffering", MediaStatus::Buffering),
        ("rewinding", MediaStatus::Other("rewinding".to_owned())),
    ] {
        let player = value(read(SPEAKER, text, json!({})));
        assert_eq!(player.status(), &status);
        assert_eq!(status.as_str(), text);
    }
}

// -----------------------------------------------------------------------------------------
// Select, number, text, presence
// -----------------------------------------------------------------------------------------

#[test]
fn select_and_input_select() {
    const HOUSE_MODE: InputSelect = InputSelect::new("input_select.house_mode");
    const PROGRAMME: Select = Select::new("select.washer_programme");
    let attributes = json!({"options": ["Home", "Away", "Night"]});
    let mode = value(read(HOUSE_MODE, "Away", attributes.clone()));
    assert_eq!(mode.option(), "Away");
    assert_eq!(mode.options(), ["Home", "Away", "Night"]);
    let programme = value(read(PROGRAMME, "Night", attributes));
    assert_eq!(programme.option(), "Night");
    assert_eq!(programme.options().len(), 3);

    for bad in [
        json!({}),
        json!({"options": "Home"}),
        json!({"options": ["Home", 2]}),
        json!({"options": null}),
    ] {
        let mode = value(read(PROGRAMME, "Home", bad));
        assert_eq!(mode.option(), "Home");
        assert_eq!(mode.options(), [] as [&str; 0]);
    }
}

#[test]
fn number_and_input_number() {
    const THRESHOLD: InputNumber = InputNumber::new("input_number.attic_fan_threshold");
    const BASS: Number = Number::new("number.studio_speaker_bass");
    let attributes = json!({
        "min": 0, "max": 40.5, "step": 0.5, "unit_of_measurement": "°C", "mode": "slider",
    });
    let threshold = value(read(THRESHOLD, "27.5", attributes.clone()));
    assert_eq!(threshold.value(), 27.5);
    assert_eq!(threshold.min(), Some(0.0));
    assert_eq!(threshold.max(), Some(40.5));
    assert_eq!(threshold.step(), Some(0.5));
    assert_eq!(threshold.unit(), Some("°C"));
    assert_eq!(threshold.attr::<String>("mode").as_deref(), Some("slider"));
    let bass = value(read(BASS, "-4", attributes));
    assert_eq!(bass.value(), -4.0);

    let bass = value(read(
        BASS,
        "3",
        json!({"min": "low", "max": null, "step": [1], "unit_of_measurement": 1}),
    ));
    assert_eq!(
        (bass.min(), bass.max(), bass.step(), bass.unit()),
        (None, None, None, None)
    );
    assert!(read(BASS, "loud", json!({})).is_malformed());
    assert!(read(THRESHOLD, "", json!({})).is_malformed());
    assert!(read(THRESHOLD, "NaN", json!({})).is_malformed());
}

#[test]
fn domains_read_as_text() {
    fn text<E: Entity<State = TextState>>(entity: E, state: &str) {
        let read = value(read(entity, state, json!({"friendly_name": "Thing"})));
        assert_eq!(read.state(), state);
        assert_eq!(read.raw().friendly_name(), Some("Thing"));
        assert_eq!(
            read.attr::<String>("friendly_name").as_deref(),
            Some("Thing")
        );
    }
    text(InputText::new("input_text.door_note"), "Back at five");
    text(InputText::new("input_text.door_note"), "");
    text(Text::new("text.display_message"), "Welcome");
    text(Weather::new("weather.rooftop_station"), "partlycloudy");
    text(GenericEntity::new("valve.garden_sprinkler"), "closed");
    text(GenericEntity::new("light.porch"), "on");
    text(EntityId::new("zone.allotment"), "0");
}

#[test]
fn person_and_device_tracker() {
    const RESIDENT: Person = Person::new("person.resident_one");
    const PHONE: DeviceTracker = DeviceTracker::new("device_tracker.resident_one_phone");
    let home = value(read(RESIDENT, "home", json!({"source": PHONE})));
    assert_eq!(home.location(), "home");
    assert!(home.is_home() && !home.is_not_home());
    assert_eq!(
        home.attr::<String>("source").as_deref(),
        Some("device_tracker.resident_one_phone")
    );

    let away = value(read(PHONE, "not_home", json!({})));
    assert!(away.is_not_home() && !away.is_home());

    let zone = value(read(RESIDENT, "Allotment", json!({})));
    assert_eq!(zone.location(), "Allotment");
    assert!(!zone.is_home() && !zone.is_not_home());
    assert_eq!(zone.in_zones(), [] as [&str; 0]);
    assert!(!zone.is_in_zone(Zone::new("zone.allotment")));

    // Overlapping zones, a passive one among them: the state names one, `in_zones` all.
    let zones = json!({"in_zones": ["zone.home", "zone.garden"]});
    let both = value(read(PHONE, "home", zones));
    assert_eq!(both.in_zones(), ["zone.home", "zone.garden"]);
    assert!(both.is_in_zone(Zone::new("zone.garden")));
    assert!(!both.is_in_zone(Zone::new("zone.allotment")));
}

// -----------------------------------------------------------------------------------------
// Cover, lock, vacuum
// -----------------------------------------------------------------------------------------

#[test]
fn cover() {
    const DOOR: Cover = Cover::new("cover.garage_door");
    let door = value(read(DOOR, "open", json!({"current_position": 100})));
    assert_eq!(door.status(), &CoverStatus::Open);
    assert!(door.is_open() && !door.is_closed());
    assert_eq!(door.position(), Some(100));

    let door = value(read(DOOR, "closed", json!({"current_position": 101})));
    assert!(door.is_closed() && !door.is_open());
    assert_eq!(door.position(), None);
    let door = value(read(DOOR, "closed", json!({"current_position": "low"})));
    assert_eq!(door.position(), None);

    for (text, status) in [
        ("opening", CoverStatus::Opening),
        ("closing", CoverStatus::Closing),
        ("stuck", CoverStatus::Other("stuck".to_owned())),
    ] {
        let door = value(read(DOOR, text, json!({})));
        assert_eq!(door.status(), &status);
        assert!(!door.is_open() && !door.is_closed());
        assert_eq!(status.as_str(), text);
    }
}

#[test]
fn lock() {
    const DOOR: Lock = Lock::new("lock.porch_door");
    let door = value(read(DOOR, "locked", json!({})));
    assert_eq!(door.status(), &LockStatus::Locked);
    assert!(door.is_locked() && !door.is_unlocked());
    let door = value(read(DOOR, "unlocked", json!({})));
    assert!(door.is_unlocked() && !door.is_locked());

    for (text, status) in [
        ("locking", LockStatus::Locking),
        ("unlocking", LockStatus::Unlocking),
        ("jammed", LockStatus::Jammed),
        ("open", LockStatus::Open),
        ("opening", LockStatus::Opening),
        ("ajar", LockStatus::Other("ajar".to_owned())),
    ] {
        let door = value(read(DOOR, text, json!({})));
        assert_eq!(door.status(), &status);
        assert!(!door.is_locked() && !door.is_unlocked());
        assert_eq!(status.as_str(), text);
    }
}

#[test]
fn vacuum() {
    const ROBOT: Vacuum = Vacuum::new("vacuum.cellar_robot");
    let robot = value(read(ROBOT, "cleaning", json!({"fan_speed": "quiet"})));
    assert_eq!(robot.status(), &VacuumStatus::Cleaning);
    assert!(robot.is_cleaning() && !robot.is_docked());
    assert_eq!(robot.fan_speed(), Some("quiet"));

    let robot = value(read(ROBOT, "docked", json!({"fan_speed": 2})));
    assert!(robot.is_docked() && !robot.is_cleaning());
    assert_eq!(robot.fan_speed(), None);

    for (text, status) in [
        ("idle", VacuumStatus::Idle),
        ("paused", VacuumStatus::Paused),
        ("returning", VacuumStatus::Returning),
        ("error", VacuumStatus::Error),
        ("mopping", VacuumStatus::Other("mopping".to_owned())),
    ] {
        let robot = value(read(ROBOT, text, json!({})));
        assert_eq!(robot.status(), &status);
        assert_eq!(status.as_str(), text);
    }
}

// -----------------------------------------------------------------------------------------
// Sun, timer
// -----------------------------------------------------------------------------------------

#[test]
fn sun() {
    const SUN: Sun = Sun::new("sun.sun");
    let sun = value(read(
        SUN,
        "above_horizon",
        json!({
            "next_dawn": "2026-12-02T06:10:00+00:00",
            "next_dusk": "2026-12-01T16:20:00+00:00",
            "next_rising": "2026-12-02T06:50:00.500000+00:00",
            "next_setting": "2026-12-01T15:40:00+00:00",
            "elevation": 12.25,
            "azimuth": 170,
            "rising": true,
        }),
    ));
    assert!(sun.is_above_horizon() && !sun.is_below_horizon());
    assert_eq!(sun.elevation(), Some(12.25));
    assert_eq!(sun.azimuth(), Some(170.0));
    assert_eq!(sun.is_rising(), Some(true));
    assert_eq!(sun.next_rising(), Some(time("2026-12-02T06:50:00.5Z")));
    assert_eq!(sun.next_setting(), Some(time("2026-12-01T15:40:00Z")));
    assert_eq!(sun.next_dawn(), Some(time("2026-12-02T06:10:00Z")));
    assert_eq!(sun.next_dusk(), Some(time("2026-12-01T16:20:00Z")));

    let sun = value(read(
        SUN,
        "below_horizon",
        json!({"next_rising": "tomorrow", "next_setting": 1_797_500_000, "elevation": "low", "rising": "yes"}),
    ));
    assert!(sun.is_below_horizon() && !sun.is_above_horizon());
    assert_eq!(sun.elevation(), None);
    assert_eq!(sun.azimuth(), None);
    assert_eq!(sun.is_rising(), None);
    assert_eq!(sun.next_rising(), None);
    assert_eq!(sun.next_setting(), None);
    assert_eq!(sun.next_dawn(), None);
    assert_eq!(sun.next_dusk(), None);

    assert!(read(SUN, "eclipsed", json!({})).is_malformed());
}

#[test]
fn timer() {
    const LAUNDRY: Timer = Timer::new("timer.laundry");
    let laundry = value(read(
        LAUNDRY,
        "active",
        json!({"duration": "0:45:00", "finishes_at": "2026-12-01T10:45:00+00:00", "remaining": "0:45:00"}),
    ));
    assert_eq!(laundry.status(), &TimerStatus::Active);
    assert!(laundry.is_active() && !laundry.is_idle());
    assert_eq!(laundry.finishes_at(), Some(time("2026-12-01T10:45:00Z")));
    assert_eq!(
        laundry.attr::<String>("duration").as_deref(),
        Some("0:45:00")
    );

    let laundry = value(read(LAUNDRY, "idle", json!({"duration": "0:45:00"})));
    assert!(laundry.is_idle() && !laundry.is_active());
    assert_eq!(laundry.finishes_at(), None);

    let laundry = value(read(LAUNDRY, "paused", json!({"finishes_at": 12})));
    assert_eq!(laundry.status(), &TimerStatus::Paused);
    assert!(!laundry.is_idle() && !laundry.is_active());
    assert_eq!(laundry.finishes_at(), None);

    let laundry = value(read(LAUNDRY, "snoozed", json!({"finishes_at": "soon"})));
    assert_eq!(laundry.status(), &TimerStatus::Other("snoozed".to_owned()));
    assert_eq!(laundry.finishes_at(), None);
}

// -----------------------------------------------------------------------------------------
// Button, scene, event: the time something last happened
// -----------------------------------------------------------------------------------------

#[test]
fn button_and_input_button() {
    const IDENTIFY: Button = Button::new("button.garage_door_identify");
    const DOORBELL_TEST: InputButton = InputButton::new("input_button.doorbell_test");

    let pressed = value(read(
        IDENTIFY,
        "2026-12-01T06:30:00.250000+00:00",
        json!({"device_class": "identify"}),
    ));
    assert_eq!(
        pressed.last_pressed(),
        Some(time("2026-12-01T06:30:00.25Z"))
    );
    assert_eq!(pressed.raw().state, "2026-12-01T06:30:00.250000+00:00");
    assert_eq!(
        pressed.attr::<String>("device_class").as_deref(),
        Some("identify")
    );
    let pressed = value(read(DOORBELL_TEST, "2026-12-01T07:30:00+01:00", json!({})));
    assert_eq!(pressed.last_pressed(), Some(time("2026-12-01T06:30:00Z")));

    // Never pressed is `unknown`, like every entity without a value.
    let never = read(IDENTIFY, "unknown", json!({}));
    assert!(never.is_unknown());
    assert_eq!(
        never
            .value()
            .and_then(crabode_runtime::state::ButtonState::last_pressed),
        None
    );
    // A state that is not a time: a value without a time.
    let odd = value(read(DOORBELL_TEST, "pressed", json!({})));
    assert_eq!(odd.last_pressed(), None);
    assert_eq!(odd.raw().state, "pressed");
}

#[test]
fn scene() {
    const EVENING: Scene = Scene::new("scene.studio_evening");
    let scene = value(read(EVENING, "2026-12-01T18:00:00+00:00", json!({})));
    assert_eq!(scene.last_activated(), Some(time("2026-12-01T18:00:00Z")));
    assert!(read(EVENING, "unknown", json!({})).is_unknown());
    assert_eq!(
        value(read(EVENING, "scening", json!({}))).last_activated(),
        None
    );
}

#[test]
fn event() {
    const REMOTE_BUTTON: Event = Event::new("event.studio_remote_button");
    let fired = value(read(
        REMOTE_BUTTON,
        "2026-12-01T20:15:30.123+00:00",
        json!({
            "event_type": "long_release",
            "event_types": ["initial_press", "short_release", "long_release"],
            "device_class": "button",
        }),
    ));
    assert_eq!(fired.last_event(), Some(time("2026-12-01T20:15:30.123Z")));
    assert_eq!(fired.event_type(), Some("long_release"));
    assert_eq!(
        fired.event_types(),
        ["initial_press", "short_release", "long_release"]
    );
    assert_eq!(
        fired.attr::<String>("device_class").as_deref(),
        Some("button")
    );

    // Never fired.
    let never = read(
        REMOTE_BUTTON,
        "unknown",
        json!({"event_type": null, "event_types": ["initial_press"]}),
    );
    assert!(never.is_unknown());

    let odd = value(read(
        REMOTE_BUTTON,
        "just now",
        json!({"event_type": 3, "event_types": ["initial_press", 4]}),
    ));
    assert_eq!(odd.last_event(), None);
    assert_eq!(odd.event_type(), None);
    assert_eq!(odd.event_types(), [] as [&str; 0]);
}

// -----------------------------------------------------------------------------------------
// Whole numbers that arrive as floats
// -----------------------------------------------------------------------------------------

#[test]
fn whole_number_attributes_take_a_float_and_round_it() {
    let light = value(read(
        PORCH,
        "on",
        json!({"brightness": 127.5, "color_temp_kelvin": 2702.4, "rgb_color": [255.0, 166.6, 0.4]}),
    ));
    assert_eq!(light.brightness(), Some(128));
    assert_eq!(light.color_temp_kelvin(), Some(2702));
    assert_eq!(light.rgb(), Some((255, 167, 0)));
    let light = value(read(
        PORCH,
        "on",
        json!({"brightness": 200.0, "color_temp_kelvin": 6500.0, "rgb_color": [0, 0.0, 255]}),
    ));
    assert_eq!(light.brightness(), Some(200));
    assert_eq!(light.brightness_percent(), Some(78));
    assert_eq!(light.color_temp_kelvin(), Some(6500));
    assert_eq!(light.rgb(), Some((0, 0, 255)));

    // Out of range stays out of range, whichever way it is written.
    for attributes in [
        json!({"brightness": 255.6, "color_temp_kelvin": -0.6, "rgb_color": [255.6, 0, 0]}),
        json!({"brightness": -0.6, "color_temp_kelvin": 1e12, "rgb_color": [0, -1.0, 0]}),
        json!({"brightness": [128.0], "color_temp_kelvin": "2700.0", "rgb_color": [1.0, 2.0, 3.0, 4.0]}),
    ] {
        let light = value(read(PORCH, "on", attributes));
        assert_eq!(light.brightness(), None);
        assert_eq!(light.color_temp_kelvin(), None);
        assert_eq!(light.rgb(), None);
    }
    // Rounding into the range is fine.
    let light = value(read(
        PORCH,
        "on",
        json!({"brightness": 255.4, "color_temp_kelvin": -0.4}),
    ));
    assert_eq!(light.brightness(), Some(255));
    assert_eq!(light.color_temp_kelvin(), Some(0));

    let fan = |percentage: Value| {
        value(read(
            Fan::new("fan.attic"),
            "on",
            json!({"percentage": percentage}),
        ))
        .percentage()
    };
    assert_eq!(fan(json!(33.0)), Some(33));
    assert_eq!(fan(json!(66.6)), Some(67));
    assert_eq!(fan(json!(100.4)), Some(100));
    assert_eq!(fan(json!(100.6)), None);
    assert_eq!(fan(json!(-3.0)), None);

    let cover = |position: Value| {
        let attributes = json!({"current_position": position});
        value(read(Cover::new("cover.garage_door"), "open", attributes)).position()
    };
    assert_eq!(cover(json!(50.0)), Some(50));
    assert_eq!(cover(json!(49.5)), Some(50));
    assert_eq!(cover(json!(0.2)), Some(0));
    assert_eq!(cover(json!(101.0)), None);
}

// -----------------------------------------------------------------------------------------
// Alarm control panel, water heater, humidifier, lawn mower
// -----------------------------------------------------------------------------------------

#[test]
fn alarm_control_panel() {
    const HOUSE: AlarmControlPanel = AlarmControlPanel::new("alarm_control_panel.house");
    let house = value(read(
        HOUSE,
        "armed_away",
        json!({"code_format": "number", "changed_by": "Keypad", "code_arm_required": true,
               "supported_features": 63}),
    ));
    assert_eq!(house.status(), &AlarmControlPanelStatus::ArmedAway);
    assert!(house.is_armed() && house.is_armed_away() && !house.is_armed_home());
    assert!(!house.is_disarmed() && !house.is_triggered());
    assert_eq!(house.code_format(), Some(AlarmCodeFormat::Number));
    assert_eq!(house.changed_by(), Some("Keypad"));
    assert_eq!(house.code_arm_required(), Some(true));
    assert!(
        house
            .supported_features()
            .contains(AlarmControlPanelFeatures::ARM_AWAY | AlarmControlPanelFeatures::TRIGGER)
    );

    let house = value(read(HOUSE, "disarmed", json!({"code_format": null})));
    assert!(house.is_disarmed() && !house.is_armed());
    assert_eq!(house.code_format(), None);
    assert_eq!(house.code_arm_required(), None);

    for (text, status, armed) in [
        ("armed_home", AlarmControlPanelStatus::ArmedHome, true),
        ("armed_night", AlarmControlPanelStatus::ArmedNight, true),
        (
            "armed_vacation",
            AlarmControlPanelStatus::ArmedVacation,
            true,
        ),
        (
            "armed_custom_bypass",
            AlarmControlPanelStatus::ArmedCustomBypass,
            true,
        ),
        ("pending", AlarmControlPanelStatus::Pending, false),
        ("arming", AlarmControlPanelStatus::Arming, false),
        ("disarming", AlarmControlPanelStatus::Disarming, false),
        ("triggered", AlarmControlPanelStatus::Triggered, false),
        (
            "armed_partly",
            AlarmControlPanelStatus::Other("armed_partly".to_owned()),
            false,
        ),
    ] {
        let house = value(read(HOUSE, text, json!({})));
        assert_eq!(house.status(), &status);
        assert_eq!(house.is_armed(), armed, "{text}");
        assert_eq!(status.as_str(), text);
    }
    assert!(value(read(HOUSE, "triggered", json!({}))).is_triggered());
}

#[test]
fn water_heater() {
    const BOILER: WaterHeater = WaterHeater::new("water_heater.boiler");
    let boiler = value(read(
        BOILER,
        "eco",
        json!({"current_temperature": 48.5, "temperature": 55, "target_temp_high": null,
               "target_temp_low": null, "min_temp": 40, "max_temp": 65,
               "operation_list": ["eco", "performance", "off"], "operation_mode": "eco",
               "away_mode": "off", "supported_features": 15}),
    ));
    assert_eq!(boiler.mode(), &WaterHeaterMode::Eco);
    assert!(boiler.is_on() && !boiler.is_off());
    assert_eq!(boiler.current_temperature(), Some(48.5));
    assert_eq!(boiler.target_temperature(), Some(55.0));
    assert_eq!(boiler.target_temperature_high(), None);
    assert_eq!(boiler.min_temperature(), Some(40.0));
    assert_eq!(boiler.max_temperature(), Some(65.0));
    assert_eq!(
        boiler.modes(),
        [
            WaterHeaterMode::Eco,
            WaterHeaterMode::Performance,
            WaterHeaterMode::Off
        ]
    );
    assert_eq!(boiler.away_mode(), Some(false));
    assert!(
        boiler
            .supported_features()
            .contains(WaterHeaterFeatures::ON_OFF | WaterHeaterFeatures::OPERATION_MODE)
    );

    let boiler = value(read(BOILER, "off", json!({"away_mode": "on"})));
    assert!(boiler.is_off() && !boiler.is_on());
    assert_eq!(boiler.away_mode(), Some(true));
    assert_eq!(boiler.modes(), []);

    let boiler = value(read(BOILER, "vendor_turbo", json!({"target_temp_low": 45})));
    assert_eq!(
        boiler.mode(),
        &WaterHeaterMode::Other("vendor_turbo".to_owned())
    );
    assert!(boiler.is_on());
    assert_eq!(boiler.target_temperature_low(), Some(45.0));
}

#[test]
fn humidifier() {
    const DRYER: Humidifier = Humidifier::new("humidifier.cellar_dryer");
    let dryer = value(read(
        DRYER,
        "on",
        json!({"humidity": 50, "current_humidity": 61, "action": "drying", "mode": "boost",
               "available_modes": ["normal", "boost"], "min_humidity": 30.0,
               "max_humidity": 80.0, "device_class": "dehumidifier", "supported_features": 1}),
    ));
    assert!(dryer.is_on() && !dryer.is_off());
    assert_eq!(dryer.action(), Some(HumidifierAction::Drying));
    assert!(dryer.is_drying() && !dryer.is_humidifying());
    assert_eq!(dryer.target_humidity(), Some(50.0));
    assert_eq!(dryer.current_humidity(), Some(61.0));
    assert_eq!(dryer.min_humidity(), Some(30.0));
    assert_eq!(dryer.max_humidity(), Some(80.0));
    assert_eq!(dryer.mode(), Some("boost"));
    assert_eq!(dryer.available_modes(), ["normal", "boost"]);
    assert!(dryer.is_dehumidifier());
    assert_eq!(dryer.supported_features(), HumidifierFeatures::MODES);

    let off = value(read(DRYER, "off", json!({"action": "off"})));
    assert!(off.is_off());
    assert_eq!(off.action(), Some(HumidifierAction::Off));
    assert!(!off.is_dehumidifier());
    assert_eq!(off.mode(), None);
    assert!(read(DRYER, "drying", json!({})).is_malformed());
}

#[test]
fn lawn_mower() {
    const MOWER: LawnMower = LawnMower::new("lawn_mower.garden");
    let mower = value(read(MOWER, "mowing", json!({"supported_features": 15})));
    assert_eq!(mower.activity(), &LawnMowerActivity::Mowing);
    assert!(mower.is_mowing() && !mower.is_docked());
    assert!(
        mower
            .supported_features()
            .contains(LawnMowerFeatures::START_MOWING | LawnMowerFeatures::STOP)
    );
    for (text, activity) in [
        ("paused", LawnMowerActivity::Paused),
        ("docked", LawnMowerActivity::Docked),
        ("returning", LawnMowerActivity::Returning),
        ("idle", LawnMowerActivity::Idle),
        ("error", LawnMowerActivity::Error),
        ("edging", LawnMowerActivity::Other("edging".to_owned())),
    ] {
        let mower = value(read(MOWER, text, json!({})));
        assert_eq!(mower.activity(), &activity);
        assert!(!mower.is_mowing());
        assert_eq!(activity.as_str(), text);
    }
    let mower = value(read(MOWER, "error", json!({})));
    assert!(mower.is_error() && !mower.is_idle() && !mower.is_paused() && !mower.is_returning());
}

// -----------------------------------------------------------------------------------------
// Date, time, datetime, input_datetime, counter, schedule, zone
// -----------------------------------------------------------------------------------------

#[test]
fn date_time_and_datetime() {
    const HOLIDAY: Date = Date::new("date.holiday_start");
    const WAKE_UP: Time = Time::new("time.wake_up");
    const SERVICE: Datetime = Datetime::new("datetime.next_service");

    let holiday = value(read(HOLIDAY, "2026-12-24", json!({})));
    assert_eq!(holiday.date(), civil::date(2026, 12, 24));
    let wake_up = value(read(WAKE_UP, "07:30:00", json!({})));
    assert_eq!(wake_up.time(), civil::time(7, 30, 0, 0));
    let precise = value(read(WAKE_UP, "07:30:00.250000", json!({})));
    assert_eq!(precise.time(), civil::time(7, 30, 0, 250_000_000));
    let service = value(read(SERVICE, "2026-12-24T18:00:00+00:00", json!({})));
    assert_eq!(service.timestamp(), time("2026-12-24T18:00:00Z"));

    for state in ["24/12/2026", "2026-13-01", "today", ""] {
        assert!(read(HOLIDAY, state, json!({})).is_malformed(), "{state:?}");
    }
    for state in ["7:30", "25:00:00", "half past seven", ""] {
        assert!(read(WAKE_UP, state, json!({})).is_malformed(), "{state:?}");
    }
    // A point in time needs its offset.
    for state in ["2026-12-24T18:00:00", "2026-12-24", ""] {
        assert!(read(SERVICE, state, json!({})).is_malformed(), "{state:?}");
    }
}

#[test]
fn input_datetime() {
    const ARRIVAL: InputDatetime = InputDatetime::new("input_datetime.guests_arrive");

    let both = value(read(
        ARRIVAL,
        "2026-12-24 18:30:00",
        json!({"has_date": true, "has_time": true, "timestamp": 1_798_133_400.0}),
    ));
    assert!(both.has_date() && both.has_time());
    assert_eq!(both.date(), Some(civil::date(2026, 12, 24)));
    assert_eq!(both.time(), Some(civil::time(18, 30, 0, 0)));
    assert_eq!(
        both.datetime(),
        Some(civil::date(2026, 12, 24).at(18, 30, 0, 0))
    );
    assert_eq!(both.timestamp(), Some(time("2026-12-24T17:30:00Z")));

    let day = value(read(
        ARRIVAL,
        "2026-12-24",
        json!({"has_date": true, "has_time": false, "timestamp": 1_798_066_800.0}),
    ));
    assert!(day.has_date() && !day.has_time());
    assert_eq!(day.date(), Some(civil::date(2026, 12, 24)));
    assert_eq!((day.time(), day.datetime()), (None, None));
    assert_eq!(day.timestamp(), Some(time("2026-12-23T23:00:00Z")));

    // Only a time: its `timestamp` is the seconds since midnight, not a point in time.
    let hour = value(read(
        ARRIVAL,
        "18:30:00",
        json!({"has_date": false, "has_time": true, "timestamp": 66_600}),
    ));
    assert!(!hour.has_date() && hour.has_time());
    assert_eq!(hour.time(), Some(civil::time(18, 30, 0, 0)));
    assert_eq!((hour.date(), hour.timestamp()), (None, None));

    for state in ["2026-12-24T18:30:00", "2026-12-24 18:30", "soon", ""] {
        assert!(read(ARRIVAL, state, json!({})).is_malformed(), "{state:?}");
    }
}

#[test]
fn counter() {
    const VISITORS: Counter = Counter::new("counter.visitors");
    let visitors = value(read(
        VISITORS,
        "5",
        json!({"initial": 0, "step": 1, "minimum": 0, "maximum": 10, "editable": true}),
    ));
    assert_eq!(visitors.value(), 5);
    assert_eq!(visitors.initial(), Some(0));
    assert_eq!(visitors.step(), Some(1));
    assert_eq!(
        (visitors.minimum(), visitors.maximum()),
        (Some(0), Some(10))
    );

    let unlimited = value(read(VISITORS, "-3", json!({"initial": 0, "step": 2})));
    assert_eq!(unlimited.value(), -3);
    assert_eq!((unlimited.minimum(), unlimited.maximum()), (None, None));

    for state in ["5.0", "five", ""] {
        assert!(read(VISITORS, state, json!({})).is_malformed(), "{state:?}");
    }
}

#[test]
fn schedule() {
    const QUIET_HOURS: Schedule = Schedule::new("schedule.quiet_hours");
    let on = value(read(
        QUIET_HOURS,
        "on",
        json!({"next_event": "2026-12-24T22:00:00+01:00", "volume": "low"}),
    ));
    assert!(on.is_on() && !on.is_off());
    assert_eq!(on.next_event(), Some(time("2026-12-24T21:00:00Z")));
    assert_eq!(on.attr::<String>("volume").as_deref(), Some("low"));

    let empty = value(read(QUIET_HOURS, "off", json!({"next_event": null})));
    assert!(empty.is_off() && empty.next_event().is_none());
    assert!(read(QUIET_HOURS, "idle", json!({})).is_malformed());
}

#[test]
fn zone() {
    const ALLOTMENT: Zone = Zone::new("zone.allotment");
    let allotment = value(read(
        ALLOTMENT,
        "2",
        json!({
            "latitude": 52.37,
            "longitude": 4.89,
            "radius": 100.0,
            "passive": false,
            "persons": ["person.resident_one", "person.resident_two"],
            "device_trackers": ["device_tracker.resident_one_phone"],
            "editable": true,
        }),
    ));
    assert_eq!(allotment.occupants(), 2);
    assert!(allotment.is_occupied() && !allotment.is_unoccupied());
    assert_eq!(
        allotment.persons(),
        ["person.resident_one", "person.resident_two"]
    );
    assert_eq!(
        allotment.device_trackers(),
        ["device_tracker.resident_one_phone"]
    );
    assert_eq!(
        (
            allotment.latitude(),
            allotment.longitude(),
            allotment.radius()
        ),
        (Some(52.37), Some(4.89), Some(100.0))
    );
    assert_eq!(allotment.is_passive(), Some(false));

    // Before Home Assistant 2026.10 a zone does not list device trackers.
    let empty = value(read(ALLOTMENT, "0", json!({"persons": []})));
    assert!(empty.is_unoccupied() && !empty.is_occupied());
    assert!(empty.persons().is_empty() && empty.device_trackers().is_empty());

    for state in ["-1", "1.0", "two", ""] {
        assert!(
            read(ALLOTMENT, state, json!({})).is_malformed(),
            "{state:?}"
        );
    }
}

#[test]
fn calendar() {
    const BINS: Calendar = Calendar::new("calendar.bin_collection");
    let next = value(read(
        BINS,
        "off",
        json!({"message": "Paper", "all_day": true, "start_time": "2026-12-28 00:00:00",
               "end_time": "2026-12-29 00:00:00", "location": "", "description": "Blue bin",
               "supported_features": 7}),
    ));
    assert!(!next.is_event_active());
    assert_eq!(next.message(), Some("Paper"));
    assert_eq!(next.is_all_day(), Some(true));
    assert_eq!(
        next.start_time(),
        Some(civil::date(2026, 12, 28).at(0, 0, 0, 0))
    );
    assert_eq!(
        next.end_time(),
        Some(civil::date(2026, 12, 29).at(0, 0, 0, 0))
    );
    assert_eq!(
        (next.location(), next.description()),
        (None, Some("Blue bin"))
    );
    assert!(
        next.supported_features()
            .contains(CalendarFeatures::CREATE_EVENT)
    );

    // No event at all: no attributes.
    let empty = value(read(BINS, "off", json!({})));
    assert_eq!((empty.message(), empty.start_time()), (None, None));
    assert!(value(read(BINS, "on", json!({}))).is_event_active());
    assert!(read(BINS, "idle", json!({})).is_malformed());
}

#[test]
fn todo_list() {
    const SHOPPING: Todo = Todo::new("todo.shopping");
    let list = value(read(SHOPPING, "3", json!({"supported_features": 15})));
    assert_eq!(list.incomplete(), 3);
    assert!(!list.is_all_completed());
    assert!(
        list.supported_features()
            .contains(TodoFeatures::CREATE_TODO_ITEM)
    );
    assert!(value(read(SHOPPING, "0", json!({}))).is_all_completed());
    for state in ["-1", "2.0", "many", ""] {
        assert!(read(SHOPPING, state, json!({})).is_malformed(), "{state:?}");
    }
}
