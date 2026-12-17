//! What an automation does through its `Ha`: waits, service calls, dry-run mode and the
//! store, end to end through the runtime and a `FakeHa`, on the paused clock. Every entity
//! and value is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crabode_runtime::call::{Outcome, ServiceErrorKind};
use crabode_runtime::entity::{BinarySensor, Light};
use crabode_runtime::runtime::{BoxError, RunError};
use crabode_runtime::service::ServiceCall;
use crabode_runtime::testing::{CallReply, FakeHa};
use crabode_runtime::{Ha, Runtime, Store};
use serde_json::json;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

const PORCH: Light = Light::new("light.porch");
const STUDIO: Light = Light::new("light.studio");
const PORCH_MOTION: BinarySensor = BinarySensor::new("binary_sensor.porch_motion");

/// The time a test gets, on the paused clock: a test that hangs gets here at once.
const LIMIT: Duration = Duration::from_secs(24 * 3600);

async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

struct Running {
    stop: oneshot::Sender<()>,
    run: JoinHandle<Result<(), RunError>>,
}

fn start(runtime: Runtime) -> Running {
    let (stop, stopped) = oneshot::channel::<()>();
    Running {
        stop,
        run: tokio::spawn(runtime.run_until(stopped)),
    }
}

impl Running {
    async fn shut_down(self) {
        drop(self.stop);
        self.run
            .await
            .expect("the task of the runtime")
            .expect("a clean shutdown");
    }
}

fn turn(light: Light, service: &str) -> ServiceCall {
    ServiceCall::new("light", service).target(light)
}

/// A home with a porch light that does what it is told, and a motion sensor.
fn home() -> FakeHa {
    let fake = FakeHa::new();
    fake.set_state(PORCH, "off", json!({}));
    fake.set_state(STUDIO, "off", json!({}));
    fake.set_state(PORCH_MOTION, "off", json!({"device_class": "motion"}));
    fake.on_call(|call, home| {
        if call.domain == "light" {
            let state = if call.service == "turn_on" {
                "on"
            } else {
                "off"
            };
            for light in call.entity_ids() {
                home.update_state(light, state);
            }
        }
        CallReply::Done
    });
    fake
}

/// The light is on while there is motion and for two minutes after.
async fn porch_light(ha: Ha) -> Result<(), BoxError> {
    loop {
        ha.wait_until(PORCH_MOTION.on()).await;
        ha.call(&turn(PORCH, "turn_on")).await?;
        ha.wait_until(PORCH_MOTION.off())
            .for_at_least(Duration::from_secs(120))
            .await;
        ha.call(&turn(PORCH, "turn_off")).await?;
    }
}

