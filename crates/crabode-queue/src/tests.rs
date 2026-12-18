use std::fmt::Write as _;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::Wake;
use std::time::Duration;

use super::*;

fn limit(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap_or(NonZeroUsize::MIN)
}

fn drain<T>(receiver: &mut Receiver<T>) -> Vec<Result<T, Lagged>> {
    std::iter::from_fn(|| receiver.try_recv()).collect()
}

#[derive(Default)]
struct CountWakes(AtomicUsize);

impl Wake for CountWakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn items_come_out_in_the_order_they_went_in() {
    let (sender, mut receiver) = channel(limit(10));
    for item in 0..10 {
        sender.send(item).unwrap();
    }
    assert_eq!(drain(&mut receiver), (0..10).map(Ok).collect::<Vec<_>>());
}

#[test]
fn past_the_limit_the_newest_are_dropped_and_counted_after_the_ones_kept() {
    let (sender, mut receiver) = channel(limit(3));
    for item in 1..=7 {
        sender.send(item).unwrap();
    }
    assert_eq!(
        drain(&mut receiver),
        [Ok(1), Ok(2), Ok(3), Err(Lagged { missed: 4 })]
    );
    assert_eq!(receiver.try_recv(), None);
}

#[test]
fn the_count_comes_before_the_first_item_that_fits_again() {
    let (sender, mut receiver) = channel(limit(2));
    for item in 1..=4 {
        sender.send(item).unwrap();
    }
    assert_eq!(receiver.try_recv(), Some(Ok(1)));
    sender.send(5).unwrap();
    sender.send(6).unwrap();
    assert_eq!(
        drain(&mut receiver),
        [
            Ok(2),
            Err(Lagged { missed: 2 }),
            Ok(5),
            Err(Lagged { missed: 1 })
        ],
        "5 fitted once 1 was read; 6 did not, and a reader that caught up hears of it at once"
    );
    sender.send(7).unwrap();
    assert_eq!(drain(&mut receiver), [Ok(7)]);
}

#[test]
fn the_count_is_told_once() {
    let (sender, mut receiver) = channel(limit(1));
    for item in 1..=3 {
        sender.send(item).unwrap();
    }
    assert_eq!(drain(&mut receiver), [Ok(1), Err(Lagged { missed: 2 })]);
    sender.send(4).unwrap();
    assert_eq!(drain(&mut receiver), [Ok(4)]);
}

#[test]
fn an_unlimited_item_always_goes_in_and_takes_no_room() {
    let (sender, mut receiver) = channel(limit(1));
    sender.send(1).unwrap();
    sender.send(2).unwrap();
    sender.send_unlimited(100).unwrap();
    sender.send_unlimited(101).unwrap();
    assert_eq!(receiver.try_recv(), Some(Ok(1)));
    sender.send(3).unwrap();
    assert_eq!(
        drain(&mut receiver),
        [Err(Lagged { missed: 1 }), Ok(100), Ok(101), Ok(3)]
    );
}

#[test]
fn the_queue_ends_after_its_items_when_every_sender_is_gone() {
    let (sender, mut receiver) = channel(limit(1));
    let other = sender.clone();
    sender.send(1).unwrap();
    other.send(2).unwrap();
    drop(sender);
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(Ok(1))));
    assert_eq!(
        receiver.poll_recv(&mut cx),
        Poll::Ready(Some(Err(Lagged { missed: 1 })))
    );
    assert_eq!(
        receiver.poll_recv(&mut cx),
        Poll::Pending,
        "one sender is left"
    );
    drop(other);
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(None));
}

#[test]
fn a_sender_learns_that_the_reader_is_gone_and_the_items_are_freed() {
    let (sender, receiver) = channel(limit(4));
    let item = Arc::new(());
    sender.send(Arc::clone(&item)).unwrap();
    assert!(!sender.is_closed());
    drop(receiver);
    assert!(sender.is_closed());
    assert_eq!(Arc::strong_count(&item), 1, "the queued item is dropped");
    assert_eq!(sender.send(Arc::clone(&item)), Err(Closed));
    assert_eq!(sender.send_unlimited(Arc::clone(&item)), Err(Closed));
    assert_eq!(Arc::strong_count(&item), 1);
}

#[test]
fn a_waiting_reader_is_woken_by_a_send_by_an_unlimited_send_and_by_the_last_sender_leaving() {
    let wakes = Arc::new(CountWakes::default());
    let waker = Waker::from(Arc::clone(&wakes));
    let mut cx = Context::from_waker(&waker);
    let (sender, mut receiver) = channel(limit(1));

    assert_eq!(receiver.poll_recv(&mut cx), Poll::Pending);
    sender.send(1).unwrap();
    assert_eq!(wakes.0.load(Ordering::SeqCst), 1);
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(Ok(1))));

    assert_eq!(receiver.poll_recv(&mut cx), Poll::Pending);
    sender.send_unlimited(2).unwrap();
    assert_eq!(wakes.0.load(Ordering::SeqCst), 2);
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(Some(Ok(2))));

    assert_eq!(receiver.poll_recv(&mut cx), Poll::Pending);
    let other = sender.clone();
    drop(sender);
    assert_eq!(wakes.0.load(Ordering::SeqCst), 2, "a sender is left");
    drop(other);
    assert_eq!(wakes.0.load(Ordering::SeqCst), 3);
    assert_eq!(receiver.poll_recv(&mut cx), Poll::Ready(None));
}

