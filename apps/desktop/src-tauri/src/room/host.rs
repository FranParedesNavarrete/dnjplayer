//! Host side: accept loop, join approval, fan-out and heartbeats (§3.3).
//!
//! One actor task owns all room state; the accept loop, every peer's reader
//! and the Tauri commands talk to it over one mpsc queue, so nothing here
//! needs a lock.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use iroh::endpoint::{Connection, Incoming, RecvStream, SendStream};
use iroh::{Endpoint, EndpointId};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::clock::{self, Clock};
use super::endpoint::{close_bounded, selected_path, PathInfo};
use super::events::{
    ContentDescriptor, GuestControl, GuestState, HostStateIn, MemberRole, RoomEvent, RoomMember,
    StateReason,
};
use super::invite::{verify_proof, Secret};
use super::link::{self, GoneReason, LinkEvent};
use super::protocol::{
    self, read_msg, ByeReason, RejectReason, Wire, WireContent, WireMember, WirePolicy, PROTO_MINOR,
};
use super::Sink;

pub const MAX_GUESTS: usize = 4;
const MAX_PENDING: usize = 3;
const PENDING_TIMEOUT: Duration = Duration::from_secs(60);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
const HEARTBEAT_PLAYING: Duration = Duration::from_secs(1);
const HEARTBEAT_PAUSED: Duration = Duration::from_secs(3);
/// Min spacing between `State` broadcasts (the wire carries at most ~10/s).
const STATE_MIN_GAP: Duration = Duration::from_millis(100);
/// No publish from the frontend for this long: it is gone or frozen, so the
/// heartbeat stops claiming the room is playing.
const FRONTEND_STALE: Duration = Duration::from_secs(3);
const KEEPALIVE: Duration = Duration::from_secs(3);
const CONN_INFO_EVERY: Duration = Duration::from_secs(5);
const BAD_SECRET_WINDOW: Duration = Duration::from_secs(60);
const BAD_SECRET_MAX: usize = 5;
/// How long to let a `Rejected`/`Bye` reach the guest before closing.
const FLUSH_WAIT: Duration = Duration::from_millis(400);

/// Application close codes on the QUIC connection.
pub const CLOSE_NORMAL: u32 = 0;
pub const CLOSE_REJECTED: u32 = 1;