#[tokio::test(start_paused = true)]
async fn an_automation_waits_holds_and_calls_through_its_handle() {
    within(async {
        let fake = home();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("porch_light", porch_light)
            .build()
            .expect("a runtime");
        let running = start(runtime);

        // Nothing moves: nothing is called.
        fake.wait_until_subscribed().await;
        fake.settle().await;
        assert_eq!(fake.calls(), []);

        fake.update_state(PORCH_MOTION, "on");
        let call = fake.expect_call("light", "turn_on").await;
        assert_eq!(call.target, json!({"entity_id": ["light.porch"]}));

        // Motion that stops and comes back within the two minutes starts the hold over.
        fake.update_state(PORCH_MOTION, "off");
        tokio::time::sleep(Duration::from_secs(100)).await;
        fake.update_state(PORCH_MOTION, "on");
        fake.settle().await;
        let still = Instant::now();
        fake.update_state(PORCH_MOTION, "off");
        fake.expect_call("light", "turn_off").await;
        assert_eq!(still.elapsed(), Duration::from_secs(120));

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_wait_does_not_return_when_the_generation_ends() {
    within(async {
        let fake = home();
        let returned = Arc::new(AtomicUsize::new(0));
        let starts = Arc::new(AtomicUsize::new(0));
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("waiting", {
                let (returned, starts) = (Arc::clone(&returned), Arc::clone(&starts));
                move |ha: Ha| {
                    let (returned, starts) = (Arc::clone(&returned), Arc::clone(&starts));
                    async move {
                        starts.fetch_add(1, Ordering::SeqCst);
                        ha.wait_until(PORCH_MOTION.on()).await;
                        returned.fetch_add(1, Ordering::SeqCst);
                        Ok::<(), BoxError>(())
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        fake.wait_until_subscribed().await;
        fake.settle().await;
        assert_eq!(starts.load(Ordering::SeqCst), 1);

        // The connection breaks while it waits: the wait is cancelled, not answered, and
        // the automation waits again in the next generation.
        fake.drop_connection();
        tokio::time::sleep(Duration::from_secs(5)).await;
        fake.settle().await;
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        assert_eq!(returned.load(Ordering::SeqCst), 0);

        fake.update_state(PORCH_MOTION, "on");
        fake.settle().await;
        assert_eq!(returned.load(Ordering::SeqCst), 1);

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn in_dry_run_mode_the_automation_runs_and_nothing_is_sent() {
    within(async {
        let fake = home();
        let (outcomes, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .dry_run(true)
            .automation("porch_light", move |ha: Ha| {
                let outcomes = outcomes.clone();
                async move {
                    assert!(ha.is_dry_run());
                    ha.wait_until(PORCH_MOTION.on()).await;
                    let outcome = ha.call(&turn(PORCH, "turn_on")).await?;
                    // A service that answers cannot be answered without being sent, and
                    // a query is sent all the same.
                    let forecast = ServiceCall::new("weather", "get_forecasts");
                    let refused = ha
                        .call_for_response(&forecast)
                        .await
                        .expect_err("not sent in dry-run mode");
                    let answer = ha.query(&forecast).await?;
                    drop(outcomes.send((outcome, refused.kind().clone(), answer)));
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        fake.wait_until_subscribed().await;
        fake.respond_to_next_call(json!({"forecast": []}));

        fake.update_state(PORCH_MOTION, "on");
        let (outcome, refused, answer) = seen.recv().await.expect("the automation's report");
        assert_eq!(outcome, Outcome::DryRun);
        assert_eq!(refused, ServiceErrorKind::DryRun);
        assert_eq!(answer, json!({"forecast": []}));

        // The one frame that went out is the query: the light was never called.
        fake.settle().await;
        let calls = fake.take_calls();
        assert_eq!(calls.len(), 1, "{calls:?}");
        assert!(calls[0].is("weather", "get_forecasts"));
        assert_eq!(fake.state(PORCH).expect("the porch light").state, "off");

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_store_is_per_automation_and_outlives_the_generation() {
    within(async {
        let fake = home();
        let store = Store::in_memory();
        let (reports, mut seen) = mpsc::unbounded_channel();
        // Counts its own starts in its store, and says what it found.
        let counting = move |ha: Ha| {
            let reports = reports.clone();
            async move {
                let before: u32 = ha.store().get("starts")?.unwrap_or(0);
                ha.store().set("starts", &(before + 1)).await?;
                ha.shared_store().set("last", ha.name()).await?;
                drop(reports.send((ha.name().to_owned(), before)));
                Ok::<(), BoxError>(())
            }
        };
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .store(store.clone())
            .automation("first", counting.clone())
            .automation("second", counting)
            .build()
            .expect("a runtime");
        let running = start(runtime);

        // Each automation has its own "starts": both find none.
        let mut found = vec![seen.recv().await, seen.recv().await];
        found.sort();
        assert_eq!(
            found,
            [
                Some(("first".to_owned(), 0)),
                Some(("second".to_owned(), 0))
            ]
        );

        // After a reconnect each finds its own count again.
        fake.drop_connection();
        let mut found = vec![seen.recv().await, seen.recv().await];
        found.sort();
        assert_eq!(
            found,
            [
                Some(("first".to_owned(), 1)),
                Some(("second".to_owned(), 1))
            ]
        );
        fake.settle().await;

        // The runtime's store is the one that was given, with a part per automation.
        assert_eq!(store.scoped("first").get::<u32>("starts").unwrap(), Some(2));
        assert_eq!(
            store.scoped("second").get::<u32>("starts").unwrap(),
            Some(2)
        );
        assert_eq!(store.get::<u32>("starts").unwrap(), None);
        assert!(store.get::<String>("last").unwrap().is_some());

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_automation_tells_its_own_changes_from_someone_elses_across_a_reconnect() {
    within(async {
        let fake = home();
        let (reports, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            // Turns the porch light on once, in the first generation only.
            .automation("switcher", |ha: Ha| async move {
                if ha.generation() == 1 {
                    ha.call(&turn(PORCH, "turn_on")).await?;
                }
                Ok::<(), BoxError>(())
            })
            // Reports every change of the two lights and whether the program made it.
            .automation("observer", move |ha: Ha| {
                let reports = reports.clone();
                async move {
                    let mut lights = ha.watch([PORCH.id(), STUDIO.id()]);
                    while let Some(Ok(change)) = lights.next().await {
                        let own = ha.caller().is_own_settled(&change).await;
                        let _ = reports.send((ha.generation(), change.entity, own));
                    }
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        assert_eq!(seen.recv().await, Some((1, PORCH.id(), true)));
        // Someone else turns the studio light on.
        fake.update_state(STUDIO, "on");
        assert_eq!(seen.recv().await, Some((1, STUDIO.id(), false)));

        // After a reconnect, a late change that still carries the context of the call
        // made in the first generation is recognised: the memory is the runtime's.
        let context = fake
            .state(PORCH)
            .expect("the porch light")
            .context
            .id
            .expect("the context of the call");
        fake.drop_connection();
        tokio::time::sleep(Duration::from_secs(5)).await;
        fake.wait_until_subscribed().await;
        fake.send_entities_event(json!({"c": {"light.porch": {"+": {
            "a": {"brightness": 200},
            "c": context,
            "lu": 1_797_500_100.0,
        }}}}));
        assert_eq!(seen.recv().await, Some((2, PORCH.id(), true)));

        running.shut_down().await;
    })
    .await;
}
