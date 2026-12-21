//! The platforms beyond the first eight (light, cover, fan, ...) against a real Home Assistant
//! and a real broker: does Home Assistant accept each config, show the state the program
//! publishes, and send the commands in the shape the code reads?
//!
//! Like `real_home_assistant.rs`, these are `#[ignore]`d and do nothing unless `CRABODE_TEST_HA_URL`
//! is set; they need the same **throwaway** Home Assistant and broker, on `127.0.0.1`, and clean
//! up what they make.
//!
//! ```text
//! CRABODE_TEST_HA_URL=http://127.0.0.1:18123 CRABODE_TEST_HA_TOKEN_FILE=/path/to/token-file \
//! CRABODE_TEST_MQTT_BROKER=127.0.0.1:18883 CRABODE_TEST_MQTT_USER=tester CRABODE_TEST_MQTT_PASSWORD=... \
//! cargo test -p crabode-runtime --all-features --test real_platforms -- --ignored --test-threads=1
//! ```
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    clippy::float_cmp
)]

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crabode_client::Client as HaClient;
use crabode_mqtt::entities::InfraredSignal;
use crabode_mqtt::entities::{
    AlarmAction, AlarmCode, AlarmState, ColorMode, Commands, CoverCommand, CoverState, Device,
    Entities, EntitiesOwner, FanCommand, FanDirection, HumidifierAction, HumidifierClass,
    HumidifierCommand, LightColor, LightState, LockAction, LockState, SirenState, UpdateState,
    ValveCommand, ValveState, WaterHeaterCommand, WaterHeaterMode,
};
use crabode_mqtt::entities::{
    LawnMowerActivity, LawnMowerCommand, SourceType, TrackerLocation, VacuumAction, VacuumActivity,
    VacuumCommand, VacuumState,
};
use crabode_mqtt::{Client as MqttClient, Options, Publish, QoS, Tcp};
use crabode_runtime::features::{
    AlarmControlPanelFeatures, CoverFeatures, FanFeatures, Features, HumidifierFeatures,
    LawnMowerFeatures, LightFeatures, LockFeatures, SirenFeatures, UpdateFeatures, VacuumFeatures,
    ValveFeatures, WaterHeaterFeatures,
};
use crabode_runtime::state::{
    self, AlarmControlPanelState, CalendarState, CounterState, DateState, DatetimeState,
    HumidifierState, InputDatetimeState, LawnMowerState, PresenceState, RawState, ScheduleState,
    TimeState, TodoState, TypedState, WaterHeaterState, ZoneState,
};
use serde_json::{Value, json};
use tokio::time::{sleep, timeout};

struct Env {
    url: String,
    token: String,
    broker: String,
    user: String,
    password: String,
}

fn env() -> Option<Env> {
    let url = std::env::var("CRABODE_TEST_HA_URL").ok()?;
    assert!(
        url.starts_with("http://127.0.0.1:") && !url.contains(":8123"),
        "refusing to use {url}: only a throwaway Home Assistant on 127.0.0.1, never port 8123"
    );
    let broker = std::env::var("CRABODE_TEST_MQTT_BROKER").expect("CRABODE_TEST_MQTT_BROKER");
    assert!(
        broker.starts_with("127.0.0.1:") && broker != "127.0.0.1:1883",
        "refusing to use {broker}: only a throwaway broker on 127.0.0.1, never port 1883"
    );
    let file = std::env::var("CRABODE_TEST_HA_TOKEN_FILE").expect("CRABODE_TEST_HA_TOKEN_FILE");
    Some(Env {
        url,
        token: std::fs::read_to_string(file)
            .expect("the token file")
            .trim()
            .to_string(),
        broker,
        user: std::env::var("CRABODE_TEST_MQTT_USER").expect("CRABODE_TEST_MQTT_USER"),
        password: std::env::var("CRABODE_TEST_MQTT_PASSWORD").expect("CRABODE_TEST_MQTT_PASSWORD"),
    })
}

const WAIT: Duration = Duration::from_secs(15);

