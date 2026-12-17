//! `Caller` against a scripted Home Assistant: a real WebSocket server inside the test, over
//! an in-memory pipe. Every entity, id and value is made up.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value
)]

use std::future::Future;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use crabode_client::{Client, Refusal};
use crabode_runtime::call::{Caller, CallerOptions, Mode, Outcome, ServiceError, ServiceErrorKind};
use crabode_runtime::entity::{EntityId, Light};
use crabode_runtime::service::{Map, ResponseKind, Service, ServiceCall, Target, codegen};
use crabode_runtime::{Change, LiveStates, RawState};
use serde_json::{Value, json};
use tracing::Level;

use support::{FakeHa, event, refusal, success};

/// The scripted server: the idea of the helper in `crabode-client`'s tests, cut down to what
/// these tests need.
mod support {
    use crabode_client::{Client, ClientOptions};
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use tokio::io::DuplexStream;
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::Message;

    const TOKEN: &str = "test-token";
    const VERSION: &str = "2026.12.0";

    /// The server side of one connection. The test says what it sends and checks what
    /// arrives.
    pub(crate) struct FakeHa {
        ws: WebSocketStream<DuplexStream>,
    }

    impl FakeHa {
        /// A client and its server, authenticated, over an in-memory pipe. The client sends
        /// no pings: every frame the server sees is one a test caused.
        pub(crate) async fn connect() -> (Client, FakeHa) {
            // Before anything under test can log: see `logs`.
            crate::logs::install();
            let (client_end, server_end) = tokio::io::duplex(64 * 1024);
            let server = async {
                let ws = tokio_tungstenite::accept_async(server_end)
                    .await
                    .expect("the WebSocket handshake");
                let mut ha = FakeHa { ws };
                ha.authenticate().await;
                ha
            };
            let options = ClientOptions::default().with_ping_interval(None);
            let client = Client::connect_over_with(client_end, TOKEN, options);
            let (client, ha) = tokio::join!(client, server);
            (client.expect("connecting"), ha)
        }

        /// Sends one frame.
        pub(crate) async fn send(&mut self, frame: Value) {
            self.ws
                .send(Message::text(frame.to_string()))
                .await
                .expect("sending to the client");
        }

        /// The next command from the client.
        pub(crate) async fn receive(&mut self) -> Value {
            loop {
                let frame = self.ws.next().await.expect("the client hung up");
                if let Message::Text(text) = frame.expect("reading from the client") {
                    return serde_json::from_str(text.as_str()).expect("JSON from the client");
                }
            }
        }

        /// The next command from the client, as its id and the rest of it.
        pub(crate) async fn receive_command(&mut self) -> (u64, Value) {
            let mut command = self.receive().await;
            let id = command
                .as_object_mut()
                .and_then(|command| command.remove("id"))
                .and_then(|id| id.as_u64())
                .expect("a command with an id");
            (id, command)
        }

        /// Takes the next command, answers it with `result`, and returns it without its id.
        pub(crate) async fn answer(&mut self, result: Value) -> Value {
            let (id, command) = self.receive_command().await;
            self.send(success(id, result)).await;
            command
        }

        /// Closes the connection with a closing handshake.
        pub(crate) async fn close(mut self) {
            self.ws.close(None).await.expect("closing");
            // Read until the client has answered, so that it sees a clean close.
            while let Some(Ok(_)) = self.ws.next().await {}
        }

        async fn authenticate(&mut self) {
            self.send(json!({"type": "auth_required", "ha_version": VERSION}))
                .await;
            assert_eq!(
                self.receive().await,
                json!({"type": "auth", "access_token": TOKEN})
            );
            self.send(json!({"type": "auth_ok", "ha_version": VERSION}))
                .await;
            let (id, features) = self.receive_command().await;
            assert_eq!(features["type"], "supported_features");
            self.send(success(id, Value::Null)).await;
        }
    }

    pub(crate) fn success(id: u64, result: Value) -> Value {
        json!({"id": id, "type": "result", "success": true, "result": result})
    }

    pub(crate) fn refusal(id: u64, code: &str, message: &str) -> Value {
        json!({
            "id": id,
            "type": "result",
            "success": false,
            "error": {"code": code, "message": message},
        })
    }

    pub(crate) fn event(id: u64, payload: Value) -> Value {
        json!({"id": id, "type": "event", "event": payload})
    }
}

/// What the code under test logs, kept for the test to read.
///
/// One `tracing` subscriber for the whole test program stores every event with its fields
/// as text, and a test reads the events of its own thread (a test and the tasks it spawns
/// run on one thread, which no other test shares). It is installed before any test talks to
/// its server, by [`FakeHa::connect`].
///
/// A subscriber per test, set for its thread, would be simpler and loses events: `tracing`
/// decides once per log statement whether anyone listens, and while at most one subscriber
/// is alive it asks the thread that gets to the statement first, which may be a test
/// without one. For the same reason the one subscriber is there before the first statement
/// is reached on any thread.
mod logs {
    use std::collections::BTreeMap;
    use std::fmt::Debug;
    use std::sync::{Mutex, OnceLock};
    use std::thread::ThreadId;

    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Level, Metadata, Subscriber};

    /// One logged event. The text of the event is the field `message`.
    #[derive(Debug, Clone)]
    pub(crate) struct Line {
        pub level: Level,
        pub fields: BTreeMap<String, String>,
    }

    impl Line {
        pub(crate) fn field(&self, name: &str) -> Option<&str> {
            self.fields.get(name).map(String::as_str)
        }
    }

    static LINES: Mutex<Vec<(ThreadId, Line)>> = Mutex::new(Vec::new());

    /// The events of one test.
    pub(crate) struct Capture {
        thread: ThreadId,
    }

    /// Makes sure the subscriber is there. Every thread that gets past this logs into it.
    pub(crate) fn install() {
        static INSTALLED: OnceLock<()> = OnceLock::new();
        INSTALLED.get_or_init(|| {
            tracing::subscriber::set_global_default(Keeper)
                .expect("no other subscriber in this test program");
        });
    }

    /// What this test logs, from its start on.
    pub(crate) fn capture() -> Capture {
        install();
        Capture {
            thread: std::thread::current().id(),
        }
    }

    impl Capture {
        /// The events of this test with this text, in the order they were logged.
        pub(crate) fn with_message(&self, message: &str) -> Vec<Line> {
            let lines = LINES.lock().expect("the lines");
            lines
                .iter()
                .filter(|(thread, line)| {
                    *thread == self.thread && line.field("message") == Some(message)
                })
                .map(|(_, line)| line.clone())
                .collect()
        }
    }

    struct Fields<'a>(&'a mut BTreeMap<String, String>);

    impl Visit for Fields<'_> {
        fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
            self.0.insert(field.name().to_owned(), format!("{value:?}"));
        }

        fn record_str(&mut self, field: &Field, value: &str) {
            self.0.insert(field.name().to_owned(), value.to_owned());
        }
    }

    struct Keeper;

    impl Subscriber for Keeper {
        fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _span: &Attributes<'_>) -> Id {
            Id::from_u64(1)
        }

        fn record(&self, _span: &Id, _values: &Record<'_>) {}

        fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

        fn event(&self, event: &Event<'_>) {
            let mut fields = BTreeMap::new();
            event.record(&mut Fields(&mut fields));
            let line = Line {
                level: *event.metadata().level(),
                fields,
            };
            let thread = std::thread::current().id();
            LINES.lock().expect("the lines").push((thread, line));
        }

        fn enter(&self, _span: &Id) {}

        fn exit(&self, _span: &Id) {}
    }
}

