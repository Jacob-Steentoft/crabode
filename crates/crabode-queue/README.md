# crabode-queue

The queue between a connection and the code that reads from it, used by every stream in
[`crabode`](https://github.com/Jacob-Steentoft/crabode): the events of a Home Assistant
subscription, the changes of states, trigger firings, MQTT messages and MQTT entity commands.
Programs do not use this crate directly; they meet its [`Lagged`] in those streams.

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
