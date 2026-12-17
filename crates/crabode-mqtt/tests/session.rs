//! The client against `FakeBroker`, on Tokio's paused clock.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::future::Future;
use std::time::Duration;

use crabode_mqtt::testing::FakeBroker;
use crabode_mqtt::{
    Client, CloseReason, ConnectionState, LinkError, Options, Publish, PublishError, QoS, Refusal,
    SubscribeError,
};
use tokio::time::{Instant, sleep};

/// Fails a test that waits for something that never happens. On the paused clock waiting
/// forever is virtual time passing (the keep-alive pings go on), not a hang, so the limit is
/// in virtual time.
async fn within<F: Future>(future: F) -> F::Output {
    tokio::time::timeout(Duration::from_secs(3600), future)
        .await
        .expect("did not happen within an hour of virtual time")
}

fn options() -> Options {
    Options::new("test-client")
}

fn start(broker: &FakeBroker) -> Client {
    Client::start(broker.connector(), options()).expect("valid options")
}

async fn connected(broker: &FakeBroker) -> Client {
    let client = start(broker);
    within(client.wait_connected()).await.expect("connects");
    client
}

async fn state_where(
    client: &Client,
    wanted: impl Fn(&ConnectionState) -> bool,
) -> ConnectionState {
    let mut state = client.watch_state();
    within(async {
        loop {
            {
                let current = state.borrow_and_update();
                if wanted(&current) {
                    return current.clone();
                }
            }
            state.changed().await.expect("the client is alive");
        }
    })
    .await
}

fn retained_state(topic: &str, payload: &str) -> Publish {
    Publish::text(topic, payload)
        .qos(QoS::AtLeastOnce)
        .retain(true)
}

// ---- Connecting ----

#[tokio::test(start_paused = true)]
async fn connects_with_what_the_options_say() {
    let broker = FakeBroker::new();
    let will = retained_state("app/availability", "offline");
    let client = Client::start(
        broker.connector(),
        Options::new("app")
            .credentials("user", "secret")
            .keep_alive(Duration::from_secs(20))
            .will(will.clone()),
    )
    .unwrap();
    assert_eq!(client.state(), ConnectionState::Connecting);
    within(client.wait_connected()).await.unwrap();
    assert_eq!(
        client.state(),
        ConnectionState::Connected { connections: 1 }
    );

    let connects = broker.connects();
    assert_eq!(connects.len(), 1);
    let connect = &connects[0];
    assert_eq!(connect.client_id, "app");
    assert_eq!(connect.username.as_deref(), Some("user"));
    assert_eq!(connect.password.as_deref(), Some("secret"));
    assert_eq!(connect.keep_alive, 20);
    assert!(connect.clean_session);
    assert_eq!(connect.will.as_ref(), Some(&will));
    assert!(connect.accepted);
}

