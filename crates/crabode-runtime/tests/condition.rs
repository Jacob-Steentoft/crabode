//! Conditions, asked against a state cache: what is true when, for every kind of handle.
//! Every entity and value is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use crabode_runtime::condition::{self, DOMAIN_CONDITIONS, HANDLE_CONDITIONS, all, any, not, when};
use crabode_runtime::entity::{
    AlarmControlPanel, Automation, BinarySensor, Button, Calendar, Climate, Counter, Cover, Date,
    Datetime, DeviceTracker, Entity, EntityId, Fan, GenericEntity, Humidifier, InputBoolean,
    InputDatetime, InputNumber, InputSelect, InputText, LawnMower, Light, Lock, MediaPlayer,
    Number, Person, Remote, Schedule, Script, Select, Sensor, Sun, Switch, TYPED_DOMAINS, Text,
    Time, Timer, Todo, TypedEntity, Update, Vacuum, WaterHeater, Weather, Zone,
};
use crabode_runtime::state::{Reading, WaterHeaterMode};
use crabode_runtime::{Condition, StateCache, StateView, Timestamp};
use serde_json::{Value, json};

// A handle type as generated code makes it for a domain the runtime has no type for.
crabode_runtime::define_handle!(pub Camera, "camera");

const PORCH: Light = Light::new("light.porch");
const SPOT_A: Light = Light::new("light.studio_spot_a");
const SPOT_B: Light = Light::new("light.studio_spot_b");
const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");
const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");
const CELLAR_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.cellar_temperature");
const DOOR_COUNT: Sensor<i64> = Sensor::new("sensor.door_count");
const WASHER_PROGRAMME: Sensor = Sensor::new("sensor.washer_programme");
const NEXT_ALARM: Sensor<Timestamp> = Sensor::new("sensor.next_alarm");
const ATTIC_FAN: Fan = Fan::new("fan.attic");
const PORCH_CAMERA: Camera = Camera::new("camera.porch");
const DOORBELL: EntityId = EntityId::new("binary_sensor.doorbell");
const KETTLE: GenericEntity = GenericEntity::new("switch.kettle");

/// A cache that holds these entities, each as `(id, state, attributes)`.
fn cache(entities: &[(&str, &str, Value)]) -> StateCache {
    let mut cache = StateCache::new();
    for (id, state, attributes) in entities {
        cache
            .apply(&json!({"a": {*id: {"s": state, "a": attributes, "lc": 1_797_500_000.0}}}))
            .expect("a well-formed addition");
    }
    cache
}

/// A cache that holds one entity with this state and no attributes.
fn one(entity: impl Entity, state: &str) -> StateCache {
    cache(&[(entity.id().as_str(), state, json!({}))])
}

// -----------------------------------------------------------------------------------------
// Each condition, with a value
// -----------------------------------------------------------------------------------------

/// `condition` is true for exactly the states in `true_for`, out of `states`.
fn assert_true_for(entity: impl Entity, condition: &Condition, states: &[&str], true_for: &[&str]) {
    for state in states {
        assert_eq!(
            condition.holds(&one(entity, state)),
            true_for.contains(state),
            "{condition} with the state {state:?}"
        );
    }
}

#[test]
fn on_and_off_follow_the_state() {
    let states = ["on", "off"];
    macro_rules! check {
        ($($handle:ident, $id:literal;)+) => {
            $(
                let handle = $handle::new($id);
                assert_true_for(handle, &handle.on(), &states, &["on"]);
                assert_true_for(handle, &handle.off(), &states, &["off"]);
            )+
        };
    }
    check! {
        Light, "light.porch";
        Switch, "switch.kettle";
        BinarySensor, "binary_sensor.porch_motion";
        InputBoolean, "input_boolean.guests";
        Fan, "fan.attic";
        Script, "script.goodnight";
        Automation, "automation.porch_light";
        Remote, "remote.studio";
        Update, "update.attic_fan_firmware";
    }
}

