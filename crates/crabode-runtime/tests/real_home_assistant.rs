//! The program's own MQTT entities against a real Home Assistant and a real broker, in real
//! time, over real TCP.
//!
//! The fake broker and the discovery JSON were written by the same hand, from summaries of
//! Home Assistant's documentation. These tests are the check against the software that
//! somebody else wrote: does Home Assistant accept the configs, show the states, and send the
//! commands in the shape the code expects?
//!
//! They are `#[ignore]`d and do nothing unless `CRABODE_TEST_HA_URL` is set, so a plain `cargo test`
//! never touches a network. Use a **throwaway** Home Assistant (a container with nothing of
//! value in it, with one `input_boolean.test_flag` for the trigger test) that is connected
//! to a **throwaway** broker: the tests create and delete entities and open and drop many
//! connections, and they clean up what they make (entities, retained messages).
//!
//! ```text
//! CRABODE_TEST_HA_URL=http://127.0.0.1:18123 CRABODE_TEST_HA_TOKEN_FILE=/path/to/token-file \
//! CRABODE_TEST_MQTT_BROKER=127.0.0.1:18883 CRABODE_TEST_MQTT_USER=tester CRABODE_TEST_MQTT_PASSWORD=... \
//! cargo test -p crabode-runtime --all-features --test real_home_assistant -- --ignored --test-threads=1
//! ```
//!
//! One test restarts Home Assistant itself: it needs `CRABODE_TEST_HA_CONTAINER` (the name of the
//! throwaway Home Assistant container, which must contain `test`) and, when `podman` is not on the
//! path, `CRABODE_TEST_PODMAN`. Without the container name it does nothing.
//!
//! The token is read from a file named in the environment, never from the command line, and
//! never printed. As a guard, both addresses must be on `127.0.0.1` and must not be a usual
//! port (8123 for Home Assistant, 1883 for a broker) of something that depends on them.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    clippy::float_cmp
)]

use std::future::Future;
use std::io;
use std::net::Shutdown;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crabode_client::Client as HaClient;
use crabode_mqtt::entities::{
    ClimateCommand, Device, Entities, EntitiesOwner, EntityCategory, HvacAction, HvacMode,
    NumberMode, StateClass, TextMode,
};
use crabode_mqtt::{
    Client as MqttClient, Connect, ConnectFuture, Options, Publish, QoS, Stream, Subscription,
};
use crabode_runtime::runtime::BoxError;
use crabode_runtime::{Ha, Runtime};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{sleep, timeout};

// ---------------------------------------------------------------------------------------
// The environment and the guard.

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

// ---------------------------------------------------------------------------------------
// A real TCP connector that can be cut and held shut, to make an unclean disconnect.

#[derive(Clone)]
struct Link {
    address: String,
    blocked: Arc<AtomicBool>,
    sockets: Arc<Mutex<Vec<std::net::TcpStream>>>,
    opened: Arc<AtomicUsize>,
}

impl Link {
    fn new(env: &Env) -> Self {
        Self {
            address: env.broker.clone(),
            blocked: Arc::default(),
            sockets: Arc::default(),
            opened: Arc::default(),
        }
    }

    /// Ends every connection without a goodbye, and refuses new ones until `unblock`.
    fn cut(&self) {
        self.blocked.store(true, Ordering::SeqCst);
        for socket in self.sockets.lock().unwrap().drain(..) {
            let _ = socket.shutdown(Shutdown::Both);
        }
    }

    fn unblock(&self) {
        self.blocked.store(false, Ordering::SeqCst);
    }
}

impl Connect for Link {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(async move {
            if self.blocked.load(Ordering::SeqCst) {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionRefused,
                    "held shut",
                ));
            }
            self.opened.fetch_add(1, Ordering::SeqCst);
            let stream = TcpStream::connect(&self.address).await?;
            stream.set_nodelay(true)?;
            let std = stream.into_std()?;
            self.sockets.lock().unwrap().push(std.try_clone()?);
            Ok(Box::new(TcpStream::from_std(std)?) as Box<dyn Stream>)
        })
    }
}

// ---------------------------------------------------------------------------------------
// One run: a name nothing else uses, a connection to Home Assistant, and cleanup.

struct Rig {
    env: Env,
    ha: HaClient,
    /// Used in every object id, so that `sensor.<run>_x` is ours.
    run: String,
}

