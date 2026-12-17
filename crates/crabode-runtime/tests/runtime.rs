//! The runtime against `FakeHa`: generations, the supervisor, `Ha`, on the paused clock.
//! Every entity and value is made up.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::manual_assert
)]

use std::collections::BTreeMap;
use std::future::{Future, pending};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crabode_client::{CallError, Client, ClientOptions, ConnectError};
use crabode_runtime::entity::{Light, Sensor};
use crabode_runtime::runtime::{Backoff, BoxError, BuildError, RunError};
use crabode_runtime::testing::FakeHa;
use crabode_runtime::{Ha, Runtime};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

const PORCH: Light = Light::new("light.porch");
const GARAGE: Light = Light::new("light.garage");
const ATTIC_TEMPERATURE: Sensor<f64> = Sensor::new("sensor.attic_temperature");

/// The time a test gets, on the paused clock: a test that hangs gets here at once.
const LIMIT: Duration = Duration::from_secs(24 * 3600);

/// What the automations of these tests return.
type Outcome = Result<(), BoxError>;

/// Runs a test with a time limit, so that a regression fails instead of hanging.
async fn within<T>(test: impl Future<Output = T>) -> T {
    tokio::time::timeout(LIMIT, test)
        .await
        .expect("the test did not finish in time")
}

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// A runtime that is running, and the way to stop it.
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
    /// Asks the runtime to shut down and waits until it has.
    async fn shut_down(self) -> Result<(), RunError> {
        drop(self.stop);
        self.run.await.expect("the task of the runtime")
    }
}

/// Something shared between an automation and its test.
#[derive(Debug)]
struct Shared<T>(Arc<Mutex<T>>);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T: Default> Default for Shared<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T> Shared<T> {
    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self.0.lock().expect("no test panics under this lock"))
    }
}

impl<T: Clone> Shared<T> {
    fn get(&self) -> T {
        self.with(|value| value.clone())
    }
}

impl<T> Shared<Vec<T>> {
    fn push(&self, value: T) {
        self.with(|values| values.push(value));
    }
}

/// When things happened, in whole milliseconds since the test began.
#[derive(Clone)]
struct Times {
    began: Instant,
    at: Shared<Vec<u64>>,
}

impl Times {
    fn new() -> Self {
        Self {
            began: Instant::now(),
            at: Shared::default(),
        }
    }

    fn now(&self) {
        let millis = self.began.elapsed().as_millis();
        self.at.push(u64::try_from(millis).expect("a short test"));
    }

    fn millis(&self) -> Vec<u64> {
        self.at.get()
    }

    fn count(&self) -> usize {
        self.at.with(|at| at.len())
    }
}

/// Who is alive, by generation: every task of the tests' automations holds a
/// [`Presence`] for as long as it exists.
#[derive(Default)]
struct Census {
    alive: Mutex<BTreeMap<u64, usize>>,
    /// Every time a task of one generation ran while one of another was alive.
    overlaps: Mutex<Vec<String>>,
    /// The generation and the moment of every sign of life.
    signs: Mutex<Vec<(u64, Instant)>>,
}

impl Census {
    fn enter(self: &Arc<Self>, generation: u64) -> Presence {
        *self
            .alive
            .lock()
            .expect("the census")
            .entry(generation)
            .or_default() += 1;
        self.sign_of_life(generation);
        Presence {
            census: Arc::clone(self),
            generation,
        }
    }

    /// A task of `generation` ran just now.
    fn sign_of_life(&self, generation: u64) {
        let alive = self.alive.lock().expect("the census");
        for (other, count) in alive.iter() {
            if *other != generation && *count > 0 {
                self.overlaps.lock().expect("the census").push(format!(
                    "generation {generation} ran while {count} task(s) of generation {other} were alive"
                ));
            }
        }
        self.signs
            .lock()
            .expect("the census")
            .push((generation, Instant::now()));
    }

    fn alive(&self, generation: u64) -> usize {
        let alive = self.alive.lock().expect("the census");
        alive.get(&generation).copied().unwrap_or(0)
    }

    fn overlaps(&self) -> Vec<String> {
        self.overlaps.lock().expect("the census").clone()
    }

    /// The last sign of life of a generation.
    fn last_sign(&self, generation: u64) -> Option<Instant> {
        let signs = self.signs.lock().expect("the census");
        signs
            .iter()
            .filter(|(of, _)| *of == generation)
            .map(|(_, at)| *at)
            .max()
    }

    fn first_sign(&self, generation: u64) -> Option<Instant> {
        let signs = self.signs.lock().expect("the census");
        signs
            .iter()
            .filter(|(of, _)| *of == generation)
            .map(|(_, at)| *at)
            .min()
    }
}

/// One live task. Dropped when the future of the task is dropped.
struct Presence {
    census: Arc<Census>,
    generation: u64,
}

impl Drop for Presence {
    fn drop(&mut self) {
        let mut alive = self.census.alive.lock().expect("the census");
        *alive.get_mut(&self.generation).expect("it entered") -= 1;
    }
}

/// An automation that shows a sign of life every second, itself and from a task it
/// spawned.
async fn living(ha: Ha, census: Arc<Census>) -> Outcome {
    let generation = ha.generation();
    let _presence = census.enter(generation);
    let spawned_presence = census.enter(generation);
    ha.spawn({
        let ha = ha.clone();
        let census = Arc::clone(&census);
        async move {
            let _presence = spawned_presence;
            loop {
                ha.sleep(seconds(1)).await;
                census.sign_of_life(generation);
            }
        }
    });
    loop {
        ha.sleep(seconds(1)).await;
        census.sign_of_life(generation);
    }
}