#[tokio::test(start_paused = true)]
async fn invalid_options_start_nothing() {
    let broker = FakeBroker::new();
    let result = Client::start(
        broker.connector(),
        options().keep_alive(Duration::from_secs(100_000)),
    );
    assert!(result.is_err());
    sleep(Duration::from_secs(1)).await;
    assert_eq!(broker.connection_attempts(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_slow_broker_is_a_connect_timeout() {
    let broker = FakeBroker::new();
    broker.stop_answering();
    let client = start(&broker);
    let state = state_where(&client, |state| {
        matches!(state, ConnectionState::Reconnecting { .. })
    })
    .await;
    assert_eq!(
        state,
        ConnectionState::Reconnecting {
            cause: LinkError::ConnectTimeout,
            attempt: 1,
            retry_in: Duration::from_secs(1),
        }
    );
    broker.resume_answering();
    within(client.wait_connected()).await.unwrap();
}

// ---- Reconnecting ----

#[tokio::test(start_paused = true)]
async fn backoff_doubles_to_a_minute_with_no_random_part() {
    let broker = FakeBroker::new();
    broker.refuse_connections(true);
    let start_time = Instant::now();
    let client = start(&broker);
    // Tries at 0, 1, 3, 7, 15, 31, 63, 123, 183 seconds.
    let tries = [0u64, 1, 3, 7, 15, 31, 63, 123, 183];
    for (index, at) in tries.iter().enumerate() {
        tokio::time::sleep_until(start_time + Duration::from_millis(at * 1000 + 500)).await;
        assert_eq!(broker.connection_attempts(), index as u64 + 1, "at {at} s");
    }
    // The state says how long it waits, and how many tries have failed.
    let state = client.state();
    let ConnectionState::Reconnecting {
        attempt, retry_in, ..
    } = state
    else {
        panic!("{state:?}");
    };
    assert_eq!(attempt, 9);
    assert_eq!(retry_in, Duration::from_secs(60));
}

#[tokio::test(start_paused = true)]
async fn the_state_follows_loss_and_return() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    broker.drop_connection();
    let state = state_where(&client, |state| {
        matches!(state, ConnectionState::Reconnecting { .. })
    })
    .await;
    assert_eq!(
        state,
        ConnectionState::Reconnecting {
            cause: LinkError::PeerClosed,
            attempt: 1,
            retry_in: Duration::from_secs(1),
        }
    );
    let state = state_where(&client, |state| {
        matches!(state, ConnectionState::Connected { .. })
    })
    .await;
    assert_eq!(state, ConnectionState::Connected { connections: 2 });
    assert_eq!(broker.connections(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_good_connection_starts_the_backoff_over() {
    let broker = FakeBroker::new();
    broker.refuse_connections(true);
    let client = start(&broker);
    // Three failed tries (at 0, 1 and 3 s): the next wait is 8 s.
    sleep(Duration::from_millis(3500)).await;
    broker.refuse_connections(false);
    within(client.wait_connected()).await.unwrap();
    // A connection that lasts more than a minute.
    sleep(Duration::from_secs(61)).await;
    broker.refuse_connections(true);
    broker.drop_connection();
    let state = state_where(&client, |state| {
        matches!(state, ConnectionState::Reconnecting { .. })
    })
    .await;
    let ConnectionState::Reconnecting {
        attempt, retry_in, ..
    } = state
    else {
        panic!("{state:?}");
    };
    assert_eq!((attempt, retry_in), (1, Duration::from_secs(1)));
}

#[tokio::test(start_paused = true)]
async fn a_short_connection_does_not_start_the_backoff_over() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    // The broker accepts and drops, again and again: the waits grow.
    let mut waits = Vec::new();
    for _ in 0..4 {
        broker.drop_connection();
        let state = state_where(&client, |state| {
            matches!(state, ConnectionState::Reconnecting { .. })
        })
        .await;
        if let ConnectionState::Reconnecting { retry_in, .. } = state {
            waits.push(retry_in.as_secs());
        }
        state_where(&client, |state| {
            matches!(state, ConnectionState::Connected { .. })
        })
        .await;
    }
    assert_eq!(waits, [1, 2, 4, 8]);
}

#[tokio::test(start_paused = true)]
async fn a_silent_broker_is_found_by_the_keep_alive() {
    let broker = FakeBroker::new();
    let client = Client::start(
        broker.connector(),
        options().keep_alive(Duration::from_secs(10)),
    )
    .unwrap();
    within(client.wait_connected()).await.unwrap();
    // Idle for a while: pings keep it up.
    sleep(Duration::from_secs(100)).await;
    assert_eq!(
        client.state(),
        ConnectionState::Connected { connections: 1 }
    );

    broker.stop_answering();
    let silent_since = Instant::now();
    let state = state_where(&client, |state| {
        matches!(state, ConnectionState::Reconnecting { .. })
    })
    .await;
    let ConnectionState::Reconnecting { cause, .. } = state else {
        unreachable!()
    };
    assert_eq!(cause, LinkError::KeepAliveTimeout);
    // One and a half periods after the last sign of life, which was within the last 10 s.
    let waited = silent_since.elapsed();
    assert!(
        waited <= Duration::from_secs(15) && waited >= Duration::from_secs(5),
        "{waited:?}"
    );

    broker.resume_answering();
    state_where(&client, |state| {
        matches!(state, ConnectionState::Connected { connections: 2 })
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn the_keep_alive_is_off_when_zero() {
    let broker = FakeBroker::new();
    let client = Client::start(broker.connector(), options().keep_alive(Duration::ZERO)).unwrap();
    within(client.wait_connected()).await.unwrap();
    broker.stop_answering();
    sleep(Duration::from_secs(24 * 3600)).await;
    assert_eq!(
        client.state(),
        ConnectionState::Connected { connections: 1 }
    );
}

// ---- Refused logins ----

#[tokio::test(start_paused = true)]
async fn wrong_credentials_end_the_client_after_one_try() {
    let broker = FakeBroker::new();
    broker.require_credentials("user", "right");
    let client = Client::start(broker.connector(), options().credentials("user", "wrong")).unwrap();
    let reason = within(client.wait_connected()).await.unwrap_err();
    assert_eq!(
        reason,
        CloseReason::Fatal(LinkError::Refused(Refusal::NotAuthorized))
    );
    // Not tried again, however long it waits.
    sleep(Duration::from_secs(3600)).await;
    assert_eq!(broker.connection_attempts(), 1);
    assert_eq!(client.state(), ConnectionState::Closed(reason));
    assert_eq!(
        client.publish(Publish::text("a", "b")).await,
        Err(PublishError::Closed)
    );
    assert!(matches!(
        client.subscribe("a").await,
        Err(SubscribeError::Closed)
    ));
}

#[tokio::test(start_paused = true)]
async fn not_authorized_is_fatal_too() {
    let broker = FakeBroker::new();
    broker.refuse_logins_with(Some(Refusal::NotAuthorized));
    let client = start(&broker);
    assert_eq!(
        within(client.wait_connected()).await,
        Err(CloseReason::Fatal(LinkError::Refused(
            Refusal::NotAuthorized
        )))
    );
    assert!(LinkError::Refused(Refusal::NotAuthorized).is_fatal());
    assert!(LinkError::Refused(Refusal::BadCredentials).is_fatal());
    assert!(!LinkError::Refused(Refusal::ServerUnavailable).is_fatal());
    assert!(!LinkError::PeerClosed.is_fatal());
}

#[tokio::test(start_paused = true)]
async fn right_credentials_are_accepted() {
    let broker = FakeBroker::new();
    broker.require_credentials("user", "right");
    let client = Client::start(broker.connector(), options().credentials("user", "right")).unwrap();
    within(client.wait_connected()).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_broker_that_is_starting_is_tried_again() {
    let broker = FakeBroker::new();
    broker.refuse_logins_with(Some(Refusal::ServerUnavailable));
    let client = start(&broker);
    let state = state_where(&client, |state| {
        matches!(state, ConnectionState::Reconnecting { attempt: 3, .. })
    })
    .await;
    assert!(matches!(
        state,
        ConnectionState::Reconnecting {
            cause: LinkError::Refused(Refusal::ServerUnavailable),
            ..
        }
    ));
    broker.refuse_logins_with(None);
    within(client.wait_connected()).await.unwrap();
}

// ---- Publishing ----

#[tokio::test(start_paused = true)]
async fn publishes_reach_the_broker_with_their_flags() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    let messages = [
        Publish::text("porch/light/state", "ON"),
        Publish::text("porch/light/state", "OFF").qos(QoS::AtLeastOnce),
        retained_state("porch/light/config", "{}"),
        Publish::new("porch/raw", vec![0u8, 255, 10]).retain(true),
        Publish::new("porch/empty", Vec::new()),
    ];
    for message in &messages {
        client.publish(message.clone()).await.unwrap();
    }
    assert_eq!(broker.take_published(), messages);
    assert_eq!(
        broker.retained("porch/light/config").unwrap().payload,
        b"{}"
    );
    assert_eq!(broker.retained("porch/raw").unwrap().payload, [0, 255, 10]);
    assert!(broker.retained("porch/light/state").is_none());

    // An empty retained payload deletes the retained message.
    client
        .publish(retained_state("porch/light/config", ""))
        .await
        .unwrap();
    assert!(broker.retained("porch/light/config").is_none());
}

#[tokio::test(start_paused = true)]
async fn a_qos_1_publish_waits_for_the_acknowledgement() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    broker.stop_answering();
    let waiting = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .publish(Publish::text("a/b", "x").qos(QoS::AtLeastOnce))
                .await
        }
    });
    broker.settle().await;
    assert!(!waiting.is_finished(), "no acknowledgement yet");
    broker.resume_answering();
    within(waiting).await.unwrap().unwrap();
    assert_eq!(broker.published().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn many_publishes_at_once_are_all_acknowledged() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    let mut tasks = Vec::new();
    for number in 0..200 {
        let client = client.clone();
        tasks.push(tokio::spawn(async move {
            client
                .publish(Publish::text(format!("n/{number}"), "x").qos(QoS::AtLeastOnce))
                .await
        }));
    }
    for task in tasks {
        within(task).await.unwrap().unwrap();
    }
    assert_eq!(broker.published().len(), 200);
}

#[tokio::test(start_paused = true)]
async fn a_large_message_goes_through_a_small_pipe() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    let mut commands = client.subscribe("big/#").await.unwrap();
    let payload = vec![7u8; 300_000];
    client
        .publish(Publish::new("big/one", payload.clone()).qos(QoS::AtLeastOnce))
        .await
        .unwrap();
    assert_eq!(broker.next_published().await.payload, payload);
    // And back, in pieces that no read of the client lines up with.
    let message = within(commands.next()).await.unwrap();
    assert_eq!(message.payload, payload);
}

#[tokio::test(start_paused = true)]
async fn bad_messages_are_refused_before_sending() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    for topic in ["", "a/+", "a/#", "a\0b"] {
        assert!(
            client
                .publish(Publish::text(topic, "x"))
                .await
                .unwrap_err()
                .not_sent(),
            "{topic:?}"
        );
        assert!(matches!(
            client.publish(Publish::text(topic, "x")).await,
            Err(PublishError::Invalid(_))
        ));
    }
    let small = Client::start(
        broker.connector(),
        Options::new("small").max_packet_size(100),
    )
    .unwrap();
    assert!(matches!(
        small.publish(Publish::new("a", vec![0; 200])).await,
        Err(PublishError::Invalid(_))
    ));
    assert_eq!(broker.published(), [] as [Publish; 0]);
}

// ---- Publishing without a connection ----

#[tokio::test(start_paused = true)]
async fn publishes_that_are_not_retained_state_fail_at_once_without_a_connection() {
    let broker = FakeBroker::new();
    broker.refuse_connections(true);
    let client = start(&broker);
    sleep(Duration::from_millis(10)).await;
    let refused = [
        Publish::text("a", "x"),
        Publish::text("a", "x").retain(true),
        Publish::text("a", "x").qos(QoS::AtLeastOnce),
    ];
    for message in refused {
        let error = client.publish(message).await.unwrap_err();
        assert_eq!(error, PublishError::NotConnected);
        assert!(error.not_sent());
    }
}

#[tokio::test(start_paused = true)]
async fn retained_qos_1_state_waits_and_the_latest_per_topic_wins() {
    let broker = FakeBroker::new();
    broker.refuse_connections(true);
    let client = start(&broker);
    sleep(Duration::from_millis(10)).await;

    let mut waiting = Vec::new();
    for (topic, payload) in [("a", "1"), ("b", "x"), ("a", "2"), ("a", "3")] {
        let client = client.clone();
        waiting.push(tokio::spawn(async move {
            client.publish(retained_state(topic, payload)).await
        }));
        broker.settle().await;
    }
    assert_eq!(broker.published(), [] as [Publish; 0]);

    broker.refuse_connections(false);
    let results: Vec<_> = {
        let mut results = Vec::new();
        for task in waiting {
            results.push(within(task).await.unwrap());
        }
        results
    };
    assert_eq!(
        results,
        [
            Err(PublishError::Superseded),
            Ok(()),
            Err(PublishError::Superseded),
            Ok(()),
        ]
    );
    // Sent in the order of the surviving publishes.
    let sent: Vec<_> = broker
        .take_published()
        .into_iter()
        .map(|message| (message.topic, message.payload))
        .collect();
    assert_eq!(
        sent,
        [
            ("b".to_owned(), b"x".to_vec()),
            ("a".to_owned(), b"3".to_vec())
        ]
    );
    assert_eq!(broker.retained("a").unwrap().payload, b"3");
}

#[tokio::test(start_paused = true)]
async fn a_publish_that_waits_is_sent_even_if_nobody_waits_for_it() {
    let broker = FakeBroker::new();
    broker.refuse_connections(true);
    let client = start(&broker);
    sleep(Duration::from_millis(10)).await;
    // The future is dropped after its first poll.
    let _ = tokio::time::timeout(
        Duration::from_millis(5),
        client.publish(retained_state("a", "1")),
    )
    .await;
    broker.refuse_connections(false);
    assert_eq!(within(broker.next_published()).await.payload, b"1");
}

#[tokio::test(start_paused = true)]
async fn a_publish_in_flight_when_the_connection_ends_has_an_unknown_outcome() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    broker.stop_answering();
    let waiting = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .publish(Publish::text("a", "x").qos(QoS::AtLeastOnce))
                .await
        }
    });
    broker.settle().await;
    broker.drop_connection();
    broker.resume_answering();
    let error = within(waiting).await.unwrap().unwrap_err();
    assert_eq!(error, PublishError::OutcomeUnknown);
    assert!(!error.not_sent());
    // Not repeated by the client: nothing was published after the reconnect.
    within(client.wait_connected()).await.unwrap();
    broker.settle().await;
    assert_eq!(broker.published(), [] as [Publish; 0]);
}