#[test]
fn the_conditions_of_the_other_domains_follow_the_state() {
    let person = Person::new("person.alex");
    let tracker = DeviceTracker::new("device_tracker.alex_phone");
    let places = ["home", "not_home", "studio"];
    assert_true_for(person, &person.home(), &places, &["home"]);
    assert_true_for(person, &person.not_home(), &places, &["not_home"]);
    assert_true_for(tracker, &tracker.home(), &places, &["home"]);
    assert_true_for(tracker, &tracker.not_home(), &places, &["not_home"]);

    let player = MediaPlayer::new("media_player.studio");
    let statuses = [
        "off",
        "on",
        "idle",
        "playing",
        "paused",
        "standby",
        "buffering",
    ];
    assert_true_for(player, &player.playing(), &statuses, &["playing"]);
    assert_true_for(player, &player.off(), &statuses, &["off"]);

    let door = Cover::new("cover.garage_door");
    let positions = ["open", "closed", "opening", "closing"];
    assert_true_for(door, &door.open(), &positions, &["open"]);
    assert_true_for(door, &door.closed(), &positions, &["closed"]);

    let lock = Lock::new("lock.front_door");
    let statuses = [
        "locked",
        "unlocked",
        "locking",
        "unlocking",
        "jammed",
        "open",
        "opening",
    ];
    assert_true_for(lock, &lock.locked(), &statuses, &["locked"]);
    assert_true_for(lock, &lock.unlocked(), &statuses, &["unlocked"]);

    let vacuum = Vacuum::new("vacuum.cellar");
    let statuses = ["cleaning", "docked", "idle", "paused", "returning", "error"];
    assert_true_for(vacuum, &vacuum.cleaning(), &statuses, &["cleaning"]);
    assert_true_for(vacuum, &vacuum.docked(), &statuses, &["docked"]);

    let alarm = AlarmControlPanel::new("alarm_control_panel.house");
    let statuses = [
        "disarmed",
        "armed_home",
        "armed_away",
        "armed_night",
        "armed_vacation",
        "armed_custom_bypass",
        "pending",
        "arming",
        "disarming",
        "triggered",
    ];
    let armed = [
        "armed_home",
        "armed_away",
        "armed_night",
        "armed_vacation",
        "armed_custom_bypass",
    ];
    assert_true_for(alarm, &alarm.armed(), &statuses, &armed);
    assert_true_for(alarm, &alarm.armed_home(), &statuses, &["armed_home"]);
    assert_true_for(alarm, &alarm.armed_away(), &statuses, &["armed_away"]);
    assert_true_for(alarm, &alarm.armed_night(), &statuses, &["armed_night"]);
    assert_true_for(
        alarm,
        &alarm.armed_vacation(),
        &statuses,
        &["armed_vacation"],
    );
    let bypass = alarm.armed_custom_bypass();
    assert_true_for(alarm, &bypass, &statuses, &["armed_custom_bypass"]);
    assert_true_for(alarm, &alarm.disarmed(), &statuses, &["disarmed"]);
    assert_true_for(alarm, &alarm.triggered(), &statuses, &["triggered"]);

    let mower = LawnMower::new("lawn_mower.garden");
    let activities = ["mowing", "paused", "docked", "returning", "idle", "error"];
    for (condition, state) in [
        (mower.mowing(), "mowing"),
        (mower.paused(), "paused"),
        (mower.docked(), "docked"),
        (mower.returning(), "returning"),
        (mower.idle(), "idle"),
        (mower.error(), "error"),
    ] {
        assert_true_for(mower, &condition, &activities, &[state]);
    }

    let boiler = WaterHeater::new("water_heater.boiler");
    let modes = ["eco", "performance", "heat_pump", "off", "vendor_turbo"];
    let on = ["eco", "performance", "heat_pump", "vendor_turbo"];
    assert_true_for(boiler, &boiler.on(), &modes, &on);
    assert_true_for(boiler, &boiler.off(), &modes, &["off"]);
    let eco = boiler.mode_is(WaterHeaterMode::Eco);
    assert_true_for(boiler, &eco, &modes, &["eco"]);
    let turbo = boiler.mode_is(WaterHeaterMode::Other("vendor_turbo".into()));
    assert_true_for(boiler, &turbo, &modes, &["vendor_turbo"]);

    let dryer = Humidifier::new("humidifier.cellar_dryer");
    assert_true_for(dryer, &dryer.on(), &["on", "off", "idle"], &["on"]);
    assert_true_for(dryer, &dryer.off(), &["on", "off", "idle"], &["off"]);
    let with = |action: &str, mode: &str| {
        cache(&[(
            "humidifier.cellar_dryer",
            "on",
            json!({"action": action, "mode": mode}),
        )])
    };
    assert!(dryer.drying().holds(&with("drying", "boost")));
    assert!(!dryer.drying().holds(&with("humidifying", "boost")));
    assert!(dryer.humidifying().holds(&with("humidifying", "boost")));
    assert!(!dryer.humidifying().holds(&one(dryer, "on")));
    assert!(dryer.mode_is("boost").holds(&with("idle", "boost")));
    assert!(!dryer.mode_is("Boost").holds(&with("idle", "boost")));

    let sun = Sun::new("sun.sun");
    let heights = ["above_horizon", "below_horizon"];
    assert_true_for(sun, &sun.above_horizon(), &heights, &["above_horizon"]);
    assert_true_for(sun, &sun.below_horizon(), &heights, &["below_horizon"]);

    let timer = Timer::new("timer.laundry");
    let statuses = ["idle", "active", "paused"];
    assert_true_for(timer, &timer.active(), &statuses, &["active"]);
    assert_true_for(timer, &timer.idle(), &statuses, &["idle"]);

    let quiet_hours = Schedule::new("schedule.quiet_hours");
    let switched = ["on", "off", "idle"];
    assert_true_for(quiet_hours, &quiet_hours.on(), &switched, &["on"]);
    assert_true_for(quiet_hours, &quiet_hours.off(), &switched, &["off"]);

    let bins = Calendar::new("calendar.bin_collection");
    assert_true_for(bins, &bins.event_active(), &switched, &["on"]);
    let shopping = Todo::new("todo.shopping");
    let counts = ["0", "1", "3", "-1", "1.0", "many"];
    assert_true_for(shopping, &shopping.all_completed(), &counts, &["0"]);
    assert_true_for(shopping, &shopping.above(1.0), &counts, &["3"]);
    assert_true_for(shopping, &shopping.between(0.0, 1.0), &counts, &["0", "1"]);

    let office = Zone::new("zone.office");
    let counts = ["0", "1", "3", "-1", "1.0", "many"];
    assert_true_for(office, &office.occupied(), &counts, &["1", "3"]);
    assert_true_for(office, &office.unoccupied(), &counts, &["0"]);

    // In a zone by `in_zones`: overlapping zones at once, whatever the state says.
    let gym = Zone::new("zone.gym");
    let in_zones = |zones: Value| {
        cache(&[
            ("person.alex", "Office", json!({"in_zones": zones})),
            (
                "device_tracker.alex_phone",
                "home",
                json!({"in_zones": zones}),
            ),
        ])
    };
    let both = in_zones(json!(["zone.office", "zone.home"]));
    for (entity, in_office, not_in_gym) in [
        (person.id(), person.in_zone(office), person.not_in_zone(gym)),
        (
            tracker.id(),
            tracker.in_zone(office),
            tracker.not_in_zone(gym),
        ),
    ] {
        assert!(in_office.holds(&both), "{entity}");
        assert!(not_in_gym.holds(&both), "{entity}");
        assert!(!in_office.holds(&in_zones(json!([]))), "{entity}");
    }
    assert!(person.in_zone(Zone::new("zone.home")).holds(&both));
    assert!(!person.in_zone(gym).holds(&both));
    assert!(!person.not_in_zone(office).holds(&both));
    // Before Home Assistant 2026.5 there is no `in_zones`: in no zone at all.
    let older = cache(&[("person.alex", "Office", json!({}))]);
    assert!(!person.in_zone(office).holds(&older));
    assert!(person.not_in_zone(office).holds(&older));

    let mode = Select::new("select.attic_fan_mode");
    let helper = InputSelect::new("input_select.house_mode");
    let options = ["Away", "away", "Home", ""];
    assert_true_for(mode, &mode.option_is("Away"), &options, &["Away"]);
    assert_true_for(helper, &helper.option_is("Away"), &options, &["Away"]);
    assert_true_for(helper, &helper.option_is(String::new()), &options, &[""]);
}

