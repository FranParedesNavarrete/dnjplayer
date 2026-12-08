//! Tauri commands for rooms (watch together). Contract: `docs/internal/ROOMS-CONTRACT.md`.
//!
//! Every command is async and only awaits network/actor work (never blocks a
//! worker). Errors are `"code: text"` and never contain the invite, the secret
//! or any argument verbatim.

use std::sync::Arc;

use tauri::ipc::Channel;
use tauri::State;

use crate::room::events::{
    ContentDescriptor, GuestControl, GuestReportIn, GuestRequestIn, HostStateIn, RoomEvent, RoomInfo,
};
use crate::room::{clock, RoomManager, Sink};

fn sink(channel: Channel<RoomEvent>) -> Sink {
    Arc::new(move |ev: RoomEvent| {
        if let Err(e) = channel.send(ev) {
            log::debug!("[room] event channel closed: {e}");
        }
    })
}

#[tauri::command]
pub async fn room_create(
    rooms: State<'_, RoomManager>,
    display_name: String,
    on_event: Channel<RoomEvent>,
) -> Result<RoomInfo, String> {
    rooms.create(display_name, sink(on_event)).await
}

#[tauri::command]
pub async fn room_join(
    rooms: State<'_, RoomManager>,
    invite: String,
    display_name: String,
    on_event: Channel<RoomEvent>,
) -> Result<RoomInfo, String> {
    rooms.join(&invite, display_name, sink(on_event)).await
}

/// Never logged anywhere: the string goes straight to the clipboard code.
#[tauri::command]
pub async fn room_invite(rooms: State<'_, RoomManager>) -> Result<String, String> {
    rooms.invite().await
}

#[tauri::command]
pub async fn room_decide_join(rooms: State<'_, RoomManager>, peer: String, accept: bool) -> Result<(), String> {
    rooms.decide_join(peer, accept).await
}

#[tauri::command]
pub async fn room_kick(rooms: State<'_, RoomManager>, peer: String) -> Result<(), String> {
    rooms.kick(peer).await
}

#[tauri::command]
pub async fn room_set_policy(rooms: State<'_, RoomManager>, guest_control: GuestControl) -> Result<(), String> {
    rooms.set_policy(guest_control).await
}

#[tauri::command]
pub async fn room_leave(rooms: State<'_, RoomManager>) -> Result<(), String> {
    rooms.leave().await
}

#[tauri::command]
pub async fn room_publish_state(rooms: State<'_, RoomManager>, state: HostStateIn) -> Result<(), String> {
    rooms.publish_state(state).await
}

#[tauri::command]
pub async fn room_load_item(
    rooms: State<'_, RoomManager>,
    content: ContentDescriptor,
    start_ms: f64,
    autoplay_at_local_us: Option<f64>,
) -> Result<u32, String> {
    rooms.load_item(content, start_ms, autoplay_at_local_us).await
}

#[tauri::command]
pub async fn room_schedule_play(
    rooms: State<'_, RoomManager>,
    item_seq: u32,
    pos_ms: f64,
    at_local_us: f64,
) -> Result<(), String> {
    rooms.schedule_play(item_seq, pos_ms, at_local_us).await
}

#[tauri::command]
pub async fn room_report(rooms: State<'_, RoomManager>, report: GuestReportIn) -> Result<(), String> {
    rooms.report(report).await
}

#[tauri::command]
pub async fn room_request(rooms: State<'_, RoomManager>, req: GuestRequestIn) -> Result<(), String> {
    rooms.request(req).await
}

/// µs of this machine's monotonic room clock. `async` on purpose: a sync command
/// runs on the main thread and would queue behind UI work, which is exactly the
/// jitter the frontend's calibration is trying to measure around.
#[tauri::command]
pub async fn room_clock_now() -> u64 {
    clock::now_us()
}
