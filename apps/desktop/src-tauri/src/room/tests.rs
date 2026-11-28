//! In-process integration: a host and guests on separate iroh endpoints in one
//! tokio runtime, loopback only (no relay, no DNS), so the tests are hermetic.
//! The guest's clock is skewed by `SKEW_US` so every time conversion is real.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;

use super::clock::{self, Clock};
use super::endpoint::NetMode;
use super::events::*;
use super::RoomManager;

/// Guest clock = host clock + 1000 s.
const SKEW_US: u64 = 1_000_000_000;
/// Loopback conversion error bound: the estimator is within rtt/2, and
/// loopback rtt is well under a millisecond, so 20 ms is very generous.
const TOL_US: i64 = 20_000;
const WAIT: Duration = Duration::from_secs(10);

type Rx = mpsc::UnboundedReceiver<RoomEvent>;

fn sink() -> (super::Sink, Rx) {
    let (tx, rx) = mpsc::unbounded_channel();
    (Arc::new(move |e| { let _ = tx.send(e); }), rx)
}

fn host_mgr() -> RoomManager {
    RoomManager::with_clock(NetMode::LocalOnly, Clock::default())
}

fn guest_mgr() -> RoomManager {
    RoomManager::with_clock(NetMode::LocalOnly, Clock::skewed(SKEW_US))
}