#[test]
fn numbers_are_compared_and_a_state_that_is_not_a_number_is_never_above_or_below() {
    let numbers = ["-3", "27.9", "28", "28.0", "28.1", "30", "1e3"];
    let not_numbers = ["n/a", "", "warm", "NaN", "inf", "-inf", "28 °C", "0x1c"];
    let states = [&numbers[..], &not_numbers[..]].concat();

    let attic = ATTIC_TEMPERATURE;
    assert_true_for(attic, &attic.above(28.0), &states, &["28.1", "30", "1e3"]);
    assert_true_for(attic, &attic.below(28.0), &states, &["-3", "27.9"]);
    // Both ends are included.
    assert_true_for(
        attic,
        &attic.between(27.9, 28.0),
        &states,
        &["27.9", "28", "28.0"],
    );
    assert_true_for(attic, &attic.between(28.0, 27.9), &states, &[]);
    // Not a number, so not a value: nothing is said about it, not even by the opposite.
    for state in not_numbers {
        let cache = one(attic, state);
        assert!(cache.get(attic).is_malformed(), "{state:?}");
        assert!(!attic.has_value().holds(&cache), "{state:?}");
        assert!(!attic.above(f64::NEG_INFINITY).holds(&cache), "{state:?}");
        assert!(!attic.below(f64::INFINITY).holds(&cache), "{state:?}");
        assert!(not(attic.above(28.0)).holds(&cache), "{state:?}");
    }
    // A limit that is not a number compares with nothing.
    assert_true_for(attic, &attic.above(f64::NAN), &states, &[]);
    assert_true_for(attic, &attic.below(f64::NAN), &states, &[]);
    assert_true_for(attic, &attic.between(f64::NAN, 100.0), &states, &[]);

    // A whole-number sensor: `28.0` is not a whole number.
    let whole = ["-3", "28", "30"];
    let count = DOOR_COUNT;
    let states = [&whole[..], &["27.9", "28.0", "n/a"]].concat();
    assert_true_for(count, &count.above(28.0), &states, &["30"]);
    assert_true_for(count, &count.below(28.5), &states, &["-3", "28"]);
    assert_true_for(count, &count.between(28.0, 30.0), &states, &["28", "30"]);

    // The number domains.
    let states = ["0", "49.5", "50", "50.5", "100", "n/a", ""];
    let number = Number::new("number.attic_fan_speed");
    let helper = InputNumber::new("input_number.comfort_temperature");
    assert_true_for(number, &number.above(50.0), &states, &["50.5", "100"]);
    assert_true_for(number, &number.below(50.0), &states, &["0", "49.5"]);
    assert_true_for(
        number,
        &number.between(49.5, 50.0),
        &states,
        &["49.5", "50"],
    );
    assert_true_for(helper, &helper.above(50.0), &states, &["50.5", "100"]);
    assert_true_for(helper, &helper.below(50.0), &states, &["0", "49.5"]);
    assert_true_for(
        helper,
        &helper.between(49.5, 50.0),
        &states,
        &["49.5", "50"],
    );

    // A counter is a whole number, like Home Assistant's `int`.
    let visitors = Counter::new("counter.visitors");
    let states = ["-2", "0", "5", "6", "5.0", "n/a"];
    assert_true_for(visitors, &visitors.above(5.0), &states, &["6"]);
    assert_true_for(visitors, &visitors.below(0.5), &states, &["-2", "0"]);
    assert_true_for(visitors, &visitors.between(0.0, 5.0), &states, &["0", "5"]);
}

#[test]
fn is_asks_the_typed_state_and_only_with_a_value() {
    let bright = PORCH.is(|light| light.brightness_percent().is_some_and(|b| b > 80));
    let lit = |brightness: u8| cache(&[("light.porch", "on", json!({"brightness": brightness}))]);
    assert!(bright.holds(&lit(255)));
    assert!(!bright.holds(&lit(128)));
    assert!(!bright.holds(&one(PORCH, "off")));

    // The closure is not called without a value, so it cannot say yes by accident.
    let always = PORCH.is(|_| true);
    assert!(always.holds(&one(PORCH, "on")));
    for state in ["unavailable", "unknown", "dimmed"] {
        assert!(!always.holds(&one(PORCH, state)), "{state}");
    }
    assert!(!always.holds(&StateCache::new()));

    // The same, written for any handle.
    let generic = condition::is(ATTIC_TEMPERATURE, |attic| *attic.value() > 20.0);
    assert!(generic.holds(&one(ATTIC_TEMPERATURE, "21")));
    assert!(!generic.holds(&one(ATTIC_TEMPERATURE, "19")));

    // The sensors that are not numbers.
    let cotton = WASHER_PROGRAMME.is(|programme| programme.value() == "cotton");
    assert!(cotton.holds(&one(WASHER_PROGRAMME, "cotton")));
    let set = NEXT_ALARM.is(|alarm| alarm.value().as_second() > 0);
    assert!(set.holds(&one(NEXT_ALARM, "2027-01-05T06:30:00+00:00")));
    assert!(!set.holds(&one(NEXT_ALARM, "tomorrow")));
}

#[test]
fn state_is_compares_the_text_whatever_the_handle_reads_it_as() {
    let weather = Weather::new("weather.home");
    assert_true_for(
        weather,
        &weather.state_is("cloudy"),
        &["cloudy", "Cloudy", "sunny", "", "cloudy "],
        &["cloudy"],
    );
    // A light whose state is not one a light has: no value for `on()`, and still a text.
    let dimmed = one(PORCH, "dimmed");
    assert!(dimmed.get(PORCH).is_malformed());
    assert!(PORCH.state_is("dimmed").holds(&dimmed));
    assert!(!PORCH.has_value().holds(&dimmed));
    // A number is compared as text.
    assert!(
        ATTIC_TEMPERATURE
            .state_is("28.0")
            .holds(&one(ATTIC_TEMPERATURE, "28.0"))
    );
    assert!(
        !ATTIC_TEMPERATURE
            .state_is("28")
            .holds(&one(ATTIC_TEMPERATURE, "28.0"))
    );

    // Without a value there is no text: `unavailable` and `unknown` are asked for by name.
    for state in ["unavailable", "unknown"] {
        let cache = one(PORCH, state);
        assert!(!PORCH.state_is(state).holds(&cache), "{state}");
        assert!(
            !condition::state_is(PORCH.id(), state).holds(&cache),
            "{state}"
        );
    }
    assert!(PORCH.unavailable().holds(&one(PORCH, "unavailable")));
    assert!(PORCH.unknown().holds(&one(PORCH, "unknown")));
}

