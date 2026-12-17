//! The MQTT 3.1.1 packets this crate uses, and their encoding.
//!
//! Only the subset that a client with QoS 0 and 1 needs: `CONNECT`, `CONNACK`, `PUBLISH`,
//! `PUBACK`, `SUBSCRIBE`, `SUBACK`, `UNSUBSCRIBE`, `UNSUBACK`, `PINGREQ`, `PINGRESP` and
//! `DISCONNECT`. The packets of QoS 2 (`PUBREC`, `PUBREL`, `PUBCOMP`) are recognised and
//! refused as unsupported.
//!
//! [`decode`] reads the first packet of a byte buffer, or says that more bytes are needed; it
//! never panics on any input. [`encode`] appends a packet. Both directions are implemented for
//! every packet, because the [`FakeBroker`](crate::testing::FakeBroker) is the other end.

use crate::options::QoS;
use crate::topic;

/// The largest value of the "remaining length" field: four bytes of seven bits.
const MAX_REMAINING_LENGTH: usize = 268_435_455;

/// Why bytes are not a packet.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum DecodeError {
    /// Not valid MQTT 3.1.1.
    #[error("malformed packet: {0}")]
    Malformed(&'static str),
    /// Valid MQTT, but not something this crate speaks.
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    /// The packet is larger than the limit.
    #[error("the packet is larger than the limit of {0} bytes")]
    TooLarge(usize),
}

/// Why a packet cannot be written.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum EncodeError {
    #[error("a string is longer than 65535 bytes")]
    StringTooLong,
    #[error("the packet is longer than the protocol allows")]
    TooLong,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Connect {
    pub protocol_level: u8,
    pub client_id: String,
    pub keep_alive: u16,
    pub clean_session: bool,
    pub username: Option<String>,
    pub password: Option<Vec<u8>>,
    pub will: Option<Will>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Will {
    pub topic: String,
    pub payload: Vec<u8>,
    pub qos: QoS,
    pub retain: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PublishPacket {
    pub dup: bool,
    pub qos: QoS,
    pub retain: bool,
    pub topic: String,
    /// Present exactly when the QoS is 1.
    pub pkid: Option<u16>,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Packet {
    Connect(Connect),
    ConnAck {
        session_present: bool,
        code: u8,
    },
    Publish(PublishPacket),
    PubAck(u16),
    Subscribe {
        pkid: u16,
        filters: Vec<(String, QoS)>,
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

// ---- Encoding ----

fn put_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_be_bytes());
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), EncodeError> {
    let length = u16::try_from(bytes.len()).map_err(|_| EncodeError::StringTooLong)?;
    put_u16(out, length);
    out.extend_from_slice(bytes);
    Ok(())
}

fn put_str(out: &mut Vec<u8>, text: &str) -> Result<(), EncodeError> {
    put_bytes(out, text.as_bytes())
}

/// Appends the "remaining length": seven bits per byte, low bits first, the top bit says
/// that another byte follows.
fn put_remaining_length(out: &mut Vec<u8>, mut length: usize) -> Result<(), EncodeError> {
    if length > MAX_REMAINING_LENGTH {
        return Err(EncodeError::TooLong);
    }
    loop {
        #[expect(clippy::cast_possible_truncation)]
        let mut byte = (length & 0x7F) as u8;
        length /= 128;
        if length > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if length == 0 {
            return Ok(());
        }
    }
}

fn qos_bits(qos: QoS) -> u8 {
    match qos {
        QoS::AtMostOnce => 0,
        QoS::AtLeastOnce => 1,
    }
}

/// Appends the bytes of `packet` to `out`. On an error `out` is left as it was.
pub(crate) fn encode(packet: &Packet, out: &mut Vec<u8>) -> Result<(), EncodeError> {
    let start = out.len();
    let result = encode_inner(packet, out);
    if result.is_err() {
        out.truncate(start);
    }
    result
}

fn encode_inner(packet: &Packet, out: &mut Vec<u8>) -> Result<(), EncodeError> {
    let mut body = Vec::new();
    let first = match packet {
        Packet::Connect(connect) => {
            put_str(&mut body, "MQTT")?;
            body.push(connect.protocol_level);
            let mut flags = 0u8;
            if connect.username.is_some() {
                flags |= 0x80;
            }
            if connect.password.is_some() {
                flags |= 0x40;
            }
            if let Some(will) = &connect.will {
                flags |= 0x04 | (qos_bits(will.qos) << 3);
                if will.retain {
                    flags |= 0x20;
                }
            }
            if connect.clean_session {
                flags |= 0x02;
            }
            body.push(flags);
            put_u16(&mut body, connect.keep_alive);
            put_str(&mut body, &connect.client_id)?;
            if let Some(will) = &connect.will {
                put_str(&mut body, &will.topic)?;
                put_bytes(&mut body, &will.payload)?;
            }
            if let Some(username) = &connect.username {
                put_str(&mut body, username)?;
            }
            if let Some(password) = &connect.password {
                put_bytes(&mut body, password)?;
            }
            0x10
        }
        Packet::ConnAck {
            session_present,
            code,
        } => {
            body.extend_from_slice(&[u8::from(*session_present), *code]);
            0x20
        }
        Packet::Publish(publish) => {
            put_str(&mut body, &publish.topic)?;
            if let Some(pkid) = publish.pkid {
                put_u16(&mut body, pkid);
            }
            body.extend_from_slice(&publish.payload);
            0x30 | (u8::from(publish.dup) << 3)
                | (qos_bits(publish.qos) << 1)
                | u8::from(publish.retain)
        }
        Packet::PubAck(pkid) => {
            put_u16(&mut body, *pkid);
            0x40
        }
        Packet::Subscribe { pkid, filters } => {
            put_u16(&mut body, *pkid);
            for (filter, qos) in filters {
                put_str(&mut body, filter)?;
                body.push(qos_bits(*qos));
            }
            0x82
        }
        Packet::SubAck { pkid, codes } => {
            put_u16(&mut body, *pkid);
            body.extend_from_slice(codes);
            0x90
        }
        Packet::Unsubscribe { pkid, filters } => {
            put_u16(&mut body, *pkid);
            for filter in filters {
                put_str(&mut body, filter)?;
            }
            0xA2
        }
        Packet::UnsubAck(pkid) => {
            put_u16(&mut body, *pkid);
            0xB0
        }
        Packet::PingReq => 0xC0,
        Packet::PingResp => 0xD0,
        Packet::Disconnect => 0xE0,
    };
    out.push(first);
    put_remaining_length(out, body.len())?;
    out.extend_from_slice(&body);
    Ok(())
}

// ---- Decoding ----

/// A cursor over the body of a packet.
struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], DecodeError> {
        if self.rest.len() < count {
            return Err(DecodeError::Malformed("the packet ends too early"));
        }
        let (taken, rest) = self.rest.split_at(count);
        self.rest = rest;
        Ok(taken)
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, DecodeError> {
        let bytes = self.take(2)?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }

    fn bytes(&mut self) -> Result<&'a [u8], DecodeError> {
        let length = usize::from(self.u16()?);
        self.take(length)
    }

    /// A string: UTF-8, without NUL.
    fn str(&mut self) -> Result<&'a str, DecodeError> {
        let text = std::str::from_utf8(self.bytes()?)
            .map_err(|_| DecodeError::Malformed("a string is not valid UTF-8"))?;
        if text.contains('\0') {
            return Err(DecodeError::Malformed("a string contains NUL"));
        }
        Ok(text)
    }

    fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.rest)
    }

    fn finish(&self) -> Result<(), DecodeError> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::Malformed("the packet has bytes after its end"))
        }
    }
}