// ---------------------------------------------------------------------------------------------
// The services of the tests, written as generated code writes them
// ---------------------------------------------------------------------------------------------

const PORCH: Light = Light::new("light.porch");
const STUDIO: Light = Light::new("light.studio");
const USER: &str = "5f0c0a8e2d7b4c1b9a3e6d2f1c0b9a8e";

/// `light.turn_on`: never answers.
struct TurnOn {
    target: Target,
    brightness_pct: Option<f64>,
    transition: Option<f64>,
}

impl TurnOn {
    fn new(target: Target) -> Self {
        Self {
            target,
            brightness_pct: None,
            transition: None,
        }
    }

    fn brightness_pct(mut self, value: impl Into<f64>) -> Self {
        self.brightness_pct = Some(value.into());
        self
    }

    fn transition(mut self, value: impl Into<f64>) -> Self {
        self.transition = Some(value.into());
        self
    }
}

impl Service for TurnOn {
    const DOMAIN: &'static str = "light";
    const SERVICE: &'static str = "turn_on";
    const RESPONSE: ResponseKind = ResponseKind::None;

    fn target(&self) -> Option<&Target> {
        Some(&self.target)
    }

    fn data(&self) -> Map<String, Value> {
        let mut data = Map::new();
        codegen::put_some(&mut data, "brightness_pct", &self.brightness_pct);
        codegen::put_some(&mut data, "transition", &self.transition);
        data
    }
}

/// `weather.get_forecasts`: only works when asked for its answer.
struct GetForecasts {
    target: Target,
}

impl Service for GetForecasts {
    const DOMAIN: &'static str = "weather";
    const SERVICE: &'static str = "get_forecasts";
    const RESPONSE: ResponseKind = ResponseKind::Required;

    fn target(&self) -> Option<&Target> {
        Some(&self.target)
    }

    fn data(&self) -> Map<String, Value> {
        let mut data = Map::new();
        codegen::put(&mut data, "type", "daily");
        data
    }
}

/// `garden.water`: a made-up service without a target that answers when asked.
struct Water {
    minutes: f64,
}

impl Service for Water {
    const DOMAIN: &'static str = "garden";
    const SERVICE: &'static str = "water";
    const RESPONSE: ResponseKind = ResponseKind::Optional;

    fn target(&self) -> Option<&Target> {
        None
    }

    fn data(&self) -> Map<String, Value> {
        let mut data = Map::new();
        codegen::put(&mut data, "minutes", &self.minutes);
        data
    }
}

fn porch_on() -> TurnOn {
    TurnOn::new(Target::new().entity(PORCH)).brightness_pct(50)
}

fn forecasts() -> GetForecasts {
    GetForecasts {
        target: Target::new().entity(EntityId::new("weather.home")),
    }
}

/// The frame of [`porch_on`], without its id.
fn porch_on_frame() -> Value {
    json!({
        "type": "call_service",
        "domain": "light",
        "service": "turn_on",
        "service_data": {"brightness_pct": 50},
        "target": {"entity_id": ["light.porch"]},
    })
}

/// The result of a `call_service` command, as Home Assistant sends it.
fn context(id: &str) -> Value {
    json!({"context": {"id": id, "parent_id": null, "user_id": USER}})
}

/// A change of the porch light whose new state has this context.
fn change(id: Option<&str>, parent_id: Option<&str>) -> Change {
    let mut state = RawState::new("on");
    state.context.id = id.map(str::to_owned);
    state.context.parent_id = parent_id.map(str::to_owned);
    Change {
        entity: PORCH.id(),
        old: Some(Arc::new(RawState::new("off"))),
        new: Some(Arc::new(state)),
    }
}

fn change_by(id: &str) -> Change {
    change(Some(id), None)
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// The time a test gets.
const LIMIT: Duration = Duration::from_secs(20);

/// Runs a test with a time limit, so that a regression fails instead of hanging.
async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

/// The same for a test on the paused clock, which may move it by hours: when such a test
/// hangs, the clock runs to this limit at once.
async fn within_a_paused_day<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(24 * 60 * 60), test)
        .await
        .expect("the test did not finish in time")
}

async fn live() -> (Caller, FakeHa, Client) {
    let (client, ha) = FakeHa::connect().await;
    (Caller::new(client.clone(), Mode::Live), ha, client)
}

async fn dry_run() -> (Caller, FakeHa, Client) {
    let (client, ha) = FakeHa::connect().await;
    (Caller::new(client.clone(), Mode::DryRun), ha, client)
}

/// Checks that nothing was sent since the last frame the server read: a marker command is
/// sent now, and it is the next thing the server sees.
async fn nothing_was_sent(client: &Client, ha: &mut FakeHa) {
    let (marker, command) =
        tokio::join!(client.call("marker", Value::Null), ha.answer(Value::Null));
    marker.expect("the marker");
    assert_eq!(command, json!({"type": "marker"}), "a frame was sent");
}

/// Sends a call and answers it with `result`. Returns what the call returned and the frame
/// the server saw, without its id.
async fn exchange<T>(
    call: impl Future<Output = Result<T, ServiceError>>,
    ha: &mut FakeHa,
    result: Value,
) -> (Result<T, ServiceError>, Value) {
    tokio::join!(call, ha.answer(result))
}

