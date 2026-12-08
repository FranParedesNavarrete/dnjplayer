// Rooms (watch together) — shared types between the Rust bridge, room-service and the UI.
// Contract: docs/internal/ROOMS-CONTRACT.md. Field names are camelCase on this side; Rust
// uses `#[serde(rename_all = "camelCase")]` so the JSON matches exactly.

export type RoomRole = 'none' | 'host' | 'guest';

export type RoomStatus = 'idle' | 'creating' | 'connecting' | 'pending' | 'active' | 'ended';

/** Who may drive playback besides the host. 'playpause' is the default (§8.1). */
export type GuestControl = 'none' | 'playpause' | 'full';

export type GuestState = 'loading' | 'ready' | 'playing' | 'paused' | 'stalled' | 'no_content' | 'error';

export interface RoomMember {
	peer: string;
	displayName: string;
	role: 'host' | 'guest';
	/** Host side only, from the guest's last report. */
	state?: GuestState;
	driftMs?: number;
	direct?: boolean;
	rttMs?: number;
}

export interface PendingJoin {
	peer: string;
	displayName: string;
	os: string;
}

export interface RoomInfo {
	role: 'host' | 'guest';
	selfPeer: string;
	roomName: string;
}

/** What the host plays. Never carries the host's Mega path (it can contain a third party's email). */
export interface MegaContent {
	kind: 'mega';
	/** Basename, NFC, no separators, ≤ 255 chars. */
	name: string;
	/** Exact bytes. */
	size: number;
	mtimeUtc: number | null;
	ext: string;
}

export type ContentDescriptor = MegaContent;

/** Host → Rust (`room_publish_state`). Times are this machine's room clock (µs), see room_clock_now. */
export interface HostStateIn {
	itemSeq: number;
	anchorPosMs: number;
	anchorLocalUs: number;
	rate: number;
	paused: boolean;
	hostBuffering: boolean;
	reason: 'tick' | 'play' | 'pause' | 'seek' | 'rate' | 'load';
}

/** Guest → Rust (`room_report`). */
export interface GuestReportIn {
	itemSeq: number;
	posMs: number;
	atLocalUs: number;
	state: GuestState;
	bufferedAheadMs: number;
	driftMs: number;
}

export interface GuestRequestIn {
	kind: 'toggle_pause' | 'seek' | 'next' | 'prev';
	posMs?: number;
}

/**
 * Rust → frontend, over the `Channel<RoomEvent>` passed to room_create / room_join.
 * Every time field is already converted to THIS machine's room clock (µs).
 */
export type RoomEvent =
	| { type: 'joinRequested'; peer: string; displayName: string; os: string }
	| { type: 'joinCancelled'; peer: string }
	| { type: 'pending' }
	| { type: 'welcome'; roomName: string; selfPeer: string; members: RoomMember[]; guestControl: GuestControl }
	| { type: 'members'; members: RoomMember[] }
	| { type: 'peerLeft'; peer: string; reason: string }
	| { type: 'policy'; guestControl: GuestControl }
	| {
			type: 'hostState';
			itemSeq: number;
			seq: number;
			anchorPosMs: number;
			anchorLocalUs: number;
			rate: number;
			paused: boolean;
			hostBuffering: boolean;
			reason: HostStateIn['reason'];
	  }
	| { type: 'loadItem'; itemSeq: number; content: ContentDescriptor; startMs: number; autoplayAtLocalUs: number | null }
	| { type: 'playAt'; itemSeq: number; seq: number; posMs: number; atLocalUs: number }
	| {
			type: 'peerReport';
			peer: string;
			itemSeq: number;
			posMs: number;
			atLocalUs: number;
			state: GuestState;
			bufferedAheadMs: number;
			driftMs: number;
	  }
	| { type: 'guestRequest'; peer: string; kind: GuestRequestIn['kind']; posMs: number | null }
	| { type: 'connInfo'; peer: string | null; direct: boolean; rttMs: number }
	| { type: 'clock'; offsetUs: number; rttUs: number }
	| { type: 'ended'; reason: 'host_left' | 'host_lost' | 'kicked' | 'rejected' | 'bad_secret' | 'full' | 'version' | 'left' | 'error' }
	| { type: 'error'; code: string; detail: string };

/** One Mega file in the guest's own account that could be the host's item. */
export interface MegaMatch {
	path: string;
	name: string;
	size: number;
	mtimeUtc: number | null;
}

export type MatchStatus = 'idle' | 'searching' | 'found' | 'ambiguous' | 'none' | 'error';

export interface MatchState {
	status: MatchStatus;
	/** What the host is playing. */
	wanted: MegaContent | null;
	candidates: MegaMatch[];
	chosen: MegaMatch | null;
	error?: string;
}

export interface SyncDiag {
	driftMs: number;
	factor: number;
	lastHardSeekAt: number | null;
	clockRttMs: number | null;
}