fn unique() -> String {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!(
        "pf{}x{}n{}",
        std::process::id(),
        nanos % 100_000,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// One run: a name nothing else uses, a connection to Home Assistant, and cleanup.
struct Rig {
    env: Env,
    ha: HaClient,
    run: String,
}

impl Rig {
    /// Whether Home Assistant is at least `release`; says so and why when it is not.
    fn needs(&self, (year, month): (u32, u32), what: &str) -> bool {
        let version = self.ha.ha_version();
        let mut parts = version
            .split('.')
            .map(|part| part.parse::<u32>().unwrap_or(0));
        let found = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
        if found >= (year, month) {
            return true;
        }
        eprintln!("skipped: {what} needs Home Assistant >= {year}.{month}, this is {version}");
        false
    }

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
        })
    }

    /// An object id of this run.
    fn oid(&self, name: &str) -> String {
        format!("{}_{name}", self.run)
    }

    fn id(&self, domain: &str, name: &str) -> String {
        format!("{domain}.{}_{name}", self.run)
    }

    fn options(&self, client_id: &str) -> Options {
        Options::new(format!("{}-{client_id}", self.run))
            .credentials(&self.env.user, &self.env.password)
    }

    async fn owner(&self) -> EntitiesOwner {
        let entities = Entities::builder(format!("crabode-test/{}", self.run))
            .start(Tcp::new(self.env.broker.clone()), self.options("owner"))
            .expect("valid options");
        timeout(WAIT, entities.wait_connected())
            .await
            .expect("connected to the broker in time")
            .expect("the broker accepts the login");
        entities
    }

    fn device(&self) -> Device {
        Device::new(format!("{}-device", self.run))
            .name(format!("Rig {}", self.run))
            .manufacturer("Example")
    }

    async fn ws(&self, command: &str, fields: Value) -> Value {
        self.ha
            .call(command, fields)
            .await
            .unwrap_or_else(|error| panic!("{command}: {error}"))
    }

    async fn registry(&self) -> Vec<Value> {
        self.ws("config/entity_registry/list", Value::Null)
            .await
            .as_array()
            .expect("a list")
            .clone()
    }

    async fn registered(&self, unique_id: &str) -> Option<Value> {
        self.registry()
            .await
            .into_iter()
            .find(|entry| entry["unique_id"] == unique_id)
    }

    /// The registry entry of the entity with this unique id, once Home Assistant has made it.
    async fn find(&self, unique_id: &str) -> Value {
        wait(&format!("{unique_id} in the entity registry"), || async {
            self.registered(unique_id).await
        })
        .await
    }

    async fn state(&self, entity_id: &str) -> Option<Value> {
        self.ws("get_states", Value::Null)
            .await
            .as_array()
            .expect("a list")
            .iter()
            .find(|state| state["entity_id"] == entity_id)
            .cloned()
    }

    /// Waits until the entity's state passes `check`, and returns it.
    async fn state_where(&self, entity_id: &str, check: impl Fn(&Value) -> bool) -> Value {
        let mut last = Value::Null;
        let found = timeout(WAIT, async {
            loop {
                if let Some(state) = self.state(entity_id).await {
                    if check(&state) {
                        return state;
                    }
                    last = state;
                }
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        found.unwrap_or_else(|_| panic!("{entity_id} never became as expected; last: {last}"))
    }

    /// Waits until the entity has this state, and returns the whole state.
    async fn expect_state(&self, entity_id: &str, expected: &str) -> Value {
        self.state_where(entity_id, |state| state["state"] == expected)
            .await
    }

    async fn service(&self, domain: &str, service: &str, entity_id: &str, data: Value) {
        self.ws(
            "call_service",
            json!({
                "domain": domain,
                "service": service,
                "service_data": data,
                "target": {"entity_id": entity_id},
            }),
        )
        .await;
    }

    /// What Home Assistant logged at warning level or above about this run.
    async fn complaints(&self) -> Vec<String> {
        self.ws("system_log/list", Value::Null)
            .await
            .as_array()
            .expect("a list")
            .iter()
            .filter(|entry| entry.to_string().contains(&self.run))
            .map(ToString::to_string)
            .collect()
    }

    /// Ends the owner cleanly, clears every retained message of the run and checks that Home
    /// Assistant has nothing of it left.
    async fn finish(&self, entities: &EntitiesOwner) {
        let _ = entities.shutdown().await;
        let client = MqttClient::start(Tcp::new(self.env.broker.clone()), self.options("cleanup"))
            .expect("options");
        timeout(WAIT, client.wait_connected())
            .await
            .expect("connected in time")
            .expect("login");
        let mut sub = client.subscribe("#").await.expect("subscribe");
        let topics: Vec<String> = sub
            .retained()
            .await
            .into_iter()
            .filter(|message| message.topic.contains(&self.run) && !message.payload.is_empty())
            .map(|message| message.topic)
            .collect();
        for topic in topics {
            client
                .publish(
                    Publish::new(topic, Vec::new())
                        .qos(QoS::AtLeastOnce)
                        .retain(true),
                )
                .await
                .expect("clearing a retained message");
        }
        drop(sub);
        let _ = client.shutdown(None).await;
        let _ = timeout(Duration::from_secs(5), async {
            while self.registry().await.iter().any(|entry| {
                entry["entity_id"]
                    .as_str()
                    .is_some_and(|id| id.contains(&self.run))
            }) {
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        for entry in self.registry().await {
            if entry["entity_id"]
                .as_str()
                .is_some_and(|id| id.contains(&self.run))
            {
                eprintln!("left in the registry after the run: {}", entry["entity_id"]);
                self.ws(
                    "config/entity_registry/remove",
                    json!({"entity_id": entry["entity_id"]}),
                )
                .await;
            }
        }
        let devices = self.ws("config/device_registry/list", Value::Null).await;
        for device in devices.as_array().expect("a list") {
            if device.to_string().contains(&self.run) {
                eprintln!("left as a device after the run: {}", device["name"]);
                let _ = self
                    .ha
                    .call(
                        "config/device_registry/remove_config_entry",
                        json!({"device_id": device["id"], "config_entry_id": device["config_entries"][0]}),
                    )
                    .await;
            }
        }
    }

    /// Removes an entity through its handle's `remove` and waits until Home Assistant has
    /// deleted it.
    async fn gone(&self, entity_id: &str) {
        wait(&format!("{entity_id} to be deleted"), || async {
            self.state(entity_id).await.is_none().then_some(())
        })
        .await;
    }
}

/// Polls until `probe` returns something, for at most [`WAIT`].
async fn wait<T, F, Fut>(what: &str, mut probe: F) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    timeout(WAIT, async {
        loop {
            if let Some(found) = probe().await {
                return found;
            }
            sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// The next command, within a few seconds.
async fn next<C: Send>(commands: &Commands<C>) -> C {
    timeout(Duration::from_secs(8), commands.next())
        .await
        .expect("a command within 8 s")
        .expect("the stream is open")
        .expect("not lagged")
}

/// No command arrives within a moment.
async fn no_command<C: Send + std::fmt::Debug>(commands: &Commands<C>) {
    if let Ok(command) = timeout(Duration::from_millis(700), commands.next()).await {
        panic!("no command was expected, got {command:?}");
    }
}

/// Fires until Home Assistant hears it: it subscribes to a trigger's topic a moment after
/// `subscribe_trigger` has answered.
async fn fire_until_heard<F, Fut>(fire: F, heard: &mut crabode_client::Subscription) -> Value
where
    F: Fn() -> Fut,
    Fut: Future<Output = Result<(), crabode_mqtt::PublishError>>,
{
    timeout(WAIT, async {
        loop {
            fire().await.expect("fire");
            if let Ok(event) = timeout(Duration::from_millis(500), heard.next()).await {
                return event.expect("open").expect("not lagged");
            }
        }
    })
    .await
    .expect("the trigger fires")
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// The `supported_features` of a state, read as the runtime reads them.
/// A real state as the runtime's typed state.
fn typed<T: TypedState>(state: &Value) -> T {
    let mut raw = RawState::new(state["state"].as_str().expect("a state"));
    raw.attributes = state["attributes"].as_object().cloned().unwrap_or_default();
    T::decode(&Arc::new(raw)).expect("readable as its typed state")
}

fn features<F: Features>(state: &Value) -> F {
    F::from_bits(
        state["attributes"]["supported_features"]
            .as_u64()
            .expect("supported_features"),
    )
}

// ---------------------------------------------------------------------------------------
// Light

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn light() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let light = entities
        .light(rig.oid("lamp"))
        .name("Lamp")
        .device(rig.device())
        .color_modes([ColorMode::ColorTemp, ColorMode::Rgb])
        .kelvin_range(2700, 6500)
        .effects(["pulse", "rainbow"])
        .declare()
        .await
        .expect("declared");
    let entry = rig.find(light.unique_id()).await;
    let id = rig.id("light", "lamp");
    assert_eq!(entry["entity_id"], id);
    let commands = light.commands();

    light.set(&LightState::off()).await.expect("set");
    let state = rig.expect_state(&id, "off").await;
    let mut modes = strings(&state["attributes"]["supported_color_modes"]);
    modes.sort();
    assert_eq!(modes, ["color_temp", "rgb"]);
    assert_eq!(
        features::<LightFeatures>(&state),
        LightFeatures::EFFECT | LightFeatures::FLASH | LightFeatures::TRANSITION
    );
    assert_eq!(state["attributes"]["min_color_temp_kelvin"], 2700);
    assert_eq!(state["attributes"]["max_color_temp_kelvin"], 6500);
    assert_eq!(
        strings(&state["attributes"]["effect_list"]),
        ["pulse", "rainbow"]
    );
    assert_ne!(state["attributes"]["assumed_state"], true);

    light
        .set(
            &LightState::on()
                .brightness(128)
                .color(LightColor::Rgb(255, 100, 0))
                .effect("pulse"),
        )
        .await
        .expect("set");
    let state = rig.expect_state(&id, "on").await;
    assert_eq!(state["attributes"]["brightness"], 128);
    assert_eq!(state["attributes"]["color_mode"], "rgb");
    assert_eq!(state["attributes"]["rgb_color"], json!([255, 100, 0]));
    assert_eq!(state["attributes"]["effect"], "pulse");
    light
        .set(
            &LightState::on()
                .brightness(20)
                .color(LightColor::ColorTemp(3000)),
        )
        .await
        .expect("set");
    let state = rig
        .state_where(&id, |state| {
            state["attributes"]["color_mode"] == "color_temp"
        })
        .await;
    assert_eq!(state["attributes"]["color_temp_kelvin"], 3000);
    assert_eq!(state["attributes"]["brightness"], 20);

    rig.service("light", "turn_on", &id, json!({})).await;
    let command = next(&commands).await;
    assert!(command.on);
    assert_eq!(command.brightness, None);
    rig.service(
        "light",
        "turn_on",
        &id,
        json!({"brightness": 200, "rgb_color": [10, 20, 30], "transition": 1.5}),
    )
    .await;
    let command = next(&commands).await;
    eprintln!("turn_on with brightness, rgb and transition: {command:?}");
    assert_eq!(command.brightness, Some(200));
    assert_eq!(command.color, Some(LightColor::Rgb(10, 20, 30)));
    assert_eq!(command.transition, Some(1.5));
    rig.service("light", "turn_on", &id, json!({"color_temp_kelvin": 4000}))
        .await;
    assert_eq!(
        next(&commands).await.color,
        Some(LightColor::ColorTemp(4000))
    );
    rig.service(
        "light",
        "turn_on",
        &id,
        json!({"effect": "rainbow", "flash": "short"}),
    )
    .await;
    let command = next(&commands).await;
    assert_eq!(command.effect.as_deref(), Some("rainbow"));
    assert_eq!(command.flash, Some(2));
    // An HS color is turned into one of the light's modes by Home Assistant.
    rig.service("light", "turn_on", &id, json!({"hs_color": [240, 100]}))
        .await;
    let command = next(&commands).await;
    eprintln!("hs_color to an rgb light: {command:?}");
    assert_eq!(command.color, Some(LightColor::Rgb(0, 0, 255)));
    rig.service("light", "turn_off", &id, json!({})).await;
    assert!(!next(&commands).await.on);
    no_command(&commands).await;

    // The program applies a command.
    let after = light.current().unwrap().with_command(&{
        let mut command = crabode_mqtt::entities::LightCommand::default();
        command.on = true;
        command.brightness = Some(99);
        command
    });
    light.set(&after).await.expect("set");
    let state = rig
        .state_where(&id, |state| state["attributes"]["brightness"] == 99)
        .await;
    assert_eq!(state["attributes"]["color_temp_kelvin"], 3000);

    drop(commands);
    light.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

// ---------------------------------------------------------------------------------------
// Cover and valve

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn cover() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let cover = entities
        .cover(rig.oid("blind"))
        .name("Blind")
        .device(rig.device())
        .device_class("blind")
        .position(true)
        .tilt(true)
        .declare()
        .await
        .expect("declared");
    let entry = rig.find(cover.unique_id()).await;
    let id = rig.id("cover", "blind");
    assert_eq!(entry["entity_id"], id);
    let commands = cover.commands();

    cover.set_state(CoverState::Closed).await.expect("set");
    cover.set_position(0).await.expect("set");
    cover.set_tilt(30).await.expect("set");
    let state = rig.expect_state(&id, "closed").await;
    assert_eq!(state["attributes"]["device_class"], "blind");
    assert_ne!(state["attributes"]["assumed_state"], true);
    let state = rig
        .state_where(&id, |state| {
            state["attributes"]["current_tilt_position"] == 30
        })
        .await;
    assert_eq!(state["attributes"]["current_position"], 0);
    assert_eq!(
        features::<CoverFeatures>(&state),
        CoverFeatures::OPEN
            | CoverFeatures::CLOSE
            | CoverFeatures::STOP
            | CoverFeatures::SET_POSITION
            | CoverFeatures::OPEN_TILT
            | CoverFeatures::CLOSE_TILT
            | CoverFeatures::STOP_TILT
            | CoverFeatures::SET_TILT_POSITION
    );
    cover.set_state(CoverState::Opening).await.expect("set");
    rig.expect_state(&id, "opening").await;
    cover.set_position(55).await.expect("set");
    cover.set_state(CoverState::Stopped).await.expect("set");
    let state = rig.expect_state(&id, "open").await;
    assert_eq!(state["attributes"]["current_position"], 55);

    for (service, data, expected) in [
        ("open_cover", json!({}), CoverCommand::Open),
        ("close_cover", json!({}), CoverCommand::Close),
        ("stop_cover", json!({}), CoverCommand::Stop),
        (
            "set_cover_position",
            json!({"position": 42}),
            CoverCommand::SetPosition(42),
        ),
        (
            "set_cover_tilt_position",
            json!({"tilt_position": 70}),
            CoverCommand::SetTilt(70),
        ),
        ("open_cover_tilt", json!({}), CoverCommand::SetTilt(100)),
        ("close_cover_tilt", json!({}), CoverCommand::SetTilt(0)),
        ("stop_cover_tilt", json!({}), CoverCommand::StopTilt),
    ] {
        rig.service("cover", service, &id, data).await;
        assert_eq!(next(&commands).await, expected, "{service}");
    }
    no_command(&commands).await;

    drop(commands);
    cover.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn valve() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let tap = entities
        .valve(rig.oid("tap"))
        .device(rig.device())
        .device_class("water")
        .declare()
        .await
        .expect("declared");
    let main = entities
        .valve(rig.oid("main"))
        .device(rig.device())
        .reports_position(true)
        .stop(true)
        .declare()
        .await
        .expect("declared");
    rig.find(tap.unique_id()).await;
    rig.find(main.unique_id()).await;
    let (tap_id, main_id) = (rig.id("valve", "tap"), rig.id("valve", "main"));

    tap.set_state(ValveState::Closed).await.expect("set");
    let state = rig.expect_state(&tap_id, "closed").await;
    assert_eq!(
        features::<ValveFeatures>(&state),
        ValveFeatures::OPEN | ValveFeatures::CLOSE
    );
    assert_eq!(state["attributes"]["device_class"], "water");
    tap.set_state(ValveState::Opening).await.expect("set");
    rig.expect_state(&tap_id, "opening").await;
    let commands = tap.commands();
    rig.service("valve", "open_valve", &tap_id, json!({})).await;
    assert_eq!(next(&commands).await, ValveCommand::Open);
    rig.service("valve", "close_valve", &tap_id, json!({}))
        .await;
    assert_eq!(next(&commands).await, ValveCommand::Close);
    no_command(&commands).await;
    drop(commands);

    main.set_position(30, Some(ValveState::Opening))
        .await
        .expect("set");
    let state = rig.expect_state(&main_id, "opening").await;
    assert_eq!(
        features::<ValveFeatures>(&state),
        ValveFeatures::OPEN
            | ValveFeatures::CLOSE
            | ValveFeatures::SET_POSITION
            | ValveFeatures::STOP
    );
    assert_eq!(state["attributes"]["current_position"], 30);
    main.set_position(100, None).await.expect("set");
    let state = rig.expect_state(&main_id, "open").await;
    assert_eq!(state["attributes"]["current_position"], 100);
    main.set_position(0, None).await.expect("set");
    rig.expect_state(&main_id, "closed").await;
    let commands = main.commands();
    for (service, data, expected) in [
        ("open_valve", json!({}), ValveCommand::SetPosition(100)),
        ("close_valve", json!({}), ValveCommand::SetPosition(0)),
        ("stop_valve", json!({}), ValveCommand::Stop),
        (
            "set_valve_position",
            json!({"position": 65}),
            ValveCommand::SetPosition(65),
        ),
    ] {
        rig.service("valve", service, &main_id, data).await;
        assert_eq!(next(&commands).await, expected, "{service}");
    }
    drop(commands);

    tap.remove().await.expect("remove");
    main.remove().await.expect("remove");
    rig.gone(&tap_id).await;
    rig.gone(&main_id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

// ---------------------------------------------------------------------------------------
// Fan

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn fan() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let fan = entities
        .fan(rig.oid("ceiling"))
        .device(rig.device())
        .percentage(true)
        .preset_modes(["breeze", "sleep"])
        .oscillation(true)
        .direction(true)
        .declare()
        .await
        .expect("declared");
    rig.find(fan.unique_id()).await;
    let id = rig.id("fan", "ceiling");
    let commands = fan.commands();

    fan.set_on(true).await.expect("set");
    fan.set_percentage(Some(40)).await.expect("set");
    fan.set_preset(Some("breeze")).await.expect("set");
    fan.set_oscillating(true).await.expect("set");
    fan.set_direction(FanDirection::Reverse).await.expect("set");
    let state = rig
        .state_where(&id, |state| {
            state["state"] == "on" && state["attributes"]["direction"] == "reverse"
        })
        .await;
    let attributes = &state["attributes"];
    assert_eq!(attributes["percentage"], 40);
    assert_eq!(features::<FanFeatures>(&state), FanFeatures::all_known());
    assert_eq!(attributes["preset_mode"], "breeze");
    assert_eq!(attributes["oscillating"], true);
    assert_eq!(strings(&attributes["preset_modes"]), ["breeze", "sleep"]);
    fan.set_preset(None).await.expect("set");
    fan.set_percentage(None).await.expect("set");
    rig.state_where(&id, |state| {
        state["attributes"]["preset_mode"].is_null() && state["attributes"]["percentage"].is_null()
    })
    .await;

    for (service, data, expected) in [
        ("turn_off", json!({}), vec![FanCommand::TurnOff]),
        (
            "set_percentage",
            json!({"percentage": 70}),
            vec![FanCommand::SetPercentage(70)],
        ),
        (
            "set_preset_mode",
            json!({"preset_mode": "sleep"}),
            vec![FanCommand::SetPreset("sleep".into())],
        ),
        (
            "oscillate",
            json!({"oscillating": false}),
            vec![FanCommand::Oscillate(false)],
        ),
        (
            "set_direction",
            json!({"direction": "forward"}),
            vec![FanCommand::SetDirection(FanDirection::Forward)],
        ),
        (
            "turn_on",
            json!({"percentage": 20}),
            vec![FanCommand::TurnOn, FanCommand::SetPercentage(20)],
        ),
    ] {
        rig.service("fan", service, &id, data).await;
        for expected in expected {
            assert_eq!(next(&commands).await, expected, "{service}");
        }
    }
    rig.service("fan", "set_percentage", &id, json!({"percentage": 0}))
        .await;
    assert_eq!(next(&commands).await, FanCommand::SetPercentage(0));
    no_command(&commands).await;

    drop(commands);
    fan.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

// ---------------------------------------------------------------------------------------
// Lock

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn lock() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let door = entities
        .lock(rig.oid("door"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    let gate = entities
        .lock(rig.oid("gate"))
        .device(rig.device())
        .open(true)
        .code_format(r"^\d{4}$")
        .declare()
        .await
        .expect("declared");
    rig.find(door.unique_id()).await;
    rig.find(gate.unique_id()).await;
    let (door_id, gate_id) = (rig.id("lock", "door"), rig.id("lock", "gate"));

    for (state, shown) in [
        (LockState::Locked, "locked"),
        (LockState::Unlocking, "unlocking"),
        (LockState::Jammed, "jammed"),
        (LockState::Open, "open"),
    ] {
        door.set(state).await.expect("set");
        rig.expect_state(&door_id, shown).await;
    }
    let commands = door.commands();
    rig.service("lock", "lock", &door_id, json!({})).await;
    assert_eq!(next(&commands).await.action, LockAction::Lock);
    rig.service("lock", "unlock", &door_id, json!({})).await;
    assert_eq!(next(&commands).await.action, LockAction::Unlock);
    drop(commands);

    gate.set(LockState::Locked).await.expect("set");
    let state = rig.expect_state(&gate_id, "locked").await;
    assert_eq!(features::<LockFeatures>(&state), LockFeatures::OPEN);
    let door_state = rig.state(&door_id).await.expect("a state");
    assert!(features::<LockFeatures>(&door_state).is_empty());
    assert_eq!(state["attributes"]["code_format"], r"^\d{4}$");
    let commands = gate.commands();
    rig.service("lock", "unlock", &gate_id, json!({"code": "1234"}))
        .await;
    let command = next(&commands).await;
    assert_eq!(command.action, LockAction::Unlock);
    assert_eq!(command.code.as_deref(), Some("1234"));
    rig.service("lock", "open", &gate_id, json!({"code": "4321"}))
        .await;
    let command = next(&commands).await;
    assert_eq!(command.action, LockAction::Open);
    assert_eq!(command.code.as_deref(), Some("4321"));
    // A code that does not match the format is refused by Home Assistant.
    let refused = rig
        .ha
        .call(
            "call_service",
            json!({"domain": "lock", "service": "lock",
                   "service_data": {"code": "12"}, "target": {"entity_id": gate_id}}),
        )
        .await;
    assert!(refused.is_err(), "{refused:?}");
    no_command(&commands).await;
    drop(commands);

    door.remove().await.expect("remove");
    gate.remove().await.expect("remove");
    rig.gone(&door_id).await;
    rig.gone(&gate_id).await;
    let complaints = rig.complaints().await;
    assert!(
        complaints
            .iter()
            .all(|complaint| complaint.contains("doesn't match pattern")),
        "{complaints:?}"
    );
    rig.finish(&entities).await;
}

// ---------------------------------------------------------------------------------------
// Event and device trigger

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn event() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let bell = entities
        .event(rig.oid("bell"), ["ring", "double_press"])
        .device(rig.device())
        .device_class("doorbell")
        .declare()
        .await
        .expect("declared");
    rig.find(bell.unique_id()).await;
    let id = rig.id("event", "bell");
    let state = rig.expect_state(&id, "unknown").await;
    assert_eq!(
        strings(&state["attributes"]["event_types"]),
        ["ring", "double_press"]
    );
    assert_eq!(state["attributes"]["device_class"], "doorbell");

    bell.trigger("ring").await.expect("trigger");
    let first = rig
        .state_where(&id, |state| state["attributes"]["event_type"] == "ring")
        .await;
    let mut attributes = serde_json::Map::new();
    attributes.insert("count".into(), json!(2));
    bell.trigger_with("double_press", attributes)
        .await
        .expect("trigger");
    let second = rig
        .state_where(&id, |state| {
            state["attributes"]["event_type"] == "double_press"
        })
        .await;
    assert_eq!(second["attributes"]["count"], 2);
    // The same event again is a new event: the state is the time it happened.
    sleep(Duration::from_millis(20)).await;
    bell.trigger("double_press").await.expect("trigger");
    let third = rig
        .state_where(&id, |state| state["state"] != second["state"])
        .await;
    assert_ne!(first["state"], third["state"]);

    bell.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn device_trigger() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let short = entities
        .device_trigger(rig.oid("short"), "button_short_press", "button_1")
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    let remote = entities
        .device(
            rig.oid("remote"),
            Device::new(format!("{}-device-remote", rig.run)),
        )
        .expect("a device");
    let long = remote
        .device_trigger("long", "button_long_press", "button_2")
        .declare()
        .await
        .expect("declared");

    let device_id = |identifier: String| {
        let rig = &rig;
        async move {
            wait(&format!("the device {identifier}"), || async {
                let devices = rig.ws("config/device_registry/list", Value::Null).await;
                devices.as_array()?.iter().find_map(|device| {
                    (device["identifiers"] == json!([["mqtt", identifier]]))
                        .then(|| device["id"].as_str().unwrap().to_owned())
                })
            })
            .await
        }
    };
    let own = device_id(format!("{}-device", rig.run)).await;
    let other = device_id(format!("{}-device-remote", rig.run)).await;
    for (device, kind, subtype) in [
        (&own, "button_short_press", "button_1"),
        (&other, "button_long_press", "button_2"),
    ] {
        let triggers = wait("the device triggers", || async {
            let list = rig
                .ws(
                    "device_automation/trigger/list",
                    json!({"device_id": device}),
                )
                .await;
            (!list.as_array()?.is_empty()).then_some(list)
        })
        .await;
        assert_eq!(triggers.as_array().unwrap().len(), 1, "{triggers}");
        assert_eq!(triggers[0]["domain"], "mqtt");
        assert_eq!(triggers[0]["type"], kind);
        assert_eq!(triggers[0]["subtype"], subtype);
    }

    let mut fired = rig
        .ha
        .subscribe(
            "subscribe_trigger",
            json!({"trigger": {"platform": "device", "domain": "mqtt", "device_id": own,
                               "type": "button_short_press", "subtype": "button_1"}}),
        )
        .await
        .expect("subscribed");
    let mut fired_long = rig
        .ha
        .subscribe(
            "subscribe_trigger",
            json!({"trigger": {"platform": "device", "domain": "mqtt", "device_id": other,
                               "type": "button_long_press", "subtype": "button_2"}}),
        )
        .await
        .expect("subscribed");
    let event = fire_until_heard(|| short.fire(), &mut fired).await;
    assert_eq!(
        event["variables"]["trigger"]["payload"],
        "button_short_press_button_1"
    );
    let event = fire_until_heard(|| long.fire(), &mut fired_long).await;
    assert_eq!(
        event["variables"]["trigger"]["payload"],
        "button_long_press_button_2"
    );
    drop((fired, fired_long));

    short.remove().await.expect("remove");
    remote.remove().await.expect("remove");
    // A device that only had triggers is removed with its last one.
    for device in [&own, &other] {
        wait("the device to be gone", || async {
            let devices = rig.ws("config/device_registry/list", Value::Null).await;
            devices
                .as_array()?
                .iter()
                .all(|known| known["id"] != *device)
                .then_some(())
        })
        .await;
    }
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

// ---------------------------------------------------------------------------------------
// Siren and alarm control panel

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn siren() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let siren = entities
        .siren(rig.oid("alarm"))
        .device(rig.device())
        .tones(["fire", "bell"])
        .declare()
        .await
        .expect("declared");
    rig.find(siren.unique_id()).await;
    let id = rig.id("siren", "alarm");
    let commands = siren.commands();

    siren.set(&SirenState::off()).await.expect("set");
    let state = rig.expect_state(&id, "off").await;
    assert_eq!(
        strings(&state["attributes"]["available_tones"]),
        ["fire", "bell"]
    );
    assert_eq!(
        features::<SirenFeatures>(&state),
        SirenFeatures::all_known()
    );
    assert_ne!(state["attributes"]["assumed_state"], true);
    siren
        .set(&SirenState::on().tone("bell").duration(30).volume(0.5))
        .await
        .expect("set");
    let state = rig.expect_state(&id, "on").await;
    assert_eq!(state["attributes"]["tone"], "bell");
    assert_eq!(state["attributes"]["duration"], 30);
    assert_eq!(state["attributes"]["volume_level"], 0.5);

    rig.service(
        "siren",
        "turn_on",
        &id,
        json!({"tone": "fire", "duration": 5, "volume_level": 0.25}),
    )
    .await;
    let command = next(&commands).await;
    assert!(command.on);
    assert_eq!(command.tone.as_deref(), Some("fire"));
    assert_eq!(command.duration, Some(5));
    assert_eq!(command.volume, Some(0.25));
    rig.service("siren", "turn_on", &id, json!({})).await;
    let command = next(&commands).await;
    assert!(command.on && command.tone.is_none());
    rig.service("siren", "turn_off", &id, json!({})).await;
    assert!(!next(&commands).await.on);
    no_command(&commands).await;

    drop(commands);
    siren.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn alarm_control_panel() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let house = entities
        .alarm_control_panel(rig.oid("house"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    let panel = entities
        .alarm_control_panel(rig.oid("panel"))
        .device(rig.device())
        .actions([AlarmAction::ArmAway, AlarmAction::ArmHome])
        .code(AlarmCode::Number)
        .code_required(true, true, false)
        .declare()
        .await
        .expect("declared");
    rig.find(house.unique_id()).await;
    rig.find(panel.unique_id()).await;
    let (house_id, panel_id) = (
        rig.id("alarm_control_panel", "house"),
        rig.id("alarm_control_panel", "panel"),
    );

    for state in [
        AlarmState::Disarmed,
        AlarmState::Arming,
        AlarmState::ArmedCustomBypass,
        AlarmState::Triggered,
    ] {
        house.set(state).await.expect("set");
        rig.expect_state(&house_id, state.as_str()).await;
    }
    let state = rig.state(&house_id).await.unwrap();
    assert_eq!(
        features::<AlarmControlPanelFeatures>(&state),
        AlarmControlPanelFeatures::all_known()
    );
    assert!(state["attributes"]["code_format"].is_null());
    let read: AlarmControlPanelState = typed(&state);
    assert!(read.is_triggered() && !read.is_armed());
    assert_eq!(read.code_format(), None);
    assert_eq!(
        read.supported_features(),
        AlarmControlPanelFeatures::all_known()
    );
    let commands = house.commands();
    for (service, action) in [
        ("alarm_arm_home", AlarmAction::ArmHome),
        ("alarm_arm_away", AlarmAction::ArmAway),
        ("alarm_arm_night", AlarmAction::ArmNight),
        ("alarm_arm_vacation", AlarmAction::ArmVacation),
        ("alarm_arm_custom_bypass", AlarmAction::ArmCustomBypass),
        ("alarm_trigger", AlarmAction::Trigger),
        ("alarm_disarm", AlarmAction::Disarm),
    ] {
        rig.service("alarm_control_panel", service, &house_id, json!({}))
            .await;
        let command = next(&commands).await;
        assert_eq!(command.action, action, "{service}");
        assert_eq!(command.code, None);
    }
    drop(commands);

    panel.set(AlarmState::Disarmed).await.expect("set");
    let state = rig.expect_state(&panel_id, "disarmed").await;
    assert_eq!(state["attributes"]["code_format"], "number");
    assert_eq!(
        features::<AlarmControlPanelFeatures>(&state),
        AlarmControlPanelFeatures::ARM_HOME | AlarmControlPanelFeatures::ARM_AWAY
    );
    let commands = panel.commands();
    rig.service(
        "alarm_control_panel",
        "alarm_arm_away",
        &panel_id,
        json!({"code": "1234"}),
    )
    .await;
    let command = next(&commands).await;
    assert_eq!(command.action, AlarmAction::ArmAway);
    assert_eq!(command.code.as_deref(), Some("1234"));
    rig.service(
        "alarm_control_panel",
        "alarm_disarm",
        &panel_id,
        json!({"code": "9876"}),
    )
    .await;
    let command = next(&commands).await;
    assert_eq!(command.action, AlarmAction::Disarm);
    assert_eq!(command.code.as_deref(), Some("9876"));
    // Arming without the required code is refused.
    let refused = rig
        .ha
        .call(
            "call_service",
            json!({"domain": "alarm_control_panel", "service": "alarm_arm_home",
                   "service_data": {}, "target": {"entity_id": panel_id}}),
        )
        .await;
    assert!(refused.is_err(), "{refused:?}");
    no_command(&commands).await;
    drop(commands);

    house.remove().await.expect("remove");
    panel.remove().await.expect("remove");
    rig.gone(&house_id).await;
    rig.gone(&panel_id).await;
    let complaints = rig.complaints().await;
    assert!(
        complaints
            .iter()
            .all(|complaint| complaint.contains("code")),
        "{complaints:?}"
    );
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn humidifier() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let dryer = entities
        .humidifier(rig.oid("dryer"))
        .device(rig.device())
        .device_class(HumidifierClass::Dehumidifier)
        .modes(["normal", "boost"])
        .current_humidity(true)
        .action(true)
        .min_humidity(30)
        .max_humidity(80)
        .declare()
        .await
        .expect("declared");
    rig.find(dryer.unique_id()).await;
    let id = rig.id("humidifier", "dryer");
    let commands = dryer.commands();

    dryer.set_on(true).await.expect("set");
    dryer.set_target_humidity(Some(55)).await.expect("set");
    dryer.set_current_humidity(Some(61.4)).await.expect("set");
    dryer.set_mode(Some("boost")).await.expect("set");
    dryer
        .set_action(HumidifierAction::Drying)
        .await
        .expect("set");
    let state = rig
        .state_where(&id, |state| {
            state["state"] == "on" && state["attributes"]["action"] == "drying"
        })
        .await;
    let attributes = &state["attributes"];
    assert_eq!(attributes["device_class"], "dehumidifier");
    assert_eq!(
        features::<HumidifierFeatures>(&state),
        HumidifierFeatures::MODES
    );
    assert_eq!(attributes["humidity"], 55);
    assert_eq!(attributes["current_humidity"], 61);
    assert_eq!(attributes["mode"], "boost");
    assert_eq!(strings(&attributes["available_modes"]), ["normal", "boost"]);
    assert_eq!(attributes["min_humidity"], 30.0);
    assert_eq!(attributes["max_humidity"], 80.0);
    let read: HumidifierState = typed(&state);
    assert!(read.is_on() && read.is_drying() && read.is_dehumidifier());
    assert_eq!(read.target_humidity(), Some(55.0));
    assert_eq!(read.current_humidity(), Some(61.0));
    assert_eq!(read.mode(), Some("boost"));
    assert_eq!(read.available_modes(), ["normal", "boost"]);
    assert_eq!(
        (read.min_humidity(), read.max_humidity()),
        (Some(30.0), Some(80.0))
    );
    assert_eq!(read.supported_features(), HumidifierFeatures::MODES);
    dryer.set_mode(None).await.expect("set");
    dryer.set_target_humidity(None).await.expect("set");
    rig.state_where(&id, |state| {
        state["attributes"]["mode"].is_null() && state["attributes"]["humidity"].is_null()
    })
    .await;

    rig.service("humidifier", "set_humidity", &id, json!({"humidity": 45}))
        .await;
    assert_eq!(next(&commands).await, HumidifierCommand::SetHumidity(45));
    rig.service("humidifier", "set_mode", &id, json!({"mode": "normal"}))
        .await;
    assert_eq!(
        next(&commands).await,
        HumidifierCommand::SetMode("normal".into())
    );
    rig.service("humidifier", "turn_off", &id, json!({})).await;
    assert_eq!(next(&commands).await, HumidifierCommand::TurnOff);
    rig.service("humidifier", "turn_on", &id, json!({})).await;
    assert_eq!(next(&commands).await, HumidifierCommand::TurnOn);
    no_command(&commands).await;

    drop(commands);
    dryer.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn water_heater() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let boiler = entities
        .water_heater(rig.oid("boiler"))
        .device(rig.device())
        .modes([
            WaterHeaterMode::Eco,
            WaterHeaterMode::Performance,
            WaterHeaterMode::Off,
        ])
        .power(true)
        .min_temp(40.0)
        .max_temp(70.0)
        .precision(0.5)
        .temperature_unit("C")
        .declare()
        .await
        .expect("declared");
    rig.find(boiler.unique_id()).await;
    let id = rig.id("water_heater", "boiler");
    let commands = boiler.commands();

    boiler.set_current_temperature(51.5).await.expect("set");
    boiler.set_target_temperature(55.0).await.expect("set");
    boiler.set_mode(WaterHeaterMode::Eco).await.expect("set");
    let state = rig
        .state_where(&id, |state| {
            state["state"] == "eco" && state["attributes"]["temperature"] == 55.0
        })
        .await;
    let attributes = &state["attributes"];
    assert_eq!(attributes["current_temperature"], 51.5);
    assert_eq!(
        strings(&attributes["operation_list"]),
        ["eco", "performance", "off"]
    );
    assert_eq!(attributes["min_temp"], 40.0);
    assert_eq!(attributes["max_temp"], 70.0);
    let read: WaterHeaterState = typed(&state);
    assert_eq!(read.mode(), &state::WaterHeaterMode::Eco);
    assert!(read.is_on());
    assert_eq!(read.current_temperature(), Some(51.5));
    assert_eq!(read.target_temperature(), Some(55.0));
    assert_eq!(
        read.modes(),
        [
            state::WaterHeaterMode::Eco,
            state::WaterHeaterMode::Performance,
            state::WaterHeaterMode::Off
        ]
    );
    assert_eq!(read.min_temperature(), Some(40.0));
    assert_eq!(read.max_temperature(), Some(70.0));
    assert_eq!(
        features::<WaterHeaterFeatures>(&state),
        WaterHeaterFeatures::TARGET_TEMPERATURE
            | WaterHeaterFeatures::OPERATION_MODE
            | WaterHeaterFeatures::ON_OFF
    );

    rig.service(
        "water_heater",
        "set_temperature",
        &id,
        json!({"temperature": 60, "operation_mode": "performance"}),
    )
    .await;
    assert_eq!(
        next(&commands).await,
        WaterHeaterCommand::SetMode(WaterHeaterMode::Performance)
    );
    assert_eq!(
        next(&commands).await,
        WaterHeaterCommand::SetTemperature(60.0)
    );
    rig.service(
        "water_heater",
        "set_operation_mode",
        &id,
        json!({"operation_mode": "off"}),
    )
    .await;
    assert_eq!(
        next(&commands).await,
        WaterHeaterCommand::SetMode(WaterHeaterMode::Off)
    );
    rig.service("water_heater", "turn_off", &id, json!({}))
        .await;
    assert_eq!(next(&commands).await, WaterHeaterCommand::TurnOff);
    rig.service("water_heater", "turn_on", &id, json!({})).await;
    assert_eq!(next(&commands).await, WaterHeaterCommand::TurnOn);
    no_command(&commands).await;

    drop(commands);
    boiler.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn scene() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let evening = entities
        .scene(rig.oid("evening"))
        .device(rig.device())
        .payload_on("GO")
        .declare()
        .await
        .expect("declared");
    rig.find(evening.unique_id()).await;
    let id = rig.id("scene", "evening");
    let commands = evening.commands();
    rig.state_where(&id, |state| state["state"] != "unavailable")
        .await;
    rig.service("scene", "turn_on", &id, json!({})).await;
    next(&commands).await;
    rig.service("scene", "turn_on", &id, json!({})).await;
    next(&commands).await;
    no_command(&commands).await;
    let state = rig.state(&id).await.expect("a state");
    assert_ne!(state["state"], "unknown");

    drop(commands);
    evening.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn update() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let firmware = entities
        .update(rig.oid("firmware"))
        .device(rig.device())
        .firmware(true)
        .install(true)
        .declare()
        .await
        .expect("declared");
    rig.find(firmware.unique_id()).await;
    let id = rig.id("update", "firmware");
    let commands = firmware.commands();

    firmware
        .set(&UpdateState::current("1.0.0").title("Firmware"))
        .await
        .expect("set");
    let state = rig.expect_state(&id, "off").await;
    assert_eq!(state["attributes"]["installed_version"], "1.0.0");
    assert_eq!(state["attributes"]["title"], "Firmware");
    assert_eq!(state["attributes"]["device_class"], "firmware");
    assert_eq!(
        features::<UpdateFeatures>(&state),
        UpdateFeatures::INSTALL | UpdateFeatures::PROGRESS
    );
    firmware
        .set(
            &UpdateState::available("1.0.0", "1.1.0")
                .release_summary("Fixes")
                .release_url("https://example.org/notes"),
        )
        .await
        .expect("set");
    let state = rig.expect_state(&id, "on").await;
    let attributes = &state["attributes"];
    assert_eq!(attributes["latest_version"], "1.1.0");
    assert_eq!(attributes["release_summary"], "Fixes");
    assert_eq!(attributes["release_url"], "https://example.org/notes");
    assert_eq!(attributes["title"], "Firmware");
    assert_eq!(attributes["in_progress"], false);

    rig.service("update", "install", &id, json!({})).await;
    next(&commands).await;
    firmware
        .set(&UpdateState::available("1.0.0", "1.1.0").installing(Some(40.0)))
        .await
        .expect("set");
    let state = rig
        .state_where(&id, |state| state["attributes"]["in_progress"] == true)
        .await;
    assert_eq!(state["attributes"]["update_percentage"], 40.0);
    firmware
        .set(&UpdateState::current("1.1.0"))
        .await
        .expect("set");
    let state = rig
        .state_where(&id, |state| {
            state["state"] == "off" && state["attributes"]["in_progress"] == false
        })
        .await;
    assert!(state["attributes"]["update_percentage"].is_null());
    no_command(&commands).await;

    drop(commands);
    firmware.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn notify() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let speaker = entities
        .notify(rig.oid("speaker"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    rig.find(speaker.unique_id()).await;
    let id = rig.id("notify", "speaker");
    rig.state_where(&id, |state| state["state"] != "unavailable")
        .await;
    let messages = speaker.commands();
    rig.service(
        "notify",
        "send_message",
        &id,
        json!({"message": "The post is here", "title": "Porch"}),
    )
    .await;
    assert_eq!(next(&messages).await, "The post is here");
    no_command(&messages).await;
    let state = rig.state(&id).await.expect("a state");
    assert_ne!(state["state"], "unknown");

    drop(messages);
    speaker.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn tag_scanner() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let reader = entities
        .tag_scanner(rig.oid("reader"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    let device_name = format!("Rig {}", rig.run);
    let device_id = wait("the scanner's device", || async {
        let devices = rig.ws("config/device_registry/list", Value::Null).await;
        devices
            .as_array()
            .expect("a list")
            .iter()
            .find(|device| device["name"] == device_name.as_str())
            .map(|device| device["id"].clone())
    })
    .await;
    let mut scanned = rig
        .ha
        .subscribe("subscribe_events", json!({"event_type": "tag_scanned"}))
        .await
        .expect("subscribed");
    let tag = format!("{}-tag", rig.run);
    let event = fire_until_heard(|| reader.scanned(&tag), &mut scanned).await;
    assert_eq!(event["data"]["tag_id"], tag.as_str());
    assert_eq!(event["data"]["device_id"], device_id);
    let tags = rig.ws("tag/list", Value::Null).await;
    assert!(
        tags.as_array()
            .expect("a list")
            .iter()
            .any(|known| known["id"] == tag.as_str()),
        "Home Assistant keeps the scanned tag: {tags}"
    );

    drop(scanned);
    rig.ws("tag/delete", json!({"tag_id": tag})).await;
    reader.remove().await.expect("remove");
    wait("the scanner's device to be deleted", || async {
        let devices = rig.ws("config/device_registry/list", Value::Null).await;
        (!devices.to_string().contains(&device_name)).then_some(())
    })
    .await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn date_time_and_datetime() {
    use jiff::Timestamp;
    use jiff::civil::{Date, Time};

    let Some(rig) = Rig::new().await else { return };
    if !rig.needs((2026, 5), "MQTT date, time and datetime") {
        return;
    }
    let entities = rig.owner().await;
    let holiday = entities
        .date(rig.oid("holiday"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    let alarm = entities
        .time(rig.oid("alarm"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    let visit = entities
        .datetime(rig.oid("visit"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    for unique_id in [holiday.unique_id(), alarm.unique_id(), visit.unique_id()] {
        rig.find(unique_id).await;
    }
    let ids = [
        rig.id("date", "holiday"),
        rig.id("time", "alarm"),
        rig.id("datetime", "visit"),
    ];

    holiday
        .set(Some(Date::constant(2026, 12, 24)))
        .await
        .expect("set");
    alarm
        .set(Some(Time::constant(7, 30, 0, 0)))
        .await
        .expect("set");
    let at: Timestamp = "2026-12-24T18:00:00Z".parse().unwrap();
    visit.set(Some(at)).await.expect("set");
    let state = rig.expect_state(&ids[0], "2026-12-24").await;
    assert_eq!(
        typed::<DateState>(&state).date(),
        Date::constant(2026, 12, 24)
    );
    let state = rig.expect_state(&ids[1], "07:30:00").await;
    assert_eq!(
        typed::<TimeState>(&state).time(),
        Time::constant(7, 30, 0, 0)
    );
    let state = rig.expect_state(&ids[2], "2026-12-24T18:00:00+00:00").await;
    assert_eq!(typed::<DatetimeState>(&state).timestamp(), at);
    holiday.set(None).await.expect("set");
    rig.expect_state(&ids[0], "unknown").await;

    let (dates, times, datetimes) = (holiday.commands(), alarm.commands(), visit.commands());
    rig.service("date", "set_value", &ids[0], json!({"date": "2027-01-01"}))
        .await;
    assert_eq!(next(&dates).await, Date::constant(2027, 1, 1));
    rig.service("time", "set_value", &ids[1], json!({"time": "06:45:30"}))
        .await;
    assert_eq!(next(&times).await, Time::constant(6, 45, 30, 0));
    rig.service(
        "datetime",
        "set_value",
        &ids[2],
        json!({"datetime": "2027-01-01T11:00:00+01:00"}),
    )
    .await;
    assert_eq!(
        next(&datetimes).await,
        "2027-01-01T10:00:00Z".parse::<Timestamp>().unwrap()
    );
    no_command(&dates).await;

    drop((dates, times, datetimes));
    for (handle, id) in [
        (holiday.remove().await, &ids[0]),
        (alarm.remove().await, &ids[1]),
        (visit.remove().await, &ids[2]),
    ] {
        handle.expect("remove");
        rig.gone(id).await;
    }
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

/// Sets up an integration through its config flow with `data` as the answer to its first form,
/// and returns the id of the config entry.
async fn config_flow(rig: &Rig, handler: &str, data: &Value) -> String {
    let form = http_post(
        rig,
        "/api/config/config_entries/flow",
        &json!({"handler": handler}),
    )
    .await;
    assert_eq!(form["type"], "form", "{form}");
    let flow = form["flow_id"].as_str().expect("a flow id");
    let done = http_post(
        rig,
        &format!("/api/config/config_entries/flow/{flow}"),
        data,
    )
    .await;
    assert_eq!(done["type"], "create_entry", "{done}");
    done["result"]["entry_id"]
        .as_str()
        .expect("an entry id")
        .to_owned()
}

/// The entity of `domain` that a config entry made.
async fn entity_of(rig: &Rig, entry: &str, domain: &str) -> String {
    wait(&format!("the {domain} entity of {entry}"), || async {
        rig.registry()
            .await
            .into_iter()
            .find(|entity| {
                entity["config_entry_id"] == entry
                    && entity["entity_id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with(&format!("{domain}.")))
            })
            .and_then(|entity| entity["entity_id"].as_str().map(str::to_owned))
    })
    .await
}

/// Calls a service for its answer, as `Caller::query` does, and returns the answer.
async fn answer(rig: &Rig, domain: &str, service: &str, entity: &str, data: Value) -> Value {
    let reply = rig
        .ws(
            "call_service",
            json!({"domain": domain, "service": service, "service_data": data,
                   "target": {"entity_id": entity}, "return_response": true}),
        )
        .await;
    reply["response"].clone()
}

/// A local calendar, a local to-do list and the throwaway's template weather: their states,
/// and the answers of `calendar.get_events`, `todo.get_items` and `weather.get_forecasts` as
/// the runtime reads them.
#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn calendar_todo_and_weather() {
    use crabode_runtime::answer::{
        CalendarEvent, DayOrTime, Forecast, ForecastKind, TodoItem, TodoStatus,
    };
    use crabode_runtime::entity::{Calendar, EntityId, Todo, Weather};
    use jiff::ToSpan;
    use jiff::civil::Date;
    use jiff::tz::TimeZone;

    let Some(rig) = Rig::new().await else { return };

    // A calendar's state looks a year ahead at most.
    let today = TimeZone::UTC.to_datetime(jiff::Timestamp::now()).date();
    let day = |days: i64| today.checked_add(days.days()).expect("a day");
    let (out_day, paper_day) = (day(2), day(4));

    let calendar_entry = config_flow(
        &rig,
        "local_calendar",
        &json!({"calendar_name": format!("Calendar {}", rig.run)}),
    )
    .await;
    let calendar = entity_of(&rig, &calendar_entry, "calendar").await;
    rig.service(
        "calendar",
        "create_event",
        &calendar,
        json!({"summary": "Paper", "start_date": paper_day.to_string(),
               "end_date": day(5).to_string(),
               "description": "Blue bin"}),
    )
    .await;
    rig.service(
        "calendar",
        "create_event",
        &calendar,
        json!({"summary": "Bins out", "location": "Kerb",
               "start_date_time": format!("{out_day}T19:00:00+00:00"),
               "end_date_time": format!("{out_day}T19:15:00+00:00")}),
    )
    .await;
    let state = rig
        .state_where(&calendar, |state| {
            state["attributes"]["message"] == "Bins out"
        })
        .await;
    let read = typed::<CalendarState>(&state);
    assert!(!read.is_event_active());
    assert_eq!(read.is_all_day(), Some(false));
    assert!(read.start_time().is_some() && read.end_time().is_some());
    assert_eq!(read.location(), Some("Kerb"));

    let handle = Calendar::from_id(EntityId::parse(&calendar).expect("an id")).expect("a calendar");
    let events = answer(
        &rig,
        "calendar",
        "get_events",
        &calendar,
        json!({"start_date_time": format!("{out_day}T00:00:00+00:00"),
               "end_date_time": format!("{}T00:00:00+00:00", day(7))}),
    )
    .await;
    let events = CalendarEvent::list_from(&events, handle).expect("readable events");
    let out = events
        .iter()
        .find(|event| event.summary() == "Bins out")
        .expect("Bins out");
    let paper = events
        .iter()
        .find(|event| event.summary() == "Paper")
        .expect("Paper");
    assert_eq!(events.len(), 2, "{events:?}");
    assert_eq!(
        out.start(),
        DayOrTime::Time(format!("{out_day}T19:00:00Z").parse().unwrap())
    );
    assert_eq!(
        out.end(),
        DayOrTime::Time(format!("{out_day}T19:15:00Z").parse().unwrap())
    );
    assert_eq!(out.location(), Some("Kerb"));
    assert!(paper.is_all_day());
    assert_eq!(paper.start(), DayOrTime::Day(paper_day));
    assert_eq!(paper.end(), DayOrTime::Day(day(5)));
    assert_eq!(paper.description(), Some("Blue bin"));

    let list_entry = config_flow(
        &rig,
        "local_todo",
        &json!({"todo_list_name": format!("List {}", rig.run)}),
    )
    .await;
    let list = entity_of(&rig, &list_entry, "todo").await;
    rig.service(
        "todo",
        "add_item",
        &list,
        json!({"item": "Milk", "due_date": "2030-01-02", "description": "Oat"}),
    )
    .await;
    rig.service("todo", "add_item", &list, json!({"item": "Bread"}))
        .await;
    rig.service(
        "todo",
        "update_item",
        &list,
        json!({"item": "Bread", "status": "completed"}),
    )
    .await;
    let state = rig.expect_state(&list, "1").await;
    assert_eq!(typed::<TodoState>(&state).incomplete(), 1);

    let handle = Todo::from_id(EntityId::parse(&list).expect("an id")).expect("a list");
    let items = answer(&rig, "todo", "get_items", &list, json!({})).await;
    let items = TodoItem::list_from(&items, handle).expect("readable items");
    let milk = items
        .iter()
        .find(|item| item.summary() == Some("Milk"))
        .expect("Milk");
    let bread = items
        .iter()
        .find(|item| item.summary() == Some("Bread"))
        .expect("Bread");
    assert_eq!(items.len(), 2, "{items:?}");
    assert_eq!(milk.status(), Some(TodoStatus::NeedsAction));
    assert_eq!(milk.due(), Some(DayOrTime::Day(Date::constant(2030, 1, 2))));
    assert_eq!(milk.description(), Some("Oat"));
    assert!(milk.uid().is_some());
    assert!(bread.is_completed());
    let open = answer(
        &rig,
        "todo",
        "get_items",
        &list,
        json!({"status": "needs_action"}),
    )
    .await;
    let open = TodoItem::list_from(&open, handle).expect("readable items");
    assert_eq!(
        open.iter().map(TodoItem::summary).collect::<Vec<_>>(),
        [Some("Milk")]
    );

    // The throwaway's template weather, with one daily forecast.
    let weather = "weather.test_weather";
    let handle = Weather::new("weather.test_weather");
    let forecasts = answer(
        &rig,
        "weather",
        "get_forecasts",
        weather,
        json!({"type": "daily"}),
    )
    .await;
    let forecasts = Forecast::list_from(&forecasts, handle).expect("readable forecasts");
    let [snow] = &forecasts[..] else {
        panic!("one forecast: {forecasts:?}")
    };
    assert_eq!(
        snow.at(),
        "2030-01-02T00:00:00Z".parse::<jiff::Timestamp>().unwrap()
    );
    assert_eq!(snow.condition(), Some("snowy"));
    assert_eq!(
        (snow.temperature(), snow.low_temperature()),
        (Some(1.5), Some(-2.0))
    );
    assert_eq!(snow.precipitation(), Some(3.2));
    assert_eq!(snow.precipitation_probability(), Some(70.0));
    let refused = rig
        .ha
        .call(
            "call_service",
            json!({"domain": "weather", "service": "get_forecasts",
                   "service_data": {"type": ForecastKind::Hourly.as_str()},
                   "target": {"entity_id": weather}, "return_response": true}),
        )
        .await
        .expect_err("no hourly forecast")
        .to_string();
    // Before 2026.11 the refusal was a plain error.
    let code = if rig.needs(
        (2026, 11),
        "the validation error of an unsupported forecast",
    ) {
        "service_validation_error"
    } else {
        "home_assistant_error"
    };
    assert!(
        refused.contains(code) && refused.contains("hourly"),
        "{refused}"
    );

    for (entry, entity) in [(&calendar_entry, &calendar), (&list_entry, &list)] {
        http(
            &rig,
            "DELETE",
            &format!("/api/config/config_entries/entry/{entry}"),
            None,
        )
        .await;
        rig.gone(entity).await;
    }
    assert_eq!(rig.complaints().await, [] as [String; 0]);
}

/// The zone of the throwaway Home Assistant (`scripts/throwaway.sh`).
const TEST_ZONE: &str = "zone.test_zone";

/// The helpers of the throwaway's `configuration.yaml`: their states and services as the runtime
/// reads them.
#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn helpers() {
    use jiff::civil::{Date, Time};

    let Some(rig) = Rig::new().await else { return };

    let counter = "counter.test_counter";
    rig.service("counter", "reset", counter, json!({})).await;
    let state = rig.expect_state(counter, "3").await;
    let read = typed::<CounterState>(&state);
    assert_eq!(read.value(), 3);
    assert_eq!((read.initial(), read.step()), (Some(3), Some(2)));
    assert_eq!((read.minimum(), read.maximum()), (Some(0), Some(10)));
    rig.service("counter", "set_value", counter, json!({"value": 10}))
        .await;
    let state = rig.expect_state(counter, "10").await;
    assert_eq!(typed::<CounterState>(&state).value(), 10);
    // No further than its maximum, and down by its step.
    rig.service("counter", "increment", counter, json!({}))
        .await;
    rig.service("counter", "decrement", counter, json!({}))
        .await;
    rig.expect_state(counter, "8").await;
    // A value off the step or outside the limits is refused, as the test kit's fake refuses it.
    // Before 2026.9 the service took no negative value, and refused one before the counter did.
    let negatives = rig.needs((2026, 9), "a counter's negative `set_value`");
    if !negatives {
        let refused = rig
            .ha
            .call(
                "call_service",
                json!({"domain": "counter", "service": "set_value",
                       "service_data": {"value": -2}, "target": {"entity_id": counter}}),
            )
            .await
            .expect_err("refused")
            .to_string();
        assert!(
            refused.contains("value must be at least 0") && refused.contains("invalid_format"),
            "{refused}"
        );
    }
    let below = negatives.then_some((-2, "exceeding the minimum value of 0"));
    for (value, why) in [
        (9, "is not a multiple of the step size 2"),
        (12, "exceeding the maximum value of 10"),
    ]
    .into_iter()
    .chain(below)
    {
        let refused = rig
            .ha
            .call(
                "call_service",
                json!({"domain": "counter", "service": "set_value",
                       "service_data": {"value": value}, "target": {"entity_id": counter}}),
            )
            .await
            .expect_err("refused");
        let refused = refused.to_string();
        assert!(
            refused.contains(&format!("Value {value} for {counter} {why}"))
                && refused.contains("unknown_error"),
            "{refused}"
        );
    }

    let both = "input_datetime.test_both";
    let only_time = "input_datetime.test_time";
    rig.service(
        "input_datetime",
        "set_datetime",
        both,
        json!({"datetime": "2026-12-24 18:30:00"}),
    )
    .await;
    let state = rig.expect_state(both, "2026-12-24 18:30:00").await;
    let read = typed::<InputDatetimeState>(&state);
    assert!(read.has_date() && read.has_time());
    assert_eq!(
        read.datetime(),
        Some(Date::constant(2026, 12, 24).at(18, 30, 0, 0))
    );
    // Its point in time is the local time in Home Assistant's time zone.
    let config = rig.ws("get_config", Value::Null).await;
    let zone = config["time_zone"].as_str().expect("a time zone");
    let local = Date::constant(2026, 12, 24).at(18, 30, 0, 0);
    let at = local.in_tz(zone).expect("a known time zone").timestamp();
    assert_eq!(read.timestamp(), Some(at));
    rig.service(
        "input_datetime",
        "set_datetime",
        only_time,
        json!({"time": "07:30:00"}),
    )
    .await;
    let state = rig.expect_state(only_time, "07:30:00").await;
    let read = typed::<InputDatetimeState>(&state);
    assert_eq!(read.time(), Some(Time::constant(7, 30, 0, 0)));
    assert_eq!((read.date(), read.timestamp()), (None, None));

    // On every day from midnight to midnight, with data.
    let schedule = rig.expect_state("schedule.test_schedule", "on").await;
    let read = typed::<ScheduleState>(&schedule);
    assert!(read.is_on());
    assert_eq!(read.attr::<String>("volume").as_deref(), Some("low"));

    let zone = rig.state(TEST_ZONE).await.expect("the test zone");
    let read = typed::<ZoneState>(&zone);
    assert_eq!(
        (read.latitude(), read.longitude(), read.radius()),
        (Some(1.0), Some(1.0), Some(1000.0))
    );
    assert_eq!(read.is_passive(), Some(false));
    assert!(read.is_unoccupied() && read.persons().is_empty());

    assert_eq!(rig.complaints().await, [] as [String; 0]);
}

/// GETs a path of Home Assistant over plain HTTP/1.1, with the token, and returns the body.
async fn http_get(rig: &Rig, path: &str) -> Vec<u8> {
    http(rig, "GET", path, None).await
}

/// POSTs JSON to a path of Home Assistant and returns the JSON answer.
async fn http_post(rig: &Rig, path: &str, body: &Value) -> Value {
    serde_json::from_slice(&http(rig, "POST", path, Some(body)).await).expect("a JSON answer")
}

/// A request to Home Assistant over plain HTTP/1.1, with the token; returns the body of a 200.
async fn http(rig: &Rig, method: &str, path: &str, body: Option<&Value>) -> Vec<u8> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let address = rig
        .env
        .url
        .trim_start_matches("http://")
        .trim_end_matches('/');
    let mut stream = tokio::net::TcpStream::connect(address)
        .await
        .expect("connect to Home Assistant");
    let body = body.map(Value::to_string).unwrap_or_default();
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        rig.env.token,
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
    assert!(head.starts_with("HTTP/1.1 200"), "{head}");
    assert!(
        !head
            .to_ascii_lowercase()
            .contains("transfer-encoding: chunked"),
        "{head}"
    );
    response[split + 4..].to_vec()
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn device_tracker() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let phone = entities
        .device_tracker(rig.oid("phone"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    let router = entities
        .device_tracker(rig.oid("laptop"))
        .device(rig.device())
        .source_type(SourceType::Router)
        .declare()
        .await
        .expect("declared");
    rig.find(phone.unique_id()).await;
    rig.find(router.unique_id()).await;
    let (phone_id, laptop_id) = (
        rig.id("device_tracker", "phone"),
        rig.id("device_tracker", "laptop"),
    );

    router
        .set_location(Some(TrackerLocation::Home))
        .await
        .expect("set");
    let state = rig.expect_state(&laptop_id, "home").await;
    assert_eq!(state["attributes"]["source_type"], "router");
    router
        .set_location(Some(TrackerLocation::NotHome))
        .await
        .expect("set");
    rig.expect_state(&laptop_id, "not_home").await;
    router
        .set_location(Some(TrackerLocation::Zone("Office".into())))
        .await
        .expect("set");
    rig.expect_state(&laptop_id, "Office").await;

    let config = rig.ws("get_config", Value::Null).await;
    let (home_lat, home_lon) = (
        config["latitude"].as_f64().expect("a latitude"),
        config["longitude"].as_f64().expect("a longitude"),
    );
    phone.set_location(None).await.expect("set");
    phone
        .set_position(home_lat, home_lon, 10.0)
        .await
        .expect("set");
    let state = rig.expect_state(&phone_id, "home").await;
    assert_eq!(state["attributes"]["source_type"], "gps");
    assert_eq!(state["attributes"]["gps_accuracy"], 10.0);
    let in_zones = rig.needs((2026, 5), "a tracker's `in_zones`");
    if in_zones {
        assert_eq!(typed::<PresenceState>(&state).in_zones(), ["zone.home"]);
    }
    // The throwaway's `zone.test_zone`, at 1, 1 with a radius of 1 km.
    phone.set_position(1.0, 1.0, 10.0).await.expect("set");
    let state = rig.expect_state(&phone_id, "Test zone").await;
    if in_zones {
        assert_eq!(typed::<PresenceState>(&state).in_zones(), [TEST_ZONE]);
    }
    if rig.needs((2026, 10), "a zone's `device_trackers`") {
        let zone = rig
            .state_where(TEST_ZONE, |zone| {
                zone["attributes"]["device_trackers"] == json!([phone_id])
            })
            .await;
        assert_eq!(typed::<ZoneState>(&zone).occupants(), 0);
    }
    phone
        .set_position(home_lat + 1.0, home_lon, 10.0)
        .await
        .expect("set");
    let state = rig.expect_state(&phone_id, "not_home").await;
    assert_eq!(state["attributes"]["latitude"], home_lat + 1.0);

    for (handle, id) in [
        (phone.remove().await, &phone_id),
        (router.remove().await, &laptop_id),
    ] {
        handle.expect("remove");
        rig.gone(id).await;
    }
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn lawn_mower() {
    let Some(rig) = Rig::new().await else { return };
    if !rig.needs((2026, 10), "the MQTT lawn mower's stop") {
        return;
    }
    let entities = rig.owner().await;
    let mower = entities
        .lawn_mower(rig.oid("mower"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    rig.find(mower.unique_id()).await;
    let id = rig.id("lawn_mower", "mower");
    let commands = mower.commands();
    mower
        .set_activity(Some(LawnMowerActivity::Docked))
        .await
        .expect("set");
    let state = rig.expect_state(&id, "docked").await;
    assert_eq!(
        features::<LawnMowerFeatures>(&state),
        LawnMowerFeatures::all_known()
    );
    assert_ne!(state["attributes"]["assumed_state"], true);
    let read: LawnMowerState = typed(&state);
    assert!(read.is_docked() && !read.is_mowing());
    assert_eq!(read.supported_features(), LawnMowerFeatures::all_known());
    mower
        .set_activity(Some(LawnMowerActivity::Returning))
        .await
        .expect("set");
    rig.expect_state(&id, "returning").await;

    for (service, expected) in [
        ("start_mowing", LawnMowerCommand::StartMowing),
        ("pause", LawnMowerCommand::Pause),
        ("dock", LawnMowerCommand::Dock),
    ] {
        rig.service("lawn_mower", service, &id, json!({})).await;
        assert_eq!(next(&commands).await, expected);
    }
    rig.service("lawn_mower", "stop", &id, json!({})).await;
    let command = next(&commands).await;
    assert_eq!(command, LawnMowerCommand::Stop);
    mower
        .set_activity(Some(command.activity()))
        .await
        .expect("set");
    rig.expect_state(&id, "idle").await;
    no_command(&commands).await;

    drop(commands);
    mower.remove().await.expect("remove");
    rig.gone(&id).await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn vacuum() {
    let Some(rig) = Rig::new().await else { return };
    if !rig.needs((2026, 5), "the MQTT vacuum's clean_area") {
        return;
    }
    let entities = rig.owner().await;
    let robot = entities
        .vacuum(rig.oid("robot"))
        .device(rig.device())
        .actions([
            VacuumAction::Start,
            VacuumAction::Pause,
            VacuumAction::ReturnToBase,
            VacuumAction::Locate,
        ])
        .fan_speeds(["quiet", "max"])
        .send_command(true)
        .segments(true)
        .declare()
        .await
        .expect("declared");
    rig.find(robot.unique_id()).await;
    let id = rig.id("vacuum", "robot");
    let commands = robot.commands();

    robot
        .set(&VacuumState::new(VacuumActivity::Docked).fan_speed("quiet"))
        .await
        .expect("set");
    let state = rig.expect_state(&id, "docked").await;
    assert_eq!(state["attributes"]["fan_speed"], "quiet");
    assert_eq!(
        strings(&state["attributes"]["fan_speed_list"]),
        ["quiet", "max"]
    );
    let base = VacuumFeatures::STATE
        | VacuumFeatures::START
        | VacuumFeatures::PAUSE
        | VacuumFeatures::RETURN_HOME
        | VacuumFeatures::LOCATE
        | VacuumFeatures::FAN_SPEED
        | VacuumFeatures::SEND_COMMAND;
    assert_eq!(features::<VacuumFeatures>(&state), base);

    robot
        .set(
            &VacuumState::new(VacuumActivity::Cleaning)
                .fan_speed("max")
                .segments([("1", "Kitchen"), ("2", "Hall")]),
        )
        .await
        .expect("set");
    let state = rig
        .state_where(&id, |state| {
            state["state"] == "cleaning" && state["attributes"]["fan_speed"] == "max"
        })
        .await;
    assert_eq!(
        features::<VacuumFeatures>(&state),
        base | VacuumFeatures::CLEAN_AREA
    );
    let segments = rig
        .ws("vacuum/get_segments", json!({"entity_id": id}))
        .await;
    assert_eq!(
        segments["segments"],
        json!([
            {"id": "1", "name": "Kitchen", "group": null},
            {"id": "2", "name": "Hall", "group": null},
        ])
    );

    for (service, data, expected) in [
        (
            "start",
            json!({}),
            VacuumCommand::Action(VacuumAction::Start),
        ),
        (
            "pause",
            json!({}),
            VacuumCommand::Action(VacuumAction::Pause),
        ),
        (
            "return_to_base",
            json!({}),
            VacuumCommand::Action(VacuumAction::ReturnToBase),
        ),
        (
            "locate",
            json!({}),
            VacuumCommand::Action(VacuumAction::Locate),
        ),
        (
            "set_fan_speed",
            json!({"fan_speed": "quiet"}),
            VacuumCommand::SetFanSpeed("quiet".into()),
        ),
    ] {
        rig.service("vacuum", service, &id, data).await;
        assert_eq!(next(&commands).await, expected);
    }
    rig.service(
        "vacuum",
        "send_command",
        &id,
        json!({"command": "mop", "params": {"level": 2}}),
    )
    .await;
    let VacuumCommand::SendCommand { command, params } = next(&commands).await else {
        panic!("a send_command");
    };
    assert_eq!(command, "mop");
    assert_eq!(params["level"], 2);
    rig.service(
        "vacuum",
        "send_command",
        &id,
        json!({"command": "beep", "params": ["a", "b"]}),
    )
    .await;
    assert_eq!(
        next(&commands).await,
        VacuumCommand::SendCommand {
            command: "beep".into(),
            params: serde_json::Map::new()
        }
    );

    let area = rig
        .ws(
            "config/area_registry/create",
            json!({"name": format!("{} area", rig.run)}),
        )
        .await;
    let area_id = area["area_id"].as_str().expect("an area id").to_owned();
    rig.ws(
        "config/entity_registry/update",
        json!({
            "entity_id": id,
            "options_domain": "vacuum",
            "options": {
                "area_mapping": {area_id.clone(): ["2", "1"]},
                "last_seen_segments": [
                    {"id": "1", "name": "Kitchen", "group": null},
                    {"id": "2", "name": "Hall", "group": null},
                ],
            },
        }),
    )
    .await;
    rig.service(
        "vacuum",
        "clean_area",
        &id,
        json!({"cleaning_area_id": [area_id.clone()]}),
    )
    .await;
    assert_eq!(
        next(&commands).await,
        VacuumCommand::CleanSegments(vec!["2".into(), "1".into()])
    );
    no_command(&commands).await;

    drop(commands);
    robot.remove().await.expect("remove");
    rig.gone(&id).await;
    rig.ws("config/area_registry/delete", json!({"area_id": area_id}))
        .await;
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn camera_and_image() {
    let Some(rig) = Rig::new().await else { return };
    let entities = rig.owner().await;
    let picture: Vec<u8> = (0..=255u8).cycle().take(3000).collect();
    let camera = entities
        .camera(rig.oid("door"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    let image = entities
        .image(rig.oid("chart"))
        .device(rig.device())
        .content_type("image/png")
        .declare()
        .await
        .expect("declared");
    let link = entities
        .image(rig.oid("link"))
        .device(rig.device())
        .url(true)
        .declare()
        .await
        .expect("declared");
    for unique_id in [camera.unique_id(), image.unique_id(), link.unique_id()] {
        rig.find(unique_id).await;
    }
    let (camera_id, image_id, link_id) = (
        rig.id("camera", "door"),
        rig.id("image", "chart"),
        rig.id("image", "link"),
    );

    camera.set_image(picture.clone()).await.expect("set");
    image.set_image(picture.clone()).await.expect("set");
    let state = rig
        .state_where(&camera_id, |state| state["state"] == "idle")
        .await;
    let path = state["attributes"]["entity_picture"]
        .as_str()
        .expect("a picture path")
        .to_owned();
    assert_eq!(http_get(&rig, &path).await, picture);
    let state = rig
        .state_where(&image_id, |state| {
            state["state"] != "unknown" && state["state"] != "unavailable"
        })
        .await;
    let path = state["attributes"]["entity_picture"]
        .as_str()
        .expect("a picture path")
        .to_owned();
    assert_eq!(http_get(&rig, &path).await, picture);

    link.set_url("http://127.0.0.1:1/none.png")
        .await
        .expect("set");
    rig.state_where(&link_id, |state| {
        state["state"] != "unknown" && state["state"] != "unavailable"
    })
    .await;

    for (handle, id) in [
        (camera.remove().await, &camera_id),
        (image.remove().await, &image_id),
        (link.remove().await, &link_id),
    ] {
        handle.expect("remove");
        rig.gone(id).await;
    }
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn infrared() {
    let Some(rig) = Rig::new().await else { return };
    if !rig.needs((2026, 8), "MQTT infrared and LED Infrared") {
        return;
    }
    let entities = rig.owner().await;
    let emitter = entities
        .infrared_emitter(rig.oid("blaster"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    let receiver = entities
        .infrared_receiver(rig.oid("eye"))
        .device(rig.device())
        .declare()
        .await
        .expect("declared");
    rig.find(emitter.unique_id()).await;
    rig.find(receiver.unique_id()).await;
    let (emitter_id, receiver_id) = (rig.id("infrared", "blaster"), rig.id("infrared", "eye"));
    let state = rig.expect_state(&receiver_id, "unknown").await;
    assert_eq!(state["attributes"]["device_class"], "receiver");
    let state = rig.expect_state(&emitter_id, "unknown").await;
    assert_eq!(state["attributes"]["device_class"], "emitter");

    let signal = InfraredSignal::new(vec![9000, -4500, 560, -560]).modulation(38000);
    let heard = timeout(WAIT, async {
        loop {
            receiver.received(&signal).await.expect("received");
            sleep(Duration::from_millis(500)).await;
            if let Some(state) = rig.state(&receiver_id).await
                && state["state"] != "unknown"
            {
                return state;
            }
        }
    })
    .await
    .expect("Home Assistant hears the signal");
    assert!(
        heard["state"]
            .as_str()
            .is_some_and(|text| text.contains('T')),
        "the time of the last signal: {heard}"
    );

    // Home Assistant has no action for an emitter; an integration that uses one sends
    // through it. LED Infrared needs no hardware: its buttons send through the emitter.
    let flow = http_post(
        &rig,
        "/api/config/config_entries/flow",
        &json!({"handler": "led_infrared"}),
    )
    .await;
    let flow_id = flow["flow_id"].as_str().expect("a flow").to_owned();
    let done = http_post(
        &rig,
        &format!("/api/config/config_entries/flow/{flow_id}"),
        &json!({"infrared_entity_id": emitter_id, "device_type": "generic_24_key"}),
    )
    .await;
    assert_eq!(done["type"], "create_entry", "{done}");
    let entry_id = done["result"]["entry_id"]
        .as_str()
        .expect("an entry")
        .to_owned();
    let button = wait("a button of the LED remote", || async {
        rig.registry()
            .await
            .into_iter()
            .find(|entry| {
                entry["config_entry_id"] == entry_id.as_str()
                    && entry["entity_id"]
                        .as_str()
                        .is_some_and(|id| id.starts_with("button."))
            })
            .map(|entry| entry["entity_id"].as_str().unwrap().to_owned())
    })
    .await;
    let commands = emitter.commands();
    rig.state_where(&button, |state| state["state"] != "unavailable")
        .await;
    rig.service("button", "press", &button, json!({})).await;
    let command = next(&commands).await;
    http(
        &rig,
        "DELETE",
        &format!("/api/config/config_entries/entry/{entry_id}"),
        None,
    )
    .await;
    assert!(command.timings.len() > 2, "{command:?}");
    assert!(command.modulation.is_some(), "{command:?}");
    rig.state_where(&emitter_id, |state| state["state"] != "unknown")
        .await;
    no_command(&commands).await;

    drop(commands);
    for (handle, id) in [
        (emitter.remove().await, &emitter_id),
        (receiver.remove().await, &receiver_id),
    ] {
        handle.expect("remove");
        rig.gone(id).await;
    }
    assert_eq!(rig.complaints().await, [] as [String; 0]);
    rig.finish(&entities).await;
}