/// Polls a future once.
async fn poll_once<F: Future>(mut future: Pin<&mut F>) -> Poll<F::Output> {
    std::future::poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await
}

fn kind(result: Result<impl std::fmt::Debug, ServiceError>) -> ServiceErrorKind {
    result.expect_err("the call fails").kind().clone()
}

// ---------------------------------------------------------------------------------------------
// The frame, and what comes back
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_typed_call_is_one_call_service_frame_and_returns_its_context() {
    within(async {
        let (caller, mut ha, _client) = live().await;
        assert_eq!(caller.mode(), Mode::Live);
        assert!(!caller.is_dry_run());

        let (outcome, frame) = exchange(
            caller.call(&porch_on()),
            &mut ha,
            context("01JG0000000000000000000001"),
        )
        .await;
        assert_eq!(frame, porch_on_frame());
        let outcome = outcome.expect("the call");
        assert_eq!(
            outcome,
            Outcome::Sent {
                context: Some("01JG0000000000000000000001".to_owned())
            }
        );
        assert!(outcome.was_sent());
        assert_eq!(outcome.context_id(), Some("01JG0000000000000000000001"));
    })
    .await;
}

#[tokio::test]
async fn target_data_and_return_response_are_only_in_the_frame_when_there_is_something() {
    within(async {
        let (caller, mut ha, _client) = live().await;

        // By hand, with nothing: the domain and the service.
        let reload = ServiceCall::new("script", "reload");
        let (outcome, frame) = exchange(caller.call(&reload), &mut ha, context("c1")).await;
        assert_eq!(
            frame,
            json!({"type": "call_service", "domain": "script", "service": "reload"})
        );
        assert_eq!(outcome.expect("the call").context_id(), Some("c1"));

        // By hand, with data and without a target.
        let notify = ServiceCall::new("notify", "mobile_app_tablet")
            .data(json!({"message": "The washer is done"}))
            .field("title", "Laundry");
        let (outcome, frame) = exchange(caller.call(&notify), &mut ha, context("c2")).await;
        assert_eq!(
            frame,
            json!({
                "type": "call_service",
                "domain": "notify",
                "service": "mobile_app_tablet",
                "service_data": {"message": "The washer is done", "title": "Laundry"},
            })
        );
        assert!(outcome.expect("the call").was_sent());

        // By hand, with a target of several kinds and without data.
        let off = ServiceCall::new("light", "turn_off").target(
            Target::new()
                .entities([PORCH, STUDIO])
                .area(crabode_runtime::AreaId::new("attic")),
        );
        let (outcome, frame) = exchange(caller.call(&off), &mut ha, context("c3")).await;
        assert_eq!(
            frame,
            json!({
                "type": "call_service",
                "domain": "light",
                "service": "turn_off",
                "target": {"entity_id": ["light.porch", "light.studio"], "area_id": ["attic"]},
            })
        );
        assert!(outcome.expect("the call").was_sent());

        // Typed, without a target, with data.
        let (outcome, frame) =
            exchange(caller.call(&Water { minutes: 2.5 }), &mut ha, context("c4")).await;
        assert_eq!(
            frame,
            json!({
                "type": "call_service",
                "domain": "garden",
                "service": "water",
                "service_data": {"minutes": 2.5},
            })
        );
        assert!(outcome.expect("the call").was_sent());
    })
    .await;
}

#[tokio::test]
async fn the_answer_of_a_service_is_asked_for_and_returned() {
    within(async {
        let (caller, mut ha, _client) = live().await;
        let forecast = json!({"weather.home": {"forecast": [{"temperature": 4.5}]}});
        let mut result = context("01JG0000000000000000000002");
        result["response"] = forecast.clone();
        let asked = json!({
            "type": "call_service",
            "domain": "weather",
            "service": "get_forecasts",
            "service_data": {"type": "daily"},
            "target": {"entity_id": ["weather.home"]},
            "return_response": true,
        });

        // A service that only works when asked: asked whichever way it is called.
        let (answer, frame) = exchange(
            caller.call_for_response(&forecasts()),
            &mut ha,
            result.clone(),
        )
        .await;
        assert_eq!(frame, asked);
        assert_eq!(answer.expect("the answer"), forecast);

        let (answer, frame) = exchange(caller.query(&forecasts()), &mut ha, result.clone()).await;
        assert_eq!(frame, asked);
        assert_eq!(answer.expect("the answer"), forecast);

        let (outcome, frame) = exchange(caller.call(&forecasts()), &mut ha, result.clone()).await;
        assert_eq!(frame, asked);
        assert_eq!(
            outcome.expect("the call").context_id(),
            Some("01JG0000000000000000000002")
        );

        // A service that answers when asked: the method decides.
        let water = Water { minutes: 3.0 };
        let (outcome, frame) = exchange(caller.call(&water), &mut ha, context("c1")).await;
        assert_eq!(
            frame,
            json!({
                "type": "call_service",
                "domain": "garden",
                "service": "water",
                "service_data": {"minutes": 3},
            })
        );
        assert!(outcome.expect("the call").was_sent());

        let mut watered = context("c2");
        watered["response"] = json!({"litres": 12});
        let (answer, frame) = exchange(caller.call_for_response(&water), &mut ha, watered).await;
        assert_eq!(
            frame,
            json!({
                "type": "call_service",
                "domain": "garden",
                "service": "water",
                "service_data": {"minutes": 3},
                "return_response": true,
            })
        );
        assert_eq!(answer.expect("the answer"), json!({"litres": 12}));

        // By hand: asked when it was built that way, and when the method says so.
        let by_hand = ServiceCall::new("weather", "get_forecasts")
            .target(EntityId::new("weather.home"))
            .field("type", "daily");
        let (answer, frame) =
            exchange(caller.call_for_response(&by_hand), &mut ha, result.clone()).await;
        assert_eq!(frame, asked);
        assert_eq!(answer.expect("the answer"), forecast);

        let (outcome, frame) = exchange(
            caller.call(&by_hand.clone().return_response(true)),
            &mut ha,
            result.clone(),
        )
        .await;
        assert_eq!(frame, asked);
        assert!(outcome.expect("the call").was_sent());

        let (outcome, frame) = exchange(caller.call(&by_hand), &mut ha, context("c3")).await;
        assert_eq!(frame.get("return_response"), None);
        assert!(outcome.expect("the call").was_sent());
    })
    .await;
}

