//! Control protocol on ALPN `dnjplayer/room/1` (spec §3.1–§3.3, Mega only per §10).
//!
//! Framing: a `u32` big-endian length followed by one UTF-8 JSON object, at
//! most 64 KiB. Messages are tagged by `t`; an unknown `t` decodes to
//! [`Wire::Unknown`] and is ignored, so a newer minor version can add messages.
//! Every time is in µs of the SENDER's room clock; positions are ms.

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use unicode_normalization::{is_nfc, UnicodeNormalization};

use super::events::{
    ContentDescriptor, GuestControl, GuestState, MemberRole, RequestKind, StateReason,
};

pub const ALPN_ROOM: &[u8] = b"dnjplayer/room/1";
pub const PROTO_MINOR: u16 = 0;
pub const MAX_FRAME: usize = 64 * 1024;

pub const MAX_DISPLAY_NAME: usize = 40;
pub const MAX_FILE_NAME: usize = 255;
const MAX_EXT: usize = 16;
const MAX_SHORT: usize = 64;
const MAX_CAPS: usize = 16;
const MAX_MEMBERS: usize = 16;
pub const RATE_MIN: f64 = 0.25;
pub const RATE_MAX: f64 = 4.0;
/// Positions beyond ~3 years of media are nonsense.
const MAX_POS_MS: i64 = 100_000_000_000;

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Diag {
    pub os: String,
    #[serde(default)]
    pub mpv_version: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct WireMember {
    pub peer: String,
    pub display_name: String,
    pub role: MemberRole,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq)]
pub struct WirePolicy {
    pub guest_control: GuestControl,
}

/// What the host plays. Mega only; never a path.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WireContent {
    Mega {
        name: String,
        size: u64,
        mtime_utc: Option<i64>,
        ext: String,
    },
}

impl From<ContentDescriptor> for WireContent {
    fn from(c: ContentDescriptor) -> Self {
        match c {
            ContentDescriptor::Mega { name, size, mtime_utc, ext } => {
                WireContent::Mega { name, size, mtime_utc, ext }
            }
        }
    }
}

