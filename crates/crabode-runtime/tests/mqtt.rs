//! The program's own entities over MQTT (cargo feature `mqtt`), end to end through the
//! runtime, a `FakeHa` and a `FakeBroker`, on the paused clock. Every name is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crabode_mqtt::entities::{Entities, EntitiesOwner};
use crabode_mqtt::testing::FakeBroker;
use crabode_mqtt::{Options, Publish, QoS};
use crabode_runtime::ha::MqttUnavailable;
use crabode_runtime::runtime::{Backoff, BoxError, MqttPolicy, MqttSetupError, RunError};
use crabode_runtime::testing::{FakeHa, within};
use crabode_runtime::{Ha, Runtime};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

const LIMIT: Duration = Duration::from_secs(24 * 3600);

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

fn entities(broker: &FakeBroker) -> EntitiesOwner {
    Entities::builder("porch-automations")
        .start(broker.connector(), Options::new("porch-automations"))
        .expect("valid options")
}

/// An automation that owns a select, reports what it restored, and applies the commands
/// it gets: `set` of the option, nothing else.
fn select_automation(
    object_id: &'static str,
    report: mpsc::UnboundedSender<(&'static str, bool)>,
) -> impl Fn(Ha) -> std::pin::Pin<Box<dyn Future<Output = Result<(), BoxError>> + Send>>
+ Send
+ Sync
+ 'static {
    move |ha: Ha| {
        let report = report.clone();
        Box::pin(async move {
            let select = ha
                .mqtt()?
                .select(object_id, ["auto", "on", "off"])
                .declare()
                .await?;
            report.send((object_id, ha.is_dry_run())).ok();
            select.set("auto").await?;
            while let Some(Ok(option)) = select.commands().next().await {
                select.set(&option).await?;
            }
            Ok(())
        })
    }
}