/// Next event matching `pred`, skipping others (clock, connInfo, ...).
async fn wait_for(rx: &mut Rx, what: &str, pred: impl Fn(&RoomEvent) -> bool) -> RoomEvent {
    let fut = async {
        loop {
            match rx.recv().await {
                Some(e) if pred(&e) => return e,
                Some(_) => {}
                None => panic!("event channel closed while waiting for {what}"),
            }
        }
    };
    tokio::time::timeout(WAIT, fut)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

/// Assert nothing matching `pred` arrives within `d`.
async fn assert_none(rx: &mut Rx, d: Duration, what: &str, pred: impl Fn(&RoomEvent) -> bool) {
    let r = tokio::time::timeout(d, async {
        loop {
            match rx.recv().await {
                Some(e) if pred(&e) => return e,
                Some(_) => {}
                None => std::future::pending::<()>().await,
            }
        }
    })
    .await;
    if let Ok(e) = r {
        panic!("unexpected {what}: {e:?}");
    }
}

fn content() -> ContentDescriptor {
    ContentDescriptor::Mega {
        name: "Hajime no Ippo 01.mkv".into(),
        size: 923_570_123,
        mtime_utc: Some(1_700_000_000),
        ext: "mkv".into(),
    }
}

/// Create a room, join it, approve. Returns the guest's peer id.
async fn join_and_approve(host: &RoomManager, hrx: &mut Rx, guest: &RoomManager, gname: &str) -> (String, Rx) {
    let invite = host.invite().await.unwrap();
    let (gsink, mut grx) = sink();
    let ginfo = guest.join(&invite, gname.into(), gsink).await.unwrap();
    assert_eq!(ginfo.role, RoomRole::Guest);

    let req = wait_for(hrx, "joinRequested", |e| matches!(e, RoomEvent::JoinRequested { .. })).await;
    let RoomEvent::JoinRequested { peer, display_name, os } = req else { unreachable!() };
    assert_eq!(peer, ginfo.self_peer);
    assert_eq!(display_name, gname);
    assert_eq!(os, std::env::consts::OS);
    wait_for(&mut grx, "pending", |e| matches!(e, RoomEvent::Pending)).await;

    host.decide_join(peer.clone(), true).await.unwrap();
    let w = wait_for(&mut grx, "welcome", |e| matches!(e, RoomEvent::Welcome { .. })).await;
    let RoomEvent::Welcome { self_peer, members, guest_control, .. } = w else { unreachable!() };
    assert_eq!(self_peer, peer);
    assert_eq!(guest_control, GuestControl::Playpause);
    assert_eq!(members[0].role, MemberRole::Host);
    assert!(members.iter().any(|m| m.peer == peer && m.role == MemberRole::Guest));
    wait_for(&mut grx, "members", |e| matches!(e, RoomEvent::Members { .. })).await;
    wait_for(hrx, "host members", |e| {
        matches!(e, RoomEvent::Members { members } if members.iter().any(|m| m.peer == peer))
    })
    .await;
    (peer, grx)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn join_approve_sync_and_kick() {
    let host = host_mgr();
    let (hsink, mut hrx) = sink();
    let info = host.create("Fran".into(), hsink).await.unwrap();
    assert_eq!(info.role, RoomRole::Host);
    assert_eq!(info.room_name, "Fran");
    let invite = host.invite().await.unwrap();
    assert!(invite.starts_with(super::invite::INVITE_PREFIX));

    let guest = guest_mgr();
    let (peer, mut grx) = join_and_approve(&host, &mut hrx, &guest, "Ana").await;

    // A second create/join while in a room is refused.
    let (s2, _r2) = sink();
    assert!(host.create("x".into(), s2).await.unwrap_err().starts_with("already_in_room"));
    // Role checks.
    assert!(guest.invite().await.unwrap_err().starts_with("not_host"));
    assert!(host
        .request(GuestRequestIn { kind: RequestKind::Next, pos_ms: None })
        .await
        .unwrap_err()
        .starts_with("not_guest"));

    // The guest's clock estimate converges on the true skew (guest − host).
    let c = wait_for(&mut grx, "clock", |e| matches!(e, RoomEvent::Clock { .. })).await;
    let RoomEvent::Clock { offset_us, .. } = c else { unreachable!() };
    assert!((offset_us + SKEW_US as i64).abs() < TOL_US, "offset {offset_us}");

    // LoadItem goes out with the item sequence the command returned.
    let seq = host.load_item(content(), 0.0, None).await.unwrap();
    assert_eq!(seq, 1);
    let l = wait_for(&mut grx, "loadItem", |e| matches!(e, RoomEvent::LoadItem { .. })).await;
    assert_eq!(
        l,
        RoomEvent::LoadItem { item_seq: 1, content: content(), start_ms: 0, autoplay_at_local_us: None }
    );

    // State: the anchor arrives on the guest's clock.
    let anchor = clock::now_us();
    host.publish_state(HostStateIn {
        item_seq: 1,
        anchor_pos_ms: 61_000.4,
        anchor_local_us: anchor as f64,
        rate: 1.0,
        paused: false,
        host_buffering: false,
        reason: StateReason::Play,
    })
    .await
    .unwrap();
    let s = wait_for(&mut grx, "hostState", |e| {
        matches!(e, RoomEvent::HostState { reason: StateReason::Play, .. })
    })
    .await;
    let RoomEvent::HostState { anchor_local_us, anchor_pos_ms, seq: s1, .. } = s else { unreachable!() };
    assert_eq!(anchor_pos_ms, 61_000);
    assert!(
        (anchor_local_us as i64 - (anchor + SKEW_US) as i64).abs() < TOL_US,
        "anchor converted to the guest clock"
    );

    // Heartbeat while playing: re-anchored, position advanced with time.
    let h = wait_for(&mut grx, "heartbeat", |e| matches!(e, RoomEvent::HostState { reason: StateReason::Tick, .. })).await;
    let RoomEvent::HostState { anchor_local_us: a2, anchor_pos_ms: p2, seq: s2, .. } = h else { unreachable!() };
    assert!(s2 > s1);
    let advanced_ms = p2 - 61_000;
    let anchor_moved_ms = (a2 as i64 - anchor_local_us as i64) / 1000;
    assert!(advanced_ms >= 500, "heartbeat re-anchors ({advanced_ms} ms)");
    assert!((advanced_ms - anchor_moved_ms).abs() <= 25, "pos and anchor move together");

    // Out-of-range input is refused before it reaches the wire.
    let bad = host
        .publish_state(HostStateIn {
            item_seq: 1,
            anchor_pos_ms: 0.0,
            anchor_local_us: 0.0,
            rate: 8.0,
            paused: false,
            host_buffering: false,
            reason: StateReason::Rate,
        })
        .await;
    assert!(bad.unwrap_err().starts_with("bad_input"));
    assert!(host.schedule_play(7, 0.0, 0.0).await.unwrap_err().starts_with("stale_item"));

    // PlayAt converted too.
    let at = clock::now_us() + 600_000;
    host.schedule_play(1, 0.0, at as f64).await.unwrap();
    let p = wait_for(&mut grx, "playAt", |e| matches!(e, RoomEvent::PlayAt { .. })).await;
    let RoomEvent::PlayAt { at_local_us, .. } = p else { unreachable!() };
    assert!((at_local_us as i64 - (at + SKEW_US) as i64).abs() < TOL_US);

    // Guest report → host, converted back to the host clock.
    let g_at = clock::now_us() + SKEW_US;
    guest
        .report(GuestReportIn {
            item_seq: 1,
            pos_ms: 61_500.0,
            at_local_us: g_at as f64,
            state: GuestState::Playing,
            buffered_ahead_ms: 15_000.0,
            drift_ms: -12.5,
        })
        .await
        .unwrap();
    let r = wait_for(&mut hrx, "peerReport", |e| matches!(e, RoomEvent::PeerReport { .. })).await;
    let RoomEvent::PeerReport { peer: rp, at_local_us, state, drift_ms, .. } = r else { unreachable!() };
    assert_eq!(rp, peer);
    assert_eq!(state, GuestState::Playing);
    assert_eq!(drift_ms, -12.5);
    assert!((at_local_us as i64 - (g_at - SKEW_US) as i64).abs() < TOL_US);

    // Requests are gated by the policy (default playpause).
    guest.request(GuestRequestIn { kind: RequestKind::Seek, pos_ms: Some(5_000.0) }).await.unwrap();
    guest.request(GuestRequestIn { kind: RequestKind::TogglePause, pos_ms: None }).await.unwrap();
    let q = wait_for(&mut hrx, "guestRequest", |e| matches!(e, RoomEvent::GuestRequest { .. })).await;
    assert_eq!(q, RoomEvent::GuestRequest { peer: peer.clone(), kind: RequestKind::TogglePause, pos_ms: None });
    host.set_policy(GuestControl::Full).await.unwrap();
    wait_for(&mut grx, "policy", |e| matches!(e, RoomEvent::Policy { guest_control: GuestControl::Full })).await;
    guest.request(GuestRequestIn { kind: RequestKind::Seek, pos_ms: Some(5_000.0) }).await.unwrap();
    let q = wait_for(&mut hrx, "guestRequest seek", |e| matches!(e, RoomEvent::GuestRequest { .. })).await;
    assert_eq!(q, RoomEvent::GuestRequest { peer: peer.clone(), kind: RequestKind::Seek, pos_ms: Some(5_000) });

    // Kick: the host sees peerLeft, the guest is ended as kicked.
    host.kick(peer.clone()).await.unwrap();
    let left = wait_for(&mut hrx, "peerLeft", |e| matches!(e, RoomEvent::PeerLeft { .. })).await;
    assert_eq!(left, RoomEvent::PeerLeft { peer: peer.clone(), reason: "kicked".into() });
    wait_for(&mut grx, "ended kicked", |e| matches!(e, RoomEvent::Ended { reason: EndedReason::Kicked })).await;
    // The guest's session is over; leave stays idempotent.
    guest.leave().await.unwrap();
    guest.leave().await.unwrap();

    host.leave().await.unwrap();
    host.leave().await.unwrap();
    assert!(host.invite().await.unwrap_err().starts_with("not_in_room"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_join_replays_and_host_leave_ends_guest() {
    let host = host_mgr();
    let (hsink, mut hrx) = sink();
    host.create("Fran".into(), hsink).await.unwrap();
    // Content and a paused state exist before anyone joins.
    let seq = host.load_item(content(), 0.0, Some(clock::now_us() as f64)).await.unwrap();
    let anchor = clock::now_us();
    host.publish_state(HostStateIn {
        item_seq: seq,
        anchor_pos_ms: 30_000.0,
        anchor_local_us: anchor as f64,
        rate: 1.0,
        paused: true,
        host_buffering: false,
        reason: StateReason::Pause,
    })
    .await
    .unwrap();

    let guest = guest_mgr();
    let (_peer, mut grx) = join_and_approve(&host, &mut hrx, &guest, "Ana").await;
    let l = wait_for(&mut grx, "replayed loadItem", |e| matches!(e, RoomEvent::LoadItem { .. })).await;
    assert!(matches!(l, RoomEvent::LoadItem { item_seq: 1, autoplay_at_local_us: None, .. }));
    let s = wait_for(&mut grx, "replayed state", |e| matches!(e, RoomEvent::HostState { .. })).await;
    let RoomEvent::HostState { paused, anchor_pos_ms, .. } = s else { unreachable!() };
    assert!(paused);
    assert_eq!(anchor_pos_ms, 30_000, "paused: the position does not move");

    host.leave().await.unwrap();
    wait_for(&mut grx, "ended host_left", |e| matches!(e, RoomEvent::Ended { reason: EndedReason::HostLeft })).await;
    guest.leave().await.unwrap();
}

fn playing_state(seq: u32, pos_ms: f64) -> HostStateIn {
    HostStateIn {
        item_seq: seq,
        anchor_pos_ms: pos_ms,
        anchor_local_us: clock::now_us() as f64,
        rate: 1.0,
        paused: false,
        host_buffering: false,
        reason: StateReason::Play,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_item_state_is_rejected() {
    let host = host_mgr();
    let (hsink, _hrx) = sink();
    host.create("Fran".into(), hsink).await.unwrap();
    // Nothing loaded yet: no item can be current.
    assert!(host.publish_state(playing_state(1, 0.0)).await.unwrap_err().starts_with("stale_item"));
    let seq1 = host.load_item(content(), 0.0, None).await.unwrap();
    host.publish_state(playing_state(seq1, 0.0)).await.unwrap();
    let seq2 = host.load_item(content(), 0.0, None).await.unwrap();
    // The old item's seq with the new file's position is exactly the bug.
    assert!(host.publish_state(playing_state(seq1, 5_000.0)).await.unwrap_err().starts_with("stale_item"));
    host.publish_state(playing_state(seq2, 5_000.0)).await.unwrap();
    host.leave().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn silent_frontend_freezes_the_heartbeat() {
    let host = host_mgr();
    let (hsink, mut hrx) = sink();
    host.create("Fran".into(), hsink).await.unwrap();
    let seq = host.load_item(content(), 0.0, None).await.unwrap();
    host.publish_state(playing_state(seq, 1_000.0)).await.unwrap();
    let guest = guest_mgr();
    let (_peer, mut grx) = join_and_approve(&host, &mut hrx, &guest, "Ana").await;
    // No more publishes: after ~3 s the heartbeat must say paused + buffering.
    let frozen = wait_for(&mut grx, "frozen state", |e| {
        matches!(e, RoomEvent::HostState { paused: true, host_buffering: true, .. })
    })
    .await;
    let RoomEvent::HostState { anchor_pos_ms, .. } = frozen else { unreachable!() };
    assert!(anchor_pos_ms >= 1_000, "position kept, not rewound");
    host.leave().await.unwrap();
    guest.leave().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn guest_leave_reject_and_bad_secret() {
    let host = host_mgr();
    let (hsink, mut hrx) = sink();
    host.create("Fran".into(), hsink).await.unwrap();

    // A guest that leaves shows up as peerLeft{left}.
    let a = guest_mgr();
    let (peer_a, mut arx) = join_and_approve(&host, &mut hrx, &a, "Ana").await;
    a.leave().await.unwrap();
    wait_for(&mut arx, "ended left", |e| matches!(e, RoomEvent::Ended { reason: EndedReason::Left })).await;
    let left = wait_for(&mut hrx, "peerLeft", |e| matches!(e, RoomEvent::PeerLeft { .. })).await;
    assert_eq!(left, RoomEvent::PeerLeft { peer: peer_a, reason: "left".into() });

    // Denied by the host.
    let invite = host.invite().await.unwrap();
    let b = guest_mgr();
    let (bsink, mut brx) = sink();
    b.join(&invite, "Bea".into(), bsink).await.unwrap();
    let RoomEvent::JoinRequested { peer, .. } =
        wait_for(&mut hrx, "joinRequested", |e| matches!(e, RoomEvent::JoinRequested { .. })).await
    else {
        unreachable!()
    };
    host.decide_join(peer.clone(), false).await.unwrap();
    wait_for(&mut brx, "ended rejected", |e| matches!(e, RoomEvent::Ended { reason: EndedReason::Rejected })).await;
    assert!(host.decide_join(peer, true).await.unwrap_err().starts_with("unknown_peer"));
    b.leave().await.unwrap();

    // Wrong secret: rejected without ever asking the host.
    let (head, secret) = invite.rsplit_once('#').unwrap();
    // Change only the first char: the last one carries base32 trailing bits.
    let first = if secret.starts_with('a') { 'b' } else { 'a' };
    let flipped = format!("{first}{}", &secret[1..]);
    let forged = format!("{head}#{flipped}");
    let c = guest_mgr();
    let (csink, mut crx) = sink();
    c.join(&forged, "Eve".into(), csink).await.unwrap();
    wait_for(&mut crx, "ended bad_secret", |e| matches!(e, RoomEvent::Ended { reason: EndedReason::BadSecret })).await;
    assert_none(&mut hrx, Duration::from_millis(300), "joinRequested for a bad secret", |e| {
        matches!(e, RoomEvent::JoinRequested { .. })
    })
    .await;
    c.leave().await.unwrap();

    // Garbage invites never touch the network.
    let d = guest_mgr();
    let (dsink, _drx) = sink();
    assert!(d.join("hello", "Dan".into(), dsink).await.unwrap_err().starts_with("bad_invite"));

    host.leave().await.unwrap();
}

/// The production configuration (n0 relays + DNS lookup), two endpoints on
/// this machine, as two app instances would be. Needs the network, so it is
/// not part of the default run: `cargo test n0_same_machine -- --ignored`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs the network (n0 relays)"]
async fn n0_same_machine() {
    let host = RoomManager::with_clock(NetMode::N0, Clock::default());
    let (hsink, mut hrx) = sink();
    host.create("Fran".into(), hsink).await.unwrap();
    let guest = RoomManager::with_clock(NetMode::N0, Clock::skewed(SKEW_US));
    let (_peer, mut grx) = join_and_approve(&host, &mut hrx, &guest, "Ana").await;
    let ci = wait_for(&mut grx, "connInfo", |e| matches!(e, RoomEvent::ConnInfo { .. })).await;
    eprintln!("guest path: {ci:?}");
    host.leave().await.unwrap();
    wait_for(&mut grx, "ended host_left", |e| matches!(e, RoomEvent::Ended { reason: EndedReason::HostLeft })).await;
    guest.leave().await.unwrap();
}