impl From<WireContent> for ContentDescriptor {
    fn from(c: WireContent) -> Self {
        match c {
            WireContent::Mega { name, size, mtime_utc, ext } => {
                ContentDescriptor::Mega { name, size, mtime_utc, ext }
            }
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    Denied,
    BadSecret,
    Full,
    Version,
    Kicked,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ByeReason {
    Leave,
    RoomEnded,
    Kicked,
    Shutdown,
}

/// One control message. I→A = guest to host, A→I = host to guest.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "t")]
pub enum Wire {
    /// I→A. `proof` = hex HMAC-SHA256(secret, "dnj-room-v1" ‖ host_id ‖ guest_id).
    Hello {
        proto_minor: u16,
        app_version: String,
        display_name: String,
        proof: String,
        caps: Vec<String>,
        diag: Diag,
    },
    /// A→I. The secret was right; waiting for the human.
    Pending { position_in_queue: u32 },
    /// A→I.
    Welcome {
        proto_minor: u16,
        room_name: String,
        members: Vec<WireMember>,
        policy: WirePolicy,
    },
    /// A→I, then the connection is closed.
    Rejected { reason: RejectReason },
    /// Both directions; mostly the guest asks (clock samples), the host uses it as a keepalive.
    Ping { id: u32, t0: u64 },
    Pong { id: u32, t0: u64, t1: u64, t2: u64 },
    /// A→I.
    LoadItem {
        item_seq: u32,
        content: WireContent,
        start_ms: i64,
        autoplay_at: Option<u64>,
    },
    /// A→I. Heartbeat and changes.
    State {
        item_seq: u32,
        seq: u64,
        anchor_pos_ms: i64,
        anchor_host_us: u64,
        rate: f64,
        paused: bool,
        host_buffering: bool,
        reason: StateReason,
    },
    /// A→I. Scheduled start.
    PlayAt {
        item_seq: u32,
        seq: u64,
        pos_ms: i64,
        at_host_us: u64,
    },
    /// I→A. `offset_us` is the guest's current (host − guest) estimate, so the
    /// host can put `at_guest_us` on its own clock.
    Report {
        item_seq: u32,
        pos_ms: i64,
        at_guest_us: u64,
        state: GuestState,
        buffered_ahead_ms: i64,
        drift_ms: f64,
        offset_us: Option<i64>,
    },
    /// I→A.
    Request { kind: RequestKind, pos_ms: Option<i64> },
    /// A→I.
    Members { members: Vec<WireMember> },
    /// A→I.
    Policy { guest_control: GuestControl },
    /// Both.
    Bye { reason: ByeReason },
    #[serde(other)]
    Unknown,
}

impl Wire {
    /// Short name for logs (never the payload).
    pub fn kind(&self) -> &'static str {
        match self {
            Wire::Hello { .. } => "Hello",
            Wire::Pending { .. } => "Pending",
            Wire::Welcome { .. } => "Welcome",
            Wire::Rejected { .. } => "Rejected",
            Wire::Ping { .. } => "Ping",
            Wire::Pong { .. } => "Pong",
            Wire::LoadItem { .. } => "LoadItem",
            Wire::State { .. } => "State",
            Wire::PlayAt { .. } => "PlayAt",
            Wire::Report { .. } => "Report",
            Wire::Request { .. } => "Request",
            Wire::Members { .. } => "Members",
            Wire::Policy { .. } => "Policy",
            Wire::Bye { .. } => "Bye",
            Wire::Unknown => "Unknown",
        }
    }

    /// Range and length checks (§3.1). Anything out of range is a protocol error.
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Wire::Hello { app_version, display_name, proof, caps, diag, .. } => {
                validate_display_name(display_name)?;
                short(app_version, "app_version")?;
                if proof.len() != 64 || !proof.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(ProtocolError::Invalid("proof"));
                }
                if caps.len() > MAX_CAPS {
                    return Err(ProtocolError::Invalid("caps"));
                }
                for c in caps {
                    short(c, "caps")?;
                }
                short(&diag.os, "diag.os")?;
                if let Some(v) = &diag.mpv_version {
                    short(v, "diag.mpv_version")?;
                }
                Ok(())
            }
            Wire::Welcome { room_name, members, .. } => {
                validate_display_name(room_name)?;
                validate_members(members)
            }
            Wire::Members { members } => validate_members(members),
            Wire::LoadItem { content, start_ms, .. } => {
                validate_content(content)?;
                pos(*start_ms, "start_ms")
            }
            Wire::State { anchor_pos_ms, rate, .. } => {
                pos(*anchor_pos_ms, "anchor_pos_ms")?;
                validate_rate(*rate)
            }
            Wire::PlayAt { pos_ms, .. } => pos(*pos_ms, "pos_ms"),
            Wire::Report { pos_ms, buffered_ahead_ms, drift_ms, .. } => {
                pos(*pos_ms, "pos_ms")?;
                pos(*buffered_ahead_ms, "buffered_ahead_ms")?;
                if !drift_ms.is_finite() || drift_ms.abs() > 1e9 {
                    return Err(ProtocolError::Invalid("drift_ms"));
                }
                Ok(())
            }
            Wire::Request { pos_ms, .. } => match pos_ms {
                Some(p) => pos(*p, "pos_ms"),
                None => Ok(()),
            },
            Wire::Pending { .. }
            | Wire::Rejected { .. }
            | Wire::Ping { .. }
            | Wire::Pong { .. }
            | Wire::Policy { .. }
            | Wire::Bye { .. }
            | Wire::Unknown => Ok(()),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ProtocolError {
    /// Declared length beyond `MAX_FRAME`.
    Oversize(usize),
    /// The stream ended inside a frame.
    Truncated,
    /// The stream ended cleanly between frames.
    Closed,
    /// Not JSON, or a known message with the wrong fields.
    Malformed,
    /// A field out of range (names the field, never the value).
    Invalid(&'static str),
    Io(String),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolError::Oversize(n) => write!(f, "frame too large ({n} bytes)"),
            ProtocolError::Truncated => write!(f, "truncated frame"),
            ProtocolError::Closed => write!(f, "stream closed"),
            ProtocolError::Malformed => write!(f, "malformed message"),
            ProtocolError::Invalid(field) => write!(f, "field out of range: {field}"),
            ProtocolError::Io(e) => write!(f, "io: {e}"),
        }
    }
}

fn short(s: &str, field: &'static str) -> Result<(), ProtocolError> {
    if s.chars().count() > MAX_SHORT || s.chars().any(char::is_control) {
        return Err(ProtocolError::Invalid(field));
    }
    Ok(())
}

fn pos(v: i64, field: &'static str) -> Result<(), ProtocolError> {
    if !(0..=MAX_POS_MS).contains(&v) {
        return Err(ProtocolError::Invalid(field));
    }
    Ok(())
}

pub fn validate_rate(rate: f64) -> Result<(), ProtocolError> {
    if !rate.is_finite() || !(RATE_MIN..=RATE_MAX).contains(&rate) {
        return Err(ProtocolError::Invalid("rate"));
    }
    Ok(())
}

/// 1..=40 chars, no control characters, not only whitespace.
pub fn validate_display_name(s: &str) -> Result<(), ProtocolError> {
    let n = s.chars().count();
    if n == 0 || n > MAX_DISPLAY_NAME || s.trim().is_empty() || s.chars().any(char::is_control) {
        return Err(ProtocolError::Invalid("display_name"));
    }
    Ok(())
}

/// NFC basename: non-empty, ≤ 255 chars, no `/` or `\`, no control characters,
/// not `.`/`..`, and already in NFC.
pub fn validate_file_name(s: &str) -> Result<(), ProtocolError> {
    let n = s.chars().count();
    if n == 0
        || n > MAX_FILE_NAME
        || s.contains(['/', '\\'])
        || s.chars().any(char::is_control)
        || s == "."
        || s == ".."
        || !is_nfc(s)
    {
        return Err(ProtocolError::Invalid("name"));
    }
    Ok(())
}

/// The host's side of the rule: put a name the frontend handed us into NFC
/// first, then hold it to the same validation the guest applies.
pub fn normalize_file_name(s: &str) -> Result<String, ProtocolError> {
    let n: String = s.nfc().collect();
    validate_file_name(&n)?;
    Ok(n)
}

fn validate_ext(s: &str) -> Result<(), ProtocolError> {
    if s.chars().count() > MAX_EXT || s.contains(['/', '\\', '.']) || s.chars().any(char::is_control) {
        return Err(ProtocolError::Invalid("ext"));
    }
    Ok(())
}

pub fn validate_content(c: &WireContent) -> Result<(), ProtocolError> {
    match c {
        WireContent::Mega { name, ext, .. } => {
            validate_file_name(name)?;
            validate_ext(ext)
        }
    }
}

fn validate_members(m: &[WireMember]) -> Result<(), ProtocolError> {
    if m.len() > MAX_MEMBERS {
        return Err(ProtocolError::Invalid("members"));
    }
    for x in m {
        short(&x.peer, "members.peer")?;
        validate_display_name(&x.display_name)?;
    }
    Ok(())
}

/// Encode one message into a frame (length prefix included).
pub fn encode(msg: &Wire) -> Result<Vec<u8>, ProtocolError> {
    let body = serde_json::to_vec(msg).map_err(|_| ProtocolError::Malformed)?;
    if body.len() > MAX_FRAME {
        return Err(ProtocolError::Oversize(body.len()));
    }
    let mut out = Vec::with_capacity(4 + body.len());
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

/// Decode and validate one frame body.
pub fn decode_body(body: &[u8]) -> Result<Wire, ProtocolError> {
    let msg: Wire = serde_json::from_slice(body).map_err(|_| ProtocolError::Malformed)?;
    msg.validate()?;
    Ok(msg)
}

pub async fn write_msg<W: AsyncWrite + Unpin>(w: &mut W, msg: &Wire) -> Result<(), ProtocolError> {
    let frame = encode(msg)?;
    w.write_all(&frame)
        .await
        .map_err(|e| ProtocolError::Io(e.kind().to_string()))
}

/// Read one frame. A clean end of stream before the first length byte is
/// `Closed`; an end anywhere inside a frame is `Truncated`.
pub async fn read_msg<R: AsyncRead + Unpin>(r: &mut R) -> Result<Wire, ProtocolError> {
    let mut len = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        let n = r
            .read(&mut len[got..])
            .await
            .map_err(|e| ProtocolError::Io(e.kind().to_string()))?;
        if n == 0 {
            return Err(if got == 0 {
                ProtocolError::Closed
            } else {
                ProtocolError::Truncated
            });
        }
        got += n;
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_FRAME {
        return Err(ProtocolError::Oversize(len));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await.map_err(|e| {
        if e.kind() == std::io::ErrorKind::UnexpectedEof {
            ProtocolError::Truncated
        } else {
            ProtocolError::Io(e.kind().to_string())
        }
    })?;
    decode_body(&body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn member(peer: &str, name: &str, role: MemberRole) -> WireMember {
        WireMember { peer: peer.into(), display_name: name.into(), role }
    }

    /// Golden fixtures: every wire message, exact JSON. A change in encoding
    /// is a protocol change and must fail here.
    fn fixtures() -> Vec<(Wire, serde_json::Value)> {
        let proof = "ab".repeat(32);
        vec![
            (
                Wire::Hello {
                    proto_minor: 0,
                    app_version: "1.6.0".into(),
                    display_name: "Ana".into(),
                    proof: proof.clone(),
                    caps: vec!["mega".into()],
                    diag: Diag { os: "macos".into(), mpv_version: None },
                },
                json!({"t": "Hello", "proto_minor": 0, "app_version": "1.6.0", "display_name": "Ana",
                       "proof": proof, "caps": ["mega"], "diag": {"os": "macos", "mpv_version": null}}),
            ),
            (Wire::Pending { position_in_queue: 1 }, json!({"t": "Pending", "position_in_queue": 1})),
            (
                Wire::Welcome {
                    proto_minor: 0,
                    room_name: "Fran".into(),
                    members: vec![member("h", "Fran", MemberRole::Host), member("g", "Ana", MemberRole::Guest)],
                    policy: WirePolicy { guest_control: GuestControl::Playpause },
                },
                json!({"t": "Welcome", "proto_minor": 0, "room_name": "Fran",
                       "members": [{"peer": "h", "display_name": "Fran", "role": "host"},
                                   {"peer": "g", "display_name": "Ana", "role": "guest"}],
                       "policy": {"guest_control": "playpause"}}),
            ),
            (Wire::Rejected { reason: RejectReason::Denied }, json!({"t": "Rejected", "reason": "denied"})),
            (Wire::Rejected { reason: RejectReason::BadSecret }, json!({"t": "Rejected", "reason": "bad_secret"})),
            (Wire::Rejected { reason: RejectReason::Full }, json!({"t": "Rejected", "reason": "full"})),
            (Wire::Rejected { reason: RejectReason::Version }, json!({"t": "Rejected", "reason": "version"})),
            (Wire::Rejected { reason: RejectReason::Kicked }, json!({"t": "Rejected", "reason": "kicked"})),
            (Wire::Ping { id: 7, t0: 1_000 }, json!({"t": "Ping", "id": 7, "t0": 1000})),
            (
                Wire::Pong { id: 7, t0: 1_000, t1: 5_000, t2: 5_010 },
                json!({"t": "Pong", "id": 7, "t0": 1000, "t1": 5000, "t2": 5010}),
            ),
            (
                Wire::LoadItem {
                    item_seq: 2,
                    content: WireContent::Mega {
                        name: "Hajime no Ippo 01.mkv".into(),
                        size: 923_570_123,
                        mtime_utc: Some(1_700_000_000),
                        ext: "mkv".into(),
                    },
                    start_ms: 0,
                    autoplay_at: None,
                },
                json!({"t": "LoadItem", "item_seq": 2,
                       "content": {"kind": "mega", "name": "Hajime no Ippo 01.mkv", "size": 923570123u64,
                                   "mtime_utc": 1700000000, "ext": "mkv"},
                       "start_ms": 0, "autoplay_at": null}),
            ),
            (
                Wire::State {
                    item_seq: 2,
                    seq: 41,
                    anchor_pos_ms: 61_250,
                    anchor_host_us: 9_000_000,
                    rate: 1.0,
                    paused: false,
                    host_buffering: false,
                    reason: StateReason::Tick,
                },
                json!({"t": "State", "item_seq": 2, "seq": 41, "anchor_pos_ms": 61250,
                       "anchor_host_us": 9000000, "rate": 1.0, "paused": false,
                       "host_buffering": false, "reason": "tick"}),
            ),
            (
                Wire::PlayAt { item_seq: 2, seq: 42, pos_ms: 0, at_host_us: 9_600_000 },
                json!({"t": "PlayAt", "item_seq": 2, "seq": 42, "pos_ms": 0, "at_host_us": 9600000}),
            ),
            (
                Wire::Report {
                    item_seq: 2,
                    pos_ms: 61_000,
                    at_guest_us: 4_000_000,
                    state: GuestState::Playing,
                    buffered_ahead_ms: 12_000,
                    drift_ms: -3.5,
                    offset_us: Some(5_000_000),
                },
                json!({"t": "Report", "item_seq": 2, "pos_ms": 61000, "at_guest_us": 4000000,
                       "state": "playing", "buffered_ahead_ms": 12000, "drift_ms": -3.5,
                       "offset_us": 5000000}),
            ),
            (
                Wire::Request { kind: RequestKind::Seek, pos_ms: Some(30_000) },
                json!({"t": "Request", "kind": "seek", "pos_ms": 30000}),
            ),
            (
                Wire::Request { kind: RequestKind::TogglePause, pos_ms: None },
                json!({"t": "Request", "kind": "toggle_pause", "pos_ms": null}),
            ),
            (
                Wire::Members { members: vec![member("h", "Fran", MemberRole::Host)] },
                json!({"t": "Members", "members": [{"peer": "h", "display_name": "Fran", "role": "host"}]}),
            ),
            (Wire::Policy { guest_control: GuestControl::Full }, json!({"t": "Policy", "guest_control": "full"})),
            (Wire::Bye { reason: ByeReason::Leave }, json!({"t": "Bye", "reason": "leave"})),
            (Wire::Bye { reason: ByeReason::RoomEnded }, json!({"t": "Bye", "reason": "room_ended"})),
            (Wire::Bye { reason: ByeReason::Kicked }, json!({"t": "Bye", "reason": "kicked"})),
            (Wire::Bye { reason: ByeReason::Shutdown }, json!({"t": "Bye", "reason": "shutdown"})),
        ]
    }

    #[test]
    fn golden_fixtures_encode_and_decode() {
        for (msg, want) in fixtures() {
            assert_eq!(serde_json::to_value(&msg).unwrap(), want, "encode {}", msg.kind());
            let back: Wire = serde_json::from_value(want.clone()).unwrap();
            assert_eq!(back, msg, "decode {}", msg.kind());
            msg.validate().unwrap_or_else(|e| panic!("{} should validate: {e}", msg.kind()));
            // And through the framing.
            let frame = encode(&msg).unwrap();
            assert_eq!(u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize, frame.len() - 4);
            assert_eq!(decode_body(&frame[4..]).unwrap(), msg);
        }
    }

    #[test]
    fn unknown_message_is_ignored_not_an_error() {
        let m = decode_body(br#"{"t":"Signature","item_seq":1,"duration_ms":5}"#).unwrap();
        assert_eq!(m, Wire::Unknown);
    }

    #[test]
    fn malformed_known_message_is_an_error() {
        assert_eq!(decode_body(br#"{"t":"State","item_seq":1}"#), Err(ProtocolError::Malformed));
        assert_eq!(decode_body(b"not json"), Err(ProtocolError::Malformed));
        assert_eq!(decode_body(br#"{"no_tag":1}"#), Err(ProtocolError::Malformed));
    }

    #[test]
    fn ranges_are_enforced() {
        let state = |rate: f64, pos: i64| Wire::State {
            item_seq: 1,
            seq: 1,
            anchor_pos_ms: pos,
            anchor_host_us: 0,
            rate,
            paused: false,
            host_buffering: false,
            reason: StateReason::Tick,
        };
        assert!(state(0.25, 0).validate().is_ok());
        assert!(state(4.0, 0).validate().is_ok());
        assert_eq!(state(0.24, 0).validate(), Err(ProtocolError::Invalid("rate")));
        assert_eq!(state(4.01, 0).validate(), Err(ProtocolError::Invalid("rate")));
        assert_eq!(state(f64::NAN, 0).validate(), Err(ProtocolError::Invalid("rate")));
        assert_eq!(state(1.0, -1).validate(), Err(ProtocolError::Invalid("anchor_pos_ms")));
        // Non-finite JSON cannot even be produced by serde_json; a huge drift is still caught.
        let rep = Wire::Report {
            item_seq: 1,
            pos_ms: 0,
            at_guest_us: 0,
            state: GuestState::Ready,
            buffered_ahead_ms: 0,
            drift_ms: 1e12,
            offset_us: None,
        };
        assert_eq!(rep.validate(), Err(ProtocolError::Invalid("drift_ms")));
    }

    #[test]
    fn display_name_limits() {
        assert!(validate_display_name(&"a".repeat(40)).is_ok());
        assert!(validate_display_name(&"ñ".repeat(40)).is_ok(), "chars, not bytes");
        assert!(validate_display_name(&"a".repeat(41)).is_err());
        assert!(validate_display_name("").is_err());
        assert!(validate_display_name("   ").is_err());
        assert!(validate_display_name("a\nb").is_err());
    }

    #[test]
    fn file_name_limits() {
        assert!(validate_file_name("Ep 01.mkv").is_ok());
        assert!(validate_file_name(&"a".repeat(255)).is_ok());
        assert!(validate_file_name(&"a".repeat(256)).is_err());
        assert!(validate_file_name("dir/ep.mkv").is_err());
        assert!(validate_file_name("dir\\ep.mkv").is_err());
        assert!(validate_file_name("..").is_err());
        assert!(validate_file_name("").is_err());
        assert!(validate_file_name("a\u{0}b").is_err());
        // NFD "é" (e + U+0301) is not NFC: rejected on the wire, normalized on the host.
        let nfd = "Pok\u{65}\u{301}mon.mkv";
        assert!(validate_file_name(nfd).is_err());
        assert_eq!(normalize_file_name(nfd).unwrap(), "Pok\u{e9}mon.mkv");
        assert!(validate_ext("mkv").is_ok());
        assert!(validate_ext("m/kv").is_err());
        assert!(validate_ext(&"x".repeat(17)).is_err());
    }

    #[test]
    fn hello_proof_must_be_hex32() {
        let hello = |proof: &str| Wire::Hello {
            proto_minor: 0,
            app_version: "x".into(),
            display_name: "Ana".into(),
            proof: proof.into(),
            caps: vec![],
            diag: Diag { os: "linux".into(), mpv_version: None },
        };
        assert!(hello(&"0f".repeat(32)).validate().is_ok());
        assert!(hello(&"0f".repeat(31)).validate().is_err());
        assert!(hello(&"zz".repeat(32)).validate().is_err());
    }

    #[tokio::test]
    async fn framing_round_trip_over_a_stream() {
        let (mut a, mut b) = tokio::io::duplex(1 << 20);
        let msgs: Vec<Wire> = fixtures().into_iter().map(|(m, _)| m).collect();
        for m in &msgs {
            write_msg(&mut a, m).await.unwrap();
        }
        drop(a);
        for m in &msgs {
            assert_eq!(&read_msg(&mut b).await.unwrap(), m);
        }
        assert_eq!(read_msg(&mut b).await, Err(ProtocolError::Closed));
    }

    #[tokio::test]
    async fn oversize_frame_is_rejected_before_reading_the_body() {
        let mut bytes = ((MAX_FRAME + 1) as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(b"{}");
        let mut r = &bytes[..];
        assert_eq!(read_msg(&mut r).await, Err(ProtocolError::Oversize(MAX_FRAME + 1)));
    }

    #[tokio::test]
    async fn exactly_max_frame_is_accepted_by_the_framing() {
        // A 64 KiB body of valid JSON (an unknown message padded with spaces).
        let mut body = br#"{"t":"Future"}"#.to_vec();
        body.resize(MAX_FRAME, b' ');
        let mut bytes = (MAX_FRAME as u32).to_be_bytes().to_vec();
        bytes.extend_from_slice(&body);
        let mut r = &bytes[..];
        assert_eq!(read_msg(&mut r).await, Ok(Wire::Unknown));
    }

    #[test]
    fn encode_refuses_oversize() {
        let msg = Wire::Hello {
            proto_minor: 0,
            app_version: "x".repeat(MAX_FRAME),
            display_name: "a".into(),
            proof: String::new(),
            caps: vec![],
            diag: Diag { os: String::new(), mpv_version: None },
        };
        assert!(matches!(encode(&msg), Err(ProtocolError::Oversize(_))));
    }

    #[tokio::test]
    async fn truncated_frames() {
        // Inside the length prefix.
        let mut r: &[u8] = &[0, 0];
        assert_eq!(read_msg(&mut r).await, Err(ProtocolError::Truncated));
        // Inside the body.
        let frame = encode(&Wire::Ping { id: 1, t0: 2 }).unwrap();
        let mut r = &frame[..frame.len() - 3];
        assert_eq!(read_msg(&mut r).await, Err(ProtocolError::Truncated));
        // Clean end.
        let mut r: &[u8] = &[];
        assert_eq!(read_msg(&mut r).await, Err(ProtocolError::Closed));
    }
}