// -----------------------------------------------------------------------------------------
// Without a value
// -----------------------------------------------------------------------------------------

/// A condition about a value for every kind there is, each on its own entity, and those
/// entities.
fn value_conditions() -> Vec<(EntityId, Condition)> {
    let light = Light::new("light.porch");
    let switch = Switch::new("switch.kettle");
    let motion = BinarySensor::new("binary_sensor.porch_motion");
    let guests = InputBoolean::new("input_boolean.guests");
    let fan = Fan::new("fan.attic");
    let script = Script::new("script.goodnight");
    let automation = Automation::new("automation.porch_light");
    let remote = Remote::new("remote.studio");
    let update = Update::new("update.attic_fan_firmware");
    let person = Person::new("person.alex");
    let tracker = DeviceTracker::new("device_tracker.alex_phone");
    let player = MediaPlayer::new("media_player.studio");
    let door = Cover::new("cover.garage_door");
    let lock = Lock::new("lock.front_door");
    let vacuum = Vacuum::new("vacuum.cellar");
    let sun = Sun::new("sun.sun");
    let timer = Timer::new("timer.laundry");
    let mode = Select::new("select.attic_fan_mode");
    let house_mode = InputSelect::new("input_select.house_mode");
    let speed = Number::new("number.attic_fan_speed");
    let comfort = InputNumber::new("input_number.comfort_temperature");
    let attic = ATTIC_TEMPERATURE;
    let count = DOOR_COUNT;
    let climate = Climate::new("climate.studio");
    let note = InputText::new("input_text.note");
    let button = Button::new("button.attic_fan_restart");
    let visitors = Counter::new("counter.visitors");
    let quiet_hours = Schedule::new("schedule.quiet_hours");
    let office = Zone::new("zone.office");

    let mut conditions = vec![
        (light.id(), light.on()),
        (light.id(), light.off()),
        (light.id(), light.is(|_| true)),
        (light.id(), light.has_value()),
        (switch.id(), switch.on()),
        (switch.id(), switch.off()),
        (motion.id(), motion.on()),
        (motion.id(), motion.off()),
        (guests.id(), guests.on()),
        (guests.id(), guests.off()),
        (fan.id(), fan.on()),
        (fan.id(), fan.off()),
        (script.id(), script.on()),
        (script.id(), script.off()),
        (automation.id(), automation.on()),
        (automation.id(), automation.off()),
        (remote.id(), remote.on()),
        (remote.id(), remote.off()),
        (update.id(), update.on()),
        (update.id(), update.off()),
        (person.id(), person.home()),
        (person.id(), person.not_home()),
        (tracker.id(), tracker.home()),
        (tracker.id(), tracker.not_home()),
        (person.id(), person.in_zone(office)),
        (person.id(), person.not_in_zone(office)),
        (tracker.id(), tracker.in_zone(office)),
        (tracker.id(), tracker.not_in_zone(office)),
        (visitors.id(), visitors.above(f64::NEG_INFINITY)),
        (visitors.id(), visitors.below(f64::INFINITY)),
        (quiet_hours.id(), quiet_hours.on()),
        (quiet_hours.id(), quiet_hours.off()),
        (office.id(), office.occupied()),
        (office.id(), office.unoccupied()),
        (player.id(), player.playing()),
        (player.id(), player.off()),
        (door.id(), door.open()),
        (door.id(), door.closed()),
        (lock.id(), lock.locked()),
        (lock.id(), lock.unlocked()),
        (vacuum.id(), vacuum.cleaning()),
        (vacuum.id(), vacuum.docked()),
        (sun.id(), sun.above_horizon()),
        (sun.id(), sun.below_horizon()),
        (timer.id(), timer.active()),
        (timer.id(), timer.idle()),
        (mode.id(), mode.option_is("unavailable")),
        (mode.id(), mode.option_is("unknown")),
        (house_mode.id(), house_mode.option_is("unavailable")),
        (speed.id(), speed.above(f64::NEG_INFINITY)),
        (speed.id(), speed.below(f64::INFINITY)),
        (speed.id(), speed.between(f64::NEG_INFINITY, f64::INFINITY)),
        (comfort.id(), comfort.above(f64::NEG_INFINITY)),
        (comfort.id(), comfort.below(f64::INFINITY)),
        (
            comfort.id(),
            comfort.between(f64::NEG_INFINITY, f64::INFINITY),
        ),
        (attic.id(), attic.above(f64::NEG_INFINITY)),
        (attic.id(), attic.below(f64::INFINITY)),
        (attic.id(), attic.between(f64::NEG_INFINITY, f64::INFINITY)),
        (count.id(), count.above(f64::NEG_INFINITY)),
        (count.id(), count.below(f64::INFINITY)),
        (climate.id(), climate.is(|_| true)),
        (climate.id(), climate.has_value()),
        (note.id(), note.is(|_| true)),
        (button.id(), button.is(|_| true)),
        (PORCH_CAMERA.id(), PORCH_CAMERA.is(|_| true)),
        (PORCH_CAMERA.id(), PORCH_CAMERA.has_value()),
        (DOORBELL, DOORBELL.is(|_| true)),
        (DOORBELL, DOORBELL.has_value()),
        (KETTLE.id(), KETTLE.is(|_| true)),
        (KETTLE.id(), condition::is(KETTLE, |_| true)),
        (KETTLE.id(), condition::has_value(KETTLE)),
    ];
    // The text of the state, for the states that mean "no value" and for an ordinary one.
    for text in ["unavailable", "unknown", "on", ""] {
        conditions.push((light.id(), light.state_is(text)));
        conditions.push((PORCH_CAMERA.id(), PORCH_CAMERA.state_is(text)));
        conditions.push((DOORBELL, DOORBELL.state_is(text)));
        conditions.push((KETTLE.id(), KETTLE.state_is(text)));
    }
    conditions
}

/// Which of the conditions about availability is true.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Absence {
    Missing,
    NotLoaded,
    Unavailable,
    Unknown,
}