// ---- Subscribing ----

#[tokio::test(start_paused = true)]
async fn messages_reach_the_streams_whose_filters_match() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    let mut exact = client.subscribe("porch/light/set").await.unwrap();
    let mut plus = client.subscribe("porch/+/set").await.unwrap();
    let mut hash = client.subscribe("porch/#").await.unwrap();
    assert_eq!(exact.filter(), "porch/light/set");

    broker.publish(Publish::text("porch/light/set", "1"));
    broker.publish(Publish::text("porch/fan/set", "2"));
    broker.publish(Publish::text("porch/light/state", "3"));
    broker.publish(Publish::text("garden/light/set", "4"));

    let texts = |messages: Vec<crabode_mqtt::Message>| -> Vec<String> {
        messages
            .into_iter()
            .map(|message| message.payload_str().unwrap().to_owned())
            .collect()
    };
    broker.settle().await;
    let drain = |subscription: &mut crabode_mqtt::Subscription| {
        let mut messages = Vec::new();
        while let Some(message) = subscription.try_next() {
            assert!(!message.retain);
            messages.push(message);
        }
        messages
    };
    // The broker sends a copy per matching subscription (three for "1", two for "2"), and
    // every copy goes to every stream whose filter matches: see `Client::subscribe`.
    assert_eq!(texts(drain(&mut exact)), ["1", "1", "1"]);
    assert_eq!(texts(drain(&mut plus)), ["1", "1", "1", "2", "2"]);
    assert_eq!(texts(drain(&mut hash)), ["1", "1", "1", "2", "2", "3"]);
}