fn unique() -> String {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    format!(
        "rt{}x{}n{}",
        std::process::id(),
        nanos % 100_000,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

const WAIT: Duration = Duration::from_secs(15);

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

    fn base(&self) -> String {
        format!("crabode-test/{}", self.run)
    }

    fn options(&self, client_id: &str) -> Options {
        Options::new(format!("{}-{client_id}", self.run))
            .credentials(&self.env.user, &self.env.password)
    }

    fn link(&self) -> Link {
        Link::new(&self.env)
    }

    /// The owner of this run's entities, on its own connection.
    async fn owner(&self, client_id: &str) -> (EntitiesOwner, Link) {
        let link = self.link();
        let entities = Entities::builder(self.base())
            .start(link.clone(), self.options(client_id))
            .expect("valid options");
        timeout(WAIT, entities.wait_connected())
            .await
            .expect("connected to the broker in time")
            .expect("the broker accepts the login");
        (entities, link)
    }

    /// A plain client of the broker: for what Home Assistant would see and for cleaning up.
    async fn plain(&self, client_id: &str) -> MqttClient {
        let client = MqttClient::start(self.link(), self.options(client_id)).expect("options");
        timeout(WAIT, client.wait_connected())
            .await
            .expect("connected in time")
            .expect("login");
        client
    }

    /// Records everything on the broker that belongs to this run, from now on.
    async fn spy(&self) -> Spy {
        let client = self.plain("spy").await;
        let mut sub = client.subscribe("#").await.expect("subscribe");
        // What is retained already is not "from now on".
        let _ = sub.retained().await;
        Spy {
            _client: client,
            sub,
            run: self.run.clone(),
        }
    }

    // ---- Home Assistant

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

    async fn devices(&self) -> Vec<Value> {
        self.ws("config/device_registry/list", Value::Null)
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

    /// Waits until the entity has this state, and returns the whole state.
    async fn expect_state(&self, entity_id: &str, expected: &str) -> Value {
        let mut last = Value::Null;
        let found = timeout(WAIT, async {
            loop {
                if let Some(state) = self.state(entity_id).await {
                    if state["state"] == expected {
                        return state;
                    }
                    last = state;
                }
                sleep(Duration::from_millis(100)).await;
            }
        })
        .await;
        found.unwrap_or_else(|_| panic!("{entity_id} never became {expected:?}; last: {last}"))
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

    /// Ends the owner cleanly (a dropped connection would publish the last will, a retained
    /// `offline`, after the cleaning) and cleans up.
    async fn finish(&self, entities: &EntitiesOwner) {
        let _ = entities.shutdown().await;
        self.clean_up().await;
    }

    /// Removes the registry entries of the run (if Home Assistant kept any), clears every
    /// retained message under this run's names, and checks the registry is clean.
    async fn clean_up(&self) {
        let client = self.plain("cleanup").await;
        let mut sub = client.subscribe("#").await.expect("subscribe");
        let mut topics = Vec::new();
        for message in sub.retained().await {
            if message.topic.contains(&self.run) && !message.payload.is_empty() {
                topics.push(message.topic);
            }
        }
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
        // Home Assistant removes what the empty configs say; whatever is left over is ours to
        // remove, and a finding if the test did not expect it.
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
        for device in self.devices().await {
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
async fn next<C: Send>(commands: &crabode_mqtt::entities::Commands<C>) -> C {
    timeout(Duration::from_secs(8), commands.next())
        .await
        .expect("a command within 8 s")
        .expect("the stream is open")
        .expect("not lagged")
}

/// No command arrives within a moment.
async fn no_command<C: Send + std::fmt::Debug>(commands: &crabode_mqtt::entities::Commands<C>) {
    if let Ok(command) = timeout(Duration::from_millis(700), commands.next()).await {
        panic!("no command was expected, got {command:?}");
    }
}

/// What the broker carried for this run.
struct Spy {
    _client: MqttClient,
    sub: Subscription,
    run: String,
}

impl Spy {
    /// Everything of this run that arrives until nothing has arrived for `quiet`.
    async fn drain(&mut self, quiet: Duration) -> Vec<(String, String)> {
        let mut seen = Vec::new();
        while let Ok(Some(Ok(message))) = timeout(quiet, self.sub.next()).await {
            if message.topic.contains(&self.run) {
                seen.push((
                    message.topic,
                    String::from_utf8_lossy(&message.payload).into_owned(),
                ));
            }
        }
        seen
    }
}

fn entity_id(domain: &str, rig: &Rig, name: &str) -> String {
    format!("{domain}.{}_{name}", rig.run)
}

fn device(rig: &Rig) -> Device {
    Device::new(format!("{}-device", rig.run))
        .name(format!("Rig {}", rig.run))
        .manufacturer("Example")
        .model("Test model")
        .sw_version("1.0")
}

/// The device of a registry entry: its registry record.
async fn device_of(rig: &Rig, entry: &Value) -> Value {
    let id = entry["device_id"]
        .as_str()
        .expect("the entity has a device");
    rig.devices()
        .await
        .into_iter()
        .find(|device| device["id"] == id)
        .expect("the device is in the registry")
}

// ---------------------------------------------------------------------------------------
// Each kind of entity.

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn sensor() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let sensor = entities
        .sensor(rig.oid("probe"))
        .name("Probe")
        .device(device(&rig))
        .device_class("temperature")
        .unit_of_measurement("°C")
        .state_class(StateClass::Measurement)
        .icon("mdi:thermometer")
        .entity_category(EntityCategory::Diagnostic)
        .attributes()
        .declare()
        .await
        .expect("declared");

    let entry = rig.find(sensor.unique_id()).await;
    let id = entity_id("sensor", &rig, "probe");
    assert_eq!(entry["entity_id"], id);
    assert_eq!(entry["platform"], "mqtt");
    assert_eq!(entry["original_name"], "Probe");
    assert_eq!(entry["entity_category"], "diagnostic");
    let dev = device_of(&rig, &entry).await;
    assert_eq!(dev["name"], format!("Rig {}", rig.run));
    assert_eq!(dev["manufacturer"], "Example");
    assert_eq!(dev["model"], "Test model");
    assert_eq!(dev["sw_version"], "1.0");
    assert_eq!(
        dev["identifiers"],
        json!([["mqtt", format!("{}-device", rig.run)]])
    );

    // Declared, but no state yet.
    sensor.set(21.5).await.expect("set");
    let state = rig.expect_state(&id, "21.5").await;
    assert_eq!(state["attributes"]["unit_of_measurement"], "°C");
    assert_eq!(state["attributes"]["device_class"], "temperature");
    assert_eq!(state["attributes"]["state_class"], "measurement");
    assert_eq!(state["attributes"]["icon"], "mdi:thermometer");
    assert_eq!(
        state["attributes"]["friendly_name"],
        format!("Rig {} Probe", rig.run)
    );

    sensor.set(19).await.expect("set");
    rig.expect_state(&id, "19").await;
    sensor
        .set_attributes(&json!({"probe_location": "porch", "readings": 3}))
        .await
        .expect("attributes");
    let state = wait("the attributes", || async {
        let state = rig.state(&id).await?;
        (state["attributes"]["probe_location"] == "porch").then_some(state)
    })
    .await;
    assert_eq!(state["attributes"]["readings"], 3);

    // Removing: Home Assistant deletes the entity (state and registry entry).
    sensor.remove().await.expect("remove");
    wait("the entity to be deleted", || async {
        (rig.state(&id).await.is_none() && rig.registered(sensor.unique_id()).await.is_none())
            .then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn binary_sensor() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let sensor = entities
        .binary_sensor(rig.oid("door"))
        .name("Door")
        .device(device(&rig))
        .device_class("door")
        .declare()
        .await
        .expect("declared");
    let entry = rig.find(sensor.unique_id()).await;
    let id = entity_id("binary_sensor", &rig, "door");
    assert_eq!(entry["entity_id"], id);
    sensor.set(true).await.expect("set");
    let state = rig.expect_state(&id, "on").await;
    assert_eq!(state["attributes"]["device_class"], "door");
    sensor.set(false).await.expect("set");
    rig.expect_state(&id, "off").await;
    // An odd payload pair, chosen by the program.
    sensor.remove().await.expect("remove");
    wait("deletion", || async {
        rig.state(&id).await.is_none().then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn switch() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let switch = entities
        .switch(rig.oid("pump"))
        .name("Pump")
        .device(device(&rig))
        .device_class("outlet")
        .declare()
        .await
        .expect("declared");
    let entry = rig.find(switch.unique_id()).await;
    let id = entity_id("switch", &rig, "pump");
    assert_eq!(entry["entity_id"], id);
    let commands = switch.commands();

    switch.set(false).await.expect("set");
    let state = rig.expect_state(&id, "off").await;
    assert_eq!(state["attributes"]["device_class"], "outlet");
    assert_ne!(state["attributes"]["assumed_state"], true);

    rig.service("switch", "turn_on", &id, json!({})).await;
    assert!(next(&commands).await);
    // Nothing is echoed: the state is what the program says.
    sleep(Duration::from_millis(300)).await;
    assert_eq!(rig.state(&id).await.unwrap()["state"], "off");
    switch.set(true).await.expect("set");
    rig.expect_state(&id, "on").await;

    rig.service("switch", "turn_off", &id, json!({})).await;
    assert!(!next(&commands).await);
    rig.service("switch", "toggle", &id, json!({})).await;
    // `toggle` of an entity that is on sends the off payload.
    assert!(!next(&commands).await);
    no_command(&commands).await;

    drop(commands);
    switch.remove().await.expect("remove");
    wait("deletion", || async {
        rig.state(&id).await.is_none().then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn select() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let select = entities
        .select(rig.oid("mode"), ["auto", "on", "off"])
        .name("Mode")
        .device(device(&rig))
        .entity_category(EntityCategory::Config)
        .declare()
        .await
        .expect("declared");
    let entry = rig.find(select.unique_id()).await;
    let id = entity_id("select", &rig, "mode");
    assert_eq!(entry["entity_id"], id);
    assert_eq!(entry["entity_category"], "config");
    let commands = select.commands();

    select.set("auto").await.expect("set");
    let state = rig.expect_state(&id, "auto").await;
    assert_eq!(state["attributes"]["options"], json!(["auto", "on", "off"]));

    rig.service("select", "select_option", &id, json!({"option": "on"}))
        .await;
    assert_eq!(next(&commands).await, "on");
    select.set("on").await.expect("set");
    rig.expect_state(&id, "on").await;
    rig.service("select", "select_option", &id, json!({"option": "off"}))
        .await;
    assert_eq!(next(&commands).await, "off");
    rig.service("select", "select_first", &id, json!({})).await;
    assert_eq!(next(&commands).await, "auto");
    rig.service("select", "select_next", &id, json!({"cycle": true}))
        .await;
    // The state is still "on" (nothing is echoed), so the next one is "off".
    assert_eq!(next(&commands).await, "off");

    // Home Assistant refuses an option that is not in the list, before the program hears.
    let refused = rig
        .ha
        .call(
            "call_service",
            json!({"domain": "select", "service": "select_option",
                   "service_data": {"option": "bogus"}, "target": {"entity_id": id}}),
        )
        .await;
    assert!(refused.is_err(), "{refused:?}");
    no_command(&commands).await;
    assert!(select.set("bogus").await.is_err());

    drop(commands);
    select.remove().await.expect("remove");
    wait("deletion", || async {
        rig.state(&id).await.is_none().then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn number() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let number = entities
        .number(rig.oid("target"))
        .name("Target")
        .device(device(&rig))
        .min(5.0)
        .max(30.0)
        .step(0.5)
        .unit_of_measurement("°C")
        .mode(NumberMode::Box)
        .device_class("temperature")
        .declare()
        .await
        .expect("declared");
    let entry = rig.find(number.unique_id()).await;
    let id = entity_id("number", &rig, "target");
    assert_eq!(entry["entity_id"], id);
    let commands = number.commands();

    number.set(21.5).await.expect("set");
    let state = rig.expect_state(&id, "21.5").await;
    assert_eq!(state["attributes"]["min"], 5.0);
    assert_eq!(state["attributes"]["max"], 30.0);
    assert_eq!(state["attributes"]["step"], 0.5);
    assert_eq!(state["attributes"]["unit_of_measurement"], "°C");
    assert_eq!(state["attributes"]["mode"], "box");
    assert_eq!(state["attributes"]["device_class"], "temperature");

    rig.service("number", "set_value", &id, json!({"value": 22.5}))
        .await;
    assert_eq!(next(&commands).await, 22.5);
    rig.service("number", "set_value", &id, json!({"value": 23}))
        .await;
    assert_eq!(next(&commands).await, 23.0);
    number.set(23.0).await.expect("set");
    rig.expect_state(&id, "23").await;
    // Out of range: Home Assistant refuses it, so the program never hears.
    let refused = rig
        .ha
        .call(
            "call_service",
            json!({"domain": "number", "service": "set_value",
                   "service_data": {"value": 99}, "target": {"entity_id": id}}),
        )
        .await;
    assert!(refused.is_err(), "{refused:?}");
    no_command(&commands).await;

    drop(commands);
    number.remove().await.expect("remove");
    wait("deletion", || async {
        rig.state(&id).await.is_none().then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn button() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let button = entities
        .button(rig.oid("rescan"))
        .name("Rescan")
        .device(device(&rig))
        .device_class("identify")
        .declare()
        .await
        .expect("declared");
    let entry = rig.find(button.unique_id()).await;
    let id = entity_id("button", &rig, "rescan");
    assert_eq!(entry["entity_id"], id);
    let commands = button.commands();
    let state = rig.expect_state(&id, "unknown").await;
    assert_eq!(state["attributes"]["device_class"], "identify");

    rig.service("button", "press", &id, json!({})).await;
    next(&commands).await;
    rig.service("button", "press", &id, json!({})).await;
    next(&commands).await;
    no_command(&commands).await;
    // Home Assistant records the press as the state, a timestamp.
    let state = rig.state(&id).await.unwrap();
    assert_ne!(state["state"], "unknown");

    drop(commands);
    button.remove().await.expect("remove");
    wait("deletion", || async {
        rig.state(&id).await.is_none().then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn text() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let text = entities
        .text(rig.oid("label"))
        .name("Label")
        .device(device(&rig))
        .min(1)
        .max(20)
        .mode(TextMode::Text)
        .pattern("^[a-z ]+$")
        .declare()
        .await
        .expect("declared");
    let entry = rig.find(text.unique_id()).await;
    let id = entity_id("text", &rig, "label");
    assert_eq!(entry["entity_id"], id);
    let commands = text.commands();

    text.set("hello there").await.expect("set");
    let state = rig.expect_state(&id, "hello there").await;
    assert_eq!(state["attributes"]["min"], 1);
    assert_eq!(state["attributes"]["max"], 20);
    assert_eq!(state["attributes"]["mode"], "text");
    assert_eq!(state["attributes"]["pattern"], "^[a-z ]+$");

    rig.service("text", "set_value", &id, json!({"value": "  spaced out "}))
        .await;
    // A text is taken as it is, spaces and all.
    assert_eq!(next(&commands).await, "  spaced out ");
    let refused = rig
        .ha
        .call(
            "call_service",
            json!({"domain": "text", "service": "set_value",
                   "service_data": {"value": "NOT ALLOWED"}, "target": {"entity_id": id}}),
        )
        .await;
    assert!(refused.is_err(), "{refused:?}");
    no_command(&commands).await;

    drop(commands);
    text.remove().await.expect("remove");
    wait("deletion", || async {
        rig.state(&id).await.is_none().then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn climate() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let climate = entities
        .climate(rig.oid("room"))
        .name("Room")
        .device(device(&rig))
        .modes([HvacMode::Off, HvacMode::Heat, HvacMode::Auto])
        .preset_modes(["eco", "away"])
        .min_temp(5.0)
        .max_temp(30.0)
        .temp_step(0.5)
        .precision(0.1)
        .temperature_unit("C")
        .attributes()
        .declare()
        .await
        .expect("declared");
    let entry = rig.find(climate.unique_id()).await;
    let id = entity_id("climate", &rig, "room");
    assert_eq!(entry["entity_id"], id);
    let commands = climate.commands();

    climate.set_mode(HvacMode::Heat).await.expect("mode");
    climate.set_target_temperature(21.5).await.expect("target");
    climate
        .set_current_temperature(20.2)
        .await
        .expect("current");
    climate
        .set_action(HvacAction::Heating)
        .await
        .expect("action");
    climate.set_preset("eco").await.expect("preset");
    let state = rig.expect_state(&id, "heat").await;
    let attributes = wait("the climate attributes", || async {
        let state = rig.state(&id).await?;
        (state["attributes"]["preset_mode"] == "eco"
            && state["attributes"]["hvac_action"] == "heating"
            && state["attributes"]["temperature"] == 21.5
            && state["attributes"]["current_temperature"] == 20.2)
            .then(|| state["attributes"].clone())
    })
    .await;
    let _ = state;
    let modes: Vec<&str> = attributes["hvac_modes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for mode in ["off", "heat", "auto"] {
        assert!(modes.contains(&mode), "{modes:?}");
    }
    assert_eq!(attributes["min_temp"], 5.0);
    assert_eq!(attributes["max_temp"], 30.0);
    assert_eq!(attributes["target_temp_step"], 0.5);
    // Home Assistant adds `none` (no preset) to the list itself.
    assert_eq!(attributes["preset_modes"], json!(["none", "eco", "away"]));

    rig.service(
        "climate",
        "set_temperature",
        &id,
        json!({"temperature": 22.5}),
    )
    .await;
    assert_eq!(next(&commands).await, ClimateCommand::SetTemperature(22.5));
    rig.service(
        "climate",
        "set_hvac_mode",
        &id,
        json!({"hvac_mode": "auto"}),
    )
    .await;
    assert_eq!(
        next(&commands).await,
        ClimateCommand::SetMode(HvacMode::Auto)
    );
    rig.service(
        "climate",
        "set_preset_mode",
        &id,
        json!({"preset_mode": "away"}),
    )
    .await;
    assert_eq!(
        next(&commands).await,
        ClimateCommand::SetPreset("away".to_string())
    );
    rig.service(
        "climate",
        "set_preset_mode",
        &id,
        json!({"preset_mode": "none"}),
    )
    .await;
    let none = next(&commands).await;
    eprintln!("what Home Assistant sends for the preset none: {none:?}");
    assert_eq!(none, ClimateCommand::SetPreset("none".to_string()));
    climate.set_preset("none").await.expect("no preset");
    wait("no preset", || async {
        (rig.state(&id).await?["attributes"]["preset_mode"] == "none").then_some(())
    })
    .await;
    rig.service("climate", "set_hvac_mode", &id, json!({"hvac_mode": "off"}))
        .await;
    assert_eq!(
        next(&commands).await,
        ClimateCommand::SetMode(HvacMode::Off)
    );
    // The program applies them.
    climate.set_target_temperature(22.5).await.expect("target");
    climate.set_mode(HvacMode::Auto).await.expect("mode");
    climate.set_preset("away").await.expect("preset");
    rig.expect_state(&id, "auto").await;

    // `set_temperature` that also names a mode sends both commands.
    rig.service(
        "climate",
        "set_temperature",
        &id,
        json!({"temperature": 19, "hvac_mode": "heat"}),
    )
    .await;
    let mut got = vec![next(&commands).await, next(&commands).await];
    got.sort_by_key(|command| format!("{command:?}"));
    assert!(
        got.contains(&ClimateCommand::SetMode(HvacMode::Heat)),
        "{got:?}"
    );
    assert!(
        got.contains(&ClimateCommand::SetTemperature(19.0)),
        "{got:?}"
    );

    drop(commands);
    climate.remove().await.expect("remove");
    wait("deletion", || async {
        rig.state(&id).await.is_none().then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn declare_raw() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let object = format!("{}_raw", rig.run);
    let unique_id = format!("{}-raw-unique", rig.run);
    let state_topic = format!("{}/raw/state", rig.base());
    let raw = entities
        .declare_raw(
            "sensor",
            &object,
            json!({
                "name": "Raw one",
                "unique_id": unique_id,
                "state_topic": state_topic,
                "unit_of_measurement": "W",
                "device_class": "power",
                "default_entity_id": format!("sensor.{object}"),
            }),
        )
        .await
        .expect("declared");
    assert_eq!(
        raw.discovery_topic(),
        format!("homeassistant/sensor/{object}/config")
    );
    let entry = rig.find(&unique_id).await;
    let id = format!("sensor.{object}");
    assert_eq!(entry["entity_id"], id);
    // Nothing was added: no availability, so it never shows unavailable on its own.
    raw.publish_state(&state_topic, "12.5")
        .await
        .expect("state");
    let state = rig.expect_state(&id, "12.5").await;
    assert_eq!(state["attributes"]["unit_of_measurement"], "W");
    raw.remove().await.expect("remove");
    wait("deletion", || async {
        rig.state(&id).await.is_none().then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

/// Home Assistant's own MQTT cover and light report `supported_features` and colour modes;
/// the typed views read them, a call that needs what an entity lacks is refused before it is
/// sent, and Home Assistant refuses the same call when it is sent without the check.
#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn supported_features_and_colour_modes_of_real_entities() {
    use crabode_runtime::LiveStates;
    use crabode_runtime::call::{Caller, Mode, ServiceErrorKind};
    use crabode_runtime::entity::{Cover, EntityId, Light};
    use crabode_runtime::features::CoverFeatures;
    use crabode_runtime::service::{Requirement, ServiceCall};
    use crabode_runtime::state::ColorMode;

    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let cover_object = format!("{}_gate", rig.run);
    let light_object = format!("{}_lamp", rig.run);
    let cover_topic = format!("{}/gate", rig.base());
    let light_topic = format!("{}/lamp", rig.base());
    // No position topic: open, close and stop, and no position.
    let cover = entities
        .declare_raw(
            "cover",
            &cover_object,
            json!({
                "name": "Gate",
                "unique_id": format!("{}-gate", rig.run),
                "command_topic": format!("{cover_topic}/set"),
                "state_topic": format!("{cover_topic}/state"),
                "default_entity_id": format!("cover.{cover_object}"),
            }),
        )
        .await
        .expect("declared");
    let light = entities
        .declare_raw(
            "light",
            &light_object,
            json!({
                "name": "Lamp",
                "unique_id": format!("{}-lamp", rig.run),
                "schema": "json",
                "command_topic": format!("{light_topic}/set"),
                "state_topic": format!("{light_topic}/state"),
                "supported_color_modes": ["color_temp"],
                "default_entity_id": format!("light.{light_object}"),
            }),
        )
        .await
        .expect("declared");
    cover
        .publish_state(&format!("{cover_topic}/state"), "closed")
        .await
        .expect("state");
    light
        .publish_state(&format!("{light_topic}/state"), r#"{"state": "OFF"}"#)
        .await
        .expect("state");
    let cover_id = format!("cover.{cover_object}");
    let light_id = format!("light.{light_object}");
    let raw = rig.expect_state(&cover_id, "closed").await;
    rig.expect_state(&light_id, "off").await;

    let states = timeout(WAIT, LiveStates::start(&rig.ha))
        .await
        .expect("in time")
        .expect("the states");
    let gate = Cover::from_id(EntityId::parse(&cover_id).expect("an id")).expect("a cover");
    let lamp = Light::from_id(EntityId::parse(&light_id).expect("an id")).expect("a light");
    let features = states
        .supported_features(gate)
        .expect("the cover reports features");
    assert_eq!(
        Some(features.bits()),
        raw["attributes"]["supported_features"].as_u64()
    );
    assert!(features.contains(CoverFeatures::OPEN | CoverFeatures::CLOSE | CoverFeatures::STOP));
    assert!(!features.contains(CoverFeatures::SET_POSITION));
    assert_eq!(features.unknown_bits(), 0);
    let cover_state = states.get(gate).into_value().expect("a cover");
    assert_eq!(cover_state.supported_features(), features);
    let lamp_state = states.get(lamp).into_value().expect("a light, off");
    assert_eq!(lamp_state.supported_color_modes(), [ColorMode::ColorTemp]);
    assert!(lamp_state.supports_color_temp() && !lamp_state.supports_color());

    let caller = Caller::new(rig.ha.clone(), Mode::Live).with_states(states);
    let position = ServiceCall::new("cover", "set_cover_position")
        .target(gate)
        .field("position", 50)
        .require(Requirement::service_features(&[
            CoverFeatures::SET_POSITION,
        ]));
    let error = caller.call(&position).await.expect_err("refused here");
    assert!(
        matches!(error.kind(), ServiceErrorKind::Unsupported(_)),
        "{error}"
    );
    // Home Assistant refuses it too, for the same reason.
    let error = caller
        .call(&position.unchecked())
        .await
        .expect_err("refused by Home Assistant");
    let ServiceErrorKind::Refused(refusal) = error.kind() else {
        panic!("not refused by Home Assistant: {error}");
    };
    assert_eq!(
        refusal
            .translation
            .as_ref()
            .map(|translation| translation.key.as_str()),
        Some("service_not_supported"),
        "{refusal:?}"
    );
    let red = ServiceCall::new("light", "turn_on")
        .target(lamp)
        .field("rgb_color", json!([255, 0, 0]))
        .require(Requirement::field("rgb_color", "light").attribute(
            "supported_color_modes",
            &["hs", "xy", "rgb", "rgbw", "rgbww"],
        ));
    let error = caller.call(&red).await.expect_err("refused here");
    assert!(
        matches!(error.kind(), ServiceErrorKind::Unsupported(_)),
        "{error}"
    );

    cover.remove().await.expect("remove");
    light.remove().await.expect("remove");
    rig.finish(&entities).await;
}

// ---------------------------------------------------------------------------------------
// Availability, restoring, removing.

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn availability_clean_shutdown_restart_and_crash() {
    let Some(rig) = Rig::new().await else { return };
    let spy = rig.spy().await;
    let mut spy = spy;
    let (entities, link) = rig.owner("owner").await;
    let sensor = entities
        .sensor(rig.oid("level"))
        .name("Level")
        .device(device(&rig))
        .declare()
        .await
        .expect("declared");
    let switch = entities
        .switch(rig.oid("valve"))
        .name("Valve")
        .device(device(&rig))
        .declare()
        .await
        .expect("declared");
    sensor.set(7).await.expect("set");
    switch.set(true).await.expect("set");
    let sensor_id = entity_id("sensor", &rig, "level");
    let switch_id = entity_id("switch", &rig, "valve");
    rig.expect_state(&sensor_id, "7").await;
    rig.expect_state(&switch_id, "on").await;
    let first = spy.drain(Duration::from_millis(500)).await;
    eprintln!("what the broker carried at the start: {first:#?}");

    // Unclean: the connection is cut and held shut. The broker publishes the will.
    link.cut();
    rig.expect_state(&sensor_id, "unavailable").await;
    rig.expect_state(&switch_id, "unavailable").await;
    let cut = spy.drain(Duration::from_millis(500)).await;
    assert!(
        cut.contains(&(format!("{}/status", rig.base()), "offline".to_string())),
        "{cut:?}"
    );
    // The program comes back: online, the configs and the last states, in this order.
    link.unblock();
    rig.expect_state(&sensor_id, "7").await;
    rig.expect_state(&switch_id, "on").await;
    let back = spy.drain(Duration::from_millis(700)).await;
    eprintln!("what the program sent after the reconnect: {back:#?}");
    let position = |wanted: &str| back.iter().position(|(topic, _)| topic.ends_with(wanted));
    let online = back
        .iter()
        .position(|(topic, payload)| topic.ends_with("/status") && payload == "online")
        .expect("online was sent");
    let config = position("level/config").expect("the config was sent again");
    let state = position("level/state").expect("the state was sent again");
    eprintln!("order after a reconnect: online {online}, config {config}, state {state}");
    assert!(online < config && config < state);

    // Clean: shutdown says offline first; the entities show unavailable and stay so.
    let before = link.opened.load(Ordering::SeqCst);
    entities.shutdown().await.expect("shutdown");
    rig.expect_state(&sensor_id, "unavailable").await;
    rig.expect_state(&switch_id, "unavailable").await;
    sleep(Duration::from_secs(2)).await;
    assert_eq!(
        link.opened.load(Ordering::SeqCst),
        before,
        "no new connection after a clean shutdown"
    );
    assert_eq!(rig.state(&sensor_id).await.unwrap()["state"], "unavailable");
    drop((sensor, switch));

    // A new owner (the program starts again): the entities come back with their state.
    let (entities, _) = rig.owner("owner-2").await;
    let sensor = entities
        .sensor(rig.oid("level"))
        .name("Level")
        .device(device(&rig))
        .declare()
        .await
        .expect("declared");
    let switch = entities
        .switch(rig.oid("valve"))
        .name("Valve")
        .device(device(&rig))
        .declare()
        .await
        .expect("declared");
    assert_eq!(sensor.restored().as_deref(), Some("7"));
    assert_eq!(switch.restored(), Some(true));
    rig.expect_state(&sensor_id, "7").await;
    rig.expect_state(&switch_id, "on").await;

    sensor.remove().await.expect("remove");
    switch.remove().await.expect("remove");
    wait("deletion", || async {
        (rig.state(&sensor_id).await.is_none() && rig.state(&switch_id).await.is_none())
            .then_some(())
    })
    .await;
    entities.shutdown().await.expect("shutdown");
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn a_new_owner_gets_the_retained_state_and_unchanged_state_is_not_sent() {
    let Some(rig) = Rig::new().await else { return };
    let (first, _) = rig.owner("first").await;
    let declare = |entities: Entities| {
        let rig = &rig;
        async move {
            let sensor = entities
                .sensor(rig.oid("a_sensor"))
                .device(device(rig))
                .declare()
                .await
                .unwrap();
            let binary = entities
                .binary_sensor(rig.oid("a_binary"))
                .device(device(rig))
                .declare()
                .await
                .unwrap();
            let switch = entities
                .switch(rig.oid("a_switch"))
                .device(device(rig))
                .declare()
                .await
                .unwrap();
            let select = entities
                .select(rig.oid("a_select"), ["x", "y"])
                .device(device(rig))
                .declare()
                .await
                .unwrap();
            let number = entities
                .number(rig.oid("a_number"))
                .min(0.0)
                .max(100.0)
                .device(device(rig))
                .declare()
                .await
                .unwrap();
            let text = entities
                .text(rig.oid("a_text"))
                .device(device(rig))
                .declare()
                .await
                .unwrap();
            let climate = entities
                .climate(rig.oid("a_climate"))
                .preset_modes(["eco"])
                .device(device(rig))
                .declare()
                .await
                .unwrap();
            (sensor, binary, switch, select, number, text, climate)
        }
    };
    let (sensor, binary, switch, select, number, text, climate) = declare(first.clone()).await;
    assert_eq!(sensor.restored(), None);
    sensor.set("hello").await.unwrap();
    binary.set(true).await.unwrap();
    switch.set(false).await.unwrap();
    select.set("y").await.unwrap();
    number.set(42.5).await.unwrap();
    text.set("words").await.unwrap();
    climate.set_mode(HvacMode::Heat).await.unwrap();
    climate.set_target_temperature(20.5).await.unwrap();
    climate.set_current_temperature(19.0).await.unwrap();
    climate.set_action(HvacAction::Idle).await.unwrap();
    climate.set_preset("eco").await.unwrap();
    rig.expect_state(&entity_id("sensor", &rig, "a_sensor"), "hello")
        .await;
    rig.expect_state(&entity_id("climate", &rig, "a_climate"), "heat")
        .await;
    first.shutdown().await.unwrap();
    drop((sensor, binary, switch, select, number, text, climate));

    let spy = rig.spy().await;
    let mut spy = spy;
    let (second, _) = rig.owner("second").await;
    let (sensor, binary, switch, select, number, text, climate) = declare(second.clone()).await;
    assert_eq!(sensor.restored().as_deref(), Some("hello"));
    assert_eq!(binary.restored(), Some(true));
    assert_eq!(switch.restored(), Some(false));
    assert_eq!(select.restored().as_deref(), Some("y"));
    assert_eq!(number.restored(), Some(42.5));
    assert_eq!(text.restored().as_deref(), Some("words"));
    let restored = climate.restored();
    assert_eq!(restored.mode, Some(HvacMode::Heat));
    assert_eq!(restored.target_temperature, Some(20.5));
    assert_eq!(restored.current_temperature, Some(19.0));
    assert_eq!(restored.action, Some(HvacAction::Idle));
    assert_eq!(restored.preset.as_deref(), Some("eco"));
    spy.drain(Duration::from_millis(500)).await;

    // The restored value counts as published: setting it again sends nothing.
    sensor.set("hello").await.unwrap();
    switch.set(false).await.unwrap();
    number.set(42.5).await.unwrap();
    climate.set_mode(HvacMode::Heat).await.unwrap();
    let seen = spy.drain(Duration::from_millis(700)).await;
    assert!(seen.is_empty(), "{seen:?}");
    // A different value is sent.
    sensor.set("changed").await.unwrap();
    let seen = spy.drain(Duration::from_millis(700)).await;
    assert_eq!(seen.len(), 1, "{seen:?}");

    for entry in [
        sensor.remove().await,
        binary.remove().await,
        switch.remove().await,
        select.remove().await,
        number.remove().await,
        text.remove().await,
        climate.remove().await,
    ] {
        entry.unwrap();
    }
    rig.finish(&second).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn removing_deletes_the_entity_and_it_can_be_declared_again() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let id = entity_id("sensor", &rig, "gone");
    let declare = || async {
        entities
            .sensor(rig.oid("gone"))
            .device(device(&rig))
            .declare()
            .await
            .expect("declared")
    };
    let sensor = declare().await;
    sensor.set(1).await.unwrap();
    rig.expect_state(&id, "1").await;
    let unique_id = sensor.unique_id().to_string();
    sensor.remove().await.unwrap();
    wait("the entity to be deleted", || async {
        (rig.state(&id).await.is_none() && rig.registered(&unique_id).await.is_none()).then_some(())
    })
    .await;
    // Set after remove is refused.
    assert!(sensor.set(2).await.is_err());
    drop(sensor);

    // Declared again: the same entity id comes back.
    let sensor = declare().await;
    let entry = rig.find(&unique_id).await;
    assert_eq!(entry["entity_id"], id);
    // No old state comes back: `remove` cleared the retained state too.
    sleep(Duration::from_millis(500)).await;
    let state = rig.state(&id).await.expect("the entity exists");
    assert_eq!(state["state"], "unknown", "{state}");
    sensor.set(3).await.unwrap();
    rig.expect_state(&id, "3").await;
    sensor.remove().await.unwrap();
    wait("deletion", || async {
        rig.state(&id).await.is_none().then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

// ---------------------------------------------------------------------------------------
// Dry run.

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn dry_run_publishes_nothing_but_still_hears_commands() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let mut spy = rig.spy().await;
    let dry = entities.with_dry_run(true);
    let sensor = dry
        .sensor(rig.oid("ghost"))
        .device(device(&rig))
        .attributes()
        .declare()
        .await
        .expect("declared");
    let switch = dry
        .switch(rig.oid("ghost_switch"))
        .device(device(&rig))
        .declare()
        .await
        .expect("declared");
    let climate = dry
        .climate(rig.oid("ghost_room"))
        .declare()
        .await
        .expect("declared");
    let raw = dry
        .declare_raw(
            "sensor",
            &format!("{}_ghost_raw", rig.run),
            json!({"name": "x", "unique_id": format!("{}-ghost-raw", rig.run),
                   "state_topic": format!("{}/ghost/raw", rig.base())}),
        )
        .await
        .expect("declared");
    sensor.set(1).await.unwrap();
    sensor.set_forced(1).await.unwrap();
    sensor.set_attributes(&json!({"a": 1})).await.unwrap();
    sensor.resend().await.unwrap();
    switch.set(true).await.unwrap();
    climate.set_mode(HvacMode::Heat).await.unwrap();
    raw.publish_state(&format!("{}/ghost/raw", rig.base()), "5")
        .await
        .unwrap();
    raw.publish_state_forced(&format!("{}/ghost/raw", rig.base()), "5")
        .await
        .unwrap();
    let commands = switch.commands();
    // Another client (Home Assistant would do this) commands it: the dry run hears.
    let other = rig.plain("commander").await;
    other
        .publish(Publish::text(
            format!("{}/{}/set", rig.base(), rig.oid("ghost_switch")),
            "ON",
        ))
        .await
        .unwrap();
    assert!(next(&commands).await);
    sensor.remove().await.unwrap();
    raw.remove().await.unwrap();

    let fence = format!("{}-owner/fence", rig.run);
    let seen: Vec<_> = spy
        .drain(Duration::from_secs(1))
        .await
        .into_iter()
        .filter(|(topic, _)| *topic != fence)
        .collect();
    // Only the command that the test itself sent.
    assert_eq!(
        seen,
        vec![(
            format!("{}/{}/set", rig.base(), rig.oid("ghost_switch")),
            "ON".to_string()
        )],
        "a dry run published something"
    );
    for entry in rig.registry().await {
        assert!(
            !entry["entity_id"]
                .as_str()
                .unwrap_or_default()
                .contains("ghost")
                || !entry["entity_id"].as_str().unwrap().contains(&rig.run),
            "{entry}"
        );
    }
    assert!(rig.registered(sensor.unique_id()).await.is_none());
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn through_the_runtime_a_dry_run_automation_publishes_nothing_and_shutdown_says_offline() {
    let Some(rig) = Rig::new().await else { return };
    let entities = Entities::builder(rig.base())
        .start(rig.link(), rig.options("runtime"))
        .expect("options");
    let (declared, mut declared_rx) = mpsc::unbounded_channel::<&'static str>();
    let automation = |name: &'static str, run: String| {
        let declared = declared.clone();
        move |ha: Ha| {
            let declared = declared.clone();
            let run = run.clone();
            async move {
                let object = format!("{run}_{name}");
                let sensor = ha.mqtt()?.sensor(object).name(name).declare().await?;
                sensor.set(5).await?;
                declared.send(name).ok();
                std::future::pending::<()>().await;
                Ok::<(), BoxError>(())
            }
        }
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let runtime = Runtime::builder()
        .connect_to(rig.env.url.clone(), rig.env.token.clone())
        .mqtt(entities)
        .dry_run_for("trial", true)
        .automation("trial", automation("trial", rig.run.clone()))
        .automation("steady", automation("steady", rig.run.clone()))
        .build()
        .expect("a runtime");
    let run = tokio::spawn(runtime.run_until(stopped));
    for _ in 0..2 {
        timeout(WAIT, declared_rx.recv())
            .await
            .expect("declared")
            .unwrap();
    }
    let live = entity_id("sensor", &rig, "steady");
    let ghost = entity_id("sensor", &rig, "trial");
    rig.expect_state(&live, "5").await;
    sleep(Duration::from_secs(1)).await;
    assert!(
        rig.state(&ghost).await.is_none(),
        "the dry-run entity exists"
    );

    // The runtime shuts down: the live entity says unavailable, before the connection ends.
    drop(stop);
    timeout(WAIT, run)
        .await
        .expect("the runtime ends")
        .unwrap()
        .expect("clean");
    rig.expect_state(&live, "unavailable").await;
    // The runtime owned the connection and has shut it down; what is left is the clean-up
    // (retained messages, registry entries, and the check that the registry is clean).
    rig.clean_up().await;
}

// ---------------------------------------------------------------------------------------
// A trigger, on a real Home Assistant.

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn a_state_trigger_fires_for_a_real_change() {
    let Some(rig) = Rig::new().await else { return };
    let flag = "input_boolean.test_flag";
    let initial = rig.state(flag).await.expect("the helper exists")["state"]
        .as_str()
        .unwrap()
        .to_string();
    let (ready, mut ready_rx) = mpsc::unbounded_channel::<()>();
    let (fired, mut fired_rx) =
        mpsc::unbounded_channel::<(Value, Option<crabode_runtime::state::Context>)>();
    let (stop, stopped) = oneshot::channel::<()>();
    let runtime = Runtime::builder()
        .connect_to(rig.env.url.clone(), rig.env.token.clone())
        .automation("watch", move |ha: Ha| {
            let (ready, fired) = (ready.clone(), fired.clone());
            async move {
                let mut triggers = ha
                    .triggers(json!({"platform": "state", "entity_id": "input_boolean.test_flag"}))
                    .await?;
                ready.send(()).ok();
                loop {
                    let firing = triggers.next().await.expect("not lagged");
                    fired
                        .send((firing.trigger().clone(), firing.context().cloned()))
                        .ok();
                }
                #[allow(unreachable_code)]
                Ok::<(), BoxError>(())
            }
        })
        .build()
        .expect("a runtime");
    let run = tokio::spawn(runtime.run_until(stopped));
    timeout(WAIT, ready_rx.recv())
        .await
        .expect("subscribed")
        .unwrap();

    let service = if initial == "on" {
        "turn_off"
    } else {
        "turn_on"
    };
    rig.service("input_boolean", service, flag, json!({})).await;
    let (trigger, context) = timeout(WAIT, fired_rx.recv())
        .await
        .expect("fired")
        .unwrap();
    eprintln!("a real firing: trigger = {trigger:#}, context = {context:?}");
    assert_eq!(trigger["platform"], "state");
    assert_eq!(trigger["entity_id"], flag);
    assert!(trigger["description"].is_string(), "{trigger}");
    assert_eq!(trigger["from_state"]["state"], initial);
    assert_ne!(trigger["to_state"]["state"], initial);
    assert!(context.is_some_and(|context| context.id.is_some()));

    // Put the helper back.
    let back = if initial == "on" {
        "turn_on"
    } else {
        "turn_off"
    };
    rig.service("input_boolean", back, flag, json!({})).await;
    timeout(WAIT, fired_rx.recv())
        .await
        .expect("fired again")
        .unwrap();
    drop(stop);
    timeout(WAIT, run)
        .await
        .expect("ends")
        .unwrap()
        .expect("clean");
    assert_eq!(rig.state(flag).await.unwrap()["state"], initial.as_str());
}

/// Home Assistant restarts: it says `online` on `homeassistant/status` when its MQTT integration
/// is up again, and the program answers by publishing its configs and states again.
///
/// Restarts the container named by `CRABODE_TEST_HA_CONTAINER` (with `CRABODE_TEST_PODMAN` as the
/// podman program, `podman` by default); does nothing when that variable is not set. Never
/// restarts the broker.
#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn a_home_assistant_restart_is_answered_with_the_configs_and_states_again() {
    let Ok(container) = std::env::var("CRABODE_TEST_HA_CONTAINER") else {
        return;
    };
    assert!(
        container.contains("test"),
        "refusing to restart {container}: only a throwaway Home Assistant"
    );
    let Some(mut rig) = Rig::new().await else {
        return;
    };
    let (entities, _) = rig.owner("owner").await;
    let sensor = entities
        .sensor(rig.oid("restart_probe"))
        .name("Restart probe")
        .declare()
        .await
        .expect("declared");
    sensor.set(7).await.expect("set");
    let id = entity_id("sensor", &rig, "restart_probe");
    rig.expect_state(&id, "7").await;

    let status = rig.plain("status-watch").await;
    let mut births = status
        .subscribe("homeassistant/status")
        .await
        .expect("subscribe");
    let _ = births.retained().await;
    let mut spy = rig.spy().await;

    let podman = std::env::var("CRABODE_TEST_PODMAN").unwrap_or_else(|_| "podman".into());
    let output = std::process::Command::new(&podman)
        .args(["restart", &container])
        .output()
        .expect("running podman");
    assert!(
        output.status.success(),
        "podman restart {container}: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let restart_wait = Duration::from_secs(240);
    let mut seen = Vec::new();
    timeout(restart_wait, async {
        loop {
            let message = births
                .next()
                .await
                .expect("the status stream is open")
                .expect("not lagged");
            let payload = String::from_utf8_lossy(&message.payload).into_owned();
            seen.push(payload.clone());
            if payload == "online" && !message.retain {
                return;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no birth message from Home Assistant; saw {seen:?}"));

    let config_topic = format!("homeassistant/sensor/{}/config", rig.oid("restart_probe"));
    let state_topic = format!("{}/{}/state", rig.base(), rig.oid("restart_probe"));
    let mut republished = Vec::new();
    for _ in 0..3 {
        republished.extend(spy.drain(Duration::from_secs(2)).await);
    }
    let topics: Vec<&str> = republished
        .iter()
        .map(|(topic, _)| topic.as_str())
        .collect();
    assert!(topics.contains(&config_topic.as_str()), "{topics:?}");
    assert!(topics.contains(&state_topic.as_str()), "{topics:?}");

    rig.ha = timeout(restart_wait, async {
        loop {
            if let Ok(ha) = HaClient::connect(&rig.env.url, &rig.env.token).await {
                return ha;
            }
            sleep(Duration::from_secs(2)).await;
        }
    })
    .await
    .expect("Home Assistant answers again");
    timeout(restart_wait, async {
        loop {
            if let Some(state) = rig.state(&id).await
                && state["state"] == "7"
            {
                return;
            }
            sleep(Duration::from_millis(500)).await;
        }
    })
    .await
    .expect("the entity is back in Home Assistant with its state");

    sensor.set(8).await.expect("set");
    rig.expect_state(&id, "8").await;

    sensor.remove().await.expect("remove");
    wait("the entity to be deleted", || async {
        rig.state(&id).await.is_none().then_some(())
    })
    .await;
    rig.finish(&entities).await;
}

// ---------------------------------------------------------------------------------------
// Devices whose entities are announced together.

fn porch(rig: &Rig) -> Device {
    Device::new(format!("{}-device-porch", rig.run))
        .name(format!("Porch {}", rig.run))
        .manufacturer("Example")
}

/// What Home Assistant logged at warning level or above about this run.
async fn complaints(rig: &Rig) -> Vec<String> {
    rig.ws("system_log/list", Value::Null)
        .await
        .as_array()
        .expect("a list")
        .iter()
        .filter(|entry| entry.to_string().contains(&rig.run))
        .map(ToString::to_string)
        .collect()
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn device_discovery() {
    let Some(rig) = Rig::new().await else { return };
    let (entities, _) = rig.owner("owner").await;
    let porch = entities
        .device(rig.oid("porch"), porch(&rig))
        .expect("a device");
    let pump = porch
        .switch("pump")
        .name("Pump")
        .declare()
        .await
        .expect("declared");
    let probe = porch
        .sensor("probe")
        .name("Probe")
        .device_class("temperature")
        .unit_of_measurement("°C")
        .declare()
        .await
        .expect("declared");

    let pump_entry = rig.find(pump.unique_id()).await;
    let probe_entry = rig.find(probe.unique_id()).await;
    let pump_id = format!("switch.{}_porch_pump", rig.run);
    let probe_id = format!("sensor.{}_porch_probe", rig.run);
    assert_eq!(pump_entry["entity_id"], pump_id);
    assert_eq!(probe_entry["entity_id"], probe_id);
    assert_eq!(pump_entry["device_id"], probe_entry["device_id"]);
    let device = device_of(&rig, &pump_entry).await;
    assert_eq!(device["name"], format!("Porch {}", rig.run));
    assert_eq!(
        device["identifiers"],
        json!([["mqtt", format!("{}-device-porch", rig.run)]])
    );

    probe.set(21.5).await.expect("set");
    let state = rig.expect_state(&probe_id, "21.5").await;
    assert_eq!(
        state["attributes"]["friendly_name"],
        format!("Porch {} Probe", rig.run)
    );
    pump.set(false).await.expect("set");
    rig.expect_state(&pump_id, "off").await;
    let commands = pump.commands();
    rig.service("switch", "turn_on", &pump_id, json!({})).await;
    assert!(next(&commands).await);
    drop(commands);

    // One declared later joins the device, and the others are not disturbed.
    let door = porch
        .binary_sensor("door")
        .declare()
        .await
        .expect("declared");
    let door_entry = rig.find(door.unique_id()).await;
    assert_eq!(door_entry["device_id"], pump_entry["device_id"]);
    probe.set(22).await.expect("set");
    rig.expect_state(&probe_id, "22").await;

    // Removing one component removes its entity only.
    probe.remove().await.expect("remove");
    wait("the probe to be deleted", || async {
        (rig.state(&probe_id).await.is_none() && rig.registered(probe.unique_id()).await.is_none())
            .then_some(())
    })
    .await;
    assert!(rig.registered(pump.unique_id()).await.is_some());
    pump.set(true).await.expect("set");
    rig.expect_state(&pump_id, "on").await;

    // Removing the device removes the rest, and the device.
    porch.remove().await.expect("remove");
    wait("the rest to be deleted", || async {
        (rig.registered(pump.unique_id()).await.is_none()
            && rig.registered(door.unique_id()).await.is_none())
        .then_some(())
    })
    .await;
    let device_id = pump_entry["device_id"].clone();
    wait("the device to be deleted", || async {
        rig.devices()
            .await
            .iter()
            .all(|device| device["id"] != device_id)
            .then_some(())
    })
    .await;
    assert_eq!(complaints(&rig).await, [] as [String; 0]);
    rig.finish(&entities).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn entities_announced_alone_move_into_a_device_and_stay_the_same_entities() {
    let Some(rig) = Rig::new().await else { return };
    // An earlier version of the program: entities on topics of their own.
    let (before, _) = rig.owner("before").await;
    let pump = before
        .switch(rig.oid("pump"))
        .name("Pump")
        .device(porch(&rig))
        .declare()
        .await
        .expect("declared");
    let probe = before
        .sensor(rig.oid("probe"))
        .name("Probe")
        .device(porch(&rig))
        .declare()
        .await
        .expect("declared");
    let pump_entry = rig.find(pump.unique_id()).await;
    let probe_entry = rig.find(probe.unique_id()).await;
    let pump_id = entity_id("switch", &rig, "pump");
    let probe_id = entity_id("sensor", &rig, "probe");
    probe.set(20).await.expect("set");
    rig.expect_state(&probe_id, "20").await;
    // Settings made in Home Assistant, which must survive the move.
    rig.ws(
        "config/entity_registry/update",
        json!({"entity_id": probe_id, "name": "Kept name"}),
    )
    .await;
    let (pump_unique, probe_unique) = (pump.unique_id().to_owned(), probe.unique_id().to_owned());
    drop((pump, probe));
    let _ = before.shutdown().await;

    // The new version: the same entities as components of the device.
    let (after, _) = rig.owner("after").await;
    let device = after
        .device(rig.oid("porch"), porch(&rig))
        .expect("a device");
    let pump = device
        .switch(rig.oid("pump"))
        .name("Pump")
        .unique_id(&pump_unique)
        .declare()
        .await
        .expect("declared");
    let probe = device
        .sensor(rig.oid("probe"))
        .name("Probe")
        .unique_id(&probe_unique)
        .declare()
        .await
        .expect("declared");

    probe.set(21).await.expect("set");
    rig.expect_state(&probe_id, "21").await;
    pump.set(true).await.expect("set");
    rig.expect_state(&pump_id, "on").await;
    let commands = pump.commands();
    rig.service("switch", "turn_off", &pump_id, json!({})).await;
    assert!(!next(&commands).await);
    drop(commands);
    for (unique_id, before) in [(&pump_unique, &pump_entry), (&probe_unique, &probe_entry)] {
        let entry = rig.registered(unique_id).await.expect("still registered");
        assert_eq!(entry["id"], before["id"], "the same registry entry");
        assert_eq!(entry["entity_id"], before["entity_id"]);
        assert_eq!(entry["device_id"], before["device_id"]);
    }
    assert_eq!(
        rig.registered(&probe_unique).await.unwrap()["name"],
        "Kept name"
    );
    let entries: Vec<_> = rig
        .registry()
        .await
        .into_iter()
        .filter(|entry| {
            entry["entity_id"]
                .as_str()
                .is_some_and(|id| id.contains(&rig.run))
        })
        .collect();
    assert_eq!(entries.len(), 2, "no second entity: {entries:?}");

    // The old topics are cleared.
    let client = rig.plain("check").await;
    let mut sub = client
        .subscribe("homeassistant/#")
        .await
        .expect("subscribe");
    let left: Vec<String> = sub
        .retained()
        .await
        .into_iter()
        .map(|message| message.topic)
        .filter(|topic| topic.contains(&rig.run) && !topic.contains("/device/"))
        .collect();
    drop(sub);
    let _ = client.shutdown(None).await;
    assert_eq!(left, [] as [String; 0]);
    assert_eq!(complaints(&rig).await, [] as [String; 0]);

    device.remove().await.expect("remove");
    wait("the entities to be deleted", || async {
        (rig.registered(&pump_unique).await.is_none()
            && rig.registered(&probe_unique).await.is_none())
        .then_some(())
    })
    .await;
    rig.finish(&after).await;
}

#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn an_entity_without_a_device_moves_into_one_and_stays_the_same_entity() {
    let Some(rig) = Rig::new().await else { return };
    let (before, _) = rig.owner("before").await;
    let probe = before
        .sensor(rig.oid("lonely"))
        .name("Lonely")
        .declare()
        .await
        .expect("declared");
    let entry = rig.find(probe.unique_id()).await;
    assert!(entry["device_id"].is_null(), "{entry}");
    let probe_id = entity_id("sensor", &rig, "lonely");
    probe.set(5).await.expect("set");
    rig.expect_state(&probe_id, "5").await;
    let unique = probe.unique_id().to_owned();
    drop(probe);
    let _ = before.shutdown().await;

    let (after, _) = rig.owner("after").await;
    let device = after
        .device(rig.oid("porch"), porch(&rig))
        .expect("a device");
    let probe = device
        .sensor(rig.oid("lonely"))
        .name("Lonely")
        .unique_id(&unique)
        .declare()
        .await
        .expect("declared");
    probe.set(6).await.expect("set");
    rig.expect_state(&probe_id, "6").await;
    let moved = wait("the entity on the device", || async {
        rig.registered(&unique)
            .await
            .filter(|entry| !entry["device_id"].is_null())
    })
    .await;
    assert_eq!(moved["id"], entry["id"], "the same registry entry");
    assert_eq!(moved["entity_id"], entry["entity_id"]);
    sleep(Duration::from_secs(3)).await;
    assert!(
        rig.registered(&unique).await.is_some(),
        "still there after the old topic was cleared"
    );
    assert_eq!(complaints(&rig).await, [] as [String; 0]);

    device.remove().await.expect("remove");
    wait("the entity to be deleted", || async {
        rig.registered(&unique).await.is_none().then_some(())
    })
    .await;
    rig.finish(&after).await;
}

/// Run last (the names sort it there): nothing of the runs is left in the entity registry, the
/// device registry or on the broker.
#[tokio::test]
#[ignore = "needs a throwaway Home Assistant and broker, see the module documentation"]
async fn zz_the_instance_is_left_clean() {
    let Some(rig) = Rig::new().await else { return };
    let left: Vec<_> = rig
        .registry()
        .await
        .into_iter()
        .filter(|entry| entry["platform"] == "mqtt")
        .map(|entry| entry["entity_id"].clone())
        .collect();
    assert!(left.is_empty(), "entities left over: {left:?}");
    let devices: Vec<_> = rig
        .devices()
        .await
        .into_iter()
        .filter(|device| device.to_string().contains("-device"))
        .collect();
    assert!(devices.is_empty(), "devices left over: {devices:?}");
    let client = rig.plain("clean-check").await;
    let mut sub = client.subscribe("#").await.expect("subscribe");
    let retained = sub.retained().await;
    let ours: Vec<_> = retained
        .iter()
        .filter(|message| {
            message.topic.starts_with("crabode-test/")
                || message.topic.starts_with("homeassistant/")
        })
        .map(|message| message.topic.clone())
        .collect();
    assert!(ours.is_empty(), "retained messages left over: {ours:?}");
}