/// The four conditions about a missing value agree with `expected`, as methods and as
/// functions.
fn assert_absence(entity: EntityId, states: &StateCache, expected: Absence) {
    let asked = [
        (
            Absence::Missing,
            entity.missing(),
            condition::missing(entity),
        ),
        (
            Absence::NotLoaded,
            entity.not_loaded(),
            condition::not_loaded(entity),
        ),
        (
            Absence::Unavailable,
            entity.unavailable(),
            condition::unavailable(entity),
        ),
        (
            Absence::Unknown,
            entity.unknown(),
            condition::unknown(entity),
        ),
    ];
    for (absence, method, function) in asked {
        assert_eq!(method.holds(states), absence == expected, "{method}");
        assert_eq!(function.holds(states), absence == expected, "{function}");
    }
}

#[test]
fn without_a_value_every_condition_about_a_value_is_false() {
    let conditions = value_conditions();
    let restored = json!({"restored": true, "friendly_name": "Thing"});
    let worlds: [(Absence, Option<(&str, Value)>); 4] = [
        (Absence::Missing, None),
        (Absence::NotLoaded, Some(("unavailable", restored))),
        (Absence::Unavailable, Some(("unavailable", json!({})))),
        (Absence::Unknown, Some(("unknown", json!({})))),
    ];
    for (absence, state) in worlds {
        let mut states = StateCache::new();
        if let Some((state, attributes)) = &state {
            for (entity, _) in &conditions {
                states
                    .apply(&json!({"a": {entity.as_str(): {
                        "s": state, "a": attributes, "lc": 1_797_500_000.0,
                    }}}))
                    .expect("a well-formed addition");
            }
        }
        for (entity, condition) in &conditions {
            assert!(!condition.holds(&states), "{condition} while {absence:?}");
            // `not` is plain negation: true, although nothing is known about the value.
            assert!(
                not(condition.clone()).holds(&states),
                "not({condition}) while {absence:?}"
            );
            assert!((!condition.clone()).holds(&states));
            assert_absence(*entity, &states, absence);
        }
    }
}

#[test]
fn an_entity_with_a_value_is_none_of_the_ways_to_have_none() {
    let states = cache(&[
        ("light.porch", "on", json!({})),
        // `restored` only means "not loaded" together with `unavailable`.
        ("light.studio_spot_a", "off", json!({"restored": true})),
        // A state that cannot be read as a light is not a value, and none of the four.
        ("light.studio_spot_b", "dimmed", json!({})),
    ]);
    for light in [PORCH, SPOT_A, SPOT_B] {
        for absent in [
            light.missing(),
            light.not_loaded(),
            light.unavailable(),
            light.unknown(),
        ] {
            assert!(!absent.holds(&states), "{absent}");
        }
    }
    assert!(PORCH.has_value().holds(&states));
    assert!(SPOT_A.has_value().holds(&states));
    assert!(!SPOT_B.has_value().holds(&states));
    // What the four do not cover is asked with `when`.
    let malformed = when(SPOT_B, |spot| spot.is_malformed());
    assert!(malformed.holds(&states));
    assert!(!when(PORCH, |porch| porch.is_malformed()).holds(&states));
}

#[test]
fn has_value_depends_on_the_type_the_handle_reads() {
    let states = one(ATTIC_TEMPERATURE, "n/a");
    assert!(!ATTIC_TEMPERATURE.has_value().holds(&states));
    // The same entity read as text has a value.
    assert!(
        ATTIC_TEMPERATURE
            .cast::<String>()
            .has_value()
            .holds(&states)
    );
    assert!(ATTIC_TEMPERATURE.id().has_value().holds(&states));
    assert!(
        GenericEntity::from_id(ATTIC_TEMPERATURE.id())
            .has_value()
            .holds(&states)
    );
}

#[test]
fn not_loaded_is_not_unavailable() {
    let restored = cache(&[("light.porch", "unavailable", json!({"restored": true}))]);
    assert!(PORCH.not_loaded().holds(&restored));
    assert!(!PORCH.unavailable().holds(&restored));
    // "Both spots lost power" is not true while Home Assistant is still starting.
    let starting = cache(&[
        (
            "light.studio_spot_a",
            "unavailable",
            json!({"restored": true}),
        ),
        (
            "light.studio_spot_b",
            "unavailable",
            json!({"restored": true}),
        ),
    ]);
    let both_lost_power = all([SPOT_A.unavailable(), SPOT_B.unavailable()]);
    assert!(!both_lost_power.holds(&starting));
    let lost = cache(&[
        ("light.studio_spot_a", "unavailable", json!({})),
        (
            "light.studio_spot_b",
            "unavailable",
            json!({"restored": false}),
        ),
    ]);
    assert!(both_lost_power.holds(&lost));
}

#[test]
fn not_on_is_not_off() {
    for (state, on, off) in [
        ("on", true, false),
        ("off", false, true),
        ("unavailable", false, false),
        ("unknown", false, false),
    ] {
        let states = one(PORCH, state);
        assert_eq!(PORCH.on().holds(&states), on, "{state}");
        assert_eq!(PORCH.off().holds(&states), off, "{state}");
        assert_eq!(not(PORCH.on()).holds(&states), !on, "{state}");
        assert_eq!((!PORCH.off()).holds(&states), !off, "{state}");
    }
    // Twice is the condition again.
    assert!(not(not(PORCH.on())).holds(&one(PORCH, "on")));
    assert!(!not(not(PORCH.on())).holds(&one(PORCH, "unavailable")));
}

// -----------------------------------------------------------------------------------------
// Several conditions
// -----------------------------------------------------------------------------------------

fn spots(a: &str, b: &str) -> StateCache {
    cache(&[
        ("light.studio_spot_a", a, json!({})),
        ("light.studio_spot_b", b, json!({})),
    ])
}

#[test]
fn all_any_and_or_combine() {
    let both = all([SPOT_A.on(), SPOT_B.on()]);
    let either = any([SPOT_A.on(), SPOT_B.on()]);
    let and = SPOT_A.on().and(SPOT_B.on());
    let or = SPOT_A.on().or(SPOT_B.on());
    for (a, b) in [
        ("on", "on"),
        ("on", "off"),
        ("off", "on"),
        ("off", "off"),
        ("on", "unavailable"),
        ("unavailable", "unavailable"),
    ] {
        let states = spots(a, b);
        let (a, b) = (a == "on", b == "on");
        assert_eq!(both.holds(&states), a && b);
        assert_eq!(and.holds(&states), a && b);
        assert_eq!(either.holds(&states), a || b);
        assert_eq!(or.holds(&states), a || b);
    }
    // They nest, and take what an iterator gives.
    let neither_on = not(any([SPOT_A, SPOT_B].map(Light::on)));
    let all_off = all([SPOT_A, SPOT_B].iter().map(|spot| spot.off()));
    let gone = spots("unavailable", "off");
    assert!(neither_on.holds(&gone));
    assert!(!all_off.holds(&gone));
    let mixed = ATTIC_TEMPERATURE
        .above(28.0)
        .and(ATTIC_FAN.off())
        .or(all([SPOT_A.unavailable(), SPOT_B.unavailable()]));
    assert!(mixed.holds(&spots("unavailable", "unavailable")));
    assert!(mixed.holds(&cache(&[
        ("sensor.attic_temperature", "30", json!({})),
        ("fan.attic", "off", json!({})),
    ])));
    assert!(!mixed.holds(&cache(&[
        ("sensor.attic_temperature", "30", json!({})),
        ("fan.attic", "on", json!({})),
    ])));
}

