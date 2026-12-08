//! Guest side: connect from an invite, Hello, then follow the host (§3.3).
//!
//! Every host time is converted to this machine's room clock with the
//! min-RTT offset estimator before it reaches the frontend. Host messages
//! that need a conversion and arrive before the first clock sample are held
//! (in order) and released with the first estimate.

use std::collections::VecDeque;
use std::time::Duration;

use iroh::endpoint::Connection;
use iroh::Endpoint;
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::clock::{self, Clock, OffsetEstimator, PingPong};
use super::endpoint::{bind, close_bounded, selected_path, NetMode, PathInfo};
use super::events::{EndedReason, GuestReportIn, GuestRequestIn, RoomEvent, RoomMember};
use super::invite::{proof, Invite};
use super::link::{self, GoneReason, LinkEvent};
use super::protocol::{
    validate_display_name, write_msg, ByeReason, Diag, RejectReason, Wire, WireMember, ALPN_ROOM,
    PROTO_MINOR,
};
use super::Sink;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const BURST_PINGS: u32 = 8;
const BURST_EVERY: Duration = Duration::from_millis(500);
const PING_EVERY: Duration = Duration::from_secs(10);
const REPORT_HEARTBEAT: Duration = Duration::from_secs(1);
const KEEPALIVE: Duration = Duration::from_secs(2);
const CONN_INFO_POLL: Duration = Duration::from_secs(1);
const CONN_INFO_EVERY: Duration = Duration::from_secs(5);
const FLUSH_WAIT: Duration = Duration::from_millis(300);
const MAX_DEFERRED: usize = 32;