#[tokio::test(start_paused = true)]
async fn the_clients_own_publishes_come_back_if_it_subscribes() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    let mut stream = client.subscribe("loop/#").await.unwrap();
    client.publish(Publish::text("loop/a", "x")).await.unwrap();
    let message = within(stream.next()).await.unwrap();
    assert_eq!(
        (message.topic.as_str(), message.payload_str()),
        ("loop/a", Some("x"))
    );
}

#[tokio::test(start_paused = true)]
async fn retained_messages_arrive_on_subscribe_and_say_so() {
    let broker = FakeBroker::new();
    broker.publish(retained_state("cfg/a", "1"));
    broker.publish(retained_state("cfg/b", "2"));
    broker.publish(retained_state("other/c", "3"));
    let client = connected(&broker).await;
    let mut stream = client.subscribe("cfg/+").await.unwrap();
    let mut seen = Vec::new();
    for _ in 0..2 {
        let message = within(stream.next()).await.unwrap();
        assert!(message.retain, "{message:?}");
        seen.push(message.topic);
    }
    seen.sort();
    assert_eq!(seen, ["cfg/a", "cfg/b"]);

    // What is published while subscribed is news, also when it is retained.
    broker.publish(retained_state("cfg/c", "4"));
    let message = within(stream.next()).await.unwrap();
    assert_eq!(message.topic, "cfg/c");
    assert!(!message.retain);
}

