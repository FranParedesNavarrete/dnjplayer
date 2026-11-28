//! Rooms (watch together), Mega-only MVP. Contract: `docs/internal/ROOMS-CONTRACT.md`.
//!
//! - `protocol`: wire messages, framing, validation.
//! - `invite`: invite string and HMAC proof.
//! - `clock`: room clock and offset estimator.
//! - `endpoint`: the iroh endpoint and path info.
//! - `link`: per-connection reader/writer tasks.
//! - `host` / `guest`: the two actors.
//! - `events`: frontend-facing types (`types/room.ts`).
//!
//! [`RoomManager`] is the `tauri::State`: at most one session (host or guest)
//! per app instance. Commands only ever clone a queue sender out of it and
//! await a oneshot reply, so no lock is held across network I/O except while
//! a room is being created or joined.

pub mod clock;
pub mod endpoint;
pub mod events;
pub mod guest;
pub mod host;
pub mod invite;
pub mod link;
pub mod protocol;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::task::JoinHandle;

use endpoint::NetMode;
use events::{
    ContentDescriptor, GuestControl, GuestReportIn, GuestRequestIn, HostStateIn, RoomEvent, RoomInfo,
    RoomRole,
};
use guest::GuestCmd;
use host::HostCmd;
use invite::{Invite, Secret};
use protocol::{validate_display_name, ByeReason};

/// Where a session's events go (a Tauri `Channel` in the app, an mpsc in tests).
pub type Sink = Arc<dyn Fn(RoomEvent) + Send + Sync>;

/// How long `room_leave` waits for the actor to say its goodbyes.
const LEAVE_TIMEOUT: Duration = Duration::from_secs(2);

enum Session {
    Host {
        tx: mpsc::Sender<HostCmd>,
        task: JoinHandle<()>,
        invite: String,
    },
    Guest {
        tx: mpsc::Sender<GuestCmd>,
        task: JoinHandle<()>,
    },
}

impl Session {
    fn is_finished(&self) -> bool {
        match self {
            Session::Host { task, .. } | Session::Guest { task, .. } => task.is_finished(),
        }
    }
}

#[derive(Clone)]
pub struct RoomManager {
    inner: Arc<Mutex<Option<Session>>>,
    mode: NetMode,
    clock: clock::Clock,
}

impl Default for RoomManager {
    fn default() -> Self {
        Self::new(NetMode::N0)
    }
}

fn not_in_room() -> String {
    "not_in_room: there is no open room".into()
}

fn host_gone() -> String {
    "not_in_room: the room has ended".into()
}

impl RoomManager {
    pub fn new(mode: NetMode) -> Self {
        Self { inner: Arc::new(Mutex::new(None)), mode, clock: clock::Clock::default() }
    }

    #[cfg(test)]
    pub fn with_clock(mode: NetMode, clock: clock::Clock) -> Self {
        Self { inner: Arc::new(Mutex::new(None)), mode, clock }
    }

