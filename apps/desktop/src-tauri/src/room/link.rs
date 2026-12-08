//! One control stream: a reader task and a writer task, shared by host and guest.
//!
//! - The writer drains an mpsc queue into the QUIC send stream. It stamps
//!   `Pong.t2` right before the write (so the clock sample excludes our own
//!   queueing) and sends a keepalive `Ping` when nothing else went out for a
//!   while, so the other side's 10 s silence timer never fires on an idle room.
//!   When every sender is dropped it finishes the stream, which flushes what
//!   was queued (a `Bye`, a `Rejected`) before the caller closes the connection.
//! - The reader turns frames into [`LinkEvent`]s, answers `Ping` itself (t1 is
//!   stamped at receipt), and reports the link gone after 10 s of silence, on a
//!   protocol error or on a flood.

use std::time::Duration;

use iroh::endpoint::{RecvStream, SendStream};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::clock::Clock;
use super::protocol::{read_msg, write_msg, ProtocolError, Wire};

/// Silence after which the other side is considered gone (§3.3).
pub const SILENCE: Duration = Duration::from_secs(10);
/// Control messages per second from one peer above which the excess is
/// dropped (spec §6.1 says 20/s nominal; this leaves headroom for bursts).
const FLOOD_PER_SEC: u32 = 60;
/// Messages per second at which the peer is considered abusive and the link is
/// dropped (10x the soft cap: only a broken or hostile peer gets there).
const FLOOD_HARD_PER_SEC: u32 = 600;
pub const OUT_QUEUE: usize = 256;

#[derive(Debug)]
pub enum LinkEvent {
    /// A validated message (never `Ping`, which the reader answers, nor `Unknown`).
    Msg(Wire, u64),
    Gone(GoneReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GoneReason {
    Timeout,
    Closed,
    Protocol,
    Flood,
}

impl GoneReason {
    pub fn as_str(self) -> &'static str {
        match self {
            GoneReason::Timeout => "timeout",
            GoneReason::Closed => "closed",
            GoneReason::Protocol => "protocol",
            GoneReason::Flood => "flood",
        }
    }
}

/// Queue a message without ever blocking the caller. A full queue means the
/// peer stopped reading; the silence timeout will drop it.
pub fn send(tx: &mpsc::Sender<Wire>, msg: Wire) {
    if let Err(mpsc::error::TrySendError::Full(m)) = tx.try_send(msg) {
        log::debug!("[room] outgoing queue full; dropped {}", m.kind());
    }
}

pub async fn run_writer(mut send: SendStream, mut rx: mpsc::Receiver<Wire>, keepalive: Duration, clock: Clock) {
    let mut last_sent = Instant::now();
    let mut ping_id: u32 = 0x8000_0000;
    loop {
        let msg = tokio::select! {
            m = rx.recv() => match m {
                Some(m) => m,
                None => break,
            },
            _ = tokio::time::sleep_until(last_sent + keepalive) => {
                ping_id = ping_id.wrapping_add(1) | 0x8000_0000;
                Wire::Ping { id: ping_id, t0: clock.now_us() }
            }
        };
        let msg = match msg {
            Wire::Pong { id, t0, t1, .. } => Wire::Pong { id, t0, t1, t2: clock.now_us() },
            m => m,
        };
        if let Err(e) = write_msg(&mut send, &msg).await {
            log::debug!("[room] write {} failed: {e}", msg.kind());
            return;
        }
        last_sent = Instant::now();
    }
    let _ = send.finish();
}

/// `tx` is weak so the reader never keeps the writer alive: dropping the last
/// strong sender must finish the stream even while the reader still waits.
#[derive(Debug, PartialEq, Eq)]
enum Rate {
    Ok,
    /// Over the soft cap: drop this message (`first` = first drop of the window, for logging).
    Drop { first: bool },
    Disconnect,
}

/// Fixed one-second window counter.
#[derive(Debug)]
struct RateWindow {
    start: Instant,
    count: u32,
}

impl RateWindow {
    fn new(now: Instant) -> Self {
        Self { start: now, count: 0 }
    }

    fn hit(&mut self, now: Instant) -> Rate {
        if now.duration_since(self.start) >= Duration::from_secs(1) {
            self.start = now;
            self.count = 0;
        }
        self.count += 1;
        if self.count > FLOOD_HARD_PER_SEC {
            Rate::Disconnect
        } else if self.count > FLOOD_PER_SEC {
            Rate::Drop { first: self.count == FLOOD_PER_SEC + 1 }
        } else {
            Rate::Ok
        }
    }
}

pub async fn run_reader<F>(mut recv: RecvStream, tx: mpsc::WeakSender<Wire>, clock: Clock, mut on_event: F)
where
    F: FnMut(LinkEvent) + Send,
{
    let mut window = RateWindow::new(Instant::now());
    loop {
        let msg = match tokio::time::timeout(SILENCE, read_msg(&mut recv)).await {
            Err(_) => return on_event(LinkEvent::Gone(GoneReason::Timeout)),
            Ok(Err(ProtocolError::Closed)) => return on_event(LinkEvent::Gone(GoneReason::Closed)),
            Ok(Err(ProtocolError::Io(_))) => return on_event(LinkEvent::Gone(GoneReason::Closed)),
            Ok(Err(e)) => {
                log::warn!("[room] protocol error, dropping the link: {e}");
                return on_event(LinkEvent::Gone(GoneReason::Protocol));
            }
            Ok(Ok(m)) => m,
        };
        let rx_us = clock.now_us();

        match window.hit(Instant::now()) {
            Rate::Ok => {}
            Rate::Drop { first } => {
                if first {
                    log::warn!("[room] peer exceeded {FLOOD_PER_SEC} msgs/s, dropping the excess");
                }
                continue;
            }
            Rate::Disconnect => {
                log::warn!("[room] peer exceeded {FLOOD_HARD_PER_SEC} msgs/s, dropping the link");
                return on_event(LinkEvent::Gone(GoneReason::Flood));
            }
        }

        match msg {
            Wire::Ping { id, t0 } => {
                if let Some(tx) = tx.upgrade() {
                    send(&tx, Wire::Pong { id, t0, t1: rx_us, t2: 0 });
                }
            }
            Wire::Unknown => log::debug!("[room] ignoring an unknown message (newer minor version?)"),
            m => on_event(LinkEvent::Msg(m, rx_us)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excess_is_dropped_not_disconnected() {
        let t0 = Instant::now();
        let mut w = RateWindow::new(t0);
        for _ in 0..FLOOD_PER_SEC {
            assert_eq!(w.hit(t0), Rate::Ok);
        }
        assert_eq!(w.hit(t0), Rate::Drop { first: true });
        assert_eq!(w.hit(t0), Rate::Drop { first: false });
    }

    #[test]
    fn window_resets_after_a_second() {
        let t0 = Instant::now();
        let mut w = RateWindow::new(t0);
        for _ in 0..(FLOOD_PER_SEC + 5) {
            w.hit(t0);
        }
        assert_eq!(w.hit(t0 + Duration::from_millis(1000)), Rate::Ok);
    }

    #[test]
    fn only_an_abusive_peer_is_disconnected() {
        let t0 = Instant::now();
        let mut w = RateWindow::new(t0);
        let mut last = Rate::Ok;
        for _ in 0..=FLOOD_HARD_PER_SEC {
            last = w.hit(t0);
        }
        assert_eq!(last, Rate::Disconnect);
    }
}