#[tokio::test(start_paused = true)]
async fn a_second_stream_on_a_filter_gets_the_retained_messages_and_the_first_does_not_get_them_again()
 {
    let broker = FakeBroker::new();
    broker.publish(retained_state("t/a", "1"));
    let client = connected(&broker).await;
    let mut first = client.subscribe("t/#").await.unwrap();
    assert_eq!(within(first.next()).await.unwrap().topic, "t/a");

    let mut second = client.subscribe("t/#").await.unwrap();
    let message = within(second.next()).await.unwrap();
    assert_eq!((message.topic.as_str(), message.retain), ("t/a", true));
    broker.settle().await;
    assert_eq!(first.try_next(), None, "the first stream saw it already");

    // A stream with another filter that overlaps is new too, and only it gets them.
    let mut third = client.subscribe("t/a").await.unwrap();
    assert!(within(third.next()).await.unwrap().retain);
    broker.settle().await;
    assert_eq!(first.try_next(), None);
    assert_eq!(second.try_next(), None);

    // Live news goes to all.
    broker.publish(Publish::text("t/a", "2"));
    for stream in [&mut first, &mut second, &mut third] {
        let message = within(stream.next()).await.unwrap();
        assert_eq!((message.payload_str(), message.retain), (Some("2"), false));
    }
}

#[tokio::test(start_paused = true)]
async fn dropping_the_last_stream_of_a_filter_unsubscribes() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    let first = client.subscribe("a/b").await.unwrap();
    let second = client.subscribe("a/b").await.unwrap();
    let other = client.subscribe("c/#").await.unwrap();
    assert_eq!(broker.subscriptions(), ["a/b", "c/#"]);

    drop(first);
    broker.settle().await;
    assert_eq!(
        broker.subscriptions(),
        ["a/b", "c/#"],
        "another stream still uses it"
    );
    drop(second);
    within(broker.wait_until_unsubscribed("a/b")).await;
    assert_eq!(broker.subscriptions(), ["c/#"]);
    drop(other);
    within(broker.wait_until_unsubscribed("c/#")).await;
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_is_dropped_while_it_waits_for_the_broker_does_not_stay_subscribed() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    broker.stop_answering();
    let attempt = tokio::time::timeout(Duration::from_secs(1), client.subscribe("a/b")).await;
    assert!(attempt.is_err(), "the broker did not answer");
    broker.resume_answering();
    within(broker.wait_until_unsubscribed("a/b")).await;
}

#[tokio::test(start_paused = true)]
async fn the_broker_can_refuse_a_subscription() {
    let broker = FakeBroker::new();
    broker.refuse_subscriptions_to("secret/#");
    let client = connected(&broker).await;
    assert!(matches!(
        client.subscribe("secret/#").await,
        Err(SubscribeError::Refused)
    ));
    assert!(matches!(
        client.subscribe("a/#/b").await,
        Err(SubscribeError::InvalidFilter)
    ));
    assert!(matches!(
        client.subscribe("").await,
        Err(SubscribeError::InvalidFilter)
    ));
    assert!(client.subscribe("fine/#").await.is_ok());
}

#[tokio::test(start_paused = true)]
async fn subscribing_without_a_connection_waits_for_it() {
    let broker = FakeBroker::new();
    broker.refuse_connections(true);
    let client = start(&broker);
    let waiting = tokio::spawn({
        let client = client.clone();
        async move { client.subscribe("a/b").await }
    });
    sleep(Duration::from_secs(20)).await;
    assert!(!waiting.is_finished());
    broker.refuse_connections(false);
    let mut stream = within(waiting).await.unwrap().unwrap();
    broker.publish(Publish::text("a/b", "hi"));
    assert_eq!(
        within(stream.next()).await.unwrap().payload_str(),
        Some("hi")
    );
}