pub enum GuestCmd {
    Link(LinkEvent),
    Report {
        report: GuestReportIn,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Request {
        req: GuestRequestIn,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Leave {
        reason: ByeReason,
        reply: oneshot::Sender<()>,
    },
}

pub struct Joined {
    pub tx: mpsc::Sender<GuestCmd>,
    pub task: tokio::task::JoinHandle<()>,
    pub self_peer: String,
}

/// Connect, send `Hello`, start the actor. Resolves once `Hello` is sent; the
/// approval arrives later as a `pending`/`welcome`/`ended` event.
pub async fn join(
    invite: Invite,
    display_name: String,
    mode: NetMode,
    sink: Sink,
    clock: Clock,
) -> Result<Joined, String> {
    validate_display_name(&display_name).map_err(|e| format!("bad_input: {e}"))?;
    let ep = bind(mode, false).await?;
    let host_id = invite.addr.id;
    let conn = match tokio::time::timeout(CONNECT_TIMEOUT, ep.connect(invite.addr.clone(), ALPN_ROOM)).await {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => {
            close_bounded(&ep, Duration::from_millis(300)).await;
            return Err(format!("connect: could not reach the host ({e})"));
        }
        Err(_) => {
            close_bounded(&ep, Duration::from_millis(300)).await;
            return Err(format!("connect: the host did not answer within {}s", CONNECT_TIMEOUT.as_secs()));
        }
    };
    let (mut send, recv) = match conn.open_bi().await {
        Ok(s) => s,
        Err(e) => {
            close_bounded(&ep, Duration::from_millis(300)).await;
            return Err(format!("connect: {e}"));
        }
    };
    let self_id = ep.id();
    let hello = Wire::Hello {
        proto_minor: PROTO_MINOR,
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        display_name,
        proof: proof(&invite.secret, &host_id, &self_id),
        caps: vec!["mega".into()],
        diag: Diag { os: std::env::consts::OS.to_string(), mpv_version: None },
    };
    if let Err(e) = write_msg(&mut send, &hello).await {
        close_bounded(&ep, Duration::from_millis(300)).await;
        return Err(format!("connect: could not send Hello ({e})"));
    }

    let (wtx, wrx) = mpsc::channel::<Wire>(link::OUT_QUEUE);
    tokio::spawn(link::run_writer(send, wrx, KEEPALIVE, clock));
    let (tx, rx) = mpsc::channel::<GuestCmd>(256);
    let to_actor = tx.clone();
    tokio::spawn(link::run_reader(recv, wtx.downgrade(), clock, move |ev| {
        let _ = to_actor.try_send(GuestCmd::Link(ev));
    }));

    let self_peer = self_id.to_string();
    let now = Instant::now();
    let guest = Guest {
        clock,
        sink,
        self_peer: self_peer.clone(),
        ep,
        conn,
        tx: Some(wtx),
        est: OffsetEstimator::default(),
        deferred: VecDeque::new(),
        last_report: None,
        last_report_sent: now,
        next_ping: now,
        burst_left: BURST_PINGS,
        ping_id: 0,
        path: None,
        path_checked_at: now,
        path_emitted_at: None,
    };
    let task = tokio::spawn(guest.run(rx));
    Ok(Joined { tx, task, self_peer })
}

struct Guest {
    clock: Clock,
    sink: Sink,
    self_peer: String,
    ep: Endpoint,
    conn: Connection,
    tx: Option<mpsc::Sender<Wire>>,
    est: OffsetEstimator,
    deferred: VecDeque<Wire>,
    last_report: Option<Wire>,
    last_report_sent: Instant,
    next_ping: Instant,
    burst_left: u32,
    ping_id: u32,
    path: Option<PathInfo>,
    path_checked_at: Instant,
    path_emitted_at: Option<Instant>,
}

enum Flow {
    Continue,
    End(EndedReason),
}

impl Guest {
    async fn run(mut self, mut rx: mpsc::Receiver<GuestCmd>) {
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let ended = loop {
            let flow = tokio::select! {
                cmd = rx.recv() => match cmd {
                    None => self.leave(ByeReason::Leave).await,
                    Some(GuestCmd::Leave { reason, reply }) => {
                        let f = self.leave(reason).await;
                        self.finish(f).await;
                        let _ = reply.send(());
                        return;
                    }
                    Some(cmd) => self.handle(cmd),
                },
                _ = tick.tick() => { self.on_tick(); Flow::Continue }
            };
            if let Flow::End(r) = flow {
                break r;
            }
        };
        self.finish(Flow::End(ended)).await;
    }

    async fn finish(&mut self, flow: Flow) {
        self.tx = None;
        self.conn.close(0u32.into(), b"");
        close_bounded(&self.ep, Duration::from_millis(500)).await;
        if let Flow::End(reason) = flow {
            (self.sink)(RoomEvent::Ended { reason });
        }
    }

    async fn leave(&mut self, reason: ByeReason) -> Flow {
        if let Some(tx) = self.tx.take() {
            link::send(&tx, Wire::Bye { reason });
            // Dropping the sender lets the writer flush the Bye and finish.
        }
        let _ = tokio::time::timeout(FLUSH_WAIT, self.conn.closed()).await;
        Flow::End(EndedReason::Left)
    }

    fn out(&self, msg: Wire) {
        if let Some(tx) = &self.tx {
            link::send(tx, msg);
        }
    }

    fn handle(&mut self, cmd: GuestCmd) -> Flow {
        match cmd {
            GuestCmd::Link(LinkEvent::Gone(reason)) => {
                log::info!("[room] lost the host ({})", reason.as_str());
                Flow::End(match reason {
                    GoneReason::Protocol => {
                        (self.sink)(RoomEvent::Error {
                            code: "protocol".into(),
                            detail: "the host sent something this version does not understand".into(),
                        });
                        EndedReason::Error
                    }
                    GoneReason::Flood => {
                        (self.sink)(RoomEvent::Error {
                            code: "flood".into(),
                            detail: "the host sent far too many messages and the link was dropped".into(),
                        });
                        EndedReason::Error
                    }
                    GoneReason::Timeout | GoneReason::Closed => EndedReason::HostLost,
                })
            }
            GuestCmd::Link(LinkEvent::Msg(msg, rx_us)) => self.on_msg(msg, rx_us),
            GuestCmd::Report { report, reply } => {
                let _ = reply.send(self.report(report));
                Flow::Continue
            }
            GuestCmd::Request { req, reply } => {
                let r = match req.pos_ms {
                    Some(p) if !p.is_finite() => Err("bad_input: non-finite position".to_string()),
                    _ => {
                        self.out(Wire::Request { kind: req.kind, pos_ms: req.pos_ms.map(|p| p.max(0.0).round() as i64) });
                        Ok(())
                    }
                };
                let _ = reply.send(r);
                Flow::Continue
            }
            // Handled in `run`.
            GuestCmd::Leave { .. } => Flow::Continue,
        }
    }

    fn report(&mut self, r: GuestReportIn) -> Result<(), String> {
        if ![r.pos_ms, r.at_local_us, r.buffered_ahead_ms, r.drift_ms].iter().all(|v| v.is_finite()) {
            return Err("bad_input: non-finite value in report".into());
        }
        let msg = Wire::Report {
            item_seq: r.item_seq,
            pos_ms: r.pos_ms.max(0.0).round() as i64,
            at_guest_us: r.at_local_us.max(0.0).round() as u64,
            state: r.state,
            buffered_ahead_ms: r.buffered_ahead_ms.max(0.0).round() as i64,
            drift_ms: r.drift_ms.clamp(-1e8, 1e8),
            offset_us: self.est.offset_us(),
        };
        msg.validate().map_err(|e| format!("bad_input: {e}"))?;
        self.out(msg.clone());
        self.last_report = Some(msg);
        self.last_report_sent = Instant::now();
        Ok(())
    }

    fn on_msg(&mut self, msg: Wire, rx_us: u64) -> Flow {
        match msg {
            Wire::Pending { .. } => (self.sink)(RoomEvent::Pending),
            Wire::Welcome { room_name, members, policy, .. } => (self.sink)(RoomEvent::Welcome {
                room_name,
                self_peer: self.self_peer.clone(),
                members: ui_members(members),
                guest_control: policy.guest_control,
            }),
            Wire::Members { members } => (self.sink)(RoomEvent::Members { members: ui_members(members) }),
            Wire::Policy { guest_control } => (self.sink)(RoomEvent::Policy { guest_control }),
            Wire::Rejected { reason } => {
                return Flow::End(match reason {
                    RejectReason::Denied => EndedReason::Rejected,
                    RejectReason::BadSecret => EndedReason::BadSecret,
                    RejectReason::Full => EndedReason::Full,
                    RejectReason::Version => EndedReason::Version,
                    RejectReason::Kicked => EndedReason::Kicked,
                })
            }
            Wire::Bye { reason } => {
                return Flow::End(match reason {
                    ByeReason::Kicked => EndedReason::Kicked,
                    ByeReason::Leave | ByeReason::RoomEnded | ByeReason::Shutdown => EndedReason::HostLeft,
                })
            }
            Wire::Pong { t0, t1, t2, .. } => self.on_pong(PingPong { t0, t1, t2, t3: rx_us }),
            m @ (Wire::State { .. } | Wire::LoadItem { .. } | Wire::PlayAt { .. }) => {
                match self.est.offset_us() {
                    Some(off) => self.emit_host(m, off),
                    None => {
                        if self.deferred.len() >= MAX_DEFERRED {
                            self.deferred.pop_front();
                        }
                        self.deferred.push_back(m);
                    }
                }
            }
            other => log::debug!("[room] guest ignoring unexpected {}", other.kind()),
        }
        Flow::Continue
    }

    fn on_pong(&mut self, pp: PingPong) {
        let had = self.est.offset_us().is_some();
        let upd = self.est.add(pp.sample());
        if upd.reset {
            log::info!("[room] clock jump detected; re-running the ping burst");
            self.burst_left = BURST_PINGS;
            self.next_ping = Instant::now();
        }
        if !upd.accepted {
            return;
        }
        if let (Some(off), Some(rtt)) = (self.est.offset_us(), self.est.rtt_min_us()) {
            (self.sink)(RoomEvent::Clock { offset_us: off, rtt_us: rtt });
            if !had {
                while let Some(m) = self.deferred.pop_front() {
                    self.emit_host(m, off);
                }
            }
        }
    }

    /// Convert host-clock times and hand the message to the frontend.
    fn emit_host(&self, m: Wire, off: i64) {
        let ev = match m {
            Wire::State { item_seq, seq, anchor_pos_ms, anchor_host_us, rate, paused, host_buffering, reason } => {
                RoomEvent::HostState {
                    item_seq,
                    seq,
                    anchor_pos_ms,
                    anchor_local_us: clock::remote_to_local(anchor_host_us, off),
                    rate,
                    paused,
                    host_buffering,
                    reason,
                }
            }
            Wire::LoadItem { item_seq, content, start_ms, autoplay_at } => RoomEvent::LoadItem {
                item_seq,
                content: content.into(),
                start_ms,
                autoplay_at_local_us: autoplay_at.map(|a| clock::remote_to_local(a, off)),
            },
            Wire::PlayAt { item_seq, seq, pos_ms, at_host_us } => RoomEvent::PlayAt {
                item_seq,
                seq,
                pos_ms,
                at_local_us: clock::remote_to_local(at_host_us, off),
            },
            _ => return,
        };
        (self.sink)(ev);
    }

    fn on_tick(&mut self) {
        let now = Instant::now();
        if now >= self.next_ping {
            self.ping_id = self.ping_id.wrapping_add(1) & 0x7fff_ffff;
            self.out(Wire::Ping { id: self.ping_id, t0: self.clock.now_us() });
            if self.burst_left > 0 {
                self.burst_left -= 1;
            }
            self.next_ping = now + if self.burst_left > 0 { BURST_EVERY } else { PING_EVERY };
        }
        if now.duration_since(self.last_report_sent) >= REPORT_HEARTBEAT {
            if let Some(Wire::Report { item_seq, pos_ms, at_guest_us, state, buffered_ahead_ms, drift_ms, .. }) =
                self.last_report.clone()
            {
                self.out(Wire::Report {
                    item_seq,
                    pos_ms,
                    at_guest_us,
                    state,
                    buffered_ahead_ms,
                    drift_ms,
                    offset_us: self.est.offset_us(),
                });
                self.last_report_sent = now;
            }
        }
        if now.duration_since(self.path_checked_at) >= CONN_INFO_POLL {
            self.path_checked_at = now;
            if let Some(info) = selected_path(&self.conn) {
                let changed = self.path.is_none_or(|old| old.direct != info.direct);
                let due = self.path_emitted_at.is_none_or(|t| now.duration_since(t) >= CONN_INFO_EVERY);
                self.path = Some(info);
                if changed || due {
                    self.path_emitted_at = Some(now);
                    (self.sink)(RoomEvent::ConnInfo { peer: None, direct: info.direct, rtt_ms: info.rtt_ms });
                }
            }
        }
    }
}

fn ui_members(m: Vec<WireMember>) -> Vec<RoomMember> {
    m.into_iter()
        .map(|w| RoomMember::plain(w.peer, w.display_name, w.role))
        .collect()
}