pub enum HostCmd {
    Incoming {
        id: EndpointId,
        conn: Connection,
        send: SendStream,
        recv: RecvStream,
        display_name: String,
        os: String,
        proof_ok: bool,
    },
    Link {
        peer: String,
        ev: LinkEvent,
    },
    Decide {
        peer: String,
        accept: bool,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Kick {
        peer: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    SetPolicy {
        policy: GuestControl,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Publish {
        state: HostStateIn,
        reply: oneshot::Sender<Result<(), String>>,
    },
    LoadItem {
        content: ContentDescriptor,
        start_ms: f64,
        autoplay_at_local_us: Option<f64>,
        reply: oneshot::Sender<Result<u32, String>>,
    },
    SchedulePlay {
        item_seq: u32,
        pos_ms: f64,
        at_local_us: f64,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Leave {
        reason: ByeReason,
        reply: oneshot::Sender<()>,
    },
}

struct Peer {
    display_name: String,
    tx: mpsc::Sender<Wire>,
    conn: Connection,
    approved: bool,
    since: Instant,
    state: Option<GuestState>,
    drift_ms: Option<f64>,
    path: Option<PathInfo>,
    path_emitted_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy)]
struct StateCore {
    item_seq: u32,
    anchor_pos_ms: f64,
    anchor_us: u64,
    rate: f64,
    paused: bool,
    host_buffering: bool,
}

impl StateCore {
    /// Position and anchor re-expressed at `now` (heartbeats re-anchor so a
    /// late joiner never extrapolates over a long interval).
    fn at(&self, now: u64) -> (i64, u64) {
        if self.paused || self.host_buffering || now <= self.anchor_us {
            return (self.anchor_pos_ms.round() as i64, self.anchor_us);
        }
        let elapsed_ms = (now - self.anchor_us) as f64 / 1000.0;
        ((self.anchor_pos_ms + elapsed_ms * self.rate).round() as i64, now)
    }
}

/// Leading + trailing edge coalescer for `State` broadcasts.
#[derive(Debug, Default)]
struct Coalesce {
    last_sent: Option<Instant>,
    pending: Option<StateReason>,
}

impl Coalesce {
    /// `Some(reason)` = broadcast now; `None` = held for [`Coalesce::flush`].
    fn offer(&mut self, now: Instant, reason: StateReason) -> Option<StateReason> {
        let reason = match self.pending.take() {
            // A held seek/pause must not be downgraded to a tick by a later tick.
            Some(old) if reason == StateReason::Tick => old,
            _ => reason,
        };
        if self.last_sent.is_none_or(|t| now.duration_since(t) >= STATE_MIN_GAP) {
            self.last_sent = Some(now);
            Some(reason)
        } else {
            self.pending = Some(reason);
            None
        }
    }

    /// The held state, once the gap has elapsed.
    fn flush(&mut self, now: Instant) -> Option<StateReason> {
        self.pending?;
        if self.last_sent.is_none_or(|t| now.duration_since(t) >= STATE_MIN_GAP) {
            self.last_sent = Some(now);
            return self.pending.take();
        }
        None
    }

    /// A broadcast that did not go through `offer` (heartbeat).
    fn mark_sent(&mut self, now: Instant) {
        self.last_sent = Some(now);
    }

    fn clear(&mut self) {
        self.pending = None;
    }
}

struct Host {
    clock: Clock,
    self_peer: String,
    room_name: String,
    sink: Sink,
    tx_self: mpsc::Sender<HostCmd>,
    policy: GuestControl,
    peers: HashMap<String, Peer>,
    /// Approval order (members) and arrival order (pending).
    members: Vec<String>,
    pending: Vec<String>,
    blocked: HashMap<String, RejectReason>,
    bad_secret: HashMap<String, Vec<Instant>>,
    item_seq: u32,
    seq: u64,
    last_load: Option<(u32, WireContent, i64)>,
    last_state: Option<StateCore>,
    last_state_sent: Instant,
    coalesce: Coalesce,
    /// When the frontend last published a state (not a heartbeat).
    last_publish_at: Instant,
}

/// Spawn the host: the accept loop and the actor. Returns the command queue
/// and the actor's join handle.
pub fn spawn(
    ep: Endpoint,
    secret: Secret,
    room_name: String,
    sink: Sink,
    clock: Clock,
) -> (mpsc::Sender<HostCmd>, tokio::task::JoinHandle<()>) {
    let (tx, rx) = mpsc::channel::<HostCmd>(256);
    let host = Host {
        clock,
        self_peer: ep.id().to_string(),
        room_name,
        sink,
        tx_self: tx.clone(),
        policy: GuestControl::default(),
        peers: HashMap::new(),
        members: Vec::new(),
        pending: Vec::new(),
        blocked: HashMap::new(),
        bad_secret: HashMap::new(),
        item_seq: 0,
        seq: 0,
        last_load: None,
        last_state: None,
        last_state_sent: Instant::now(),
        coalesce: Coalesce::default(),
        last_publish_at: Instant::now(),
    };
    let accept = tokio::spawn(accept_loop(ep.clone(), Arc::new(secret), tx.clone()));
    let task = tokio::spawn(async move {
        host.run(rx).await;
        accept.abort();
        close_bounded(&ep, Duration::from_millis(500)).await;
    });
    (tx, task)
}

async fn accept_loop(ep: Endpoint, secret: Arc<Secret>, tx: mpsc::Sender<HostCmd>) {
    let host_id = ep.id();
    while let Some(incoming) = ep.accept().await {
        let (secret, tx) = (secret.clone(), tx.clone());
        tokio::spawn(async move {
            match tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake(incoming, host_id, &secret)).await {
                Ok(Ok(cmd)) => {
                    if tx.send(cmd).await.is_err() {
                        log::debug!("[room] host gone during a handshake");
                    }
                }
                Ok(Err(e)) => log::info!("[room] incoming connection dropped: {e}"),
                Err(_) => log::info!("[room] incoming connection timed out before Hello"),
            }
        });
    }
}

async fn handshake(incoming: Incoming, host_id: EndpointId, secret: &Secret) -> Result<HostCmd, String> {
    let conn = incoming.await.map_err(|e| format!("connect: {e}"))?;
    let (send, mut recv) = conn.accept_bi().await.map_err(|e| format!("accept_bi: {e}"))?;
    let hello = read_msg(&mut recv).await;
    let (display_name, os, proof) = match hello {
        Ok(Wire::Hello { display_name, diag, proof, .. }) => (display_name, diag.os, proof),
        Ok(other) => {
            conn.close(CLOSE_REJECTED.into(), b"protocol");
            return Err(format!("expected Hello, got {}", other.kind()));
        }
        Err(e) => {
            conn.close(CLOSE_REJECTED.into(), b"protocol");
            return Err(format!("bad Hello: {e}"));
        }
    };
    let id = conn.remote_id();
    let proof_ok = verify_proof(secret, &host_id, &id, &proof);
    Ok(HostCmd::Incoming { id, conn, send, recv, display_name, os, proof_ok })
}

/// Send a final message, let it flush, then close. Runs detached so the actor
/// never waits on a slow peer.
fn close_after(conn: Connection, tx: mpsc::Sender<Wire>, last: Option<Wire>, code: u32) {
    if let Some(m) = last {
        link::send(&tx, m);
    }
    drop(tx);
    tokio::spawn(async move {
        let _ = tokio::time::timeout(FLUSH_WAIT, conn.closed()).await;
        conn.close(code.into(), b"");
    });
}

impl Host {
    async fn run(mut self, mut rx: mpsc::Receiver<HostCmd>) {
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut flush = tokio::time::interval(STATE_MIN_GAP);
        flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                cmd = rx.recv() => {
                    let Some(cmd) = cmd else { break };
                    if let Some(reply) = self.handle(cmd) {
                        self.shutdown(reply.0).await;
                        let _ = reply.1.send(());
                        return;
                    }
                }
                _ = tick.tick() => self.on_tick(),
                _ = flush.tick() => self.flush_state(),
            }
        }
        // Every handle dropped without a Leave: end the room anyway.
        self.shutdown(ByeReason::RoomEnded).await;
    }