#[test]
fn a_dropped_item_wakes_nobody() {
    let wakes = Arc::new(CountWakes::default());
    let waker = Waker::from(Arc::clone(&wakes));
    let (sender, mut receiver) = channel(limit(1));
    sender.send(1).unwrap();
    assert_eq!(
        receiver.poll_recv(&mut Context::from_waker(&waker)),
        Poll::Ready(Some(Ok(1)))
    );
    sender.send(2).unwrap();
    sender.send(3).unwrap();
    assert_eq!(wakes.0.load(Ordering::SeqCst), 0, "nobody was waiting");
}

#[tokio::test(start_paused = true)]
async fn recv_waits_for_a_send_from_another_task() {
    let (sender, mut receiver) = channel(limit(8));
    let task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        sender.send("late").unwrap();
    });
    assert_eq!(receiver.recv().await, Some(Ok("late")));
    assert_eq!(receiver.recv().await, None);
    task.await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_recv_takes_nothing() {
    let (sender, mut receiver) = channel(limit(8));
    let timed_out = tokio::time::timeout(Duration::from_secs(1), receiver.recv()).await;
    assert!(timed_out.is_err());
    sender.send(1).unwrap();
    assert_eq!(receiver.recv().await, Some(Ok(1)));
}

#[test]
fn many_threads_sending_lose_nothing_below_the_limit_and_count_everything_above_it() {
    let (sender, mut receiver) = channel(limit(1000));
    let threads: Vec<_> = (0..4)
        .map(|thread| {
            let sender = sender.clone();
            std::thread::spawn(move || {
                for item in 0..500 {
                    sender.send(thread * 1000 + item).unwrap();
                }
            })
        })
        .collect();
    drop(sender);
    for thread in threads {
        thread.join().unwrap();
    }
    let all = drain(&mut receiver);
    let kept = all.iter().filter(|entry| entry.is_ok()).count();
    let missed: u64 = all
        .iter()
        .filter_map(|entry| entry.as_ref().err().map(|lagged| lagged.missed))
        .sum();
    assert_eq!(kept, 1000);
    assert_eq!(missed, 1000);
    assert_eq!(receiver.try_recv(), None);
}

#[tokio::test(start_paused = true)]
async fn closed_waits_until_the_reader_is_gone() {
    let (sender, receiver) = channel::<u8>(limit(1));
    let other = sender.clone();
    let waiting = tokio::spawn(async move { other.closed().await });
    assert!(
        tokio::time::timeout(Duration::from_secs(1), sender.closed())
            .await
            .is_err(),
        "the reader is still there"
    );
    drop(receiver);
    sender.closed().await;
    waiting.await.unwrap();
}

#[test]
fn the_default_limit_is_home_assistants() {
    assert_eq!(DEFAULT_LIMIT.get(), 4096);
}

fn is_send_and_sync<T: Send + Sync>() {}

#[test]
fn the_ends_can_move_between_threads_when_the_items_can() {
    is_send_and_sync::<Sender<String>>();
    is_send_and_sync::<Receiver<String>>();
    is_send_and_sync::<SkipLagged<Receiver<String>>>();
    is_send_and_sync::<Lagged>();
    is_send_and_sync::<Closed>();
}

/// Counts the events with the level and the fields that a test looks at.
#[derive(Clone, Default)]
struct Warnings(Arc<Mutex<Vec<String>>>);

struct Fields(String);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
        let _ = write!(self.0, "{}={value:?} ", field.name());
    }
}

impl tracing::Subscriber for Warnings {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut fields = Fields(format!("{} ", event.metadata().level()));
        event.record(&mut fields);
        self.0.lock().unwrap().push(fields.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[tokio::test(start_paused = true)]
async fn skip_lagged_yields_the_items_and_warns_once_for_each_gap() {
    let warnings = Warnings::default();
    let _guard = tracing::subscriber::set_default(warnings.clone());
    let (sender, receiver) = channel(limit(2));
    let mut items = receiver.skip_lagged("rings");
    for item in 1..=5 {
        sender.send(item).unwrap();
    }
    assert_eq!(items.next().await, Some(1));
    assert_eq!(items.next().await, Some(2));
    sender.send(6).unwrap();
    assert_eq!(items.next().await, Some(6));
    drop(sender);
    assert_eq!(items.next().await, None);

    let warnings = warnings.0.lock().unwrap();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("WARN "), "{warnings:?}");
    assert!(warnings[0].contains("what=rings"), "{warnings:?}");
    assert!(warnings[0].contains("missed=3"), "{warnings:?}");
}

#[tokio::test(start_paused = true)]
async fn skip_lagged_is_a_stream() {
    use futures_core::Stream;
    let (sender, receiver) = channel(limit(4));
    sender.send(1).unwrap();
    drop(sender);
    let mut items = std::pin::pin!(SkipLagged::new(receiver, String::from("numbers")));
    let waker = Waker::from(Arc::new(CountWakes::default()));
    let mut cx = Context::from_waker(&waker);
    assert_eq!(items.as_mut().poll_next(&mut cx), Poll::Ready(Some(1)));
    assert_eq!(items.as_mut().poll_next(&mut cx), Poll::Ready(None));
}

#[test]
fn lagged_says_item_or_items_by_the_count() {
    assert_eq!(
        Lagged { missed: 1 }.to_string(),
        "the reader fell behind and 1 item was dropped"
    );
    assert_eq!(
        Lagged { missed: 3 }.to_string(),
        "the reader fell behind and 3 items were dropped"
    );
}