#[test]
fn all_of_nothing_is_true_and_any_of_nothing_is_false() {
    let empty = StateCache::new();
    let anything = spots("on", "off");
    for states in [&empty, &anything] {
        assert!(all([]).holds(states));
        assert!(!any([]).holds(states));
        assert!(all(Vec::new()).holds(states));
        assert!(!any(std::iter::empty()).holds(states));
        assert!(!not(all([])).holds(states));
    }
    assert!(all([]).entities().is_empty());
    assert!(any([]).entities().is_empty());
}

#[test]
fn a_condition_names_the_entities_it_reads() {
    fn ids(condition: &Condition) -> Vec<&'static str> {
        condition
            .entities()
            .into_iter()
            .map(|id| id.as_str())
            .collect()
    }
    assert_eq!(ids(&PORCH.on()), ["light.porch"]);
    assert_eq!(ids(&PORCH.unavailable()), ["light.porch"]);
    assert_eq!(
        ids(&not(ATTIC_TEMPERATURE.above(1.0))),
        ["sensor.attic_temperature"]
    );
    // Each once, whatever the order and however often it is asked.
    let condition = all([
        SPOT_B.on(),
        any([SPOT_A.on(), PORCH_MOTION.off(), SPOT_B.unavailable()]),
        not(SPOT_A.off().and(DOORBELL.state_is("on"))),
        when((KETTLE, PORCH_CAMERA), |_| true),
    ]);
    assert_eq!(
        ids(&condition),
        [
            "binary_sensor.doorbell",
            "binary_sensor.porch_motion",
            "camera.porch",
            "light.studio_spot_a",
            "light.studio_spot_b",
            "switch.kettle",
        ]
    );
}

#[test]
fn when_reads_exactly_the_entities_it_is_given() {
    let warmer = when(
        (ATTIC_TEMPERATURE, CELLAR_TEMPERATURE),
        |(attic, cellar)| match (attic.value(), cellar.value()) {
            (Some(attic), Some(cellar)) => attic.value() > cellar.value(),
            _ => false,
        },
    );
    let temperatures = |attic: &str, cellar: &str| {
        cache(&[
            ("sensor.attic_temperature", attic, json!({})),
            ("sensor.cellar_temperature", cellar, json!({})),
        ])
    };
    assert!(warmer.holds(&temperatures("21", "12.5")));
    assert!(!warmer.holds(&temperatures("12", "12.5")));
    assert!(!warmer.holds(&temperatures("21", "unavailable")));
    assert!(!warmer.holds(&one(ATTIC_TEMPERATURE, "21")));

    // Handles of several types, and what each reading says when there is no value.
    let mixed = when(
        (PORCH, PORCH_MOTION, ATTIC_TEMPERATURE, DOORBELL),
        |(porch, motion, attic, doorbell)| {
            porch.is_unavailable()
                && motion.is_and(crabode_runtime::state::OnOffState::is_on)
                && attic.is_malformed()
                && doorbell.is_missing()
        },
    );
    assert!(mixed.holds(&cache(&[
        ("light.porch", "unavailable", json!({})),
        ("binary_sensor.porch_motion", "on", json!({})),
        ("sensor.attic_temperature", "n/a", json!({})),
    ])));
    assert!(!mixed.holds(&StateCache::new()));

    // A list of one type: an array, a `Vec`, and a constant slice such as a generated `ALL`.
    const SPOTS: &[Light] = &[SPOT_A, SPOT_B, PORCH];
    fn two_on(lights: &[Reading<crabode_runtime::state::LightState>]) -> bool {
        let on = lights
            .iter()
            .filter(|light| light.is_and(crabode_runtime::state::LightState::is_on));
        on.count() >= 2
    }
    let array = when([SPOT_A, SPOT_B, PORCH], |lights| two_on(&lights));
    let vec = when(SPOTS.to_vec(), |lights| two_on(&lights));
    let slice = when(SPOTS, |lights| two_on(&lights));
    let ids = when(vec![SPOT_A.id(), SPOT_B.id(), PORCH.id()], |states| {
        states
            .iter()
            .filter(|state| state.is_and(|s| s.state() == "on"))
            .count()
            >= 2
    });
    let two = cache(&[
        ("light.studio_spot_a", "on", json!({})),
        ("light.studio_spot_b", "unavailable", json!({})),
        ("light.porch", "on", json!({})),
    ]);
    let one_on = spots("on", "off");
    for condition in [&array, &vec, &slice, &ids] {
        assert!(condition.holds(&two), "{condition}");
        assert!(!condition.holds(&one_on), "{condition}");
        assert_eq!(condition.entities().len(), 3);
    }
    // The longest tuple there is.
    let eight = when(
        (
            PORCH,
            SPOT_A,
            SPOT_B,
            PORCH_MOTION,
            ATTIC_FAN,
            KETTLE,
            DOORBELL,
            PORCH_CAMERA,
        ),
        |(a, b, c, d, e, f, g, h)| {
            a.is_missing()
                && b.is_missing()
                && c.is_missing()
                && d.is_missing()
                && e.is_missing()
                && f.is_missing()
                && g.is_missing()
                && h.is_missing()
        },
    );
    assert!(eight.holds(&StateCache::new()));
    assert_eq!(eight.entities().len(), 8);
}