fn nonzero(pkid: u16) -> Result<u16, DecodeError> {
    if pkid == 0 {
        Err(DecodeError::Malformed("a packet id is zero"))
    } else {
        Ok(pkid)
    }
}

/// A requested or granted QoS; 2 is read as 1 (what this crate can give).
fn read_qos(bits: u8) -> Result<QoS, DecodeError> {
    match bits {
        0 => Ok(QoS::AtMostOnce),
        1 | 2 => Ok(QoS::AtLeastOnce),
        _ => Err(DecodeError::Malformed("a QoS of 3")),
    }
}

/// Reads the first packet in `input`.
///
/// Returns the packet and how many bytes it took, or `None` if `input` does not hold a whole
/// packet yet (read more and call again). `max_size` limits the "remaining length" of a
/// packet: a larger one is an error as soon as its length is known, before its body arrives.
pub(crate) fn decode(
    input: &[u8],
    max_size: usize,
) -> Result<Option<(Packet, usize)>, DecodeError> {
    let Some(&first) = input.first() else {
        return Ok(None);
    };
    let mut length = 0usize;
    let mut multiplier = 1usize;
    let mut header = 1usize;
    loop {
        let Some(&byte) = input.get(header) else {
            return Ok(None);
        };
        header += 1;
        length += usize::from(byte & 0x7F) * multiplier;
        if byte & 0x80 == 0 {
            break;
        }
        if header > 4 {
            return Err(DecodeError::Malformed(
                "the remaining length is longer than four bytes",
            ));
        }
        multiplier *= 128;
    }
    if length > max_size {
        return Err(DecodeError::TooLarge(max_size));
    }
    let Some(body) = input.get(header..header + length) else {
        return Ok(None);
    };
    let packet = decode_body(first, body)?;
    Ok(Some((packet, header + length)))
}

