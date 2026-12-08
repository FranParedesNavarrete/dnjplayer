//! Types shared with the frontend. The source of truth is
//! `apps/desktop/src/lib/types/room.ts`: every struct here serializes (or
//! deserializes) to exactly that JSON, camelCase on the JS side.
//!
//! Inputs coming from the webview use `f64` for anything the frontend may
//! compute (positions, clock instants): JS numbers are not guaranteed to be
//! integral, and a fractional value would fail an `i64` field outright.

use serde::{Deserialize, Serialize};

/// Who may drive playback besides the host (`GuestControl`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum GuestControl {
    None,
    #[default]
    Playpause,
    Full,
}

impl GuestControl {
    /// Whether a guest `Request` of this kind is allowed under the policy.
    pub fn allows(self, kind: RequestKind) -> bool {
        match self {
            GuestControl::None => false,
            GuestControl::Playpause => kind == RequestKind::TogglePause,
            GuestControl::Full => true,
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GuestState {
    Loading,
    Ready,
    Playing,
    Paused,
    Stalled,
    NoContent,
    Error,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum StateReason {
    Tick,
    Play,
    Pause,
    Seek,
    Rate,
    Load,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    TogglePause,
    Seek,
    Next,
    Prev,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MemberRole {
    Host,
    Guest,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoomMember {
    pub peer: String,
    pub display_name: String,
    pub role: MemberRole,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<GuestState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drift_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtt_ms: Option<f64>,
}

impl RoomMember {
    pub fn plain(peer: String, display_name: String, role: MemberRole) -> Self {
        Self {
            peer,
            display_name,
            role,
            state: None,
            drift_ms: None,
            direct: None,
            rtt_ms: None,
        }
    }
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RoomRole {
    Host,
    Guest,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoomInfo {
    pub role: RoomRole,
    pub self_peer: String,
    pub room_name: String,
}

/// `ContentDescriptor` (`MegaContent`): never carries the host's Mega path.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ContentDescriptor {
    #[serde(rename_all = "camelCase")]
    Mega {
        name: String,
        size: u64,
        mtime_utc: Option<i64>,
        ext: String,
    },
}

/// Host → Rust (`room_publish_state`), host room-clock µs.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HostStateIn {
    pub item_seq: u32,
    pub anchor_pos_ms: f64,
    pub anchor_local_us: f64,
    pub rate: f64,
    pub paused: bool,
    pub host_buffering: bool,
    pub reason: StateReason,
}

/// Guest → Rust (`room_report`), guest room-clock µs.
#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GuestReportIn {
    pub item_seq: u32,
    pub pos_ms: f64,
    pub at_local_us: f64,
    pub state: GuestState,
    pub buffered_ahead_ms: f64,
    pub drift_ms: f64,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GuestRequestIn {
    pub kind: RequestKind,
    #[serde(default)]
    pub pos_ms: Option<f64>,
}

#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EndedReason {
    HostLeft,
    HostLost,
    Kicked,
    Rejected,
    BadSecret,
    Full,
    Version,
    Left,
    Error,
}

/// Rust → frontend over the `Channel<RoomEvent>`. Every time field is on THIS
/// machine's room clock (µs, see `clock::now_us`).
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RoomEvent {
    JoinRequested {
        peer: String,
        display_name: String,
        os: String,
    },
    JoinCancelled {
        peer: String,
    },
    Pending,
    Welcome {
        room_name: String,
        self_peer: String,
        members: Vec<RoomMember>,
        guest_control: GuestControl,
    },
    Members {
        members: Vec<RoomMember>,
    },
    PeerLeft {
        peer: String,
        reason: String,
    },
    Policy {
        guest_control: GuestControl,
    },
    HostState {
        item_seq: u32,
        seq: u64,
        anchor_pos_ms: i64,
        anchor_local_us: u64,
        rate: f64,
        paused: bool,
        host_buffering: bool,
        reason: StateReason,
    },
    LoadItem {
        item_seq: u32,
        content: ContentDescriptor,
        start_ms: i64,
        autoplay_at_local_us: Option<u64>,
    },
    PlayAt {
        item_seq: u32,
        seq: u64,
        pos_ms: i64,
        at_local_us: u64,
    },
    PeerReport {
        peer: String,
        item_seq: u32,
        pos_ms: i64,
        at_local_us: u64,
        state: GuestState,
        buffered_ahead_ms: i64,
        drift_ms: f64,
    },
    GuestRequest {
        peer: String,
        kind: RequestKind,
        pos_ms: Option<i64>,
    },
    ConnInfo {
        peer: Option<String>,
        direct: bool,
        rtt_ms: f64,
    },
    Clock {
        offset_us: i64,
        rtt_us: i64,
    },
    Ended {
        reason: EndedReason,
    },
    Error {
        code: String,
        detail: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn j(ev: &RoomEvent) -> serde_json::Value {
        serde_json::to_value(ev).expect("serialize")
    }

    /// Golden shapes against `types/room.ts`. A rename here breaks the frontend.
    #[test]
    fn room_event_shapes_match_ts() {
        assert_eq!(j(&RoomEvent::Pending), json!({"type": "pending"}));
        assert_eq!(
            j(&RoomEvent::JoinRequested {
                peer: "p".into(),
                display_name: "Ana".into(),
                os: "macos".into()
            }),
            json!({"type": "joinRequested", "peer": "p", "displayName": "Ana", "os": "macos"})
        );
        assert_eq!(
            j(&RoomEvent::JoinCancelled { peer: "p".into() }),
            json!({"type": "joinCancelled", "peer": "p"})
        );
        let host = RoomMember::plain("h".into(), "Fran".into(), MemberRole::Host);
        let mut guest = RoomMember::plain("g".into(), "Ana".into(), MemberRole::Guest);
        guest.state = Some(GuestState::NoContent);
        guest.drift_ms = Some(12.5);
        guest.direct = Some(true);
        guest.rtt_ms = Some(3.0);
        assert_eq!(
            j(&RoomEvent::Welcome {
                room_name: "Fran".into(),
                self_peer: "g".into(),
                members: vec![host.clone()],
                guest_control: GuestControl::Playpause
            }),
            json!({"type": "welcome", "roomName": "Fran", "selfPeer": "g",
                   "members": [{"peer": "h", "displayName": "Fran", "role": "host"}],
                   "guestControl": "playpause"})
        );
        assert_eq!(
            j(&RoomEvent::Members { members: vec![guest] }),
            json!({"type": "members", "members": [{"peer": "g", "displayName": "Ana", "role": "guest",
                   "state": "no_content", "driftMs": 12.5, "direct": true, "rttMs": 3.0}]})
        );
        assert_eq!(
            j(&RoomEvent::PeerLeft { peer: "g".into(), reason: "timeout".into() }),
            json!({"type": "peerLeft", "peer": "g", "reason": "timeout"})
        );
        assert_eq!(
            j(&RoomEvent::Policy { guest_control: GuestControl::None }),
            json!({"type": "policy", "guestControl": "none"})
        );
        assert_eq!(
            j(&RoomEvent::HostState {
                item_seq: 2,
                seq: 9,
                anchor_pos_ms: 61_000,
                anchor_local_us: 5_000_000,
                rate: 1.0,
                paused: false,
                host_buffering: false,
                reason: StateReason::Seek
            }),
            json!({"type": "hostState", "itemSeq": 2, "seq": 9, "anchorPosMs": 61000,
                   "anchorLocalUs": 5000000, "rate": 1.0, "paused": false,
                   "hostBuffering": false, "reason": "seek"})
        );
        assert_eq!(
            j(&RoomEvent::LoadItem {
                item_seq: 3,
                content: ContentDescriptor::Mega {
                    name: "Ep 01.mkv".into(),
                    size: 923_570_000,
                    mtime_utc: None,
                    ext: "mkv".into()
                },
                start_ms: 0,
                autoplay_at_local_us: None
            }),
            json!({"type": "loadItem", "itemSeq": 3,
                   "content": {"kind": "mega", "name": "Ep 01.mkv", "size": 923570000u64,
                               "mtimeUtc": null, "ext": "mkv"},
                   "startMs": 0, "autoplayAtLocalUs": null})
        );
        assert_eq!(
            j(&RoomEvent::PlayAt { item_seq: 3, seq: 10, pos_ms: 0, at_local_us: 7 }),
            json!({"type": "playAt", "itemSeq": 3, "seq": 10, "posMs": 0, "atLocalUs": 7})
        );
        assert_eq!(
            j(&RoomEvent::PeerReport {
                peer: "g".into(),
                item_seq: 3,
                pos_ms: 100,
                at_local_us: 8,
                state: GuestState::Playing,
                buffered_ahead_ms: 20_000,
                drift_ms: -4.0
            }),
            json!({"type": "peerReport", "peer": "g", "itemSeq": 3, "posMs": 100, "atLocalUs": 8,
                   "state": "playing", "bufferedAheadMs": 20000, "driftMs": -4.0})
        );
        assert_eq!(
            j(&RoomEvent::GuestRequest { peer: "g".into(), kind: RequestKind::TogglePause, pos_ms: None }),
            json!({"type": "guestRequest", "peer": "g", "kind": "toggle_pause", "posMs": null})
        );
        assert_eq!(
            j(&RoomEvent::ConnInfo { peer: None, direct: false, rtt_ms: 41.5 }),
            json!({"type": "connInfo", "peer": null, "direct": false, "rttMs": 41.5})
        );
        assert_eq!(
            j(&RoomEvent::Clock { offset_us: -5, rtt_us: 900 }),
            json!({"type": "clock", "offsetUs": -5, "rttUs": 900})
        );
        for (r, s) in [
            (EndedReason::HostLeft, "host_left"),
            (EndedReason::HostLost, "host_lost"),
            (EndedReason::Kicked, "kicked"),
            (EndedReason::Rejected, "rejected"),
            (EndedReason::BadSecret, "bad_secret"),
            (EndedReason::Full, "full"),
            (EndedReason::Version, "version"),
            (EndedReason::Left, "left"),
            (EndedReason::Error, "error"),
        ] {
            assert_eq!(j(&RoomEvent::Ended { reason: r }), json!({"type": "ended", "reason": s}));
        }
        assert_eq!(
            j(&RoomEvent::Error { code: "c".into(), detail: "d".into() }),
            json!({"type": "error", "code": "c", "detail": "d"})
        );
    }

    #[test]
    fn room_info_shape() {
        let info = RoomInfo { role: RoomRole::Guest, self_peer: "x".into(), room_name: String::new() };
        assert_eq!(
            serde_json::to_value(info).unwrap(),
            json!({"role": "guest", "selfPeer": "x", "roomName": ""})
        );
    }

    #[test]
    fn inputs_parse_from_ts_shapes() {
        let s: HostStateIn = serde_json::from_value(json!({"itemSeq": 1, "anchorPosMs": 1500.25,
            "anchorLocalUs": 123456.5, "rate": 1.25, "paused": true, "hostBuffering": false,
            "reason": "pause"}))
        .unwrap();
        assert_eq!(s.reason, StateReason::Pause);
        let r: GuestReportIn = serde_json::from_value(json!({"itemSeq": 1, "posMs": 10,
            "atLocalUs": 99, "state": "no_content", "bufferedAheadMs": 0, "driftMs": 0}))
        .unwrap();
        assert_eq!(r.state, GuestState::NoContent);
        let q: GuestRequestIn = serde_json::from_value(json!({"kind": "seek", "posMs": 5000})).unwrap();
        assert_eq!(q.pos_ms, Some(5000.0));
        let q: GuestRequestIn = serde_json::from_value(json!({"kind": "next"})).unwrap();
        assert_eq!(q.pos_ms, None);
        let c: ContentDescriptor = serde_json::from_value(json!({"kind": "mega", "name": "a.mkv",
            "size": 10, "mtimeUtc": 1700000000, "ext": "mkv"}))
        .unwrap();
        assert!(matches!(c, ContentDescriptor::Mega { mtime_utc: Some(1_700_000_000), .. }));
        let g: GuestControl = serde_json::from_value(json!("full")).unwrap();
        assert_eq!(g, GuestControl::Full);
    }

    #[test]
    fn policy_gates_requests() {
        use RequestKind::*;
        assert!(!GuestControl::None.allows(TogglePause));
        assert!(GuestControl::Playpause.allows(TogglePause));
        assert!(!GuestControl::Playpause.allows(Seek));
        assert!(GuestControl::Full.allows(Next));
    }
}