#[tokio::test(start_paused = true)]
async fn streams_survive_a_reconnect_and_get_the_retained_messages_again() {
    let broker = FakeBroker::new();
    broker.publish(retained_state("cfg/a", "1"));
    let client = connected(&broker).await;
    let mut stream = client.subscribe("cfg/#").await.unwrap();
    let mut commands = client.subscribe("cmd/+").await.unwrap();
    assert!(within(stream.next()).await.unwrap().retain);

    for round in 2..=4u64 {
        broker.drop_connection();
        state_where(&client, |state| {
            *state == ConnectionState::Connected { connections: round }
        })
        .await;
        // Subscribed again to both filters, with no help.
        assert_eq!(broker.subscriptions(), ["cfg/#", "cmd/+"]);
        let message = within(stream.next()).await.unwrap();
        assert_eq!((message.topic.as_str(), message.retain), ("cfg/a", true));

        broker.publish(Publish::text("cmd/x", round.to_string()));
        let command = within(commands.next()).await.unwrap();
        assert_eq!(command.payload_str(), Some(round.to_string().as_str()));
        assert!(!command.retain);
    }
    broker.settle().await;
    assert_eq!(stream.try_next(), None);
}

#[tokio::test(start_paused = true)]
async fn overlapping_filters_see_a_message_once_per_subscription() {
    // What Mosquitto does (checked in `real_broker.rs`): the broker sends a copy for each
    // matching subscription, and the client hands each copy to every matching stream.
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    let mut a = client.subscribe("x/+").await.unwrap();
    let mut b = client.subscribe("x/#").await.unwrap();
    broker.publish(Publish::text("x/y", "1"));
    for stream in [&mut a, &mut b] {
        for _ in 0..2 {
            assert_eq!(
                within(stream.next()).await.unwrap().payload_str(),
                Some("1")
            );
        }
    }
    broker.settle().await;
    assert_eq!((a.try_next(), b.try_next()), (None, None));
}

#[tokio::test(start_paused = true)]
async fn qos_1_messages_to_the_client_are_acknowledged_and_delivered() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    let mut stream = client.subscribe("q/#").await.unwrap();
    for number in 0..5 {
        broker.publish(Publish::text("q/1", number.to_string()).qos(QoS::AtLeastOnce));
    }
    for number in 0..5 {
        let message = within(stream.next()).await.unwrap();
        assert_eq!(message.payload_str(), Some(number.to_string().as_str()));
    }
}

// ---- Hooks ----

