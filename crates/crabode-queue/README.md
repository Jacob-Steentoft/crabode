# crabode-queue

The queue between a connection and the code that reads from it: bounded, never blocking the
connection, and saying how much a slow reader missed.

It is used by every stream in [`crabode`](https://github.com/Jacob-Steentoft/crabode): the events of a
Home Assistant subscription, the changes of states, trigger firings, MQTT messages and MQTT entity
commands. Programs do not use this crate directly; they meet its [`Lagged`] in those streams, and
[`SkipLagged`] where they would rather not handle it.

- **The connection never waits for a reader.** A send never blocks, so one slow reader cannot
  hold up the socket, and with it every call and every other stream.
- **The queue has a limit.** When a reader is that many items behind, new items are dropped and
  counted, so a reader that stays slower than its items cannot take all the memory.
- **The reader is told.** After the items it already has, the reader gets one [`Lagged`] with
  the number it missed, and then the items that came after, in order. It is the same
  behaviour as Tokio's `broadcast` channel, except that the newest items are dropped, not the
  oldest, and nothing is allocated before it is sent.

```
use std::num::NonZeroUsize;
use crabode_queue::{Lagged, channel};

# #[tokio::main(flavor = "current_thread")] async fn main() {
let (sender, mut receiver) = channel(NonZeroUsize::new(2).unwrap());
for item in 1..=5 {
    sender.send(item).unwrap();
}
drop(sender);
assert_eq!(receiver.recv().await, Some(Ok(1)));
assert_eq!(receiver.recv().await, Some(Ok(2)));
assert_eq!(receiver.recv().await, Some(Err(Lagged { missed: 3 })));
assert_eq!(receiver.recv().await, None);
# }
```

## Map

| Item | What it is |
|---|---|
| [`channel`] | Makes a queue with a limit: a [`Sender`] and a [`Receiver`]. |
| [`Sender`] | Sends without waiting; [`send_unlimited`] for the items that must not be lost. |
| [`Receiver`] | Reads with [`recv`], `try_recv` or as a `Stream`. |
| [`Lagged`] | The gap: how many items were dropped at this point. |
| [`SkipLagged`] | A stream of the items alone: each gap is logged as a warning and skipped. |
| [`DEFAULT_LIMIT`] | 4096, the limit every queue in crabode has unless it is set. |

## Cargo features

None.

[`Lagged`]: https://docs.rs/crabode-queue/latest/crabode_queue/struct.Lagged.html
[`SkipLagged`]: https://docs.rs/crabode-queue/latest/crabode_queue/struct.SkipLagged.html
[`channel`]: https://docs.rs/crabode-queue/latest/crabode_queue/fn.channel.html
[`Sender`]: https://docs.rs/crabode-queue/latest/crabode_queue/struct.Sender.html
[`Receiver`]: https://docs.rs/crabode-queue/latest/crabode_queue/struct.Receiver.html
[`send_unlimited`]: https://docs.rs/crabode-queue/latest/crabode_queue/struct.Sender.html#method.send_unlimited
[`recv`]: https://docs.rs/crabode-queue/latest/crabode_queue/struct.Receiver.html#method.recv
[`DEFAULT_LIMIT`]: https://docs.rs/crabode-queue/latest/crabode_queue/constant.DEFAULT_LIMIT.html

The design is in [docs/design.md](https://github.com/Jacob-Steentoft/crabode/blob/main/docs/design.md#queues)
and the changes in the [CHANGELOG](https://github.com/Jacob-Steentoft/crabode/blob/main/CHANGELOG.md).
