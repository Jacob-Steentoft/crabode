//! Triggers of Home Assistant as a stream (`Ha::triggers`), end to end through the runtime
//! and a `FakeHa`, on the paused clock. Every entity and value is made up.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::assert_matches;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use crabode_client::Refusal;
use crabode_runtime::entity::Light;
use crabode_runtime::runtime::{BoxError, RunError};
use crabode_runtime::service::ServiceCall;
use crabode_runtime::state::Context;
use crabode_runtime::testing::{CallReply, FakeHa};
use crabode_runtime::{Firing, Ha, Runtime, TriggerError, Triggers};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

const PORCH: Light = Light::new("light.porch");

/// The time a test gets, on the paused clock: a test that hangs gets here at once.
const LIMIT: Duration = Duration::from_hours(24);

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

/// The trigger a device would report when someone asks to turn the TV on.
fn tv_on() -> Value {
    json!({"trigger": "samsungtv.turn_on", "entity_id": "media_player.tv"})
}

/// What Home Assistant says fired, for the trigger above.
fn fired(description: &str) -> Value {
    json!({
        "platform": "device",
        "entity_id": "media_player.tv",
        "description": description,
    })
}

fn home() -> FakeHa {
    let fake = FakeHa::new();
    fake.set_state(PORCH, "off", json!({}));
    fake.on_call(|_, _| CallReply::Done);
    fake
}

/// Starts a runtime with one automation that subscribes to `config` and sends every
/// firing to the returned channel. The channel also gets the number of the generation of
/// each start, so that a test can tell a restart.
fn watcher(fake: &FakeHa, config: Value) -> (Running, mpsc::UnboundedReceiver<Firing>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let runtime = Runtime::builder()
        .connector(fake.connector())
        .automation("watcher", move |ha: Ha| {
            let (sender, config) = (sender.clone(), config.clone());
            async move {
                let mut triggers = ha.triggers(config).await?;
                loop {
                    let firing = triggers.next().await.expect("not lagged");
                    if sender.send(firing).is_err() {
                        return Ok::<(), BoxError>(());
                    }
                }
            }
        })
        .build()
        .expect("a runtime");
    (start(runtime), receiver)
}