    /// Returns `Some` for `Leave`, which the run loop handles (it awaits).
    fn handle(&mut self, cmd: HostCmd) -> Option<(ByeReason, oneshot::Sender<()>)> {
        match cmd {
            HostCmd::Incoming { id, conn, send, recv, display_name, os, proof_ok } => {
                self.on_incoming(id, conn, send, recv, display_name, os, proof_ok)
            }
            HostCmd::Link { peer, ev } => self.on_link(peer, ev),
            HostCmd::Decide { peer, accept, reply } => {
                let _ = reply.send(self.decide(&peer, accept));
            }
            HostCmd::Kick { peer, reply } => {
                let _ = reply.send(self.kick(&peer));
            }
            HostCmd::SetPolicy { policy, reply } => {
                self.policy = policy;
                self.broadcast(Wire::Policy { guest_control: policy });
                (self.sink)(RoomEvent::Policy { guest_control: policy });
                let _ = reply.send(Ok(()));
            }
            HostCmd::Publish { state, reply } => {
                let _ = reply.send(self.publish(state));
            }
            HostCmd::LoadItem { content, start_ms, autoplay_at_local_us, reply } => {
                let _ = reply.send(self.load_item(content, start_ms, autoplay_at_local_us));
            }
            HostCmd::SchedulePlay { item_seq, pos_ms, at_local_us, reply } => {
                let _ = reply.send(self.schedule_play(item_seq, pos_ms, at_local_us));
            }
            HostCmd::Leave { reason, reply } => return Some((reason, reply)),
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn on_incoming(
        &mut self,
        id: EndpointId,
        conn: Connection,
        send: SendStream,
        recv: RecvStream,
        display_name: String,
        os: String,
        proof_ok: bool,
    ) {
        let peer = id.to_string();
        let short = id.fmt_short();
        let (tx, rx) = mpsc::channel::<Wire>(link::OUT_QUEUE);
        tokio::spawn(link::run_writer(send, rx, KEEPALIVE, self.clock));

        if let Some(reason) = self.blocked.get(&peer) {
            log::info!("[room] refused blocked peer {short}");
            return close_after(conn, tx, Some(Wire::Rejected { reason: *reason }), CLOSE_REJECTED);
        }
        if !proof_ok {
            // No prompt to the human for a wrong secret (§3.5).
            let now = Instant::now();
            let fails = self.bad_secret.entry(peer.clone()).or_default();
            fails.retain(|t| now.duration_since(*t) < BAD_SECRET_WINDOW);
            fails.push(now);
            if fails.len() > BAD_SECRET_MAX {
                self.blocked.insert(peer.clone(), RejectReason::BadSecret);
            }
            log::info!("[room] rejected {short}: bad secret");
            return close_after(conn, tx, Some(Wire::Rejected { reason: RejectReason::BadSecret }), CLOSE_REJECTED);
        }
        if self.members.len() >= MAX_GUESTS || self.pending.len() >= MAX_PENDING {
            log::info!("[room] rejected {short}: room full");
            return close_after(conn, tx, Some(Wire::Rejected { reason: RejectReason::Full }), CLOSE_REJECTED);
        }
        // Same endpoint again (it reconnected): the old link is stale.
        if self.peers.contains_key(&peer) {
            self.remove_peer(&peer, "replaced", None);
        }

        log::info!("[room] join request from {short}");
        link::send(&tx, Wire::Pending { position_in_queue: self.pending.len() as u32 + 1 });
        self.spawn_reader(peer.clone(), recv, &tx);
        self.peers.insert(
            peer.clone(),
            Peer {
                display_name: display_name.clone(),
                tx,
                conn,
                approved: false,
                since: Instant::now(),
                state: None,
                drift_ms: None,
                path: None,
                path_emitted_at: None,
            },
        );
        self.pending.push(peer.clone());
        (self.sink)(RoomEvent::JoinRequested { peer, display_name, os });
    }

    fn spawn_reader(&self, peer: String, recv: RecvStream, tx: &mpsc::Sender<Wire>) {
        let to_actor = self.tx_self.clone();
        tokio::spawn(link::run_reader(recv, tx.downgrade(), self.clock, move |ev| {
            // `try_send`: the reader must never block on the actor. A full
            // queue would only drop a message from a flooding peer.
            let _ = to_actor.try_send(HostCmd::Link { peer: peer.clone(), ev });
        }));
    }

    fn on_link(&mut self, peer: String, ev: LinkEvent) {
        let Some(p) = self.peers.get_mut(&peer) else { return };
        match ev {
            LinkEvent::Gone(reason) => {
                if reason == GoneReason::Timeout {
                    log::info!("[room] peer silent for {:?}, dropping it", link::SILENCE);
                }
                self.remove_peer(&peer, reason.as_str(), None);
            }
            LinkEvent::Msg(msg, rx_us) => match msg {
                Wire::Bye { .. } => self.remove_peer(&peer, "left", None),
                Wire::Report { item_seq, pos_ms, at_guest_us, state, buffered_ahead_ms, drift_ms, offset_us } => {
                    if !p.approved {
                        return;
                    }
                    p.state = Some(state);
                    p.drift_ms = Some(drift_ms);
                    let at_local_us = match offset_us {
                        Some(off) => clock::local_to_remote(at_guest_us, off),
                        // No clock estimate on the guest yet: receipt time is
                        // the best we have (off by one-way latency).
                        None => rx_us,
                    };
                    (self.sink)(RoomEvent::PeerReport {
                        peer,
                        item_seq,
                        pos_ms,
                        at_local_us,
                        state,
                        buffered_ahead_ms,
                        drift_ms,
                    });
                }
                Wire::Request { kind, pos_ms } => {
                    if !p.approved {
                        return;
                    }
                    if self.policy.allows(kind) {
                        (self.sink)(RoomEvent::GuestRequest { peer, kind, pos_ms });
                    } else {
                        log::debug!("[room] guest request {kind:?} not allowed by policy {:?}", self.policy);
                    }
                }
                // Keepalive answers.
                Wire::Pong { .. } => {}
                other => log::debug!("[room] host ignoring unexpected {}", other.kind()),
            },
        }
    }

    fn decide(&mut self, peer: &str, accept: bool) -> Result<(), String> {
        if !self.pending.iter().any(|p| p == peer) {
            return Err("unknown_peer: no pending join request from that peer".into());
        }
        if !accept {
            self.pending.retain(|p| p != peer);
            if let Some(p) = self.peers.remove(peer) {
                close_after(p.conn, p.tx, Some(Wire::Rejected { reason: RejectReason::Denied }), CLOSE_REJECTED);
            }
            return Ok(());
        }
        if self.members.len() >= MAX_GUESTS {
            self.pending.retain(|p| p != peer);
            if let Some(p) = self.peers.remove(peer) {
                close_after(p.conn, p.tx, Some(Wire::Rejected { reason: RejectReason::Full }), CLOSE_REJECTED);
            }
            return Err("full: the room already has 4 guests".into());
        }
        self.pending.retain(|p| p != peer);
        self.members.push(peer.to_string());
        let welcome = Wire::Welcome {
            proto_minor: PROTO_MINOR,
            room_name: self.room_name.clone(),
            members: self.wire_members(),
            policy: WirePolicy { guest_control: self.policy },
        };
        let now = self.clock.now_us();
        let mut replay = Vec::new();
        if let Some((item_seq, content, start_ms)) = &self.last_load {
            replay.push(Wire::LoadItem {
                item_seq: *item_seq,
                content: content.clone(),
                start_ms: *start_ms,
                // A replayed autoplay instant is in the past: State says whether to play.
                autoplay_at: None,
            });
        }
        if let Some(st) = self.last_state {
            self.seq += 1;
            replay.push(self.state_wire(&st, now, StateReason::Tick));
        }
        let Some(p) = self.peers.get_mut(peer) else {
            return Err("unknown_peer: the peer disconnected".into());
        };
        p.approved = true;
        link::send(&p.tx, welcome);
        self.broadcast_members();
        if let Some(p) = self.peers.get(peer) {
            for m in replay {
                link::send(&p.tx, m);
            }
        }
        Ok(())
    }

    fn kick(&mut self, peer: &str) -> Result<(), String> {
        if !self.peers.contains_key(peer) {
            return Err("unknown_peer: no such member".into());
        }
        self.blocked.insert(peer.to_string(), RejectReason::Kicked);
        self.remove_peer(peer, "kicked", Some(Wire::Rejected { reason: RejectReason::Kicked }));
        Ok(())
    }

    fn remove_peer(&mut self, peer: &str, reason: &str, last: Option<Wire>) {
        let Some(p) = self.peers.remove(peer) else { return };
        let was_member = p.approved;
        self.members.retain(|x| x != peer);
        self.pending.retain(|x| x != peer);
        let code = if last.is_some() { CLOSE_REJECTED } else { CLOSE_NORMAL };
        close_after(p.conn, p.tx, last, code);
        if was_member {
            (self.sink)(RoomEvent::PeerLeft { peer: peer.to_string(), reason: reason.to_string() });
            self.broadcast_members();
        } else {
            (self.sink)(RoomEvent::JoinCancelled { peer: peer.to_string() });
        }
    }

    fn publish(&mut self, s: HostStateIn) -> Result<(), String> {
        protocol::validate_rate(s.rate).map_err(|e| format!("bad_input: {e}"))?;
        // A state computed for the previous item (the frontend lags the load).
        if s.item_seq != self.item_seq || self.item_seq == 0 {
            return Err("stale_item: that item is no longer the current one".into());
        }
        if !s.anchor_pos_ms.is_finite() || !s.anchor_local_us.is_finite() {
            return Err("bad_input: non-finite time".into());
        }
        let st = StateCore {
            item_seq: s.item_seq,
            anchor_pos_ms: s.anchor_pos_ms.max(0.0),
            anchor_us: s.anchor_local_us.max(0.0).round() as u64,
            rate: s.rate,
            paused: s.paused,
            host_buffering: s.host_buffering,
        };
        self.last_state = Some(st);
        self.last_publish_at = Instant::now();
        if let Some(reason) = self.coalesce.offer(Instant::now(), s.reason) {
            self.send_state(reason);
        }
        Ok(())
    }

    /// Broadcast the latest published state (the newest wins when coalescing).
    fn send_state(&mut self, reason: StateReason) {
        let Some(st) = self.last_state else { return };
        self.seq += 1;
        let msg = self.state_wire(&st, st.anchor_us, reason);
        self.broadcast(msg);
        self.last_state_sent = Instant::now();
    }

    fn flush_state(&mut self) {
        if let Some(reason) = self.coalesce.flush(Instant::now()) {
            self.send_state(reason);
        }
    }

    fn state_wire(&self, st: &StateCore, now: u64, reason: StateReason) -> Wire {
        let (pos, anchor) = st.at(now);
        Wire::State {
            item_seq: st.item_seq,
            seq: self.seq,
            anchor_pos_ms: pos.max(0),
            anchor_host_us: anchor,
            rate: st.rate,
            paused: st.paused,
            host_buffering: st.host_buffering,
            reason,
        }
    }

    fn load_item(&mut self, content: ContentDescriptor, start_ms: f64, autoplay: Option<f64>) -> Result<u32, String> {
        let ContentDescriptor::Mega { name, size, mtime_utc, ext } = content;
        let name = protocol::normalize_file_name(&name).map_err(|e| format!("bad_input: {e}"))?;
        let ext = ext.trim_start_matches('.').to_string();
        let content = WireContent::Mega { name, size, mtime_utc, ext };
        protocol::validate_content(&content).map_err(|e| format!("bad_input: {e}"))?;
        if !start_ms.is_finite() || autoplay.is_some_and(|a| !a.is_finite()) {
            return Err("bad_input: non-finite time".into());
        }
        let start_ms = start_ms.max(0.0).round() as i64;
        self.item_seq += 1;
        let item_seq = self.item_seq;
        self.last_load = Some((item_seq, content.clone(), start_ms));
        // The previous item's state must not be replayed or heartbeated.
        self.last_state = None;
        self.coalesce.clear();
        self.broadcast(Wire::LoadItem {
            item_seq,
            content,
            start_ms,
            autoplay_at: autoplay.map(|a| a.max(0.0).round() as u64),
        });
        Ok(item_seq)
    }

    fn schedule_play(&mut self, item_seq: u32, pos_ms: f64, at_local_us: f64) -> Result<(), String> {
        if item_seq != self.item_seq || self.item_seq == 0 {
            return Err("stale_item: that item is no longer the current one".into());
        }
        if !pos_ms.is_finite() || !at_local_us.is_finite() {
            return Err("bad_input: non-finite time".into());
        }
        self.seq += 1;
        self.broadcast(Wire::PlayAt {
            item_seq,
            seq: self.seq,
            pos_ms: pos_ms.max(0.0).round() as i64,
            at_host_us: at_local_us.max(0.0).round() as u64,
        });
        Ok(())
    }

    fn on_tick(&mut self) {
        let now = Instant::now();

        // Pending joins nobody decided on.
        let expired: Vec<String> = self
            .pending
            .iter()
            .filter(|p| self.peers.get(*p).is_some_and(|x| now.duration_since(x.since) >= PENDING_TIMEOUT))
            .cloned()
            .collect();
        for p in expired {
            log::info!("[room] join request timed out after {PENDING_TIMEOUT:?}");
            self.remove_peer(&p, "timeout", Some(Wire::Rejected { reason: RejectReason::Denied }));
        }

        // State heartbeat, re-anchored.
        if let Some(mut st) = self.last_state {
            // The frontend went quiet (frozen, or playing something we do not
            // share): freeze the room's clock instead of re-anchoring a ghost.
            if now.duration_since(self.last_publish_at) >= FRONTEND_STALE && !(st.paused && st.host_buffering) {
                let (pos, _) = st.at(self.clock.now_us());
                st.anchor_pos_ms = pos as f64;
                st.anchor_us = self.clock.now_us();
                st.paused = true;
                st.host_buffering = true;
                self.last_state = Some(st);
                self.last_state_sent = now.checked_sub(HEARTBEAT_PAUSED).unwrap_or(now);
            }
            let every = if st.paused { HEARTBEAT_PAUSED } else { HEARTBEAT_PLAYING };
            if now.duration_since(self.last_state_sent) >= every {
                self.seq += 1;
                let msg = self.state_wire(&st, self.clock.now_us(), StateReason::Tick);
                self.broadcast(msg);
                self.last_state_sent = now;
                self.coalesce.mark_sent(now);
            }
        }

        // Path info per member: on change, and every few seconds.
        let mut events = Vec::new();
        for id in &self.members {
            let Some(p) = self.peers.get_mut(id) else { continue };
            let Some(info) = selected_path(&p.conn) else { continue };
            let changed = p.path.is_none_or(|old| old.direct != info.direct);
            let due = p.path_emitted_at.is_none_or(|t| now.duration_since(t) >= CONN_INFO_EVERY);
            p.path = Some(info);
            if changed || due {
                p.path_emitted_at = Some(now);
                events.push(RoomEvent::ConnInfo { peer: Some(id.clone()), direct: info.direct, rtt_ms: info.rtt_ms });
            }
        }
        for e in events {
            (self.sink)(e);
        }
    }

    fn wire_members(&self) -> Vec<WireMember> {
        let mut out = vec![WireMember {
            peer: self.self_peer.clone(),
            display_name: self.room_name.clone(),
            role: MemberRole::Host,
        }];
        for id in &self.members {
            if let Some(p) = self.peers.get(id) {
                out.push(WireMember { peer: id.clone(), display_name: p.display_name.clone(), role: MemberRole::Guest });
            }
        }
        out
    }

    /// Members with the host-side extras (last report, path) for our own UI.
    fn ui_members(&self) -> Vec<RoomMember> {
        let mut out = vec![RoomMember::plain(self.self_peer.clone(), self.room_name.clone(), MemberRole::Host)];
        for id in &self.members {
            if let Some(p) = self.peers.get(id) {
                let mut m = RoomMember::plain(id.clone(), p.display_name.clone(), MemberRole::Guest);
                m.state = p.state;
                m.drift_ms = p.drift_ms;
                m.direct = p.path.map(|x| x.direct);
                m.rtt_ms = p.path.map(|x| x.rtt_ms);
                out.push(m);
            }
        }
        out
    }

    fn broadcast_members(&self) {
        self.broadcast(Wire::Members { members: self.wire_members() });
        (self.sink)(RoomEvent::Members { members: self.ui_members() });
    }

    /// To approved members only.
    fn broadcast(&self, msg: Wire) {
        for id in &self.members {
            if let Some(p) = self.peers.get(id) {
                link::send(&p.tx, msg.clone());
            }
        }
    }

    /// `Bye` to everyone (pending too), give it a moment to flush, close.
    async fn shutdown(&mut self, reason: ByeReason) {
        let peers: Vec<Peer> = self.peers.drain().map(|(_, p)| p).collect();
        self.members.clear();
        self.pending.clear();
        let mut conns = Vec::with_capacity(peers.len());
        for p in peers {
            link::send(&p.tx, Wire::Bye { reason });
            conns.push(p.conn);
            // Dropping `p.tx` lets the writer finish the stream after the Bye.
        }
        // The guest closes the connection when it reads Bye; wait for that, bounded.
        let _ = tokio::time::timeout(FLUSH_WAIT, async {
            for c in &conns {
                c.closed().await;
            }
        })
        .await;
        for c in conns {
            c.close(CLOSE_NORMAL.into(), b"room ended");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesce_leading_then_trailing_latest_wins() {
        let t0 = Instant::now();
        let mut c = Coalesce::default();
        assert_eq!(c.offer(t0, StateReason::Seek), Some(StateReason::Seek));
        // A burst inside the gap is held, the last reason wins.
        assert_eq!(c.offer(t0 + Duration::from_millis(10), StateReason::Seek), None);
        assert_eq!(c.offer(t0 + Duration::from_millis(20), StateReason::Pause), None);
        assert_eq!(c.flush(t0 + Duration::from_millis(50)), None);
        assert_eq!(c.flush(t0 + Duration::from_millis(100)), Some(StateReason::Pause));
        assert_eq!(c.flush(t0 + Duration::from_millis(300)), None);
    }

    #[test]
    fn coalesce_tick_does_not_downgrade_held_reason() {
        let t0 = Instant::now();
        let mut c = Coalesce::default();
        c.offer(t0, StateReason::Tick);
        assert_eq!(c.offer(t0 + Duration::from_millis(5), StateReason::Seek), None);
        assert_eq!(c.offer(t0 + Duration::from_millis(6), StateReason::Tick), None);
        assert_eq!(c.flush(t0 + Duration::from_millis(120)), Some(StateReason::Seek));
    }

    #[test]
    fn coalesce_wire_rate_bounded() {
        let t0 = Instant::now();
        let mut c = Coalesce::default();
        let mut sent = 0;
        // 3 publishes every 10 ms for 1 s, flushing every 10 ms.
        for i in 0..100u64 {
            let now = t0 + Duration::from_millis(i * 10);
            for _ in 0..3 {
                if c.offer(now, StateReason::Seek).is_some() {
                    sent += 1;
                }
            }
            if c.flush(now).is_some() {
                sent += 1;
            }
        }
        assert!(sent <= 11, "sent {sent}");
        assert!(sent >= 9, "sent {sent}");
    }

    #[test]
    fn coalesce_clear_drops_held_state() {
        let t0 = Instant::now();
        let mut c = Coalesce::default();
        c.offer(t0, StateReason::Seek);
        c.offer(t0 + Duration::from_millis(1), StateReason::Seek);
        c.clear();
        assert_eq!(c.flush(t0 + Duration::from_millis(500)), None);
    }
}