fn decode_body(first: u8, body: &[u8]) -> Result<Packet, DecodeError> {
    let flags = first & 0x0F;
    let mut reader = Reader { rest: body };
    // The flags of every packet but PUBLISH are fixed by the protocol.
    let fixed = |expected: u8| {
        if flags == expected {
            Ok(())
        } else {
            Err(DecodeError::Malformed("wrong flags in the packet header"))
        }
    };
    let packet = match first >> 4 {
        1 => {
            fixed(0)?;
            Packet::Connect(decode_connect(&mut reader)?)
        }
        2 => {
            fixed(0)?;
            let acknowledge = reader.u8()?;
            let code = reader.u8()?;
            if acknowledge > 1 {
                return Err(DecodeError::Malformed("reserved bits in CONNACK"));
            }
            Packet::ConnAck {
                session_present: acknowledge == 1,
                code,
            }
        }
        3 => Packet::Publish(decode_publish(flags, &mut reader)?),
        4 => {
            fixed(0)?;
            Packet::PubAck(nonzero(reader.u16()?)?)
        }
        5..=7 => return Err(DecodeError::Unsupported("QoS 2 packets")),
        8 => {
            fixed(2)?;
            let pkid = nonzero(reader.u16()?)?;
            let mut filters = Vec::new();
            while !reader.is_empty() {
                let filter = reader.str()?.to_owned();
                if !topic::is_valid_filter(&filter) {
                    return Err(DecodeError::Malformed("an invalid topic filter"));
                }
                filters.push((filter, read_qos(reader.u8()?)?));
            }
            if filters.is_empty() {
                return Err(DecodeError::Malformed("a SUBSCRIBE without a filter"));
            }
            Packet::Subscribe { pkid, filters }
        }
        9 => {
            fixed(0)?;
            let pkid = nonzero(reader.u16()?)?;
            let codes = reader.rest().to_vec();
            if codes.is_empty() || codes.iter().any(|code| !matches!(code, 0..=2 | 0x80)) {
                return Err(DecodeError::Malformed(
                    "a SUBACK without or with a wrong code",
                ));
            }
            Packet::SubAck { pkid, codes }
        }
        10 => {
            fixed(2)?;
            let pkid = nonzero(reader.u16()?)?;
            let mut filters = Vec::new();
            while !reader.is_empty() {
                let filter = reader.str()?.to_owned();
                if !topic::is_valid_filter(&filter) {
                    return Err(DecodeError::Malformed("an invalid topic filter"));
                }
                filters.push(filter);
            }
            if filters.is_empty() {
                return Err(DecodeError::Malformed("an UNSUBSCRIBE without a filter"));
            }
            Packet::Unsubscribe { pkid, filters }
        }
        11 => {
            fixed(0)?;
            Packet::UnsubAck(nonzero(reader.u16()?)?)
        }
        12 => {
            fixed(0)?;
            Packet::PingReq
        }
        13 => {
            fixed(0)?;
            Packet::PingResp
        }
        14 => {
            fixed(0)?;
            Packet::Disconnect
        }
        _ => return Err(DecodeError::Malformed("a reserved packet type")),
    };
    reader.finish()?;
    Ok(packet)
}

fn decode_connect(reader: &mut Reader<'_>) -> Result<Connect, DecodeError> {
    if reader.str()? != "MQTT" {
        return Err(DecodeError::Malformed("the protocol name is not MQTT"));
    }
    let protocol_level = reader.u8()?;
    let flags = reader.u8()?;
    if flags & 1 != 0 {
        return Err(DecodeError::Malformed("the reserved bit of CONNECT is set"));
    }
    let clean_session = flags & 0x02 != 0;
    let will_flag = flags & 0x04 != 0;
    let will_qos = (flags >> 3) & 3;
    let will_retain = flags & 0x20 != 0;
    if !will_flag && (will_qos != 0 || will_retain) {
        return Err(DecodeError::Malformed("will flags without a will"));
    }
    if flags & 0x40 != 0 && flags & 0x80 == 0 {
        return Err(DecodeError::Malformed("a password without a user name"));
    }
    let keep_alive = reader.u16()?;
    let client_id = reader.str()?.to_owned();
    let will = if will_flag {
        let topic = reader.str()?.to_owned();
        if !topic::is_valid_topic(&topic) {
            return Err(DecodeError::Malformed("an invalid topic of the will"));
        }
        let payload = reader.bytes()?.to_vec();
        Some(Will {
            topic,
            payload,
            qos: read_qos(will_qos)?,
            retain: will_retain,
        })
    } else {
        None
    };
    let username = if flags & 0x80 != 0 {
        Some(reader.str()?.to_owned())
    } else {
        None
    };
    let password = if flags & 0x40 != 0 {
        Some(reader.bytes()?.to_vec())
    } else {
        None
    };
    Ok(Connect {
        protocol_level,
        client_id,
        keep_alive,
        clean_session,
        username,
        password,
        will,
    })
}