#[tokio::test(start_paused = true)]
async fn an_automation_reacts_to_a_trigger_of_home_assistant() {
    within(async {
        let fake = home();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("tv_on_porch_on", |ha: Ha| async move {
                let mut asked = ha.triggers(tv_on()).await?;
                loop {
                    let firing = asked.next().await.expect("not lagged");
                    if firing.entity_id() == Some("media_player.tv") {
                        ha.call(&ServiceCall::new("light", "turn_on").target(PORCH))
                            .await?;
                    }
                }
                #[allow(unreachable_code)]
                Ok::<(), BoxError>(())
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        // The subscription is what the automation asked for.
        fake.wait_until_subscribed_to_triggers().await;
        let subscriptions = fake.trigger_subscriptions();
        assert_eq!(subscriptions.len(), 1);
        assert_eq!(subscriptions[0].config, tv_on());
        assert_eq!(subscriptions[0].variables, None);

        fake.settle().await;
        assert_eq!(fake.calls(), []);
        assert_eq!(fake.fire_trigger(&tv_on(), fired("asked to turn on")), 1);
        let call = fake.expect_call("light", "turn_on").await;
        assert_eq!(call.target, json!({"entity_id": ["light.porch"]}));

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_firing_says_what_fired_and_in_which_context() {
    within(async {
        let fake = home();
        let (running, mut firings) = watcher(&fake, tv_on());
        fake.wait_until_subscribed_to_triggers().await;

        let mut context = Context::default();
        context.id = Some("01JF0000000000000000000009".to_owned());
        context.user_id = Some("0123456789abcdef0123456789abcdef".to_owned());
        assert_eq!(
            fake.fire_trigger_with(|_| true, fired("with a context"), Some(context.clone())),
            1
        );
        assert_eq!(fake.fire_trigger(&tv_on(), fired("without one")), 1);

        let first = within(firings.recv()).await.expect("a firing");
        assert_eq!(first.platform(), Some("device"));
        assert_eq!(first.entity_id(), Some("media_player.tv"));
        assert_eq!(first.description(), Some("with a context"));
        assert_eq!(first.id(), None);
        assert_eq!(first.get("platform"), Some(&json!("device")));
        assert_eq!(first.get("nothing"), None);
        assert_eq!(first.trigger(), &fired("with a context"));
        assert_eq!(
            first.variables(),
            &json!({"trigger": fired("with a context")})
        );
        assert_eq!(first.context(), Some(&context));

        let second = within(firings.recv()).await.expect("a firing");
        assert_eq!(second.description(), Some("without one"));
        assert_eq!(second.context(), None);
        assert_eq!(
            second.into_variables(),
            json!({"trigger": fired("without one")})
        );

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn two_firings_in_a_row_arrive_in_order() {
    within(async {
        let fake = home();
        let (running, mut firings) = watcher(&fake, tv_on());
        fake.wait_until_subscribed_to_triggers().await;

        for number in 1..=3 {
            assert_eq!(
                fake.fire_trigger(&tv_on(), fired(&format!("firing {number}"))),
                1
            );
        }
        for number in 1..=3 {
            let firing = within(firings.recv()).await.expect("a firing");
            assert_eq!(
                firing.description(),
                Some(format!("firing {number}").as_str())
            );
        }
        fake.settle().await;
        assert!(firings.try_recv().is_err());

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_firing_for_another_trigger_is_not_delivered() {
    within(async {
        let fake = home();
        let (running, mut firings) = watcher(&fake, tv_on());
        fake.wait_until_subscribed_to_triggers().await;

        let other = json!({"trigger": "webhook", "webhook_id": "doorbell"});
        assert_eq!(fake.fire_trigger(&other, json!({"platform": "webhook"})), 0);
        fake.settle().await;
        assert!(firings.try_recv().is_err());

        // `fire_trigger_at_all` does not look at what the subscription is for.
        assert_eq!(fake.fire_trigger_at_all(json!({"platform": "webhook"})), 1);
        let firing = within(firings.recv()).await.expect("a firing");
        assert_eq!(firing.platform(), Some("webhook"));

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_list_of_triggers_is_one_subscription() {
    within(async {
        let fake = home();
        let doorbell = json!({"trigger": "webhook", "webhook_id": "doorbell"});
        let list = json!([tv_on(), doorbell]);
        let (running, mut firings) = watcher(&fake, list.clone());
        fake.wait_until_subscribed_to_triggers().await;

        let subscriptions = fake.trigger_subscriptions();
        assert_eq!(subscriptions.len(), 1);
        assert_eq!(subscriptions[0].config, list);

        assert_eq!(fake.fire_trigger(&tv_on(), fired("the TV")), 1);
        assert_eq!(
            fake.fire_trigger(&doorbell, json!({"platform": "webhook", "id": "bell"})),
            1
        );
        let first = within(firings.recv()).await.expect("a firing");
        assert_eq!(first.description(), Some("the TV"));
        let second = within(firings.recv()).await.expect("a firing");
        assert_eq!(second.platform(), Some("webhook"));
        assert_eq!(second.id(), Some("bell"));

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn variables_are_sent_along() {
    within(async {
        let fake = home();
        let (done, mut subscribed) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("with_variables", move |ha: Ha| {
                let done = done.clone();
                async move {
                    let triggers = ha
                        .triggers_with_variables(tv_on(), json!({"room": "den"}))
                        .await?;
                    done.send(()).ok();
                    // Keep the subscription for as long as the generation lasts.
                    let _kept = triggers;
                    std::future::pending::<()>().await;
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        within(subscribed.recv()).await.expect("subscribed");

        let subscriptions = fake.trigger_subscriptions();
        assert_eq!(subscriptions[0].variables, Some(json!({"room": "den"})));

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn nothing_arrives_after_the_stream_is_dropped() {
    within(async {
        let fake = home();
        let (taken, mut asked) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("once", move |ha: Ha| {
                let taken = taken.clone();
                async move {
                    let mut triggers = ha.triggers(tv_on()).await?;
                    let firing = triggers.next().await.expect("not lagged");
                    // The stream is dropped here, and so is the subscription.
                    drop(triggers);
                    taken.send(firing).ok();
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        fake.wait_until_subscribed_to_triggers().await;
        assert_eq!(fake.fire_trigger(&tv_on(), fired("the only one")), 1);
        let firing = within(asked.recv()).await.expect("a firing");
        assert_eq!(firing.description(), Some("the only one"));

        // Home Assistant has been told to unsubscribe: it has nobody to fire at.
        fake.settle().await;
        assert_eq!(fake.trigger_subscriptions(), []);
        assert_eq!(fake.fire_trigger(&tv_on(), fired("too late")), 0);
        fake.settle().await;
        assert!(asked.try_recv().is_err());

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_stream_is_a_futures_stream() {
    within(async {
        let fake = home();
        let (sender, mut seen) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("as_stream", move |ha: Ha| {
                let sender = sender.clone();
                async move {
                    let triggers = ha.triggers(tv_on()).await?;
                    let mut descriptions = triggers
                        .map(|firing| firing.expect("not lagged").description().map(str::to_owned));
                    while let Some(description) = descriptions.next().await {
                        sender.send(description).ok();
                    }
                    // The stream ends with the connection; the automation then ends too.
                    sender.send(Some("ended".to_owned())).ok();
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        fake.wait_until_subscribed_to_triggers().await;
        assert_eq!(fake.fire_trigger(&tv_on(), fired("one")), 1);
        assert_eq!(within(seen.recv()).await, Some(Some("one".to_owned())));

        // The connection ends: the stream ends (and the runtime then starts over).
        fake.drop_connection();
        assert_eq!(within(seen.recv()).await, Some(Some("ended".to_owned())));

        running.shut_down().await;
    })
    .await;
}

/// What an automation that tried to subscribe once found out.
fn try_subscribe(
    fake: &FakeHa,
    config: Value,
) -> (Running, mpsc::UnboundedReceiver<Result<(), TriggerError>>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    let runtime = Runtime::builder()
        .connector(fake.connector())
        .automation("tries", move |ha: Ha| {
            let (sender, config) = (sender.clone(), config.clone());
            async move {
                let outcome = ha.triggers(config).await.map(drop);
                sender.send(outcome).ok();
                Ok::<(), BoxError>(())
            }
        })
        .build()
        .expect("a runtime");
    (start(runtime), receiver)
}

#[tokio::test(start_paused = true)]
async fn a_token_that_is_not_an_admin_is_told_so() {
    within(async {
        let fake = home();
        fake.refuse_next_trigger_subscription("unauthorized", "Unauthorized");
        let (running, mut outcomes) = try_subscribe(&fake, tv_on());

        let error = within(outcomes.recv())
            .await
            .expect("an outcome")
            .expect_err("the subscription is refused");
        assert_eq!(
            error,
            TriggerError::NotAllowed {
                message: "Unauthorized".to_owned()
            }
        );
        assert!(error.to_string().contains("not an administrator"));
        assert!(error.to_string().contains("admin token"));
        fake.settle().await;
        assert_eq!(fake.trigger_subscriptions(), []);
        assert_eq!(fake.received("subscribe_trigger"), 1);

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_trigger_that_is_invalid_is_refused_with_the_reason() {
    within(async {
        let fake = home();
        fake.refuse_next_trigger_subscription(
            "invalid_format",
            "Unknown trigger platform 'nonsense' @ data['trigger'][0]",
        );
        let (running, mut outcomes) = try_subscribe(&fake, json!({"trigger": "nonsense"}));

        let error = within(outcomes.recv())
            .await
            .expect("an outcome")
            .expect_err("the subscription is refused");
        assert_eq!(
            error,
            TriggerError::Refused(Refusal::new(
                "invalid_format",
                "Unknown trigger platform 'nonsense' @ data['trigger'][0]"
            ))
        );
        assert!(error.to_string().contains("invalid_format"));
        assert!(error.to_string().contains("nonsense"));

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn only_the_next_subscription_is_refused() {
    within(async {
        let fake = home();
        fake.refuse_next_trigger_subscription("unauthorized", "Unauthorized");
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("retries", |ha: Ha| async move {
                // A failed subscription fails the automation: the runtime starts it again
                // after a pause.
                let mut triggers = ha.triggers(tv_on()).await?;
                loop {
                    triggers.next().await.expect("not lagged");
                }
                #[allow(unreachable_code)]
                Ok::<(), BoxError>(())
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        fake.wait_until_subscribed_to_triggers().await;
        assert_eq!(fake.received("subscribe_trigger"), 2);
        assert_eq!(fake.trigger_subscriptions().len(), 1);

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn something_that_is_not_a_trigger_is_not_sent() {
    within(async {
        let fake = home();
        let (running, mut outcomes) = try_subscribe(&fake, json!("samsungtv.turn_on"));

        let error = within(outcomes.recv())
            .await
            .expect("an outcome")
            .expect_err("nothing to subscribe to");
        assert_matches!(error, TriggerError::InvalidConfig(_));
        assert_eq!(fake.received("subscribe_trigger"), 0);

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_fake_refuses_what_home_assistant_would_refuse_first() {
    within(async {
        // Sent by hand, as `Ha::triggers` never sends it: a trigger that is neither an
        // object nor a list.
        let fake = home();
        let client = fake.connect().await.expect("a connection");
        let error = client
            .subscribe("subscribe_trigger", json!({"trigger": "samsungtv.turn_on"}))
            .await
            .expect_err("refused");
        assert_matches!(
            error,
            crabode_client::CallError::Refused(ref refusal) if refusal.code == "invalid_format",
        );
        assert_eq!(fake.trigger_subscriptions(), []);
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_reconnect_ends_the_old_stream_and_the_new_generation_subscribes_again() {
    within(async {
        let fake = home();
        let starts = Arc::new(AtomicUsize::new(0));
        let (sender, mut firings) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("watcher", {
                let starts = Arc::clone(&starts);
                move |ha: Ha| {
                    let (starts, sender) = (Arc::clone(&starts), sender.clone());
                    async move {
                        starts.fetch_add(1, Ordering::SeqCst);
                        let mut triggers = ha.triggers(tv_on()).await?;
                        loop {
                            let firing = triggers.next().await.expect("not lagged");
                            sender.send((ha.generation(), firing)).ok();
                        }
                        // `next` does not return once the connection has ended: the
                        // loop only ever sends real firings.
                        #[allow(unreachable_code)]
                        Ok::<(), BoxError>(())
                    }
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);

        fake.wait_until_subscribed_to_triggers().await;
        assert_eq!(fake.fire_trigger(&tv_on(), fired("before")), 1);
        let (generation, firing) = within(firings.recv()).await.expect("a firing");
        assert_eq!((generation, firing.description()), (1, Some("before")));

        // The connection is lost, with a firing on its way that never arrives. The old
        // subscription is gone with it.
        fake.drop_connection();
        assert_eq!(fake.trigger_subscriptions(), []);
        assert_eq!(fake.fire_trigger_at_all(fired("lost")), 0);

        // The next generation subscribes again, and only it gets firings.
        fake.wait_until_subscribed_to_triggers().await;
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        assert_eq!(fake.trigger_subscriptions().len(), 1);
        assert_eq!(fake.fire_trigger(&tv_on(), fired("after")), 1);
        let (generation, firing) = within(firings.recv()).await.expect("a firing");
        assert_eq!((generation, firing.description()), (2, Some("after")));
        fake.settle().await;
        assert!(firings.try_recv().is_err());

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_firing_before_anybody_subscribed_is_not_delivered_later() {
    within(async {
        let fake = home();
        let (stop, stopped) = oneshot::channel::<()>();
        let (go, wait_for_go) = oneshot::channel::<()>();
        let gate = Arc::new(std::sync::Mutex::new(Some(wait_for_go)));
        let (sender, mut firings) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("late", move |ha: Ha| {
                let (gate, sender) = (Arc::clone(&gate), sender.clone());
                async move {
                    let wait = gate.lock().expect("the lock").take();
                    if let Some(wait) = wait {
                        wait.await.ok();
                    }
                    let mut triggers = ha.triggers(tv_on()).await?;
                    loop {
                        let firing = triggers.next().await.expect("not lagged");
                        sender.send(firing).ok();
                    }
                    #[allow(unreachable_code)]
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .expect("a runtime");
        let run = tokio::spawn(runtime.run_until(stopped));

        // Everything is up, and the automation has not subscribed yet: nobody is told.
        fake.wait_until_subscribed().await;
        fake.settle().await;
        assert_eq!(fake.fire_trigger(&tv_on(), fired("too early")), 0);

        go.send(()).expect("the automation waits");
        fake.wait_until_subscribed_to_triggers().await;
        fake.settle().await;
        assert!(firings.try_recv().is_err());

        // Only what fires from now on counts.
        assert_eq!(fake.fire_trigger(&tv_on(), fired("in time")), 1);
        let firing = within(firings.recv()).await.expect("a firing");
        assert_eq!(firing.description(), Some("in time"));
        fake.settle().await;
        assert!(firings.try_recv().is_err());

        drop(stop);
        run.await.expect("the task").expect("a clean shutdown");
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn firings_while_the_automation_is_busy_wait_for_it_and_nothing_else_does() {
    within(async {
        let fake = home();
        let (go, wait_for_go) = oneshot::channel::<()>();
        let gate = Arc::new(std::sync::Mutex::new(Some(wait_for_go)));
        let (sender, mut firings) = mpsc::unbounded_channel();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("slow", move |ha: Ha| {
                let (gate, sender) = (Arc::clone(&gate), sender.clone());
                async move {
                    let mut triggers = ha.triggers(tv_on()).await?;
                    // Busy: the firings below arrive while nobody reads them.
                    let wait = gate.lock().expect("the lock").take();
                    if let Some(wait) = wait {
                        wait.await.ok();
                    }
                    loop {
                        sender.send(triggers.next().await.expect("not lagged")).ok();
                    }
                    #[allow(unreachable_code)]
                    Ok::<(), BoxError>(())
                }
            })
            .automation("other", |ha: Ha| async move {
                ha.call(&ServiceCall::new("light", "turn_on").target(PORCH))
                    .await?;
                Ok::<(), BoxError>(())
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        fake.wait_until_subscribed_to_triggers().await;

        for number in 0..2000 {
            assert_eq!(
                fake.fire_trigger(&tv_on(), fired(&format!("firing {number}"))),
                1
            );
        }
        // The connection still works for everybody else while the buffer fills.
        fake.settle().await;
        assert_eq!(fake.calls().len(), 1);

        go.send(()).expect("the automation waits");
        for number in 0..2000 {
            let firing = within(firings.recv()).await.expect("a firing");
            assert_eq!(
                firing.description(),
                Some(format!("firing {number}").as_str())
            );
        }

        running.shut_down().await;
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn a_stream_kept_past_its_connection_ends_and_next_never_returns() {
    within(async {
        let fake = home();
        let (handing_over, handed_over) = mpsc::unbounded_channel::<Triggers>();
        let runtime = Runtime::builder()
            .connector(fake.connector())
            .automation("keeper", move |ha: Ha| {
                let handing_over = handing_over.clone();
                async move {
                    let triggers = ha.triggers(tv_on()).await?;
                    handing_over.send(triggers).ok();
                    std::future::pending::<()>().await;
                    Ok::<(), BoxError>(())
                }
            })
            .build()
            .expect("a runtime");
        let running = start(runtime);
        let mut handed_over = handed_over;
        let mut triggers = within(handed_over.recv()).await.expect("the stream");
        assert_eq!(fake.fire_trigger(&tv_on(), fired("last one")), 1);
        fake.settle().await;
        fake.drop_connection();
        fake.settle().await;

        // What arrived before the end is handed out first, then the stream is over.
        assert!(triggers.end_reason().is_some());
        let firing = triggers
            .next_or_end()
            .await
            .expect("the firing from before")
            .expect("not lagged");
        assert_eq!(firing.description(), Some("last one"));
        assert!(triggers.next_or_end().await.is_none());
        assert!(triggers.next_or_end().await.is_none());
        // `next` waits for good, as the waits of `Ha` do.
        let waited = tokio::time::timeout(Duration::from_hours(1), triggers.next()).await;
        assert!(waited.is_err(), "next returned after the end");

        running.shut_down().await;
    })
    .await;
}