#[tokio::test]
async fn a_reply_without_a_context_or_without_the_answer() {
    within(async {
        let (caller, mut ha, _client) = live().await;

        // Not what Home Assistant sends, but the call did happen.
        let (outcome, _) = exchange(caller.call(&porch_on()), &mut ha, Value::Null).await;
        assert_eq!(outcome.expect("the call"), Outcome::Sent { context: None });

        // The short form of a context, as states have it.
        let (outcome, _) = exchange(
            caller.call(&porch_on()),
            &mut ha,
            json!({"context": "01JG0000000000000000000003"}),
        )
        .await;
        assert_eq!(
            outcome.expect("the call").context_id(),
            Some("01JG0000000000000000000003")
        );
        assert!(caller.is_own(&change_by("01JG0000000000000000000003")));

        // Asked for an answer, and the reply has none: the call happened all the same.
        let (answer, _) = exchange(
            caller.call_for_response(&forecasts()),
            &mut ha,
            context("01JG0000000000000000000004"),
        )
        .await;
        let error = answer.expect_err("no answer");
        assert_eq!(error.kind(), &ServiceErrorKind::NoResponse);
        assert!(!error.not_sent());
        assert!(!error.outcome_unknown());
        assert!(caller.is_own(&change_by("01JG0000000000000000000004")));
    })
    .await;
}