#[test]
fn a_condition_is_asked_against_any_view() {
    /// A view that is not a cache: one light that is on.
    struct OnlyPorch(std::sync::Arc<crabode_runtime::RawState>);
    impl StateView for OnlyPorch {
        fn get_raw(&self, entity: EntityId) -> Option<&std::sync::Arc<crabode_runtime::RawState>> {
            (entity == PORCH.id()).then_some(&self.0)
        }
    }
    let view = OnlyPorch(std::sync::Arc::new(crabode_runtime::RawState::new("on")));
    assert!(PORCH.on().holds(&view));
    assert!(SPOT_A.missing().holds(&view));
    assert!(all([PORCH.on(), not(SPOT_A.on())]).holds(&view));
}

// -----------------------------------------------------------------------------------------
// A condition as a value
// -----------------------------------------------------------------------------------------

#[test]
fn a_condition_is_a_value_that_can_be_kept_shared_and_shown() {
    fn assert_value<T: Clone + Send + Sync + Unpin + 'static>() {}
    assert_value::<Condition>();

    struct Room {
        occupied: Condition,
        checks: Vec<Condition>,
    }
    let room = Room {
        occupied: PORCH_MOTION.on(),
        checks: vec![PORCH.on(), ATTIC_TEMPERATURE.above(28.0), all([])],
    };
    let states = cache(&[("binary_sensor.porch_motion", "on", json!({}))]);
    let occupied = room.occupied.clone();
    let asked = std::thread::spawn(move || occupied.holds(&states));
    assert!(asked.join().expect("the thread"));
    assert_eq!(room.checks.len(), 3);

    // What it prints: how it was built, with ids. Nothing of a state.
    assert_eq!(room.occupied.to_string(), "on(binary_sensor.porch_motion)");
    let shown = all([
        PORCH.off(),
        not(ATTIC_TEMPERATURE.between(18.0, 28.5)),
        any([PORCH.state_is("on"), PORCH.is(|_| true), PORCH.missing()]),
        when((SPOT_A, SPOT_B), |_| true),
        Select::new("select.attic_fan_mode").option_is("Boost"),
        any([]),
    ]);
    assert_eq!(
        format!("{shown:?}"),
        "all(off(light.porch), not(between(sensor.attic_temperature, 18, 28.5)), \
         any(state_is(light.porch, \"on\"), is(light.porch, ..), missing(light.porch)), \
         when(light.studio_spot_a, light.studio_spot_b, ..), \
         option_is(select.attic_fan_mode, \"Boost\"), any())"
    );
}

// -----------------------------------------------------------------------------------------
// Which handle has which condition
// -----------------------------------------------------------------------------------------

fn domain_of<E: TypedEntity>(_: E) -> &'static str {
    E::DOMAIN
}

/// A row of `DOMAIN_CONDITIONS` as the handle type really has it: every method is called,
/// so a name that is listed here exists.
macro_rules! row {
    ($handle:expr => $($method:ident($($argument:expr),*)),+) => {{
        let handle = $handle;
        $( let _: Condition = handle.$method($($argument),*); )+
        (domain_of(handle), vec![$(stringify!($method)),+])
    }};
}

#[test]
fn the_table_of_domain_conditions_is_what_the_handles_have() {
    let mut rows = vec![
        row!(Automation::new("automation.porch_light") => off(), on()),
        row!(BinarySensor::new("binary_sensor.porch_motion") => off(), on()),
        row!(Cover::new("cover.garage_door") => closed(), open()),
        row!(Calendar::new("calendar.bin_collection") => event_active()),
        row!(Todo::new("todo.shopping") => above(1.0), all_completed(), below(1.0), between(1.0, 2.0)),
        row!(Counter::new("counter.visitors") => above(1.0), below(1.0), between(1.0, 2.0)),
        row!(DeviceTracker::new("device_tracker.alex_phone") => home(),
            in_zone(Zone::new("zone.office")), not_home(), not_in_zone(Zone::new("zone.office"))),
        row!(Fan::new("fan.attic") => off(), on()),
        row!(InputBoolean::new("input_boolean.guests") => off(), on()),
        row!(InputNumber::new("input_number.comfort_temperature") => above(1.0), below(1.0), between(1.0, 2.0)),
        row!(InputSelect::new("input_select.house_mode") => option_is("Away")),
        row!(Light::new("light.porch") => off(), on()),
        row!(Lock::new("lock.front_door") => locked(), unlocked()),
        row!(MediaPlayer::new("media_player.studio") => off(), playing()),
        row!(Number::new("number.attic_fan_speed") => above(1.0), below(1.0), between(1.0, 2.0)),
        row!(Person::new("person.alex") => home(), in_zone(Zone::new("zone.office")), not_home(),
            not_in_zone(Zone::new("zone.office"))),
        row!(Schedule::new("schedule.quiet_hours") => off(), on()),
        row!(Zone::new("zone.office") => occupied(), unoccupied()),
        row!(Remote::new("remote.studio") => off(), on()),
        row!(Script::new("script.goodnight") => off(), on()),
        row!(Select::new("select.attic_fan_mode") => option_is("Boost")),
        row!(ATTIC_TEMPERATURE => above(1.0), below(1.0), between(1.0, 2.0)),
        row!(Sun::new("sun.sun") => above_horizon(), below_horizon()),
        row!(Switch::new("switch.kettle") => off(), on()),
        row!(Timer::new("timer.laundry") => active(), idle()),
        row!(Update::new("update.attic_fan_firmware") => off(), on()),
        row!(Vacuum::new("vacuum.cellar") => cleaning(), docked()),
        row!(AlarmControlPanel::new("alarm_control_panel.house") => armed(), armed_away(),
            armed_custom_bypass(), armed_home(), armed_night(), armed_vacation(), disarmed(),
            triggered()),
        row!(Humidifier::new("humidifier.cellar_dryer") => drying(), humidifying(),
            mode_is("normal"), off(), on()),
        row!(LawnMower::new("lawn_mower.garden") => docked(), error(), idle(), mowing(),
            paused(), returning()),
        row!(WaterHeater::new("water_heater.boiler") => mode_is(WaterHeaterMode::Eco), off(),
            on()),
    ];
    rows.sort();
    let table: Vec<(&str, Vec<&str>)> = DOMAIN_CONDITIONS
        .iter()
        .map(|(domain, names)| (*domain, names.to_vec()))
        .collect();
    assert_eq!(table, rows);

    // Sorted, each domain once and one the runtime has a handle type for, and no name that
    // every handle has already.
    assert!(table.is_sorted());
    for (index, (domain, names)) in table.iter().enumerate() {
        assert!(index == 0 || table[index - 1].0 < *domain, "{domain}");
        assert!(
            TYPED_DOMAINS.iter().any(|(typed, _)| typed == domain),
            "{domain}"
        );
        assert!(names.is_sorted() && !names.is_empty(), "{domain}");
        for name in names {
            assert!(!HANDLE_CONDITIONS.contains(name), "{domain}: {name}");
        }
    }
}