    /// Lock, dropping a session whose actor already ended on its own (kicked,
    /// host lost, ...), so it never blocks the next create/join.
    async fn lock_live(&self) -> tokio::sync::MutexGuard<'_, Option<Session>> {
        let mut g = self.inner.lock().await;
        if g.as_ref().is_some_and(Session::is_finished) {
            *g = None;
        }
        g
    }

    pub async fn create(&self, display_name: String, sink: Sink) -> Result<RoomInfo, String> {
        let display_name = display_name.trim().to_string();
        validate_display_name(&display_name).map_err(|e| format!("bad_input: {e}"))?;
        let mut g = self.lock_live().await;
        if g.is_some() {
            return Err("already_in_room: leave the current room first".into());
        }
        let ep = endpoint::bind(self.mode, true).await?;
        let addr = endpoint::ticket_addr(&ep, self.mode).await;
        let secret = Secret::random();
        let invite = Invite { addr, secret: secret.clone() }.encode();
        let self_peer = ep.id().to_string();
        let (tx, task) = host::spawn(ep, secret, display_name.clone(), sink, self.clock);
        *g = Some(Session::Host { tx, task, invite });
        log::info!("[room] room created");
        Ok(RoomInfo { role: RoomRole::Host, self_peer, room_name: display_name })
    }

    pub async fn join(&self, invite: &str, display_name: String, sink: Sink) -> Result<RoomInfo, String> {
        let display_name = display_name.trim().to_string();
        validate_display_name(&display_name).map_err(|e| format!("bad_input: {e}"))?;
        let invite = Invite::decode(invite).map_err(|e| format!("bad_invite: {e}"))?;
        let mut g = self.lock_live().await;
        if g.is_some() {
            return Err("already_in_room: leave the current room first".into());
        }
        let joined = guest::join(invite, display_name, self.mode, sink, self.clock).await?;
        *g = Some(Session::Guest { tx: joined.tx, task: joined.task });
        log::info!("[room] joined; waiting for the host's approval");
        Ok(RoomInfo { role: RoomRole::Guest, self_peer: joined.self_peer, room_name: String::new() })
    }

    pub async fn invite(&self) -> Result<String, String> {
        match &*self.lock_live().await {
            Some(Session::Host { invite, .. }) => Ok(invite.clone()),
            Some(Session::Guest { .. }) => Err("not_host: only the host has the invite".into()),
            None => Err(not_in_room()),
        }
    }

    async fn host_tx(&self) -> Result<mpsc::Sender<HostCmd>, String> {
        match &*self.lock_live().await {
            Some(Session::Host { tx, .. }) => Ok(tx.clone()),
            Some(Session::Guest { .. }) => Err("not_host: only the host can do that".into()),
            None => Err(not_in_room()),
        }
    }

    async fn guest_tx(&self) -> Result<mpsc::Sender<GuestCmd>, String> {
        match &*self.lock_live().await {
            Some(Session::Guest { tx, .. }) => Ok(tx.clone()),
            Some(Session::Host { .. }) => Err("not_guest: only a guest can do that".into()),
            None => Err(not_in_room()),
        }
    }

    async fn ask_host<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> HostCmd) -> Result<T, String> {
        let tx = self.host_tx().await?;
        let (rtx, rrx) = oneshot::channel();
        tx.send(make(rtx)).await.map_err(|_| host_gone())?;
        rrx.await.map_err(|_| host_gone())
    }

    async fn ask_guest<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> GuestCmd) -> Result<T, String> {
        let tx = self.guest_tx().await?;
        let (rtx, rrx) = oneshot::channel();
        tx.send(make(rtx)).await.map_err(|_| host_gone())?;
        rrx.await.map_err(|_| host_gone())
    }

    pub async fn decide_join(&self, peer: String, accept: bool) -> Result<(), String> {
        self.ask_host(|reply| HostCmd::Decide { peer, accept, reply }).await?
    }

    pub async fn kick(&self, peer: String) -> Result<(), String> {
        self.ask_host(|reply| HostCmd::Kick { peer, reply }).await?
    }

    pub async fn set_policy(&self, policy: GuestControl) -> Result<(), String> {
        self.ask_host(|reply| HostCmd::SetPolicy { policy, reply }).await?
    }

    pub async fn publish_state(&self, state: HostStateIn) -> Result<(), String> {
        self.ask_host(|reply| HostCmd::Publish { state, reply }).await?
    }

    pub async fn load_item(
        &self,
        content: ContentDescriptor,
        start_ms: f64,
        autoplay_at_local_us: Option<f64>,
    ) -> Result<u32, String> {
        self.ask_host(|reply| HostCmd::LoadItem { content, start_ms, autoplay_at_local_us, reply })
            .await?
    }

    pub async fn schedule_play(&self, item_seq: u32, pos_ms: f64, at_local_us: f64) -> Result<(), String> {
        self.ask_host(|reply| HostCmd::SchedulePlay { item_seq, pos_ms, at_local_us, reply })
            .await?
    }

    pub async fn report(&self, report: GuestReportIn) -> Result<(), String> {
        self.ask_guest(|reply| GuestCmd::Report { report, reply }).await?
    }

    pub async fn request(&self, req: GuestRequestIn) -> Result<(), String> {
        self.ask_guest(|reply| GuestCmd::Request { req, reply }).await?
    }

    /// Idempotent. The host sends `Bye{room_ended}` (or `shutdown`) to everyone.
    pub async fn leave(&self) -> Result<(), String> {
        self.leave_with(false).await;
        Ok(())
    }

    async fn leave_with(&self, shutdown: bool) {
        let Some(session) = self.inner.lock().await.take() else { return };
        let (rtx, rrx) = oneshot::channel();
        let task = match session {
            Session::Host { tx, task, .. } => {
                let reason = if shutdown { ByeReason::Shutdown } else { ByeReason::RoomEnded };
                let _ = tx.send(HostCmd::Leave { reason, reply: rtx }).await;
                task
            }
            Session::Guest { tx, task } => {
                let reason = if shutdown { ByeReason::Shutdown } else { ByeReason::Leave };
                let _ = tx.send(GuestCmd::Leave { reason, reply: rtx }).await;
                task
            }
        };
        let _ = tokio::time::timeout(LEAVE_TIMEOUT, rrx).await;
        // The actor closes its own endpoint after replying; give it a moment,
        // then abandon it rather than hang the caller.
        let abort = task.abort_handle();
        if tokio::time::timeout(Duration::from_millis(600), task).await.is_err() {
            abort.abort();
        }
        log::info!("[room] left the room");
    }

    /// App exit: leave gracefully if a room is open, never waiting more than
    /// `limit`. Runs the async leave on its own thread with its own small
    /// runtime, so it works from the main thread's run-event callback and
    /// cannot deadlock on Tauri's runtime.
    pub fn shutdown_bounded(&self, limit: Duration) {
        let this = self.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new().name("room-shutdown".into()).spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(_) => return,
            };
            rt.block_on(this.leave_with(true));
            let _ = done_tx.send(());
        });
        if spawned.is_err() {
            return;
        }
        if done_rx.recv_timeout(limit).is_err() {
            log::warn!("[room] leaving the room took longer than {limit:?}; quitting anyway");
        }
    }
}