#[tokio::test(start_paused = true)]
async fn a_live_and_a_dry_run_automation_share_one_connection() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let broker = FakeBroker::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .mqtt(entities(&broker))
            .dry_run_for("trial", true)
            .automation("trial", select_automation("trial_mode", report.clone()))
            .automation("steady", select_automation("steady_mode", report))
            .build()
            .expect("a runtime");
        let running = start(runtime);

        let mut reports = [seen.recv().await.unwrap(), seen.recv().await.unwrap()];
        reports.sort_unstable();
        assert_eq!(reports, [("steady_mode", false), ("trial_mode", true)]);
        broker.settle().await;

        // The live one is on the broker; the dry-run one published nothing.
        assert!(
            broker
                .retained("homeassistant/select/steady_mode/config")
                .is_some()
        );
        assert_eq!(
            broker
                .retained("porch-automations/steady_mode/state")
                .unwrap()
                .payload,
            b"auto"
        );
        assert!(
            broker
                .retained("homeassistant/select/trial_mode/config")
                .is_none()
        );
        assert!(
            broker
                .retained("porch-automations/trial_mode/state")
                .is_none()
        );
        assert!(
            broker
                .published()
                .iter()
                .all(|message| !message.topic.contains("trial_mode")),
            "{:?}",
            broker.published()
        );

        // Both still receive commands: the dry-run one just does not publish its answer.
        broker.publish(Publish::text("porch-automations/trial_mode/set", "off"));
        broker.publish(Publish::text("porch-automations/steady_mode/set", "on"));
        broker.settle().await;
        broker.settle().await;
        assert_eq!(
            broker
                .retained("porch-automations/steady_mode/state")
                .unwrap()
                .payload,
            b"on"
        );
        assert!(
            broker
                .retained("porch-automations/trial_mode/state")
                .is_none()
        );

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_whole_runtime_in_dry_run_publishes_no_entity() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let broker = FakeBroker::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .mqtt(entities(&broker))
            .dry_run(true)
            .automation("a", select_automation("a_mode", report))
            .build()
            .unwrap();
        let running = start(runtime);
        assert_eq!(seen.recv().await.unwrap(), ("a_mode", true));
        broker.settle().await;
        assert!(
            broker
                .retained("homeassistant/select/a_mode/config")
                .is_none()
        );
        // The availability of the program is its own.
        assert_eq!(
            broker.retained("porch-automations/status").unwrap().payload,
            b"online"
        );
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_new_generation_declares_again_and_leaves_the_mqtt_session_alone() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let broker = FakeBroker::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .mqtt(entities(&broker))
            .automation("a", select_automation("a_mode", report))
            .build()
            .unwrap();
        let running = start(runtime);
        assert_eq!(seen.recv().await.unwrap(), ("a_mode", false));
        broker.settle().await;
        broker.publish(Publish::text("porch-automations/a_mode/set", "on"));
        broker.settle().await;
        assert_eq!(
            broker
                .retained("porch-automations/a_mode/state")
                .unwrap()
                .payload,
            b"on"
        );
        let attempts = broker.connection_attempts();
        broker.take_published();

        // Home Assistant goes away and comes back.
        fake.drop_connection();
        assert_eq!(seen.recv().await.unwrap(), ("a_mode", false));
        broker.settle().await;

        // The MQTT connection was not touched, and the config did not change.
        assert_eq!(broker.connection_attempts(), attempts);
        assert!(
            !broker
                .published()
                .iter()
                .any(|message| message.topic.ends_with("/config")),
            "{:?}",
            broker.published()
        );
        // The automation sets "auto" again on its start, as written; and it gets commands.
        broker.publish(Publish::text("porch-automations/a_mode/set", "off"));
        broker.settle().await;
        broker.settle().await;
        assert_eq!(
            broker
                .retained("porch-automations/a_mode/state")
                .unwrap()
                .payload,
            b"off"
        );

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_automation_that_the_supervisor_restarts_declares_again() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let broker = FakeBroker::new();
        let starts = Arc::new(AtomicUsize::new(0));
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .mqtt(entities(&broker))
            .restart_backoff(Backoff::new(Duration::from_secs(1), Duration::from_secs(1)))
            .automation("a", {
                let starts = Arc::clone(&starts);
                move |ha: Ha| {
                    let starts = Arc::clone(&starts);
                    let report = report.clone();
                    async move {
                        let select = ha.mqtt()?.select("a_mode", ["x", "y"]).declare().await?;
                        let start = starts.fetch_add(1, Ordering::SeqCst);
                        report.send(start).ok();
                        if start == 0 {
                            // Fails with the handle in hand.
                            return Err::<(), BoxError>("first run fails".into());
                        }
                        loop {
                            let option = select
                                .commands()
                                .next()
                                .await
                                .expect("commands")
                                .expect("not lagged");
                            select.set(&option).await?;
                        }
                    }
                }
            })
            .build()
            .unwrap();
        let running = start(runtime);
        assert_eq!(seen.recv().await.unwrap(), 0);
        assert_eq!(seen.recv().await.unwrap(), 1);
        broker.settle().await;
        broker.publish(Publish::text("porch-automations/a_mode/set", "y"));
        broker.settle().await;
        broker.settle().await;
        assert_eq!(
            broker
                .retained("porch-automations/a_mode/state")
                .unwrap()
                .payload,
            b"y"
        );
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn shutting_down_says_offline_and_disconnects_cleanly() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let broker = FakeBroker::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .mqtt(entities(&broker))
            .automation("a", select_automation("a_mode", report))
            .build()
            .unwrap();
        let running = start(runtime);
        seen.recv().await.unwrap();
        broker.settle().await;
        assert_eq!(
            broker.retained("porch-automations/status").unwrap().payload,
            b"online"
        );
        running.shut_down().await;
        let status = broker.retained("porch-automations/status").unwrap();
        assert_eq!(status.payload, b"offline");
        assert!(status.retain && status.qos == QoS::AtLeastOnce);
        assert_eq!(broker.clean_disconnects(), 1);
        assert_eq!(broker.delivered_wills(), [] as [Publish; 0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_broker_that_is_down_at_startup_is_waited_for() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let broker = FakeBroker::new();
        broker.refuse_connections(true);
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .mqtt(entities(&broker))
            .automation("a", select_automation("a_mode", report))
            .build()
            .unwrap();
        let running = start(runtime);
        // The automation waits at `declare`, the runtime goes on running, and nothing ends.
        assert!(
            tokio::time::timeout(Duration::from_secs(300), seen.recv())
                .await
                .is_err()
        );
        assert!(!running.run.is_finished());
        broker.refuse_connections(false);
        seen.recv().await.unwrap();
        broker.settle().await;
        assert!(
            broker
                .retained("homeassistant/select/a_mode/config")
                .is_some()
        );
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn shutting_down_says_offline_also_when_home_assistant_is_down() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        fake.refuse_connections(true);
        let broker = FakeBroker::new();
        let (report, _seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .mqtt(entities(&broker))
            .automation("a", select_automation("a_mode", report))
            .build()
            .unwrap();
        let running = start(runtime);
        tokio::time::sleep(Duration::from_secs(120)).await;
        broker.settle().await;
        // The automation never started, but the program is there, and says so.
        assert_eq!(
            broker.retained("porch-automations/status").unwrap().payload,
            b"online"
        );
        running.shut_down().await;
        assert_eq!(
            broker.retained("porch-automations/status").unwrap().payload,
            b"offline"
        );
        assert_eq!(broker.clean_disconnects(), 1);
        assert_eq!(broker.delivered_wills(), [] as [Publish; 0]);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_refused_login_ends_run_with_an_error() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let broker = FakeBroker::new();
        broker.require_credentials("user", "right");
        let wrong = Entities::builder("porch-automations")
            .start(
                broker.connector(),
                Options::new("porch-automations").credentials("user", "wrong"),
            )
            .unwrap();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .mqtt(wrong)
            .build()
            .unwrap();
        let (_stop, stopped) = oneshot::channel::<()>();
        let result = runtime.run_until(stopped).await;
        match result {
            Err(RunError::Mqtt(reason)) => {
                assert!(
                    matches!(reason, crabode_mqtt::CloseReason::Fatal(_)),
                    "{reason:?}"
                );
            }
            other => panic!("expected an MQTT error, got {other:?}"),
        }
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn without_mqtt_the_handle_is_an_error_and_nothing_else_changes() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("a", move |ha: Ha| {
                let report = report.clone();
                async move {
                    report.send(ha.mqtt().map(|_| ())).ok();
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .unwrap();
        let running = start(runtime);
        assert_eq!(
            seen.recv().await.unwrap(),
            Err(MqttUnavailable::NotConfigured)
        );
        running.shut_down().await;
    })
    .await;
}

/// What the two automations of the policy tests report: whether MQTT is there, and the call
/// the one without MQTT made.
fn refused_login_runtime(
    policy: MqttPolicy,
) -> (
    FakeHa,
    Running,
    mpsc::UnboundedReceiver<Result<(), MqttUnavailable>>,
) {
    let fake = FakeHa::new();
    let broker = FakeBroker::new();
    broker.require_credentials("user", "right");
    let wrong = Entities::builder("porch-automations")
        .start(
            broker.connector(),
            Options::new("porch-automations").credentials("user", "wrong"),
        )
        .unwrap();
    let (report, seen) = mpsc::unbounded_channel();
    let runtime = Runtime::builder()
        .connector(fake.connector())
        .mqtt(wrong)
        .mqtt_policy(policy)
        .automation("needs_mqtt", move |ha: Ha| {
            let report = report.clone();
            async move {
                // After the broker has given up on the login.
                ha.sleep(Duration::from_secs(60)).await;
                let mqtt = ha.mqtt().map(|_| ());
                report.send(mqtt.clone()).ok();
                mqtt?;
                Ok::<(), BoxError>(())
            }
        })
        .automation("lights", |ha: Ha| async move {
            ha.call(&crabode_runtime::service::ServiceCall::new(
                "light", "turn_on",
            ))
            .await?;
            Ok::<(), BoxError>(())
        })
        .build()
        .unwrap();
    (fake, start(runtime), seen)
}

#[tokio::test(start_paused = true)]
async fn when_mqtt_is_optional_a_refused_login_leaves_the_other_automations_running() {
    within(LIMIT, async {
        let (fake, running, mut seen) = refused_login_runtime(MqttPolicy::Optional);
        // The automation that needs MQTT is told why there is none, and the run goes on.
        match seen.recv().await.unwrap() {
            Err(MqttUnavailable::Closed(reason)) => {
                assert!(
                    matches!(reason, crabode_mqtt::CloseReason::Fatal(_)),
                    "{reason:?}"
                );
            }
            other => panic!("expected the closed connection, got {other:?}"),
        }
        // The one without MQTT did its work.
        fake.expect_call("light", "turn_on").await;
        assert!(!running.run.is_finished());
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn when_mqtt_is_required_a_refused_login_ends_the_run_whatever_the_automations_do() {
    within(LIMIT, async {
        let (_fake, running, _seen) = refused_login_runtime(MqttPolicy::Required);
        let ended = running.run.await.unwrap();
        assert!(matches!(ended, Err(RunError::Mqtt(_))), "{ended:?}");
    })
    .await;
}

/// `SUPERVISOR_TOKEN` is not set where the tests run, so there is no broker to be had.
fn outside_an_app() -> bool {
    std::env::var_os("SUPERVISOR_TOKEN").is_none()
}

#[tokio::test(start_paused = true)]
async fn mqtt_that_cannot_be_started_ends_the_run_or_is_done_without() {
    if !outside_an_app() {
        return;
    }
    within(LIMIT, async {
        let fake = FakeHa::new();
        let required = Runtime::builder()
            .connector(fake.connector())
            .mqtt_from_supervisor(Entities::builder("porch-automations"), "porch-automations")
            .build()
            .unwrap();
        let (_stop, stopped) = oneshot::channel::<()>();
        let ended = required.run_until(stopped).await;
        assert!(
            matches!(
                ended,
                Err(RunError::MqttSetup(MqttSetupError::Supervisor(_)))
            ),
            "{ended:?}"
        );

        let (report, mut seen) = mpsc::unbounded_channel();
        let optional = Runtime::builder()
            .connector(fake.connector())
            .mqtt_from_supervisor(Entities::builder("porch-automations"), "porch-automations")
            .mqtt_policy(MqttPolicy::Optional)
            .automation("needs_mqtt", move |ha: Ha| {
                let report = report.clone();
                async move {
                    report.send(ha.mqtt().map(|_| ())).ok();
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .unwrap();
        let running = start(optional);
        match seen.recv().await.unwrap() {
            Err(MqttUnavailable::SetupFailed(why)) => {
                assert!(why.contains("SUPERVISOR_TOKEN"), "{why}");
            }
            other => panic!("expected a failed setup, got {other:?}"),
        }
        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn mqtt_from_an_environment_without_a_broker_is_refused_by_name() {
    if !outside_an_app() || std::env::var_os("MQTT_HOST").is_some() {
        return;
    }
    within(LIMIT, async {
        let fake = FakeHa::new();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .mqtt_from_env(Entities::builder("porch-automations"), "porch-automations")
            .build()
            .unwrap();
        let (_stop, stopped) = oneshot::channel::<()>();
        let ended = runtime.run_until(stopped).await;
        assert!(
            matches!(&ended, Err(RunError::MqttSetup(MqttSetupError::Env(_)))),
            "{ended:?}"
        );
        assert!(ended.unwrap_err().to_string().contains("MQTT_HOST"));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn none_takes_mqtt_away_again() {
    within(LIMIT, async {
        let fake = FakeHa::new();
        let broker = FakeBroker::new();
        let (report, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .mqtt(entities(&broker))
            .mqtt(None)
            .automation("probe", move |ha: Ha| {
                let report = report.clone();
                async move {
                    report.send(ha.mqtt_opt().is_some()).ok();
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .unwrap();
        let running = start(runtime);
        assert!(!seen.recv().await.unwrap());
        running.shut_down().await;
    })
    .await;
}
