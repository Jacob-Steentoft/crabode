#![no_main]

use arbitrary::Arbitrary;
use crabode_mqtt::QoS;
use crabode_mqtt::fuzzing::{
    ConnectPacket, Packet, PublishPacket, Will, decode, encode, is_valid_filter, is_valid_topic,
};
use libfuzzer_sys::fuzz_target;

#[derive(Debug, Clone, Copy, Arbitrary)]
enum Qos {
    Zero,
    One,
}

impl From<Qos> for QoS {
    fn from(qos: Qos) -> Self {
        match qos {
            Qos::Zero => Self::AtMostOnce,
            Qos::One => Self::AtLeastOnce,
        }
    }
}

#[derive(Debug, Arbitrary)]
enum Shape {
    Connect {
        protocol_level: u8,
        client_id: String,
        keep_alive: u16,
        clean_session: bool,
        username: Option<String>,
        password: Option<Vec<u8>>,
        will: Option<(String, Vec<u8>, Qos, bool)>,
    },
    ConnAck {
        session_present: bool,
        code: u8,
    },
    Publish {
        dup: bool,
        qos: Qos,
        retain: bool,
        topic: String,
        pkid: u16,
        payload: Vec<u8>,
    },
    PubAck(u16),
    Subscribe {
        pkid: u16,
        filters: Vec<(String, Qos)>,
    },
    SubAck {
        pkid: u16,
        codes: Vec<u8>,
    },
    Unsubscribe {
        pkid: u16,
        filters: Vec<String>,
    },
    UnsubAck(u16),
    PingReq,
    PingResp,
    Disconnect,
}

fn text_ok(text: &str) -> bool {
    !text.contains('\0') && text.len() <= usize::from(u16::MAX)
}

impl Shape {
    fn packet(self) -> (Packet, bool) {
        match self {
            Self::Connect {
                protocol_level,
                client_id,
                keep_alive,
                clean_session,
                username,
                password,
                will,
            } => {
                let mut valid = text_ok(&client_id)
                    && username.as_deref().is_none_or(text_ok)
                    && (password.is_none() || username.is_some())
                    && password
                        .as_ref()
                        .is_none_or(|bytes| bytes.len() <= usize::from(u16::MAX));
                let will = will.map(|(topic, payload, qos, retain)| {
                    valid &= is_valid_topic(&topic) && payload.len() <= usize::from(u16::MAX);
                    Will {
                        topic,
                        payload,
                        qos: qos.into(),
                        retain,
                    }
                });
                let packet = Packet::Connect(ConnectPacket {
                    protocol_level,
                    client_id,
                    keep_alive,
                    clean_session,
                    username,
                    password,
                    will,
                });
                (packet, valid)
            }
            Self::ConnAck {
                session_present,
                code,
            } => (
                Packet::ConnAck {
                    session_present,
                    code,
                },
                code <= 5 && !(session_present && code != 0),
            ),
            Self::Publish {
                dup,
                qos,
                retain,
                topic,
                pkid,
                payload,
            } => {
                let qos = QoS::from(qos);
                let one = qos == QoS::AtLeastOnce;
                let valid = is_valid_topic(&topic) && (!dup || one) && (!one || pkid != 0);
                let packet = Packet::Publish(PublishPacket {
                    dup,
                    qos,
                    retain,
                    topic,
                    pkid: one.then_some(pkid),
                    payload,
                });
                (packet, valid)
            }
            Self::PubAck(pkid) => (Packet::PubAck(pkid), pkid != 0),
            Self::Subscribe { pkid, filters } => {
                let valid = pkid != 0
                    && !filters.is_empty()
                    && filters.iter().all(|(filter, _)| is_valid_filter(filter));
                let filters = filters
                    .into_iter()
                    .map(|(filter, qos)| (filter, qos.into()))
                    .collect();
                (Packet::Subscribe { pkid, filters }, valid)
            }
            Self::SubAck { pkid, codes } => {
                let valid = pkid != 0
                    && !codes.is_empty()
                    && codes.iter().all(|code| matches!(code, 0..=2 | 0x80));
                (Packet::SubAck { pkid, codes }, valid)
            }
            Self::Unsubscribe { pkid, filters } => {
                let valid =
                    pkid != 0 && !filters.is_empty() && filters.iter().all(|f| is_valid_filter(f));
                (Packet::Unsubscribe { pkid, filters }, valid)
            }
            Self::UnsubAck(pkid) => (Packet::UnsubAck(pkid), pkid != 0),
            Self::PingReq => (Packet::PingReq, true),
            Self::PingResp => (Packet::PingResp, true),
            Self::Disconnect => (Packet::Disconnect, true),
        }
    }
}

fuzz_target!(|shape: Shape| {
    let (packet, valid) = shape.packet();
    let mut bytes = Vec::new();
    if encode(&packet, &mut bytes).is_err() {
        assert!(bytes.is_empty());
        return;
    }
    match decode(&bytes, usize::MAX >> 4) {
        Ok(Some((decoded, used))) => {
            assert_eq!(used, bytes.len());
            assert_eq!(decoded, packet);
        }
        Ok(None) => panic!("an encoded packet is whole"),
        Err(error) => assert!(!valid, "a valid packet was refused: {error}"),
    }
});