#[tokio::test(start_paused = true)]
async fn the_hook_runs_on_every_connection_before_anything_else() {
    let broker = FakeBroker::new();
    broker.refuse_connections(true);
    let client = start(&broker);
    client.on_connect(|info| {
        vec![
            retained_state("app/availability", "online"),
            Publish::text("app/info", format!("connection {}", info.connections))
                .qos(QoS::AtLeastOnce),
        ]
    });
    // A state publish that waits for the connection: sent after the hook's messages.
    let waiting = tokio::spawn({
        let client = client.clone();
        async move { client.publish(retained_state("app/state", "on")).await }
    });
    broker.settle().await;
    let mut stream = {
        broker.refuse_connections(false);
        within(client.subscribe("app/state")).await.unwrap()
    };
    within(waiting).await.unwrap().unwrap();
    let topics = |messages: Vec<Publish>| -> Vec<String> {
        messages
            .into_iter()
            .map(|message| {
                format!(
                    "{}={}",
                    message.topic,
                    String::from_utf8(message.payload).unwrap()
                )
            })
            .collect()
    };
    assert_eq!(
        topics(broker.take_published()),
        [
            "app/availability=online",
            "app/info=connection 1",
            "app/state=on"
        ]
    );
    // The subscription came before the publish that waited, so it is news.
    assert!(!within(stream.next()).await.unwrap().retain);

    // Again after a reconnect; the state is not repeated, the hook is.
    broker.drop_connection();
    state_where(&client, |state| {
        matches!(state, ConnectionState::Connected { connections: 2 })
    })
    .await;
    assert_eq!(
        topics(vec![
            within(broker.next_published()).await,
            within(broker.next_published()).await
        ]),
        ["app/availability=online", "app/info=connection 2"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_hook_registered_while_connected_runs_at_once() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    client.on_connect(|info| {
        assert!(info.is_first());
        vec![Publish::text("hooked", "now")]
    });
    assert_eq!(within(broker.next_published()).await.topic, "hooked");
}

// ---- Ending ----

#[tokio::test(start_paused = true)]
async fn an_unclean_end_publishes_the_will() {
    let broker = FakeBroker::new();
    let will = retained_state("app/availability", "offline");
    let client = Client::start(broker.connector(), options().will(will.clone())).unwrap();
    within(client.wait_connected()).await.unwrap();
    broker.drop_connection();
    within(async {
        while broker.delivered_wills().is_empty() {
            broker.settle().await;
        }
    })
    .await;
    assert_eq!(broker.delivered_wills(), std::slice::from_ref(&will));
    assert_eq!(
        broker.retained("app/availability").unwrap().payload,
        b"offline"
    );
    assert_eq!(broker.clean_disconnects(), 0);
}

#[tokio::test(start_paused = true)]
async fn shutdown_publishes_the_farewell_and_the_will_is_discarded() {
    let broker = FakeBroker::new();
    let client = Client::start(
        broker.connector(),
        options().will(retained_state("app/availability", "will")),
    )
    .unwrap();
    client.on_connect(|_| vec![retained_state("app/availability", "online")]);
    within(client.wait_connected()).await.unwrap();
    let mut stream = client.subscribe("x").await.unwrap();

    client
        .shutdown(Some(retained_state("app/availability", "offline")))
        .await
        .unwrap();
    assert_eq!(
        broker.retained("app/availability").unwrap().payload,
        b"offline"
    );
    within(broker.wait_until_disconnected()).await;
    broker.settle().await;
    assert_eq!(broker.clean_disconnects(), 1);
    assert_eq!(broker.delivered_wills(), [] as [Publish; 0]);
    assert_eq!(
        client.state(),
        ConnectionState::Closed(CloseReason::Requested)
    );
    // The streams end, and nothing is sent any more.
    assert_eq!(within(stream.next()).await, None);
    assert_eq!(
        client.publish(Publish::text("a", "b")).await,
        Err(PublishError::Closed)
    );
    assert_eq!(client.shutdown(None).await, Err(PublishError::Closed));
    // No reconnect.
    sleep(Duration::from_secs(600)).await;
    assert_eq!(broker.connection_attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn shutdown_without_a_farewell_still_disconnects_cleanly() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    client.shutdown(None).await.unwrap();
    within(broker.wait_until_disconnected()).await;
    broker.settle().await;
    assert_eq!(broker.clean_disconnects(), 1);
}

#[tokio::test(start_paused = true)]
async fn shutdown_without_a_connection_ends_the_session_and_says_the_farewell_was_not_sent() {
    let broker = FakeBroker::new();
    broker.refuse_connections(true);
    let client = start(&broker);
    sleep(Duration::from_secs(5)).await;
    let result = client.shutdown(Some(Publish::text("a", "offline"))).await;
    assert_eq!(result, Err(PublishError::NotConnected));
    assert_eq!(
        client.state(),
        ConnectionState::Closed(CloseReason::Requested)
    );
    let attempts = broker.connection_attempts();
    sleep(Duration::from_secs(600)).await;
    assert_eq!(broker.connection_attempts(), attempts);
}

#[tokio::test(start_paused = true)]
async fn a_farewell_the_broker_never_acknowledges_gives_up_after_five_seconds() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    broker.stop_answering();
    let started = Instant::now();
    let result = client
        .shutdown(Some(Publish::text("a", "offline").qos(QoS::AtLeastOnce)))
        .await;
    assert_eq!(result, Err(PublishError::OutcomeUnknown));
    assert_eq!(started.elapsed(), Duration::from_secs(5));
    assert_eq!(
        client.state(),
        ConnectionState::Closed(CloseReason::Requested)
    );
}

#[tokio::test(start_paused = true)]
async fn dropping_every_handle_ends_the_connection_and_the_will_is_published() {
    let broker = FakeBroker::new();
    let client = Client::start(
        broker.connector(),
        options().will(Publish::text("app/availability", "offline")),
    )
    .unwrap();
    within(client.wait_connected()).await.unwrap();
    let mut state = client.watch_state();
    let stream = client.subscribe("a").await.unwrap();
    drop(client);
    broker.settle().await;
    assert_eq!(broker.connections(), 1, "a stream is still a handle");
    drop(stream);
    within(broker.wait_until_disconnected()).await;
    within(async {
        while broker.delivered_wills().is_empty() {
            broker.settle().await;
        }
    })
    .await;
    assert_eq!(broker.clean_disconnects(), 0);
    state.changed().await.unwrap();
    assert_eq!(
        *state.borrow(),
        ConnectionState::Closed(CloseReason::Abandoned)
    );
}

// ---- A broker that sends nonsense ----

/// A "broker" that answers `CONNECT` with a good `CONNACK` and then sends `after`, on every
/// connection, and counts the connections.
struct Scripted {
    after: Vec<u8>,
    attempts: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl crabode_mqtt::Connect for Scripted {
    fn connect(&self) -> crabode_mqtt::ConnectFuture<'_> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        Box::pin(async move {
            self.attempts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (client_end, mut broker_end) = tokio::io::duplex(1 << 16);
            let after = self.after.clone();
            tokio::spawn(async move {
                let mut buffer = [0u8; 256];
                if broker_end.read(&mut buffer).await.unwrap_or(0) == 0 {
                    return;
                }
                drop(broker_end.write_all(&[0x20, 0x02, 0x00, 0x00]).await);
                drop(broker_end.write_all(&after).await);
                // Keep the connection open: the client has to be the one to end it.
                while broker_end.read(&mut buffer).await.unwrap_or(0) > 0 {}
            });
            Ok(Box::new(client_end) as Box<dyn crabode_mqtt::Stream>)
        })
    }
}