/// The conditions of `HANDLE_CONDITIONS`, called as methods of `$handle`.
macro_rules! handle_conditions {
    ($handle:expr) => {{
        let handle = $handle;
        let conditions: Vec<(&str, Condition)> = vec![
            ("has_value", handle.has_value()),
            ("is", handle.is(|_| true)),
            ("missing", handle.missing()),
            ("not_loaded", handle.not_loaded()),
            ("state_is", handle.state_is("on")),
            ("unavailable", handle.unavailable()),
            ("unknown", handle.unknown()),
        ];
        let names: Vec<&str> = conditions.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, HANDLE_CONDITIONS);
        for (name, condition) in conditions {
            let entities: Vec<EntityId> = condition.entities().into_iter().collect();
            assert_eq!(entities, [Entity::id(&handle)], "{name}");
        }
    }};
}

#[test]
fn every_kind_of_handle_has_the_conditions_of_every_handle() {
    // A handle type made by `define_handle!`, as in generated code.
    handle_conditions!(PORCH_CAMERA);
    // The sensors, whatever they are read as.
    handle_conditions!(ATTIC_TEMPERATURE);
    handle_conditions!(DOOR_COUNT);
    handle_conditions!(WASHER_PROGRAMME);
    handle_conditions!(NEXT_ALARM);
    handle_conditions!(Sensor::<bool>::new("sensor.cellar_window"));
    // A bare id, and the handle for an id of any domain.
    handle_conditions!(DOORBELL);
    handle_conditions!(KETTLE);
    // The handle types of the runtime: with and without conditions of their own.
    handle_conditions!(PORCH);
    handle_conditions!(Climate::new("climate.studio"));
    handle_conditions!(Weather::new("weather.home"));
    handle_conditions!(InputText::new("input_text.note"));
    handle_conditions!(Button::new("button.attic_fan_restart"));
    handle_conditions!(Text::new("text.display_message"));
    handle_conditions!(Date::new("date.holiday_start"));
    handle_conditions!(Time::new("time.wake_up"));
    handle_conditions!(Datetime::new("datetime.next_service"));
    handle_conditions!(InputDatetime::new("input_datetime.guests_arrive"));

    // `is` is given the state type of the handle.
    let _ = PORCH_CAMERA.is(|camera| camera.state() == "recording");
    let _ = ATTIC_TEMPERATURE.is(|attic| *attic.value() > 20.0 && attic.unit() == Some("°C"));
    let _ = DOORBELL.is(|doorbell| doorbell.state() == "on");
    let _ = KETTLE.is(|kettle| kettle.attr::<f64>("power").is_some_and(|watts| watts > 5.0));
    let _ = Climate::new("climate.studio")
        .is(|climate| climate.current_temperature().is_some_and(|now| now < 18.0));
}

#[test]
fn a_made_handle_type_reads_its_state_as_text() {
    let recording = PORCH_CAMERA.state_is("recording");
    let streaming = PORCH_CAMERA.is(|camera| camera.state() == "streaming");
    let states = one(PORCH_CAMERA, "recording");
    assert!(recording.holds(&states));
    assert!(!streaming.holds(&states));
    assert!(PORCH_CAMERA.has_value().holds(&states));
    assert!(
        PORCH_CAMERA
            .unavailable()
            .holds(&one(PORCH_CAMERA, "unavailable"))
    );
    assert!(PORCH_CAMERA.missing().holds(&StateCache::new()));
}

/// Generated code makes a handle type per domain, named after it, in a module where that is
/// the only meaning of the name: the conditions must not lean on any name they do not spell
/// out.
mod named_like_rust {
    crabode_runtime::define_handle!(pub String, "string");
    crabode_runtime::define_handle!(pub Send, "send");
    crabode_runtime::define_handle!(pub Sync, "sync");
    crabode_runtime::define_handle!(pub Fn, "fn");
    crabode_runtime::define_handle!(pub Into, "into");
    crabode_runtime::define_handle!(pub Condition, "condition");
    crabode_runtime::define_handle!(pub Entity, "entity");
    crabode_runtime::define_handle!(pub Option, "option");

    pub(crate) const STRING: String = String::new("string.porch");
    pub(crate) const SEND: Send = Send::new("send.porch");
    pub(crate) const SYNC: Sync = Sync::new("sync.porch");
    pub(crate) const FN: Fn = Fn::new("fn.porch");
    pub(crate) const INTO: Into = Into::new("into.porch");
    pub(crate) const CONDITION: Condition = Condition::new("condition.porch");
    pub(crate) const ENTITY: Entity = Entity::new("entity.porch");
    pub(crate) const OPTION: Option = Option::new("option.porch");
}

#[test]
fn a_made_handle_type_can_have_the_name_of_anything_in_rust() {
    use named_like_rust::{CONDITION, ENTITY, FN, INTO, OPTION, SEND, STRING, SYNC};
    let states = cache(&[
        ("string.porch", "on", json!({})),
        ("send.porch", "on", json!({})),
        ("sync.porch", "on", json!({})),
        ("fn.porch", "on", json!({})),
        ("into.porch", "on", json!({})),
        ("condition.porch", "on", json!({})),
        ("entity.porch", "on", json!({})),
        ("option.porch", "on", json!({})),
    ]);
    macro_rules! check {
        ($($handle:expr),+) => {
            $(
                assert!($handle.is(|state| state.state() == "on").holds(&states));
                assert!($handle.state_is("on").holds(&states));
                assert!($handle.state_is(std::string::String::from("on")).holds(&states));
                assert!($handle.has_value().holds(&states));
                assert!(!$handle.unavailable().holds(&states));
                assert!(!$handle.unknown().holds(&states));
                assert!(!$handle.not_loaded().holds(&states));
                assert!(!$handle.missing().holds(&states));
            )+
        };
    }
    check!(STRING, SEND, SYNC, FN, INTO, CONDITION, ENTITY, OPTION);
}