#[tokio::test(start_paused = true)]
async fn automations_start_after_the_snapshot_and_read_the_states() {
    within(async {
        let fake = FakeHa::new();
        fake.set_time_zone("Pacific/Auckland");
        fake.set_state(PORCH, "on", json!({"brightness": 128}));
        fake.set_state(
            ATTIC_TEMPERATURE,
            "17.5",
            json!({"unit_of_measurement": "°C"}),
        );
        // Enough entities that the snapshot is a large message.
        for n in 0..2000 {
            let entity = crabode_runtime::EntityId::parse(&format!("sensor.cellar_probe_{n}"))
                .expect("an entity id");
            fake.set_state(
                entity,
                "1",
                json!({"friendly_name": format!("Cellar probe {n}")}),
            );
        }

        let (seen, mut reports) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("reader", move |ha: Ha| {
                let seen = seen.clone();
                async move {
                    // The very first thing the automation does: everything is there.
                    let report = (
                        ha.name().to_owned(),
                        ha.generation(),
                        ha.ha_version().to_owned(),
                        ha.time_zone().map(str::to_owned),
                        ha.states().read(crabode_runtime::StateCache::len),
                        ha.get(PORCH)
                            .value()
                            .and_then(crabode_runtime::state::LightState::brightness),
                        ha.get(ATTIC_TEMPERATURE)
                            .value()
                            .map(|attic| *attic.value()),
                        ha.get(GARAGE).is_missing(),
                        ha.get_raw(PORCH.id()).map(|porch| porch.state.clone()),
                        ha.states().is_stale(),
                    );
                    seen.send(report).expect("the test is listening");
                    Outcome::Ok(())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        let report = reports.recv().await.expect("the automation ran");
        assert_eq!(
            report,
            (
                "reader".to_owned(),
                1,
                "2026.12.0".to_owned(),
                Some("Pacific/Auckland".to_owned()),
                2002,
                Some(128),
                Some(17.5),
                true,
                Some("on".to_owned()),
                false,
            )
        );
        fake.settle().await;
        assert_eq!(fake.received("subscribe_entities"), 1);
        assert_eq!(fake.connection_attempts(), 1);
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_dropped_connection_ends_the_generation_and_the_next_starts_fresh() {
    within(async {
        let fake = FakeHa::new();
        fake.update_state(PORCH, "on");
        let census = Arc::new(Census::default());
        let porch_was: Shared<Vec<(u64, String)>> = Shared::default();
        let (leak, mut leaked) = mpsc::unbounded_channel::<Ha>();

        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("living", {
                let census = Arc::clone(&census);
                move |ha| living(ha, Arc::clone(&census))
            })
            .automation("reader", {
                let census = Arc::clone(&census);
                let porch_was = porch_was.clone();
                move |ha: Ha| {
                    let presence = census.enter(ha.generation());
                    let porch_was = porch_was.clone();
                    let leak = leak.clone();
                    async move {
                        let _presence = presence;
                        let porch = ha.get_raw(PORCH.id()).expect("the porch light");
                        porch_was.push((ha.generation(), porch.state.clone()));
                        leak.send(ha.clone()).expect("the test is listening");
                        pending::<Outcome>().await
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        let began = Instant::now();

        tokio::time::sleep(seconds(5)).await;
        fake.settle().await;
        assert_eq!(census.alive(1), 3);
        assert_eq!(porch_was.get(), [(1, "on".to_owned())]);
        let old = leaked.recv().await.expect("the handle of generation 1");

        // The connection breaks, and the porch light changes while nobody is connected.
        fake.drop_connection();
        fake.update_state(PORCH, "off");
        let dropped = Instant::now();
        fake.settle().await;
        // Every task of the generation is gone, before anything else happens: the
        // runtime has not even tried to connect again.
        assert_eq!(census.alive(1), 0);
        assert_eq!(fake.connection_attempts(), 1);
        assert_eq!(census.alive(2), 0);

        tokio::time::sleep(seconds(10)).await;
        // The functions were called again, and saw the world as it is now.
        assert_eq!(census.alive(2), 3);
        assert_eq!(
            porch_was.get(),
            [(1, "on".to_owned()), (2, "off".to_owned())]
        );
        assert_eq!(fake.connection_attempts(), 2);
        // Nothing of generation 1 ran after the drop, and generation 2 began a second
        // later, after the backoff.
        assert!(census.last_sign(1).expect("generation 1 lived") <= dropped);
        assert!(census.last_sign(1).expect("generation 1 lived") >= began + seconds(5));
        assert_eq!(
            census.first_sign(2).expect("generation 2 lives"),
            dropped + seconds(1)
        );
        assert!(census.last_sign(2).expect("generation 2 lives") >= dropped + seconds(9));
        assert_eq!(census.overlaps(), Vec::<String>::new());

        // A handle that was kept beyond its generation: it reads the last states it
        // knew, says that they are stale, sends nothing and spawns nothing.
        assert_eq!(old.generation(), 1);
        assert!(old.states().is_stale());
        assert!(
            old.get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_on)
        );
        let sent = old
            .client()
            .call(
                "call_service",
                json!({"domain": "light", "service": "turn_on"}),
            )
            .await;
        assert_eq!(sent, Err(CallError::NotSent));
        let ran = Arc::new(AtomicBool::new(false));
        let task = old.spawn({
            let ran = Arc::clone(&ran);
            async move { ran.store(true, Ordering::SeqCst) }
        });
        assert!(task.is_finished());
        assert_eq!(task.join().await, None);
        fake.settle().await;
        assert!(!ran.load(Ordering::SeqCst));
        assert_eq!(
            fake.calls(),
            [] as [crabode_runtime::testing::RecordedCall; 0]
        );

        // The handle of generation 2 is another one.
        let new = leaked.recv().await.expect("the handle of generation 2");
        assert_eq!(new.generation(), 2);
        assert!(!new.states().is_stale());
        assert!(
            new.get(PORCH)
                .is_and(crabode_runtime::state::LightState::is_off)
        );

        running.shut_down().await.expect("a clean shutdown");
        assert_eq!(census.alive(2), 0);
        assert_eq!(census.overlaps(), Vec::<String>::new());
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn generations_never_overlap_however_often_the_connection_breaks() {
    within(async {
        let fake = FakeHa::new();
        let census = Arc::new(Census::default());
        let mut builder = Runtime::builder()
            .connector(fake.connector())
            .reconnect_backoff(Backoff::new(Duration::from_millis(50), seconds(1)));
        for name in ["one", "two", "three"] {
            let census = Arc::clone(&census);
            builder = builder.automation(name, move |ha| living(ha, Arc::clone(&census)));
        }
        let running = start(builder.build().expect("a runtime"));

        // Breaks at every kind of moment: right away, while reconnecting, in between.
        for round in 0_u64..40 {
            tokio::time::sleep(Duration::from_millis(round * 137 % 3000)).await;
            match round % 4 {
                0 => fake.drop_connection(),
                1 => fake.restart(),
                2 => fake.send_entities_event(json!({"a": "nonsense"})),
                _ => {
                    fake.finish_startup();
                    fake.drop_connection();
                }
            }
        }
        fake.finish_startup();
        tokio::time::sleep(seconds(30)).await;

        assert_eq!(census.overlaps(), Vec::<String>::new());
        let generations = census
            .signs
            .lock()
            .expect("the census")
            .last()
            .expect("a sign")
            .0;
        assert!(generations >= 10, "only {generations} generations");
        // The last one is alive and whole, every earlier one is gone.
        assert_eq!(census.alive(generations), 6);
        for earlier in 1..generations {
            assert_eq!(census.alive(earlier), 0, "generation {earlier}");
        }
        running.shut_down().await.expect("a clean shutdown");
        assert_eq!(census.alive(generations), 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn while_home_assistant_is_starting_no_automation_runs() {
    within(async {
        let fake = FakeHa::new();
        fake.set_state(PORCH, "on", json!({"brightness": 200}));
        let starts = Times::new();
        // What the automation read of the two lights, at its start and after each change.
        let readings: Shared<Vec<(u64, String, String)>> = Shared::default();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("lights", {
                let starts = starts.clone();
                let readings = readings.clone();
                move |ha: Ha| {
                    let starts = starts.clone();
                    let readings = readings.clone();
                    async move {
                        starts.now();
                        let mut watch = ha.watch([PORCH.id(), GARAGE.id()]);
                        loop {
                            readings.push((
                                ha.generation(),
                                format!("{:?}", watch.get(PORCH).map(|porch| porch.is_on())),
                                format!("{:?}", watch.get(GARAGE).map(|garage| garage.is_on())),
                            ));
                            if watch.next().await.is_none() {
                                return Outcome::Ok(());
                            }
                        }
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        fake.settle().await;
        assert_eq!(starts.millis(), [0]);
        assert_eq!(
            readings.get(),
            [(1, "Value(true)".to_owned(), "Missing".to_owned())]
        );

        // Home Assistant restarts. The porch light's integration has not loaded yet, and
        // the garage light is an entity that takes even longer.
        tokio::time::sleep(seconds(10)).await;
        fake.restart();
        fake.mark_restored(PORCH);
        fake.mark_restored(GARAGE);

        tokio::time::sleep(seconds(60)).await;
        // The runtime is connected and waiting. Nothing was started, the states were
        // not even asked for.
        assert_eq!(fake.connections(), 1);
        assert_eq!(starts.count(), 1);
        assert_eq!(fake.received("subscribe_entities"), 1);
        assert!(fake.received("get_config") > 5);

        // What a client would read meanwhile: not loaded, which is not unavailable.
        let client: Client = fake.connect().await.expect("connecting");
        let states = crabode_runtime::LiveStates::start(&client)
            .await
            .expect("the snapshot");
        assert!(states.get(PORCH).is_not_loaded());
        assert!(!states.get(PORCH).is_unavailable());
        drop((states, client));

        // The startup finishes: the automations start at that moment.
        let finished = Instant::now();
        fake.finish_startup();
        fake.settle().await;
        assert_eq!(starts.count(), 2);
        let started = starts.began + Duration::from_millis(starts.millis()[1]);
        assert_eq!(started, finished);
        // The porch light has its value. The garage light is still only restored, and
        // reads as not loaded, never as unavailable.
        assert_eq!(
            readings.get().last().expect("a reading"),
            &(2, "Value(true)".to_owned(), "NotLoaded".to_owned())
        );

        fake.set_state(GARAGE, "off", json!({}));
        fake.settle().await;
        assert_eq!(
            readings.get().last().expect("a reading"),
            &(2, "Value(true)".to_owned(), "Value(false)".to_owned())
        );
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

/// A runtime with one automation that notes when it is started, against `fake`.
fn noting_starts(fake: &FakeHa) -> (Runtime, Times) {
    let starts = Times::new();
    let runtime = Runtime::builder()
        .connector(fake.connector())
        .automation("idle", {
            let starts = starts.clone();
            move |_ha: Ha| {
                starts.now();
                pending::<Outcome>()
            }
        })
        .build()
        .expect("a runtime");
    (runtime, starts)
}

#[tokio::test(start_paused = true)]
async fn the_end_of_the_startup_is_noticed_by_asking_when_the_event_is_not_allowed() {
    within(async {
        // The event `homeassistant_started` is for administrators only.
        let fake = FakeHa::new();
        fake.refuse_command("subscribe_events", "unauthorized", "Unauthorized");
        fake.restart();
        let (runtime, starts) = noting_starts(&fake);
        let running = start(runtime);

        tokio::time::sleep(seconds(12)).await;
        assert_eq!(starts.count(), 0);
        fake.finish_startup();
        tokio::time::sleep(seconds(10)).await;
        // Asked at 0, 5, 10 and 15 seconds.
        assert_eq!(starts.millis(), [15_000]);
        assert_eq!(fake.received("get_config"), 4);
        assert_eq!(fake.connection_attempts(), 1);
        running.shut_down().await.expect("a clean shutdown");

        // The same when the event is allowed and simply never comes.
        let fake = FakeHa::new();
        fake.restart();
        let (runtime, starts) = noting_starts(&fake);
        let running = start(runtime);
        tokio::time::sleep(seconds(12)).await;
        fake.set_core_state("STARTING");
        tokio::time::sleep(seconds(10)).await;
        assert_eq!(starts.count(), 0);
        fake.set_core_state("RUNNING");
        tokio::time::sleep(seconds(10)).await;
        assert_eq!(starts.millis(), [25_000]);
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_drops_during_the_startup_is_made_again() {
    within(async {
        let fake = FakeHa::new();
        fake.restart();
        let (runtime, starts) = noting_starts(&fake);
        let running = start(runtime);
        tokio::time::sleep(seconds(3)).await;
        fake.drop_connection();
        tokio::time::sleep(seconds(3)).await;
        assert_eq!(fake.connection_attempts(), 2);
        assert_eq!(fake.connections(), 1);
        assert_eq!(starts.count(), 0);
        fake.finish_startup();
        fake.settle().await;
        assert_eq!(starts.millis(), [6000]);
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_failing_automation_is_restarted_with_backoff_and_the_others_are_left_alone() {
    within(async {
        let fake = FakeHa::new();
        let panics = Times::new();
        let fails = Times::new();
        let steady = Times::new();
        let once = Times::new();
        let steady_ticks = Arc::new(AtomicUsize::new(0));
        let steady_cancelled = Arc::new(AtomicUsize::new(0));

        /// Counts how often the future it lives in was dropped.
        struct CountDrop(Arc<AtomicUsize>);
        impl Drop for CountDrop {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        let runtime = Runtime::builder()
            .connector(fake.connector())
            .restart_backoff(Backoff::new(seconds(1), seconds(8)).with_reset_after(seconds(60)))
            .automation("panics", {
                let panics = panics.clone();
                move |_ha: Ha| {
                    let panics = panics.clone();
                    async move {
                        panics.now();
                        if panics.count() > 0 {
                            panic!("a made-up panic");
                        }
                        Outcome::Ok(())
                    }
                }
            })
            .automation("fails", {
                let fails = fails.clone();
                move |_ha: Ha| {
                    let fails = fails.clone();
                    async move {
                        fails.now();
                        Err::<(), _>(std::io::Error::other("a made-up error"))
                    }
                }
            })
            .automation("steady", {
                let steady = steady.clone();
                let ticks = Arc::clone(&steady_ticks);
                let cancelled = Arc::clone(&steady_cancelled);
                move |ha: Ha| {
                    let steady = steady.clone();
                    let ticks = Arc::clone(&ticks);
                    let cancelled = CountDrop(Arc::clone(&cancelled));
                    async move {
                        let _cancelled = cancelled;
                        steady.now();
                        loop {
                            ha.sleep(seconds(1)).await;
                            ticks.fetch_add(1, Ordering::SeqCst);
                        }
                        #[allow(unreachable_code)]
                        Outcome::Ok(())
                    }
                }
            })
            .automation("once", {
                let once = once.clone();
                move |_ha: Ha| {
                    once.now();
                    async { Outcome::Ok(()) }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        tokio::time::sleep(Duration::from_millis(39_500)).await;
        // After 1, 2, 4 and 8 seconds, and every 8 from there.
        let expected = [0, 1000, 3000, 7000, 15_000, 23_000, 31_000, 39_000];
        assert_eq!(panics.millis(), expected);
        assert_eq!(fails.millis(), expected);
        // The steady one was started once, was never cancelled, and missed no beat.
        assert_eq!(steady.millis(), [0]);
        assert_eq!(steady_cancelled.load(Ordering::SeqCst), 0);
        assert_eq!(steady_ticks.load(Ordering::SeqCst), 39);
        // The one that returned `Ok(())` is not started again.
        assert_eq!(once.millis(), [0]);
        assert_eq!(fake.connection_attempts(), 1);

        // Until the next generation, in which each starts again, from a count of zero.
        tokio::time::sleep(Duration::from_millis(500)).await;
        fake.drop_connection();
        tokio::time::sleep(Duration::from_millis(9500)).await;
        assert_eq!(once.millis(), [0, 41_000]);
        assert_eq!(steady.millis(), [0, 41_000]);
        assert_eq!(steady_cancelled.load(Ordering::SeqCst), 1);
        assert_eq!(panics.millis()[8..], [41_000, 42_000, 44_000, 48_000]);
        assert_eq!(fails.millis()[8..], [41_000, 42_000, 44_000, 48_000]);

        running.shut_down().await.expect("a clean shutdown");
        assert_eq!(steady_cancelled.load(Ordering::SeqCst), 2);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_panic_in_the_function_itself_is_caught_and_restarted_like_one_in_its_future() {
    within(async {
        let fake = FakeHa::new();
        let calls = Times::new();
        let ready = Times::new();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .restart_backoff(Backoff::new(seconds(1), seconds(8)))
            .automation("clumsy", {
                let calls = calls.clone();
                let ready = ready.clone();
                move |_ha: Ha| {
                    calls.now();
                    // The function panics before there is a future to run.
                    if calls.count() < 3 {
                        panic!("a made-up panic in the function");
                    }
                    let ready = ready.clone();
                    async move {
                        ready.now();
                        pending::<Outcome>().await
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        tokio::time::sleep(seconds(20)).await;
        assert_eq!(calls.millis(), [0, 1000, 3000]);
        assert_eq!(ready.millis(), [3000]);
        assert_eq!(fake.connection_attempts(), 1);
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_error_caused_by_the_end_of_the_generation_does_not_restart_the_automation() {
    within(async {
        let fake = FakeHa::new();
        let starts = Times::new();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .restart_backoff(Backoff::new(Duration::from_millis(10), seconds(1)))
            .automation("watcher", {
                let starts = starts.clone();
                move |ha: Ha| {
                    starts.now();
                    async move {
                        let mut watch = ha.watch_all();
                        // The feed ends, and the automation reports it as a failure.
                        while watch.next().await.is_some() {}
                        Err::<(), _>(std::io::Error::other("the connection is gone"))
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        tokio::time::sleep(seconds(5)).await;
        fake.drop_connection();
        tokio::time::sleep(seconds(5)).await;
        // One start per generation: the error did not count as a failure to restart from.
        assert_eq!(starts.millis(), [0, 6000]);
        assert_eq!(fake.connection_attempts(), 2);
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_backoff_starts_over_after_an_automation_ran_for_a_while() {
    within(async {
        let fake = FakeHa::new();
        let starts = Times::new();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .restart_backoff(Backoff::new(seconds(1), seconds(8)).with_reset_after(seconds(60)))
            .automation("moody", {
                let starts = starts.clone();
                move |ha: Ha| {
                    let starts = starts.clone();
                    async move {
                        starts.now();
                        match starts.count() {
                            // The third and the sixth start go well for a while.
                            3 => ha.sleep(seconds(70)).await,
                            6 => ha.sleep(seconds(59)).await,
                            _ => {}
                        }
                        Err::<(), _>("a made-up error")
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        tokio::time::sleep(seconds(200)).await;
        assert_eq!(
            starts.millis(),
            [
                0, 1000,    // after 1 s
                3000,    // after 2 s, and this one runs for 70 s: the count starts over
                74_000,  // after 1 s
                76_000,  // after 2 s
                80_000,  // after 4 s, and this one runs for 59 s: not long enough
                147_000, // after 8 s
                155_000, // after 8 s
                163_000, 171_000, 179_000, 187_000, 195_000,
            ]
        );
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_rejected_token_ends_the_run_after_one_attempt() {
    within(async {
        let fake = FakeHa::new();
        let (runtime_starts, starts) = {
            let starts = Times::new();
            let runtime = Runtime::builder()
                .connector(fake.connector().with_token("not the token"))
                .automation("idle", {
                    let starts = starts.clone();
                    move |_ha: Ha| {
                        starts.now();
                        pending::<Outcome>()
                    }
                })
                .build()
                .expect("a runtime");
            (runtime, starts)
        };
        let began = Instant::now();
        let ended = runtime_starts.run_until(pending::<()>()).await;
        match ended {
            Err(RunError::Connect(ConnectError::AuthInvalid { message })) => {
                assert_eq!(message, "Invalid access token or password");
            }
            other => panic!("expected a rejected token, got {other:?}"),
        }
        assert_eq!(began.elapsed(), Duration::ZERO);
        // One attempt, and no more, however long one waits.
        tokio::time::sleep(seconds(600)).await;
        assert_eq!(fake.connection_attempts(), 1);
        assert_eq!(fake.rejected_logins(), 1);
        assert_eq!(starts.count(), 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_token_that_is_rejected_on_a_reconnect_ends_the_run_too() {
    within(async {
        let fake = FakeHa::new();
        let (runtime, starts) = noting_starts(&fake);
        let run = tokio::spawn(runtime.run_until(pending::<()>()));
        tokio::time::sleep(seconds(100)).await;
        assert_eq!(starts.count(), 1);

        // The token is revoked, and the connection breaks.
        fake.set_token("a new token");
        fake.drop_connection();
        let ended = run.await.expect("the task of the runtime");
        assert!(matches!(
            ended,
            Err(RunError::Connect(ConnectError::AuthInvalid { .. }))
        ));
        tokio::time::sleep(seconds(600)).await;
        assert_eq!(fake.connection_attempts(), 2);
        assert_eq!(fake.rejected_logins(), 1);
        assert_eq!(starts.count(), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_wrong_url_or_wrong_settings_end_the_run_after_one_attempt() {
    within(async {
        // Both are found before anything is sent anywhere.
        let began = Instant::now();
        let ended = Runtime::builder()
            .connect_to("porch", "a made-up token")
            .build()
            .expect("a runtime")
            .run_until(pending::<()>())
            .await;
        assert!(
            matches!(
                ended,
                Err(RunError::Connect(ConnectError::InvalidUrl { .. }))
            ),
            "{ended:?}"
        );

        let ended = Runtime::builder()
            .connect_to("http://homeassistant.invalid:8123", "a made-up token")
            .client_options(ClientOptions::default().with_pong_timeout(Duration::ZERO))
            .build()
            .expect("a runtime")
            .run_until(pending::<()>())
            .await;
        assert!(
            matches!(
                ended,
                Err(RunError::Connect(ConnectError::InvalidOptions { .. }))
            ),
            "{ended:?}"
        );
        assert_eq!(began.elapsed(), Duration::ZERO);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn refused_connections_are_retried_with_backoff_up_to_the_longest_wait() {
    within(async {
        let fake = FakeHa::new();
        fake.refuse_connections(true);
        let attempts = Times::new();
        let starts = Times::new();
        let runtime = Runtime::builder()
            // A connector of the test's own: it notes the time of every attempt.
            .connector({
                let fake = fake.clone();
                let attempts = attempts.clone();
                move || {
                    attempts.now();
                    let fake = fake.clone();
                    async move { fake.connect().await }
                }
            })
            .reconnect_backoff(Backoff::new(seconds(1), seconds(8)).with_reset_after(seconds(60)))
            .automation("idle", {
                let starts = starts.clone();
                move |_ha: Ha| {
                    starts.now();
                    pending::<Outcome>()
                }
            })
            .build()
            .expect("a runtime");
        let began = Instant::now();
        let running = start(runtime);

        tokio::time::sleep_until(began + seconds(40)).await;
        let refused = [0, 1000, 3000, 7000, 15_000, 23_000, 31_000, 39_000];
        assert_eq!(attempts.millis(), refused);
        assert_eq!(starts.count(), 0);
        assert_eq!(fake.connection_attempts(), 8);

        // Home Assistant is back: the next attempt, 8 seconds after the last, gets in.
        fake.refuse_connections(false);
        tokio::time::sleep_until(began + seconds(50)).await;
        assert_eq!(attempts.millis()[8..], [47_000]);
        assert_eq!(starts.millis(), [47_000]);

        // A generation that lasted 3 seconds does not count as "it works again": the
        // wait stays at its longest.
        fake.drop_connection();
        tokio::time::sleep_until(began + seconds(150)).await;
        assert_eq!(attempts.millis()[9..], [58_000]);
        assert_eq!(starts.millis(), [47_000, 58_000]);

        // One that lasted 92 seconds does: the next attempt comes after the first wait.
        fake.drop_connection();
        tokio::time::sleep_until(began + seconds(160)).await;
        assert_eq!(attempts.millis()[10..], [151_000]);
        assert_eq!(starts.millis(), [47_000, 58_000, 151_000]);

        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_gets_no_states_is_given_up_and_made_again() {
    within(async {
        let fake = FakeHa::new();
        fake.refuse_command("subscribe_entities", "unauthorized", "Unauthorized");
        let (runtime, starts) = noting_starts(&fake);
        let running = start(runtime);
        tokio::time::sleep(seconds(10)).await;
        // At 0, 1, 3 and 7 seconds: each time connected, refused, closed.
        assert_eq!(fake.connection_attempts(), 4);
        assert_eq!(fake.received("subscribe_entities"), 4);
        assert_eq!(fake.connections(), 0);
        assert_eq!(fake.clean_closes(), 4);
        assert_eq!(starts.count(), 0);

        fake.accept_command("subscribe_entities");
        tokio::time::sleep(seconds(10)).await;
        assert_eq!(starts.millis(), [15_000]);
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_home_assistant_that_hangs_is_given_up_by_the_heartbeat_and_the_connect_timeout() {
    within(async {
        let fake = FakeHa::new();
        let census = Arc::new(Census::default());
        let starts = Times::new();
        let ends = Times::new();

        struct NoteDrop(Times);
        impl Drop for NoteDrop {
            fn drop(&mut self) {
                self.0.now();
            }
        }

        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("idle", {
                let starts = starts.clone();
                let ends = ends.clone();
                let census = Arc::clone(&census);
                move |ha: Ha| {
                    starts.now();
                    let end = NoteDrop(ends.clone());
                    let presence = census.enter(ha.generation());
                    async move {
                        let _held = (end, presence);
                        pending::<Outcome>().await
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        fake.settle().await;
        assert_eq!(starts.millis(), [0]);

        fake.stop_answering();
        tokio::time::sleep(seconds(79)).await;
        // The ping after 30 seconds got no answer for 10: the generation ended.
        assert_eq!(ends.millis(), [40_000]);
        // The attempt at 41 s was given up after 30 s; the one at 73 s is still waiting.
        assert_eq!(fake.connection_attempts(), 3);
        assert_eq!(starts.count(), 1);

        fake.resume_answering();
        fake.settle().await;
        assert_eq!(starts.millis(), [0, 79_001]);
        assert_eq!(census.overlaps(), Vec::<String>::new());
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_malformed_state_event_ends_the_generation_and_a_new_one_starts() {
    within(async {
        let fake = FakeHa::new();
        fake.update_state(PORCH, "on");
        let census = Arc::new(Census::default());
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("living", {
                let census = Arc::clone(&census);
                move |ha| living(ha, Arc::clone(&census))
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        tokio::time::sleep(seconds(5)).await;
        assert_eq!(census.alive(1), 2);

        // A state that is a number. The cache cannot know what else it missed.
        fake.send_entities_event(json!({"c": {"light.porch": {"+": {"s": 5}}}}));
        let sent = Instant::now();
        fake.settle().await;
        assert_eq!(census.alive(1), 0);
        // The runtime closed the connection itself, properly.
        assert_eq!(fake.connections(), 0);
        assert_eq!(fake.clean_closes(), 1);

        tokio::time::sleep(seconds(5)).await;
        assert_eq!(census.alive(2), 2);
        assert_eq!(fake.connections(), 1);
        assert!(census.last_sign(1).expect("generation 1 lived") <= sent);
        assert_eq!(census.overlaps(), Vec::<String>::new());
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_cancels_everything_and_closes_the_connection() {
    within(async {
        let fake = FakeHa::new();
        let census = Arc::new(Census::default());
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("living", {
                let census = Arc::clone(&census);
                move |ha| living(ha, Arc::clone(&census))
            })
            .automation("fails", |_ha: Ha| async { Err::<(), _>("a made-up error") })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        tokio::time::sleep(seconds(30)).await;
        assert_eq!(census.alive(1), 2);
        assert_eq!(fake.connections(), 1);

        let asked = Instant::now();
        running.shut_down().await.expect("a clean shutdown");
        // Everything is gone when `run_until` returns, and that took no time.
        assert_eq!(census.alive(1), 0);
        assert_eq!(asked.elapsed(), Duration::ZERO);
        assert!(census.last_sign(1).expect("it lived") <= asked);

        fake.settle().await;
        assert_eq!(fake.connections(), 0);
        assert_eq!(fake.clean_closes(), 1);
        // And nothing comes back.
        tokio::time::sleep(seconds(600)).await;
        assert_eq!(fake.connection_attempts(), 1);
        assert!(census.last_sign(1).expect("it lived") <= asked);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_works_at_every_stage() {
    within(async {
        // Before anything: the shutdown is already asked for.
        let fake = FakeHa::new();
        let (runtime, starts) = noting_starts(&fake);
        runtime.run_until(async {}).await.expect("a clean shutdown");
        assert_eq!(fake.connection_attempts(), 0);
        assert_eq!(starts.count(), 0);

        // While waiting to connect again.
        let fake = FakeHa::new();
        fake.refuse_connections(true);
        let (runtime, _starts) = noting_starts(&fake);
        let running = start(runtime);
        tokio::time::sleep(seconds(100)).await;
        let asked = Instant::now();
        running.shut_down().await.expect("a clean shutdown");
        assert_eq!(asked.elapsed(), Duration::ZERO);
        let attempts = fake.connection_attempts();
        tokio::time::sleep(seconds(600)).await;
        assert_eq!(fake.connection_attempts(), attempts);

        // While connecting to a Home Assistant that does not answer.
        let fake = FakeHa::new();
        fake.stop_answering();
        let (runtime, _starts) = noting_starts(&fake);
        let running = start(runtime);
        tokio::time::sleep(seconds(10)).await;
        running.shut_down().await.expect("a clean shutdown");

        // While Home Assistant is starting: connected, and closed properly.
        let fake = FakeHa::new();
        fake.restart();
        let (runtime, starts) = noting_starts(&fake);
        let running = start(runtime);
        tokio::time::sleep(seconds(100)).await;
        assert_eq!(fake.connections(), 1);
        running.shut_down().await.expect("a clean shutdown");
        fake.settle().await;
        assert_eq!(fake.connections(), 0);
        assert_eq!(fake.clean_closes(), 1);
        assert_eq!(starts.count(), 0);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn dropping_the_run_stops_everything_too() {
    within(async {
        let fake = FakeHa::new();
        let census = Arc::new(Census::default());
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("living", {
                let census = Arc::clone(&census);
                move |ha| living(ha, Arc::clone(&census))
            })
            .build()
            .expect("a runtime");
        let run = tokio::spawn(runtime.run_until(pending::<()>()));
        tokio::time::sleep(seconds(5)).await;
        assert_eq!(census.alive(1), 2);

        run.abort();
        let dropped = Instant::now();
        fake.settle().await;
        assert_eq!(census.alive(1), 0);
        assert_eq!(fake.connections(), 0);
        tokio::time::sleep(seconds(60)).await;
        assert!(census.last_sign(1).expect("it lived") <= dropped);
        assert_eq!(fake.connection_attempts(), 1);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn spawned_tasks_die_with_a_restart_of_their_automation() {
    within(async {
        let fake = FakeHa::new();
        let alive = Arc::new(AtomicUsize::new(0));
        // How many tasks of earlier starts were alive at each start.
        let left_over: Shared<Vec<usize>> = Shared::default();
        // The start it belongs to and the moment of every tick of a task.
        let ticks: Shared<Vec<(usize, Instant)>> = Shared::default();
        // The moment each start failed.
        let failed: Shared<Vec<Instant>> = Shared::default();

        struct Alive(Arc<AtomicUsize>);
        impl Drop for Alive {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }

        let runtime = Runtime::builder()
            .connector(fake.connector())
            .restart_backoff(Backoff::new(seconds(1), seconds(2)))
            .automation("spawner", {
                let alive = Arc::clone(&alive);
                let left_over = left_over.clone();
                let ticks = ticks.clone();
                let failed = failed.clone();
                move |ha: Ha| {
                    let alive = Arc::clone(&alive);
                    let left_over = left_over.clone();
                    let ticks = ticks.clone();
                    let failed = failed.clone();
                    async move {
                        left_over.push(alive.load(Ordering::SeqCst));
                        let start = left_over.with(|starts| starts.len());
                        for _ in 0..3 {
                            alive.fetch_add(1, Ordering::SeqCst);
                            let guard = Alive(Arc::clone(&alive));
                            let ticks = ticks.clone();
                            let sleeper = ha.clone();
                            ha.spawn(async move {
                                let _guard = guard;
                                loop {
                                    sleeper.sleep(Duration::from_millis(700)).await;
                                    ticks.push((start, Instant::now()));
                                }
                            });
                        }
                        ha.sleep(seconds(5)).await;
                        failed.push(Instant::now());
                        if start.is_multiple_of(2) {
                            panic!("a made-up panic");
                        }
                        Err::<(), _>("a made-up error")
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        tokio::time::sleep(seconds(33)).await;

        // Every start ran for five seconds, longer than the backoff's `reset_after` (two
        // seconds), so the wait is one second each time: starts at 0, 6, 12, 18, 24 and 30
        // seconds. None found a task of the one before.
        assert_eq!(left_over.get(), [0, 0, 0, 0, 0, 0]);
        assert_eq!(alive.load(Ordering::SeqCst), 3);
        let failed = failed.get();
        assert_eq!(failed.len(), 5);
        let ticks = ticks.get();
        for (start, failed_at) in failed.iter().enumerate() {
            let of_start: Vec<Instant> = ticks
                .iter()
                .filter(|(of, _)| *of == start + 1)
                .map(|(_, at)| *at)
                .collect();
            // Three tasks, seven ticks each in five seconds, and not one after.
            assert_eq!(of_start.len(), 21, "start {}", start + 1);
            assert!(
                of_start.iter().all(|at| at <= failed_at),
                "start {}",
                start + 1
            );
        }

        // And with the generation.
        fake.drop_connection();
        fake.settle().await;
        assert_eq!(alive.load(Ordering::SeqCst), 0);
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_spawned_task_can_be_joined_and_aborted_and_its_panic_stays_its_own() {
    within(async {
        let fake = FakeHa::new();
        let (report, mut reports) = mpsc::unbounded_channel();
        let starts = Times::new();
        let ticks = Arc::new(AtomicUsize::new(0));
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("tasks", {
                let starts = starts.clone();
                let ticks = Arc::clone(&ticks);
                move |ha: Ha| {
                    let starts = starts.clone();
                    let report = report.clone();
                    let ticks = Arc::clone(&ticks);
                    async move {
                        starts.now();
                        let quick = ha.spawn(async { 7 });
                        let quick = quick.join().await;

                        let slow = ha.spawn(pending::<u8>());
                        ha.sleep(seconds(1)).await;
                        let slow_was_running = !slow.is_finished();
                        slow.abort();
                        ha.sleep(seconds(1)).await;
                        let slow_is_finished = slow.is_finished();
                        let slow = slow.join().await;

                        let panicking = ha.spawn(async {
                            if true {
                                panic!("a made-up panic in a task");
                            }
                            1_u8
                        });
                        let panicking = panicking.join().await;

                        // A task that is left running when the automation returns.
                        let ticker = ha.clone();
                        ha.spawn(async move {
                            loop {
                                ticker.sleep(seconds(1)).await;
                                ticks.fetch_add(1, Ordering::SeqCst);
                            }
                        });
                        report
                            .send((quick, slow_was_running, slow_is_finished, slow, panicking))
                            .expect("the test is listening");
                        Outcome::Ok(())
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        let report = reports.recv().await.expect("the automation got through");
        assert_eq!(report, (Some(7), true, true, None, None));

        // The panic of the task did not restart the automation, and the task it left
        // behind runs on after the automation has returned. (Half a second more than ten, so
        // that the test does not wake at the very moment of the tenth tick.)
        tokio::time::sleep(Duration::from_millis(10_500)).await;
        assert_eq!(starts.millis(), [0]);
        assert_eq!(ticks.load(Ordering::SeqCst), 10);

        // Until the generation ends.
        fake.refuse_connections(true);
        fake.drop_connection();
        tokio::time::sleep(seconds(10)).await;
        assert_eq!(ticks.load(Ordering::SeqCst), 10);
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_automation_reaches_home_assistant_through_its_client() {
    within(async {
        let fake = FakeHa::new();
        fake.update_state(PORCH, "off");
        fake.on_call(|call, home| {
            for light in call.entity_ids() {
                home.update_state(light, "on");
            }
            crabode_runtime::testing::CallReply::Done
        });
        let (report, mut reports) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("caller", move |ha: Ha| {
                let report = report.clone();
                async move {
                    let fields = json!({
                        "domain": "light",
                        "service": "turn_on",
                        "target": {"entity_id": PORCH.id().as_str()},
                    });
                    let result = ha.client().call("call_service", fields).await?;
                    let porch = ha.get_raw(PORCH.id()).ok_or("no porch light")?;
                    let config = ha.client().call("get_config", Value::Null).await?;
                    report.send((
                        ha.generation(),
                        result["context"]["id"] == json!(porch.context.id),
                        porch.state.clone(),
                        config["state"].clone(),
                    ))?;
                    Outcome::Ok(())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        let call = fake.expect_call("light", "turn_on").await;
        assert_eq!(call.target, json!({"entity_id": "light.porch"}));
        let report = reports.recv().await.expect("the automation got through");
        // The state that its own call caused carries the context of that call.
        assert_eq!(report, (1, true, "on".to_owned(), json!("RUNNING")));
        running.shut_down().await.expect("a clean shutdown");
    })
    .await;
}

#[test]
fn a_runtime_that_cannot_work_is_not_built() {
    let no_connection = Runtime::builder().build();
    assert_eq!(no_connection.err(), Some(BuildError::NoConnection));

    let fake = FakeHa::new();
    let idle = |_ha: Ha| pending::<Outcome>();
    let twice = Runtime::builder()
        .connector(fake.connector())
        .automation("porch_light", idle)
        .automation("attic_fan", idle)
        .automation("porch_light", idle)
        .build();
    assert_eq!(
        twice.err(),
        Some(BuildError::DuplicateAutomation {
            name: "porch_light".to_owned()
        })
    );

    let builder = || Runtime::builder().connector(fake.connector());
    let hasty = [
        builder().reconnect_backoff(Backoff::new(Duration::ZERO, seconds(1))),
        builder().restart_backoff(Backoff::new(Duration::ZERO, seconds(1))),
        builder().restart_backoff(Backoff::new(seconds(2), seconds(1))),
        builder().connect_timeout(Duration::ZERO),
        builder().startup_poll_interval(Duration::ZERO),
    ];
    for builder in hasty {
        let refused = builder.build();
        assert!(
            matches!(refused, Err(BuildError::InvalidSetting { .. })),
            "{refused:?}"
        );
    }

    // No automation at all is allowed, and so is a connection that is set twice.
    builder()
        .connect_to("http://homeassistant.invalid:8123", "a made-up token")
        .connector(fake.connector())
        .build()
        .expect("a runtime");
}

#[test]
fn nothing_that_can_be_printed_shows_the_token() {
    let token = "a-made-up-token-that-must-stay-secret";
    let builder = Runtime::builder()
        .connect_to("http://homeassistant.invalid:8123", token)
        .automation("idle", |_ha: Ha| pending::<Outcome>());
    let printed = format!("{builder:?}");
    assert!(printed.contains("idle"), "{printed}");
    assert!(!printed.contains(token), "{printed}");
    let runtime = builder.build().expect("a runtime");
    let printed = format!("{runtime:?}");
    assert!(printed.contains("idle"), "{printed}");
    assert!(!printed.contains(token), "{printed}");

    let fake = FakeHa::new();
    let printed = format!("{:?}", fake.connector().with_token(token));
    assert!(!printed.contains(token), "{printed}");
}

/// The same machinery on a runtime with several threads and the real clock, where tasks
/// really run at the same time: connections break again and again, and no two
/// generations are ever alive together.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn generations_do_not_overlap_on_a_runtime_with_several_threads() {
    let test = async {
        let fake = FakeHa::new();
        let census = Arc::new(Census::default());
        let mut builder = Runtime::builder()
            .connector(fake.connector())
            .reconnect_backoff(Backoff::new(
                Duration::from_millis(2),
                Duration::from_millis(5),
            ));
        for name in ["one", "two", "three", "four"] {
            let census = Arc::clone(&census);
            builder = builder.automation(name, move |ha: Ha| {
                let census = Arc::clone(&census);
                async move {
                    let generation = ha.generation();
                    let _presence = census.enter(generation);
                    for _ in 0..3 {
                        let presence = census.enter(generation);
                        let census = Arc::clone(&census);
                        let busy = ha.clone();
                        ha.spawn(async move {
                            let _presence = presence;
                            loop {
                                tokio::task::yield_now().await;
                                census.sign_of_life(generation);
                                busy.sleep(Duration::from_micros(200)).await;
                            }
                        });
                    }
                    let call = json!({
                        "domain": "test",
                        "service": "alive",
                        "service_data": {"generation": generation},
                    });
                    loop {
                        ha.client().call("call_service", call.clone()).await?;
                        census.sign_of_life(generation);
                        ha.sleep(Duration::from_millis(1)).await;
                    }
                    #[allow(unreachable_code)]
                    Outcome::Ok(())
                }
            });
        }
        let running = start(builder.build().expect("a runtime"));

        let mut generation = 0;
        for _ in 0..25 {
            // Wait for a call of a generation that was not seen yet, then break it.
            generation = loop {
                let call = fake.next_call().await;
                let of = call.service_data["generation"]
                    .as_u64()
                    .expect("a generation");
                if of > generation {
                    break of;
                }
            };
            fake.drop_connection();
        }
        running.shut_down().await.expect("a clean shutdown");

        assert_eq!(census.overlaps(), Vec::<String>::new());
        assert!(generation >= 25);
        for earlier in 1..=generation + 1 {
            assert_eq!(census.alive(earlier), 0, "generation {earlier}");
        }
    };
    // The real clock: a real limit.
    tokio::time::timeout(seconds(60), test)
        .await
        .expect("the test did not finish in time");
}