#[tokio::test(start_paused = true)]
async fn nonsense_from_the_broker_ends_the_connection_and_is_tried_again_later() {
    // A reserved packet type; a packet that only a client sends; a length of 256 MB (more
    // than the limit, announced before any of the body); a length of five bytes.
    let cases: [&[u8]; 4] = [
        &[0xF0, 0x00],
        &[0xC0, 0x00],
        &[0x30, 0xFF, 0xFF, 0xFF, 0x7F],
        &[0x30, 0x80, 0x80, 0x80, 0x80, 0x01],
    ];
    for after in cases {
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let client = Client::start(
            Scripted {
                after: after.to_vec(),
                attempts: attempts.clone(),
            },
            options(),
        )
        .unwrap();
        let state = state_where(&client, |state| {
            matches!(state, ConnectionState::Reconnecting { .. })
        })
        .await;
        assert!(
            matches!(
                state,
                ConnectionState::Reconnecting {
                    cause: LinkError::Protocol(_),
                    ..
                }
            ),
            "{after:02X?}: {state:?}"
        );
        // Not a tight loop: one try per backoff period, which doubles.
        sleep(Duration::from_secs(10)).await;
        let tries = attempts.load(std::sync::atomic::Ordering::SeqCst);
        assert!(
            (3..=4).contains(&tries),
            "{after:02X?}: {tries} tries in 10 s"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn packet_ids_wrap_around_and_are_not_reused_while_in_flight() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    // One that stays in flight through the whole wrap-around of the ids (if its id were
    // reused, the answer to the other publish would end it early).
    broker.stop_answering();
    let slow = {
        let client = client.clone();
        tokio::spawn(async move {
            client
                .publish(Publish::text("slow", "x").qos(QoS::AtLeastOnce))
                .await
        })
    };
    broker.settle().await;
    broker.resume_answering();
    for number in 0..70_000u32 {
        within(client.publish(Publish::text("n", number.to_string()).qos(QoS::AtLeastOnce)))
            .await
            .unwrap();
    }
    assert_eq!(broker.published().len(), 70_001);
    within(slow).await.unwrap().unwrap();
}

// ---- Where the retained messages end ----

#[tokio::test(start_paused = true)]
async fn retained_returns_what_was_retained_and_nothing_else() {
    let broker = FakeBroker::new();
    broker.publish(retained_state("r/1", "old"));
    broker.publish(retained_state("r/2", "other"));
    let client = connected(&broker).await;
    let mut sub = within(client.subscribe("r/#")).await.unwrap();
    let batch = within(sub.retained()).await;
    let mut payloads: Vec<_> = batch.iter().map(|m| m.payload_str().unwrap()).collect();
    payloads.sort_unstable();
    assert_eq!(payloads, ["old", "other"]);
    assert!(batch.iter().all(|m| m.retain));
    // Calling it again has nothing more.
    assert_eq!(
        within(sub.retained()).await,
        [] as [crabode_mqtt::Message; 0]
    );
    // Live messages come through `next` as before.
    broker.publish(Publish::text("r/3", "live"));
    assert_eq!(
        within(sub.next()).await.unwrap().payload_str(),
        Some("live")
    );
}

#[tokio::test(start_paused = true)]
async fn retained_is_empty_when_nothing_is_retained() {
    let broker = FakeBroker::new();
    let client = connected(&broker).await;
    let mut sub = within(client.subscribe("nothing/here")).await.unwrap();
    assert_eq!(
        within(sub.retained()).await,
        [] as [crabode_mqtt::Message; 0]
    );
}

#[tokio::test(start_paused = true)]
async fn a_live_message_that_beats_the_end_of_the_retained_ones_is_kept() {
    let broker = FakeBroker::new();
    broker.publish(retained_state("r/1", "old"));
    let client = connected(&broker).await;
    let mut sub = within(client.subscribe("r/#")).await.unwrap();
    // Before anything is read, a live message arrives.
    broker.publish(Publish::text("r/2", "live"));
    broker.settle().await;
    let batch = within(sub.retained()).await;
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].payload_str(), Some("old"));
    assert_eq!(
        within(sub.next()).await.unwrap().payload_str(),
        Some("live")
    );
}
