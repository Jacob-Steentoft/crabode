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
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crabode_client::Client as HaClient;
use crabode_mqtt::entities::{
    ColorMode, Commands, Device, Entities, EntitiesOwner, LightColor, LightState,
};
use crabode_mqtt::{Client as MqttClient, Options, Publish, QoS, Tcp};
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
