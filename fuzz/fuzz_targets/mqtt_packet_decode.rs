#![no_main]

use crabode_mqtt::fuzzing::{Packet, decode, encode};
use libfuzzer_sys::fuzz_target;

const LIMITS: [usize; 3] = [64, 4096, 1 << 20];

fuzz_target!(|input: &[u8]| {
    for limit in LIMITS {
        let Ok(Some((packet, used))) = decode(input, limit) else {
            continue;
        };
        assert!(used <= input.len());
        assert!(used - 1 <= limit + 4);

        for cut in 0..used {
            assert!(
                matches!(decode(&input[..cut], limit), Ok(None)),
                "a prefix of a whole packet is not a packet"
            );
        }

        let mut again = Vec::new();
        encode(&packet, &mut again).expect("a decoded packet encodes");
        let (second, length) = decode(&again, usize::MAX >> 4)
            .expect("an encoded packet decodes")
            .expect("an encoded packet is whole");
        assert_eq!(length, again.len());
        assert_eq!(second, packet);
    }

    let mut rest = input;
    let mut packets: Vec<Packet> = Vec::new();
    while let Ok(Some((packet, used))) = decode(rest, 1 << 20) {
        packets.push(packet);
        rest = &rest[used..];
    }
    assert!(packets.len() <= input.len());
});