fn decode_publish(flags: u8, reader: &mut Reader<'_>) -> Result<PublishPacket, DecodeError> {
    let qos = match (flags >> 1) & 3 {
        0 => QoS::AtMostOnce,
        1 => QoS::AtLeastOnce,
        2 => return Err(DecodeError::Unsupported("QoS 2 packets")),
        _ => return Err(DecodeError::Malformed("a PUBLISH with a QoS of 3")),
    };
    let dup = flags & 0x08 != 0;
    if dup && qos == QoS::AtMostOnce {
        return Err(DecodeError::Malformed("a QoS 0 PUBLISH with the DUP flag"));
    }
    let topic = reader.str()?.to_owned();
    if !topic::is_valid_topic(&topic) {
        return Err(DecodeError::Malformed("an invalid topic name in PUBLISH"));
    }
    let pkid = match qos {
        QoS::AtMostOnce => None,
        QoS::AtLeastOnce => Some(nonzero(reader.u16()?)?),
    };
    Ok(PublishPacket {
        dup,
        qos,
        retain: flags & 1 != 0,
        topic,
        pkid,
        payload: reader.rest().to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 1 << 20;

    fn encoded(packet: &Packet) -> Vec<u8> {
        let mut out = Vec::new();
        encode(packet, &mut out).expect("encodes");
        out
    }

    fn round_trip(packet: &Packet) {
        let bytes = encoded(packet);
        let (decoded, used) = decode(&bytes, LIMIT)
            .expect("decodes")
            .expect("a whole packet");
        assert_eq!(&decoded, packet);
        assert_eq!(used, bytes.len());
    }

    fn all_packets() -> Vec<Packet> {
        vec![
            Packet::Connect(Connect {
                protocol_level: 4,
                client_id: "automations".into(),
                keep_alive: 30,
                clean_session: true,
                username: Some("user".into()),
                password: Some(b"secret".to_vec()),
                will: Some(Will {
                    topic: "automations/availability".into(),
                    payload: b"offline".to_vec(),
                    qos: QoS::AtLeastOnce,
                    retain: true,
                }),
            }),
            Packet::Connect(Connect {
                protocol_level: 4,
                client_id: String::new(),
                keep_alive: 0,
                clean_session: true,
                username: None,
                password: None,
                will: None,
            }),
            Packet::ConnAck {
                session_present: false,
                code: 0,
            },
            Packet::ConnAck {
                session_present: true,
                code: 5,
            },
            Packet::Publish(PublishPacket {
                dup: false,
                qos: QoS::AtMostOnce,
                retain: false,
                topic: "porch/light/state".into(),
                pkid: None,
                payload: b"ON".to_vec(),
            }),
            Packet::Publish(PublishPacket {
                dup: true,
                qos: QoS::AtLeastOnce,
                retain: true,
                topic: "porch/light/state".into(),
                pkid: Some(7),
                payload: Vec::new(),
            }),
            Packet::PubAck(65_535),
            Packet::Subscribe {
                pkid: 1,
                filters: vec![
                    ("porch/+/set".into(), QoS::AtLeastOnce),
                    ("#".into(), QoS::AtMostOnce),
                ],
            },
            Packet::SubAck {
                pkid: 1,
                codes: vec![1, 0x80],
            },
            Packet::Unsubscribe {
                pkid: 2,
                filters: vec!["porch/+/set".into(), "a/b".into()],
            },
            Packet::UnsubAck(2),
            Packet::PingReq,
            Packet::PingResp,
            Packet::Disconnect,
        ]
    }

    #[test]
    fn every_packet_round_trips() {
        for packet in all_packets() {
            round_trip(&packet);
        }
    }

    #[test]
    fn known_bytes() {
        // The examples that follow the specification's own layout.
        assert_eq!(encoded(&Packet::PingReq), [0xC0, 0x00]);
        assert_eq!(encoded(&Packet::Disconnect), [0xE0, 0x00]);
        assert_eq!(
            encoded(&Packet::ConnAck {
                session_present: false,
                code: 0
            }),
            [0x20, 0x02, 0x00, 0x00]
        );
        assert_eq!(
            encoded(&Packet::Subscribe {
                pkid: 10,
                filters: vec![("a/b".into(), QoS::AtLeastOnce)]
            }),
            [0x82, 0x08, 0x00, 0x0A, 0x00, 0x03, b'a', b'/', b'b', 0x01]
        );
        assert_eq!(
            encoded(&Packet::Publish(PublishPacket {
                dup: false,
                qos: QoS::AtLeastOnce,
                retain: true,
                topic: "a/b".into(),
                pkid: Some(10),
                payload: b"hi".to_vec(),
            })),
            [
                0x33, 0x09, 0x00, 0x03, b'a', b'/', b'b', 0x00, 0x0A, b'h', b'i'
            ]
        );
        let connect = encoded(&Packet::Connect(Connect {
            protocol_level: 4,
            client_id: "c".into(),
            keep_alive: 60,
            clean_session: true,
            username: None,
            password: None,
            will: None,
        }));
        assert_eq!(
            connect,
            [
                0x10, 0x0D, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0x02, 0x00, 0x3C, 0x00, 0x01,
                b'c'
            ]
        );
    }

    /// Byte strings worked out by hand from the layouts in the MQTT 3.1.1 specification
    /// (OASIS, chapters 2 and 3), not by this code: the packet bytes, then the packet.
    /// Each is encoded to exactly these bytes and decoded back from them.
    #[test]
    fn hand_computed_packets_from_the_specification() {
        let vectors: Vec<(Vec<u8>, Packet)> = vec![
            (
                // Fixed header 0x10 (type 1, flags 0000), remaining length 30. Variable header:
                // "MQTT", level 4, flags 0xEC = user name | password | will retain | will QoS 1
                // (bits 4-3 = 01) | will flag | no clean session, keep-alive 0x012C = 300.
                // Payload in the order client id, will topic, will message, user name, password.
                [
                    &[0x10, 0x1E, 0x00, 0x04][..],
                    b"MQTT",
                    &[0x04, 0xEC, 0x01, 0x2C, 0x00, 0x02],
                    b"id",
                    &[0x00, 0x03],
                    b"w/t",
                    &[0x00, 0x03],
                    b"bye",
                    &[0x00, 0x01],
                    b"u",
                    &[0x00, 0x01],
                    b"p",
                ]
                .concat(),
                Packet::Connect(Connect {
                    protocol_level: 4,
                    client_id: "id".into(),
                    keep_alive: 300,
                    clean_session: false,
                    username: Some("u".into()),
                    password: Some(b"p".to_vec()),
                    will: Some(Will {
                        topic: "w/t".into(),
                        payload: b"bye".to_vec(),
                        qos: QoS::AtLeastOnce,
                        retain: true,
                    }),
                }),
            ),
            (
                // CONNACK: type 2, length 2, "session present" bit, return code 5.
                vec![0x20, 0x02, 0x01, 0x05],
                Packet::ConnAck {
                    session_present: true,
                    code: 5,
                },
            ),
            (
                // PUBLISH: type 3, DUP (8) + QoS 1 (2) + RETAIN (1) = flags 0xB; the packet id
                // follows the topic only for QoS above 0.
                vec![0x3B, 0x05, 0x00, 0x01, b't', 0xFF, 0xFF],
                Packet::Publish(PublishPacket {
                    dup: true,
                    qos: QoS::AtLeastOnce,
                    retain: true,
                    topic: "t".into(),
                    pkid: Some(65_535),
                    payload: Vec::new(),
                }),
            ),
            (
                // QoS 0, RETAIN: flags 1, no packet id.
                vec![0x31, 0x04, 0x00, 0x01, b't', b'x'],
                Packet::Publish(PublishPacket {
                    dup: false,
                    qos: QoS::AtMostOnce,
                    retain: true,
                    topic: "t".into(),
                    pkid: None,
                    payload: b"x".to_vec(),
                }),
            ),
            (vec![0x40, 0x02, 0x12, 0x34], Packet::PubAck(0x1234)),
            (
                // SUBSCRIBE: type 8 with the reserved flags 0010 = 0x82. Packet id 0x0102, then
                // each filter with its requested QoS byte.
                [
                    &[0x82, 0x0C, 0x01, 0x02, 0x00, 0x03][..],
                    b"a/+",
                    &[0x00, 0x00, 0x01],
                    b"#",
                    &[0x01],
                ]
                .concat(),
                Packet::Subscribe {
                    pkid: 0x0102,
                    filters: vec![
                        ("a/+".into(), QoS::AtMostOnce),
                        ("#".into(), QoS::AtLeastOnce),
                    ],
                },
            ),
            (
                // SUBACK: type 9, flags 0, one return code per filter (0x80 = failure).
                vec![0x90, 0x04, 0x00, 0x05, 0x01, 0x80],
                Packet::SubAck {
                    pkid: 5,
                    codes: vec![1, 0x80],
                },
            ),
            (
                // UNSUBSCRIBE: type 10 with the reserved flags 0010 = 0xA2.
                [&[0xA2, 0x07, 0x00, 0x03, 0x00, 0x03][..], b"a/b"].concat(),
                Packet::Unsubscribe {
                    pkid: 3,
                    filters: vec!["a/b".into()],
                },
            ),
            (vec![0xB0, 0x02, 0x00, 0x09], Packet::UnsubAck(9)),
            (vec![0xC0, 0x00], Packet::PingReq),
            (vec![0xD0, 0x00], Packet::PingResp),
            (vec![0xE0, 0x00], Packet::Disconnect),
        ];
        for (bytes, packet) in vectors {
            assert_eq!(encoded(&packet), bytes, "{packet:?}");
            assert_eq!(
                decode(&bytes, LIMIT),
                Ok(Some((packet.clone(), bytes.len()))),
                "{packet:?}"
            );
        }
    }

    /// A PUBLISH whose remaining length is exactly on each boundary of the encoding.
    #[test]
    fn publishes_with_a_remaining_length_on_each_boundary() {
        let header_bytes = [
            (127, 1),
            (128, 2),
            (16_383, 2),
            (16_384, 3),
            (2_097_151, 3),
            (2_097_152, 4),
        ];
        for (remaining, length_bytes) in header_bytes {
            // The remaining length of this PUBLISH is 2 + 1 (the topic "t") + the payload.
            let packet = Packet::Publish(PublishPacket {
                dup: false,
                qos: QoS::AtMostOnce,
                retain: false,
                topic: "t".into(),
                pkid: None,
                payload: vec![0x5A; remaining - 3],
            });
            let bytes = encoded(&packet);
            assert_eq!(bytes.len(), 1 + length_bytes + remaining, "{remaining}");
            let (decoded, used) = decode(&bytes, 1 << 22).unwrap().unwrap();
            assert_eq!(decoded, packet);
            assert_eq!(used, bytes.len());
            // One byte short is "more needed", never a packet.
            assert_eq!(decode(&bytes[..bytes.len() - 1], 1 << 22), Ok(None));
        }
        // The largest length the protocol can express: four bytes, announced in full.
        assert_eq!(
            decode(&[0x30, 0xFF, 0xFF, 0xFF, 0x7F], usize::MAX),
            Ok(None)
        );
        assert_eq!(
            decode(&[0x30, 0xFF, 0xFF, 0xFF, 0x7F], LIMIT),
            Err(DecodeError::TooLarge(LIMIT))
        );
    }

    #[test]
    fn packet_ids_are_for_qos_1_only_and_never_zero() {
        // QoS 1 PUBLISH with id 0, SUBSCRIBE with id 0, UNSUBACK with id 0.
        for bytes in [
            &[0x32, 0x05, 0x00, 0x01, b't', 0x00, 0x00][..],
            &[0x82, 0x06, 0x00, 0x00, 0x00, 0x01, b'a', 0x00],
            &[0xB0, 0x02, 0x00, 0x00],
        ] {
            assert!(matches!(
                decode(bytes, LIMIT),
                Err(DecodeError::Malformed(_))
            ));
        }
        // A QoS 0 PUBLISH has no id: the two bytes after the topic are payload.
        let (packet, _) = decode(&[0x30, 0x05, 0x00, 0x01, b't', 0x00, 0x07], LIMIT)
            .unwrap()
            .unwrap();
        assert!(
            matches!(packet, Packet::Publish(PublishPacket { pkid: None, payload, .. }) if payload == [0, 7])
        );
    }

    #[test]
    fn strings_are_utf8_with_a_16_bit_length() {
        // "é" is two bytes in UTF-8, and the length counts bytes.
        let (packet, _) = decode(&[0x30, 0x05, 0x00, 0x02, 0xC3, 0xA9, b'x'], LIMIT)
            .unwrap()
            .unwrap();
        assert!(matches!(packet, Packet::Publish(PublishPacket { topic, .. }) if topic == "é"));
        // A lone continuation byte, an overlong NUL and a UTF-16 surrogate are not UTF-8.
        for bad in [&[0x80][..], &[0xC0, 0x80], &[0xED, 0xA0, 0x80]] {
            let mut bytes = vec![
                0x30,
                2 + u8::try_from(bad.len()).unwrap(),
                0x00,
                u8::try_from(bad.len()).unwrap(),
            ];
            bytes.extend_from_slice(bad);
            assert!(matches!(
                decode(&bytes, LIMIT),
                Err(DecodeError::Malformed(_))
            ));
        }
        // The longest string is 65535 bytes; one more cannot be written.
        let mut out = Vec::new();
        assert!(put_str(&mut out, &"x".repeat(65_535)).is_ok());
        assert_eq!(
            put_str(&mut Vec::new(), &"x".repeat(65_536)),
            Err(EncodeError::StringTooLong)
        );
    }

    #[test]
    fn the_other_reserved_flags_are_checked() {
        // CONNECT with the reserved bit, with a will QoS of 3, with a password but no user
        // name, with a protocol name that is not "MQTT"; PUBACK, SUBACK, UNSUBACK, DISCONNECT
        // with flags; SUBSCRIBE with the flags of PUBLISH.
        let body = |flags: u8| {
            let mut bytes = vec![0x10, 0x0D, 0x00, 0x04];
            bytes.extend_from_slice(b"MQTT");
            bytes.extend_from_slice(&[0x04, flags, 0x00, 0x3C, 0x00, 0x01, b'c']);
            bytes
        };
        for flags in [0x03, 0x1C | 0x02, 0x42] {
            assert!(
                matches!(decode(&body(flags), LIMIT), Err(DecodeError::Malformed(_))),
                "{flags:#X}"
            );
        }
        let mut wrong_name = body(0x02);
        wrong_name[7] = b'X';
        assert!(matches!(
            decode(&wrong_name, LIMIT),
            Err(DecodeError::Malformed(_))
        ));
        for bytes in [
            &[0x41, 0x02, 0x00, 0x01][..],
            &[0x91, 0x03, 0x00, 0x01, 0x00],
            &[0xB1, 0x02, 0x00, 0x01],
            &[0xE1, 0x00],
            &[0x80, 0x06, 0x00, 0x01, 0x00, 0x01, b'a', 0x00],
            &[0xA0, 0x05, 0x00, 0x01, 0x00, 0x01, b'a'],
        ] {
            assert!(
                matches!(decode(bytes, LIMIT), Err(DecodeError::Malformed(_))),
                "{bytes:02X?}"
            );
        }
    }

    #[test]
    fn remaining_length_boundaries() {
        let cases: [(usize, &[u8]); 7] = [
            (0, &[0x00]),
            (127, &[0x7F]),
            (128, &[0x80, 0x01]),
            (16_383, &[0xFF, 0x7F]),
            (16_384, &[0x80, 0x80, 0x01]),
            (2_097_151, &[0xFF, 0xFF, 0x7F]),
            (2_097_152, &[0x80, 0x80, 0x80, 0x01]),
        ];
        for (length, expected) in cases {
            let mut out = Vec::new();
            put_remaining_length(&mut out, length).unwrap();
            assert_eq!(out, expected, "{length}");
        }
        let mut out = Vec::new();
        put_remaining_length(&mut out, MAX_REMAINING_LENGTH).unwrap();
        assert_eq!(out, [0xFF, 0xFF, 0xFF, 0x7F]);
        assert_eq!(
            put_remaining_length(&mut Vec::new(), MAX_REMAINING_LENGTH + 1),
            Err(EncodeError::TooLong)
        );
    }

    #[test]
    fn big_payloads_use_longer_lengths() {
        for size in [100, 127, 128, 16_000, 16_384, 70_000] {
            round_trip(&Packet::Publish(PublishPacket {
                dup: false,
                qos: QoS::AtMostOnce,
                retain: false,
                topic: "t".into(),
                pkid: None,
                payload: vec![0xAB; size],
            }));
        }
    }

    #[test]
    fn a_packet_split_anywhere_needs_more_bytes() {
        for packet in all_packets() {
            let bytes = encoded(&packet);
            for cut in 0..bytes.len() {
                assert_eq!(
                    decode(&bytes[..cut], LIMIT),
                    Ok(None),
                    "{packet:?} cut at {cut}"
                );
            }
        }
    }

    #[test]
    fn several_packets_in_one_read() {
        let packets = all_packets();
        let mut stream = Vec::new();
        for packet in &packets {
            encode(packet, &mut stream).unwrap();
        }
        let mut rest = stream.as_slice();
        let mut seen = Vec::new();
        while let Some((packet, used)) = decode(rest, LIMIT).unwrap() {
            seen.push(packet);
            rest = &rest[used..];
        }
        assert_eq!(rest, <&[u8]>::default());
        assert_eq!(seen, packets);
    }

    #[test]
    fn malformed_input_is_an_error() {
        let malformed: [&[u8]; 16] = [
            &[0x00, 0x00],                                           // reserved type 0
            &[0xF0, 0x00],                                           // reserved type 15
            &[0xC1, 0x00],                                           // PINGREQ with flags
            &[0xC0, 0x01, 0x00],                                     // PINGREQ with a body
            &[0x20, 0x01, 0x00],                                     // CONNACK too short
            &[0x20, 0x02, 0x02, 0x00],                               // CONNACK with reserved bits
            &[0x40, 0x02, 0x00, 0x00],                               // PUBACK with id 0
            &[0x80, 0x05, 0x00, 0x01, 0x00, 0x01, b'a'],             // SUBSCRIBE with wrong flags
            &[0x82, 0x02, 0x00, 0x01],                               // SUBSCRIBE without filters
            &[0x82, 0x06, 0x00, 0x01, 0x00, 0x01, b'a', 0x03],       // QoS 3
            &[0x82, 0x07, 0x00, 0x01, 0x00, 0x02, b'a', b'#', 0x00], // bad filter "a#"
            &[0x90, 0x03, 0x00, 0x01, 0x07],                         // SUBACK with a wrong code
            &[0x36, 0x05, 0x00, 0x01, b'a', 0x00, 0x01],             // QoS 3 PUBLISH
            &[0x30, 0x03, 0x00, 0x01, 0xFF],                         // topic that is not UTF-8
            &[0x30, 0x03, 0x00, 0x01, 0x00],                         // topic with NUL
            &[0x30, 0x02, 0x00, 0x00],                               // empty topic
        ];
        for bytes in malformed {
            assert!(
                matches!(decode(bytes, LIMIT), Err(DecodeError::Malformed(_))),
                "{bytes:02X?}: {:?}",
                decode(bytes, LIMIT)
            );
        }
        // A length that takes five bytes.
        assert!(matches!(
            decode(&[0x30, 0x80, 0x80, 0x80, 0x80, 0x01], LIMIT),
            Err(DecodeError::Malformed(_))
        ));
        // A topic that runs past the end of the packet.
        assert!(matches!(
            decode(&[0x30, 0x04, 0x00, 0x09, b'a', b'b'], LIMIT),
            Err(DecodeError::Malformed(_))
        ));
    }

    #[test]
    fn qos_2_is_unsupported_not_malformed() {
        assert!(matches!(
            decode(&[0x34, 0x06, 0x00, 0x01, b'a', 0x00, 0x01, b'x'], LIMIT),
            Err(DecodeError::Unsupported(_))
        ));
        for first in [0x50, 0x62, 0x70] {
            assert!(matches!(
                decode(&[first, 0x02, 0x00, 0x01], LIMIT),
                Err(DecodeError::Unsupported(_))
            ));
        }
    }

    #[test]
    fn a_too_large_packet_is_refused_before_its_body_arrives() {
        // 200 bytes announced, none sent, limit 100.
        assert_eq!(
            decode(&[0x30, 0xC8, 0x01], 100),
            Err(DecodeError::TooLarge(100))
        );
    }

    #[test]
    fn a_failed_encode_leaves_the_buffer_alone() {
        let mut out = vec![1, 2, 3];
        let packet = Packet::Unsubscribe {
            pkid: 1,
            filters: vec!["x".repeat(70_000)],
        };
        assert_eq!(encode(&packet, &mut out), Err(EncodeError::StringTooLong));
        assert_eq!(out, [1, 2, 3]);
    }

    #[test]
    fn will_flags_without_a_will_are_malformed() {
        // CONNECT with the will-retain bit set and no will flag.
        let bytes = [
            0x10, 0x0D, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x04, 0x22, 0x00, 0x3C, 0x00, 0x01,
            b'c',
        ];
        assert!(matches!(
            decode(&bytes, LIMIT),
            Err(DecodeError::Malformed(_))
        ));
    }

    /// Every prefix and every single-byte mutation of every packet decodes to a result and
    /// never panics.
    #[test]
    fn mutated_packets_never_panic() {
        for packet in all_packets() {
            let bytes = encoded(&packet);
            for index in 0..bytes.len() {
                for value in [0x00, 0x01, 0x02, 0x7F, 0x80, 0xFF, bytes[index] ^ 0x55] {
                    let mut mutated = bytes.clone();
                    mutated[index] = value;
                    let _ = decode(&mutated, LIMIT);
                }
            }
        }
    }
}
