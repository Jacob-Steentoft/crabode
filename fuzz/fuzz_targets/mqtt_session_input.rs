#![no_main]

use std::io;
use std::sync::Mutex;
use std::time::Duration;

use crabode_fuzz::run;
use crabode_mqtt::{Client, Connect, ConnectFuture, Options, Publish, QoS, Stream};
use libfuzzer_sys::fuzz_target;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

struct Once(Mutex<Option<DuplexStream>>);

impl Connect for Once {
    fn connect(&self) -> ConnectFuture<'_> {
        Box::pin(async move {
            let stream = self.0.lock().expect("lock").take();
            match stream {
                Some(stream) => Ok(Box::new(stream) as Box<dyn Stream>),
                None => Err(io::Error::other("one connection only")),
            }
        })
    }
}

const CONNACK: [u8; 4] = [0x20, 2, 0, 0];

fuzz_target!(|input: &[u8]| {
    let Some((size, bytes)) = input.split_first() else {
        return;
    };
    let greet = size & 0x80 == 0;
    let close = size & 0x40 != 0;
    let chunks: Vec<Vec<u8>> = bytes
        .chunks(usize::from(size & 0x3f) + 1)
        .map(<[u8]>::to_vec)
        .collect();
    run(async move {
        let (client_end, server_end) = tokio::io::duplex(1 << 16);
        let (mut from_client, mut to_client) = tokio::io::split(server_end);
        let options = Options::new("fuzz")
            .keep_alive(Duration::from_secs(10))
            .max_packet_size(1 << 16);
        let client = Client::start(Once(Mutex::new(Some(client_end))), options).expect("options");

        let drain = async move {
            let mut buffer = [0u8; 4096];
            loop {
                match from_client.read(&mut buffer).await {
                    Ok(0) | Err(_) => return,
                    Ok(_) => {
                        if greet && to_client.write_all(&CONNACK).await.is_err() {
                            return;
                        }
                        for chunk in &chunks {
                            if to_client.write_all(chunk).await.is_err() {
                                return;
                            }
                            tokio::task::yield_now().await;
                        }
                        if close {
                            drop(to_client);
                            drop(from_client);
                        }
                        tokio::time::sleep(Duration::from_secs(120)).await;
                        return;
                    }
                }
            }
        };
        let consumer = async {
            if let Ok(mut subscription) = client.subscribe("a/#").await {
                drop(subscription.retained().await);
                while let Some(message) = subscription.next().await {
                    if let Ok(message) = message {
                        drop(message.payload_str());
                    }
                }
            }
        };
        let publisher = async {
            let message = Publish::text("a/b", "x").qos(QoS::AtLeastOnce);
            drop(client.publish(message).await);
        };
        tokio::select! {
            () = drain => {}
            ((), ()) = async { tokio::join!(consumer, publisher) } => {}
        }
        drop(client.shutdown(None).await);
    });
});