#[tokio::test]
async fn calls_are_sent_in_the_order_they_are_first_polled() {
    within(async {
        let (caller, mut ha, _client) = live().await;
        let first = caller.call(&porch_on());
        let second = caller.call(&ServiceCall::new("script", "reload"));
        let third = caller.call(&Water { minutes: 1.0 });
        // Made in one order, polled in another: nothing is sent before the first poll.
        let (third, first, second, services) = tokio::join!(third, first, second, async {
            let mut services = Vec::new();
            for n in 0..3 {
                let frame = ha.answer(context(&format!("c{n}"))).await;
                services.push(frame["service"].as_str().expect("a service").to_owned());
            }
            services
        });
        assert_eq!(services, ["water", "turn_on", "reload"]);
        assert_eq!(third.expect("the call").context_id(), Some("c0"));
        assert_eq!(first.expect("the call").context_id(), Some("c1"));
        assert_eq!(second.expect("the call").context_id(), Some("c2"));
    })
    .await;
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_refusal_comes_back_with_its_code_and_message() {
    within(async {
        let (caller, mut ha, _client) = live().await;
        let (outcome, frame) = tokio::join!(caller.call(&porch_on()), async {
            let (id, frame) = ha.receive_command().await;
            ha.send(refusal(
                id,
                "service_validation_error",
                "Validation error: the porch light cannot do that",
            ))
            .await;
            frame
        });
        assert_eq!(frame, porch_on_frame());
        let error = outcome.expect_err("refused");
        assert_eq!(
            error.kind(),
            &ServiceErrorKind::Refused(Refusal::new(
                "service_validation_error",
                "Validation error: the porch light cannot do that"
            ))
        );
        assert_eq!(error.domain(), "light");
        assert_eq!(error.service(), "turn_on");
        assert_eq!(error.service_id(), "light.turn_on");
        assert!(!error.not_sent());
        assert!(!error.outcome_unknown());
        assert_eq!(
            error.to_string(),
            "light.turn_on: Home Assistant refused the call: Validation error: the porch light \
             cannot do that (service_validation_error)"
        );

        // The same for a call that asks for an answer.
        let (answer, _) = tokio::join!(caller.query(&forecasts()), async {
            let (id, frame) = ha.receive_command().await;
            ha.send(refusal(
                id,
                "not_found",
                "Service weather.get_forecasts not found.",
            ))
            .await;
            frame
        });
        assert_eq!(
            kind(answer),
            ServiceErrorKind::Refused(Refusal::new(
                "not_found",
                "Service weather.get_forecasts not found."
            ))
        );

        // The connection is as good as before.
        let (outcome, _) = exchange(caller.call(&porch_on()), &mut ha, context("c1")).await;
        assert!(outcome.expect("the call").was_sent());
    })
    .await;
}

#[tokio::test]
async fn a_connection_that_ends_before_the_reply_leaves_the_outcome_unknown() {
    within(async {
        let (caller, mut ha, client) = live().await;
        let (outcome, frame) = tokio::join!(caller.call(&porch_on()), async {
            let (_id, frame) = ha.receive_command().await;
            ha.close().await;
            frame
        });
        // Home Assistant got the call, and nobody knows what it did with it.
        assert_eq!(frame, porch_on_frame());
        let error = outcome.expect_err("no reply");
        assert_eq!(error.kind(), &ServiceErrorKind::OutcomeUnknown);
        assert!(error.outcome_unknown());
        assert!(!error.not_sent());
        assert_eq!(
            error.to_string(),
            "light.turn_on: the connection ended before the reply: the call may or may not \
             have happened"
        );

        // From here on nothing is sent.
        client.closed().await;
        let error = caller.call(&porch_on()).await.expect_err("closed");
        assert_eq!(error.kind(), &ServiceErrorKind::NotSent);
    })
    .await;
}

#[tokio::test]
async fn a_connection_that_is_dropped_before_the_reply_leaves_the_outcome_unknown() {
    within(async {
        let (caller, mut ha, _client) = live().await;
        let (answer, ()) = tokio::join!(caller.call_for_response(&forecasts()), async {
            ha.receive_command().await;
            // No closing handshake: the pipe is gone.
            drop(ha);
        });
        assert_eq!(kind(answer), ServiceErrorKind::OutcomeUnknown);
    })
    .await;
}

#[tokio::test]
async fn a_closed_client_sends_nothing() {
    within(async {
        let (caller, ha, client) = live().await;
        client.close();
        client.closed().await;
        drop(ha);

        let error = caller.call(&porch_on()).await.expect_err("closed");
        assert_eq!(error.kind(), &ServiceErrorKind::NotSent);
        assert!(error.not_sent());
        assert!(!error.outcome_unknown());
        assert_eq!(
            error.to_string(),
            "light.turn_on: not sent: the connection is closed"
        );
        assert_eq!(
            kind(caller.call_for_response(&forecasts()).await),
            ServiceErrorKind::NotSent
        );
        assert_eq!(
            kind(caller.query(&forecasts()).await),
            ServiceErrorKind::NotSent
        );
        // A call that failed is no longer in flight: nothing waits for it.
        assert!(!caller.is_own_settled(&change_by("c1")).await);
    })
    .await;
}

// ---------------------------------------------------------------------------------------------
// What is refused or skipped before anything is sent
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn an_empty_target_is_skipped_and_nothing_is_sent() {
    within(async {
        for (caller, mut ha, client) in [live().await, dry_run().await] {
            let none_on: Vec<Light> = Vec::new();
            let typed = TurnOn::new(Target::new().entities(none_on.iter().copied()));
            assert_eq!(
                caller.call(&typed).await.expect("skipped"),
                Outcome::EmptyTarget
            );
            let by_hand = ServiceCall::new("light", "turn_off").target(&none_on);
            let outcome = caller.call(&by_hand).await.expect("skipped");
            assert_eq!(outcome, Outcome::EmptyTarget);
            assert!(!outcome.was_sent());
            assert_eq!(outcome.context_id(), None);

            // A call for an answer has none to give.
            let nowhere = GetForecasts {
                target: Target::new(),
            };
            for answer in [
                caller.call_for_response(&nowhere).await,
                caller.query(&nowhere).await,
            ] {
                let error = answer.expect_err("no answer");
                assert_eq!(error.kind(), &ServiceErrorKind::EmptyTarget);
                assert!(error.not_sent());
                assert_eq!(
                    error.to_string(),
                    "weather.get_forecasts: not sent: the target is empty, so there is no answer"
                );
            }
            nothing_was_sent(&client, &mut ha).await;
        }
    })
    .await;
}

#[tokio::test]
async fn a_number_that_is_not_one_is_an_error_and_nothing_is_sent() {
    within(async {
        for (caller, mut ha, client) in [live().await, dry_run().await] {
            let error = caller
                .call(&porch_on().brightness_pct(f64::NAN))
                .await
                .expect_err("a NaN");
            assert_eq!(
                error.kind(),
                &ServiceErrorKind::NullFields {
                    fields: vec!["brightness_pct".to_owned()]
                }
            );
            assert!(error.not_sent());
            assert!(!error.outcome_unknown());
            assert_eq!(
                error.to_string(),
                "light.turn_on: not sent: the field `brightness_pct` is not a number (NaN or \
                 infinite) or null"
            );

            // Every such field is named, in the order of the data.
            let error = caller
                .call(
                    &porch_on()
                        .brightness_pct(f64::INFINITY)
                        .transition(f64::NEG_INFINITY),
                )
                .await
                .expect_err("two infinities");
            assert_eq!(
                error.kind(),
                &ServiceErrorKind::NullFields {
                    fields: vec!["brightness_pct".to_owned(), "transition".to_owned()]
                }
            );
            assert_eq!(
                error.to_string(),
                "light.turn_on: not sent: the fields `brightness_pct`, `transition` are not a \
                 number (NaN or infinite) or null"
            );

            // By hand, and for an answer: the same. The mistake is reported even when the
            // target is empty, so that it does not depend on what happens to be on.
            let by_hand = ServiceCall::new("garden", "water").field("minutes", Value::Null);
            for answer in [
                caller.call_for_response(&by_hand).await,
                caller.query(&by_hand).await,
            ] {
                assert_eq!(
                    kind(answer),
                    ServiceErrorKind::NullFields {
                        fields: vec!["minutes".to_owned()]
                    }
                );
            }
            let nowhere = TurnOn::new(Target::new()).brightness_pct(f64::NAN);
            assert!(matches!(
                kind(caller.call(&nowhere).await),
                ServiceErrorKind::NullFields { .. }
            ));
            nothing_was_sent(&client, &mut ha).await;
        }
    })
    .await;
}

// ---------------------------------------------------------------------------------------------
// Dry-run mode
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn dry_run_logs_every_call_and_sends_none() {
    within(async {
        let capture = logs::capture();

        let (caller, mut ha, client) = dry_run().await;
        assert_eq!(caller.mode(), Mode::DryRun);
        assert!(caller.is_dry_run());

        let outcome = caller.call(&porch_on()).await.expect("logged");
        assert_eq!(outcome, Outcome::DryRun);
        assert!(!outcome.was_sent());
        assert_eq!(outcome.context_id(), None);
        assert_eq!(
            caller
                .call(&ServiceCall::new("script", "reload"))
                .await
                .expect("logged"),
            Outcome::DryRun
        );
        // A service that only works when asked, called without reading its answer.
        assert_eq!(
            caller.call(&forecasts()).await.expect("logged"),
            Outcome::DryRun
        );
        // A call for its answer has none to give.
        let error = caller
            .call_for_response(&Water { minutes: 2.5 })
            .await
            .expect_err("no answer in a dry run");
        assert_eq!(error.kind(), &ServiceErrorKind::DryRun);
        assert!(error.not_sent());
        assert!(!error.outcome_unknown());
        assert_eq!(
            error.to_string(),
            "garden.water: not sent (dry run), so there is no answer"
        );

        nothing_was_sent(&client, &mut ha).await;

        let lines = capture.with_message("dry run: service call not sent");
        assert_eq!(lines.len(), 4, "{lines:#?}");
        for line in &lines {
            assert_eq!(line.level, Level::INFO);
        }
        let fields = |line: &logs::Line| {
            let mut fields = line.fields.clone();
            fields.remove("message");
            fields.into_iter().collect::<Vec<_>>()
        };
        let text = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            fields(&lines[0]),
            text(&[
                ("data", r#"{"brightness_pct":50}"#),
                ("domain", "light"),
                ("return_response", "false"),
                ("service", "turn_on"),
                ("target", r#"{"entity_id":["light.porch"]}"#),
            ])
        );
        // No target: no such field.
        assert_eq!(
            fields(&lines[1]),
            text(&[
                ("data", "{}"),
                ("domain", "script"),
                ("return_response", "false"),
                ("service", "reload"),
            ])
        );
        assert_eq!(
            fields(&lines[2]),
            text(&[
                ("data", r#"{"type":"daily"}"#),
                ("domain", "weather"),
                ("return_response", "true"),
                ("service", "get_forecasts"),
                ("target", r#"{"entity_id":["weather.home"]}"#),
            ])
        );
        assert_eq!(
            fields(&lines[3]),
            text(&[
                ("data", r#"{"minutes":2.5}"#),
                ("domain", "garden"),
                ("return_response", "true"),
                ("service", "water"),
            ])
        );

        // Nothing was sent, so nothing is the program's own.
        assert!(!caller.is_own_settled(&change_by("c1")).await);
    })
    .await;
}

#[tokio::test]
async fn a_query_is_sent_in_dry_run_mode_too() {
    within(async {
        let capture = logs::capture();

        let (caller, mut ha, client) = dry_run().await;
        let forecast = json!({"weather.home": {"forecast": []}});
        let mut result = context("01JG0000000000000000000005");
        result["response"] = forecast.clone();

        let (answer, frame) = exchange(caller.query(&forecasts()), &mut ha, result.clone()).await;
        assert_eq!(
            frame,
            json!({
                "type": "call_service",
                "domain": "weather",
                "service": "get_forecasts",
                "service_data": {"type": "daily"},
                "target": {"entity_id": ["weather.home"]},
                "return_response": true,
            })
        );
        assert_eq!(answer.expect("the answer"), forecast);

        // By hand as well.
        let by_hand = ServiceCall::new("garden", "moisture");
        let (answer, frame) = exchange(caller.query(&by_hand), &mut ha, result).await;
        assert_eq!(
            frame,
            json!({
                "type": "call_service",
                "domain": "garden",
                "service": "moisture",
                "return_response": true,
            })
        );
        assert_eq!(answer.expect("the answer"), forecast);

        // The same call through `call_for_response` is not sent.
        assert_eq!(
            kind(caller.call_for_response(&forecasts()).await),
            ServiceErrorKind::DryRun
        );
        nothing_was_sent(&client, &mut ha).await;

        // A query is not logged as "not sent".
        assert_eq!(
            capture.with_message("dry run: service call not sent").len(),
            1
        );
        assert_eq!(capture.with_message("calling service").len(), 2);
    })
    .await;
}

#[tokio::test]
async fn live_mode_logs_below_info_level() {
    within(async {
        let capture = logs::capture();

        let (caller, mut ha, _client) = live().await;
        let (outcome, _) = exchange(caller.call(&porch_on()), &mut ha, context("c1")).await;
        assert!(outcome.expect("the call").was_sent());
        let none_on: Vec<Light> = Vec::new();
        let skipped = ServiceCall::new("light", "turn_off").target(&none_on);
        assert_eq!(
            caller.call(&skipped).await.expect("skipped"),
            Outcome::EmptyTarget
        );

        let sent = capture.with_message("calling service");
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].level, Level::DEBUG);
        assert_eq!(sent[0].field("domain"), Some("light"));
        assert_eq!(sent[0].field("service"), Some("turn_on"));
        assert_eq!(sent[0].field("data"), Some(r#"{"brightness_pct":50}"#));
        assert_eq!(
            sent[0].field("target"),
            Some(r#"{"entity_id":["light.porch"]}"#)
        );
        let done = capture.with_message("service call carried out");
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].level, Level::DEBUG);
        assert_eq!(done[0].field("context"), Some("c1"));
        let skipped = capture.with_message("service call skipped: its target is empty");
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].level, Level::DEBUG);
        assert_eq!(skipped[0].field("service"), Some("turn_off"));
        assert!(
            capture
                .with_message("dry run: service call not sent")
                .is_empty()
        );
    })
    .await;
}

// ---------------------------------------------------------------------------------------------
// Whose change was it
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn a_change_with_the_context_of_a_sent_call_is_the_programs_own() {
    within(async {
        let (caller, mut ha, _client) = live().await;
        // Before any call, nothing is.
        assert!(!caller.is_own(&change_by("01JG000000000000000000000A")));

        let (outcome, _) = exchange(
            caller.call(&porch_on()),
            &mut ha,
            context("01JG000000000000000000000A"),
        )
        .await;
        assert!(outcome.expect("the call").was_sent());

        // The reply came first: the change is recognised when it comes.
        let own = change_by("01JG000000000000000000000A");
        assert!(caller.is_own(&own));
        assert!(caller.is_own_settled(&own).await);
        assert!(caller.is_own_context(&own.new.as_ref().expect("a state").context));
        // Every clone knows.
        assert!(caller.clone().is_own(&own));

        // Something a script or an automation did that the call started.
        let child = change(
            Some("01JG000000000000000000000B"),
            Some("01JG000000000000000000000A"),
        );
        assert!(caller.is_own(&child));
        assert!(caller.is_own_settled(&child).await);

        // Someone else's: another context, another parent, or none at all.
        for other in [
            change_by("01JG000000000000000000000C"),
            change(
                Some("01JG000000000000000000000C"),
                Some("01JG000000000000000000000D"),
            ),
            change(None, None),
        ] {
            assert!(!caller.is_own(&other));
            assert!(!caller.is_own_settled(&other).await);
        }

        // A removal has no new state, and so no context.
        let removal = Change {
            entity: PORCH.id(),
            old: own.new.clone(),
            new: None,
        };
        assert!(!caller.is_own(&removal));
        assert!(!caller.is_own_settled(&removal).await);

        // A call that asked for an answer is remembered like any other.
        let mut result = context("01JG000000000000000000000E");
        result["response"] = json!({});
        let (answer, _) = exchange(caller.query(&forecasts()), &mut ha, result).await;
        answer.expect("the answer");
        assert!(caller.is_own(&change_by("01JG000000000000000000000E")));
    })
    .await;
}

#[tokio::test]
async fn a_change_that_comes_before_the_reply_is_recognised_once_the_reply_is_there() {
    within(async {
        let (caller, mut ha, _client) = live().await;
        let call = tokio::spawn(caller.call(&porch_on()));
        let (id, frame) = ha.receive_command().await;
        assert_eq!(frame, porch_on_frame());

        // The change is here, and the reply is not: nobody knows the context yet.
        let own = change_by("01JG000000000000000000000A");
        let other = change_by("01JG000000000000000000000B");
        assert!(!caller.is_own(&own));
        assert!(!caller.is_own(&other));
        // The answer that waits does wait, for both: either could be the call's.
        let mut own_settled = pin!(caller.is_own_settled(&own));
        let mut other_settled = pin!(caller.is_own_settled(&other));
        assert!(poll_once(own_settled.as_mut()).await.is_pending());
        assert!(poll_once(other_settled.as_mut()).await.is_pending());

        ha.send(success(id, context("01JG000000000000000000000A")))
            .await;
        assert!(own_settled.await);
        assert!(!other_settled.await);
        assert!(caller.is_own(&own));
        assert!(!caller.is_own(&other));
        let outcome = call.await.expect("the task").expect("the call");
        assert_eq!(outcome.context_id(), Some("01JG000000000000000000000A"));
    })
    .await;
}

#[tokio::test]
async fn only_calls_that_were_started_before_the_question_are_waited_for() {
    within(async {
        let (caller, mut ha, _client) = live().await;
        let first = tokio::spawn(caller.call(&porch_on()));
        let (first_id, _) = ha.receive_command().await;

        let other = change_by("01JG000000000000000000000B");
        let mut settled = pin!(caller.is_own_settled(&other));
        assert!(poll_once(settled.as_mut()).await.is_pending());

        // A call that is started after the question cannot have caused that change.
        let second = tokio::spawn(caller.call(&ServiceCall::new("script", "reload")));
        let (second_id, _) = ha.receive_command().await;
        assert!(poll_once(settled.as_mut()).await.is_pending());

        ha.send(success(first_id, context("01JG000000000000000000000A")))
            .await;
        // The second call is still in flight, and the answer is there.
        assert!(!settled.await);
        assert!(first.await.expect("the task").expect("the call").was_sent());

        // Asked now, the second one counts.
        let mut settled = pin!(caller.is_own_settled(&other));
        assert!(poll_once(settled.as_mut()).await.is_pending());
        ha.send(success(second_id, context("01JG000000000000000000000B")))
            .await;
        assert!(settled.await);
        assert!(
            second
                .await
                .expect("the task")
                .expect("the call")
                .was_sent()
        );
    })
    .await;
}

#[tokio::test]
async fn a_call_that_fails_in_flight_is_not_waited_for_any_longer() {
    within(async {
        // Refused.
        let (caller, mut ha, _client) = live().await;
        let call = tokio::spawn(caller.call(&porch_on()));
        let (id, _) = ha.receive_command().await;
        let change = change_by("01JG000000000000000000000A");
        let mut settled = pin!(caller.is_own_settled(&change));
        assert!(poll_once(settled.as_mut()).await.is_pending());
        ha.send(refusal(
            id,
            "home_assistant_error",
            "The porch light did not answer",
        ))
        .await;
        assert!(!settled.await);
        assert!(matches!(
            kind(call.await.expect("the task")),
            ServiceErrorKind::Refused(_)
        ));

        // The connection ends.
        let (caller, mut ha, _client) = live().await;
        let call = tokio::spawn(caller.call(&porch_on()));
        ha.receive_command().await;
        let mut settled = pin!(caller.is_own_settled(&change));
        assert!(poll_once(settled.as_mut()).await.is_pending());
        ha.close().await;
        assert!(!settled.await);
        assert_eq!(
            kind(call.await.expect("the task")),
            ServiceErrorKind::OutcomeUnknown
        );
    })
    .await;
}

#[tokio::test]
async fn a_call_whose_future_was_dropped_is_still_tracked_to_its_reply() {
    within(async {
        let (caller, mut ha, _client) = live().await;
        let mut call = Box::pin(caller.call(&porch_on()));
        // As in a `select!` that goes another way after the call was sent.
        let (id, frame) = tokio::select! {
            biased;
            _ = &mut call => panic!("no reply was sent"),
            command = ha.receive_command() => command,
        };
        assert_eq!(frame, porch_on_frame());
        drop(call);

        let own = change_by("01JG000000000000000000000A");
        assert!(!caller.is_own(&own));
        let mut settled = pin!(caller.is_own_settled(&own));
        assert!(poll_once(settled.as_mut()).await.is_pending());
        ha.send(success(id, context("01JG000000000000000000000A")))
            .await;
        assert!(settled.await);
        assert!(caller.is_own(&own));
    })
    .await;
}

#[tokio::test]
async fn a_call_that_is_never_polled_sends_nothing_and_is_not_in_flight() {
    within(async {
        let (caller, mut ha, client) = live().await;
        let call = caller.call(&porch_on());
        assert!(!caller.is_own_settled(&change_by("c1")).await);
        drop(call);
        nothing_was_sent(&client, &mut ha).await;
    })
    .await;
}

#[tokio::test]
async fn the_reply_and_the_change_in_either_order_through_live_states() {
    within(async {
        let (client, mut ha) = FakeHa::connect().await;
        let (states, subscription) = tokio::join!(LiveStates::start(&client), async {
            let (id, command) = ha.receive_command().await;
            assert_eq!(command, json!({"type": "subscribe_entities"}));
            ha.send(success(id, Value::Null)).await;
            ha.send(event(
                id,
                json!({"a": {"light.porch": {
                    "s": "off", "a": {}, "c": "01JG0000000000000000000000", "lc": 1_797_500_000.0,
                }}}),
            ))
            .await;
            id
        });
        let states = states.expect("starting");
        let mut changes = states.changes();
        let caller = Caller::new(client, Mode::Live);
        let porch = |state: &str, context: &str, at: f64| {
            json!({"c": {"light.porch": {"+": {
                "s": state,
                "lc": at,
                "c": {"id": context, "parent_id": null, "user_id": USER},
            }}}})
        };

        // The service writes the state while it runs: the change is sent before the reply.
        let call = tokio::spawn(caller.call(&porch_on()));
        let (id, _) = ha.receive_command().await;
        ha.send(event(
            subscription,
            porch("on", "01JG000000000000000000000A", 1_797_500_001.0),
        ))
        .await;
        let change = changes.next().await.expect("a change").expect("not lagged");
        assert!(change.state_changed());
        assert!(!caller.is_own(&change));
        let mut settled = pin!(caller.is_own_settled(&change));
        assert!(poll_once(settled.as_mut()).await.is_pending());
        ha.send(success(id, context("01JG000000000000000000000A")))
            .await;
        assert!(settled.await);
        assert!(call.await.expect("the task").expect("the call").was_sent());
        assert!(caller.is_own(&change));

        // The device reports later: the reply is sent before the change.
        let off = ServiceCall::new("light", "turn_off").target(PORCH);
        let (outcome, _) = exchange(
            caller.call(&off),
            &mut ha,
            context("01JG000000000000000000000B"),
        )
        .await;
        assert!(outcome.expect("the call").was_sent());
        ha.send(event(
            subscription,
            porch("off", "01JG000000000000000000000B", 1_797_500_002.0),
        ))
        .await;
        let change = changes.next().await.expect("a change").expect("not lagged");
        assert!(caller.is_own(&change));
        assert!(caller.is_own_settled(&change).await);

        // Someone uses the switch on the wall.
        ha.send(event(
            subscription,
            porch("on", "01JG000000000000000000000C", 1_797_500_003.0),
        ))
        .await;
        let change = changes.next().await.expect("a change").expect("not lagged");
        assert!(!caller.is_own(&change));
        assert!(!caller.is_own_settled(&change).await);
        // The state itself can be asked, too.
        let state = states.get_raw(PORCH.id()).expect("the porch light");
        assert!(!caller.is_own_context(&state.context));
    })
    .await;
}

#[tokio::test]
async fn only_the_newest_contexts_are_remembered() {
    within(async {
        let (client, mut ha) = FakeHa::connect().await;
        let caller = Caller::with_options(client, CallerOptions::default().with_own_contexts(2));
        for id in ["c1", "c2", "c3"] {
            let (outcome, _) = exchange(caller.call(&porch_on()), &mut ha, context(id)).await;
            assert_eq!(outcome.expect("the call").context_id(), Some(id));
        }
        assert!(!caller.is_own(&change_by("c1")));
        assert!(!caller.is_own_settled(&change_by("c1")).await);
        assert!(caller.is_own(&change_by("c2")));
        assert!(caller.is_own(&change_by("c3")));

        // None at all.
        let (client, mut ha) = FakeHa::connect().await;
        let caller = Caller::with_options(client, CallerOptions::default().with_own_contexts(0));
        let (outcome, _) = exchange(caller.call(&porch_on()), &mut ha, context("c1")).await;
        assert_eq!(outcome.expect("the call").context_id(), Some("c1"));
        assert!(!caller.is_own(&change_by("c1")));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_context_is_forgotten_after_its_lifetime() {
    within_a_paused_day(async {
        let (client, mut ha) = FakeHa::connect().await;
        let options = CallerOptions::default()
            .with_mode(Mode::Live)
            .with_own_context_lifetime(Duration::from_secs(600));
        let caller = Caller::with_options(client, options);

        let (outcome, _) = exchange(caller.call(&porch_on()), &mut ha, context("c1")).await;
        assert!(outcome.expect("the call").was_sent());
        tokio::time::advance(Duration::from_secs(300)).await;
        let (outcome, _) = exchange(caller.call(&porch_on()), &mut ha, context("c2")).await;
        assert!(outcome.expect("the call").was_sent());

        tokio::time::advance(Duration::from_secs(299)).await;
        assert!(caller.is_own(&change_by("c1")));
        assert!(caller.is_own(&change_by("c2")));
        tokio::time::advance(Duration::from_secs(1)).await;
        // Ten minutes after its reply.
        assert!(!caller.is_own(&change_by("c1")));
        assert!(!caller.is_own_settled(&change_by("c1")).await);
        assert!(!caller.is_own(&change(Some("c9"), Some("c1"))));
        assert!(caller.is_own(&change_by("c2")));
        tokio::time::advance(Duration::from_secs(300)).await;
        assert!(!caller.is_own(&change_by("c2")));

        // The default is an hour.
        let (client, mut ha) = FakeHa::connect().await;
        let caller = Caller::new(client, Mode::Live);
        let (outcome, _) = exchange(caller.call(&porch_on()), &mut ha, context("c3")).await;
        assert!(outcome.expect("the call").was_sent());
        tokio::time::advance(Duration::from_secs(3599)).await;
        assert!(caller.is_own(&change_by("c3")));
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(!caller.is_own(&change_by("c3")));
    })
    .await;
}

#[tokio::test]
async fn a_caller_on_a_new_connection_keeps_the_mode_and_the_memory() {
    within(async {
        let (client, mut ha) = FakeHa::connect().await;
        let caller = Caller::new(client.clone(), Mode::Live);
        let (outcome, _) = exchange(caller.call(&porch_on()), &mut ha, context("c1")).await;
        assert!(outcome.expect("the call").was_sent());
        ha.close().await;
        client.closed().await;

        let (client, mut ha) = FakeHa::connect().await;
        let reconnected = caller.with_client(client.clone());
        assert_eq!(reconnected.mode(), Mode::Live);
        assert!(reconnected.is_own(&change_by("c1")));
        let (outcome, _) = exchange(reconnected.call(&porch_on()), &mut ha, context("c2")).await;
        assert!(outcome.expect("the call").was_sent());
        // One memory: the old handle knows the new call too. It still has no connection.
        assert!(caller.is_own(&change_by("c2")));
        assert_eq!(
            kind(caller.call(&porch_on()).await),
            ServiceErrorKind::NotSent
        );

        let dry = Caller::new(client.clone(), Mode::DryRun).with_client(client);
        assert!(dry.is_dry_run());
        assert!(!dry.is_own(&change_by("c1")));
    })
    .await;
}

/// The errors of a call are errors of the runtime, so `?` works in an automation.
#[tokio::test]
async fn a_service_error_is_a_runtime_error() {
    async fn turn_on(caller: &Caller) -> Result<Outcome, crabode_runtime::Error> {
        Ok(caller.call(&porch_on().brightness_pct(f64::NAN)).await?)
    }
    within(async {
        let (caller, _ha, _client) = live().await;
        let error = turn_on(&caller).await.expect_err("a NaN");
        assert!(
            matches!(&error, crabode_runtime::Error::Call(error) if error.not_sent()),
            "{error:?}"
        );
        assert_eq!(
            error.to_string(),
            "light.turn_on: not sent: the field `brightness_pct` is not a number (NaN or \
             infinite) or null"
        );
    })
    .await;
}

/// The futures of a caller can be handed to another thread, and do not borrow the call.
#[test]
fn the_futures_are_send_and_own_what_they_need() {
    fn assert_send<T: Send>(_: &T) {}
    fn check(caller: &Caller, change: &Change) {
        let call = caller.call(&porch_on());
        let answer = caller.call_for_response(&forecasts());
        let query = caller.query(&ServiceCall::new("garden", "moisture"));
        assert_send(&call);
        assert_send(&answer);
        assert_send(&query);
        assert_send(&caller.is_own_settled(change));
        assert_send(caller);
    }
    // Nothing to run: this only has to compile.
    let _ = check;
}
