// Room UI state. Written ONLY by services/room-service.ts; components read these and call
// room-service functions. See docs/internal/ROOMS-CONTRACT.md.
import { writable } from 'svelte/store';
import type {
	GuestControl,
	MatchState,
	PendingJoin,
	RoomMember,
	RoomRole,
	RoomStatus,
	SyncDiag
} from '$lib/types/room';

export const roomRole = writable<RoomRole>('none');
export const roomStatus = writable<RoomStatus>('idle');
/** Set when roomStatus becomes 'ended' (or a join fails); cleared on the next create/join. */
export const roomEndedReason = writable<string | null>(null);
export const roomName = writable<string>('');
export const selfPeer = writable<string | null>(null);
export const members = writable<RoomMember[]>([]);
/** Host only: guests with a valid secret waiting for approve/reject. */
export const pendingJoins = writable<PendingJoin[]>([]);
/** Guest: path to the host. Host: null (per-guest info lives on members). */
export const connInfo = writable<{ direct: boolean; rttMs: number } | null>(null);
export const guestControl = writable<GuestControl>('playpause');
/** Host only: the invitation string (secret inside: never log it). */
export const inviteCode = writable<string | null>(null);
/** Guest only: finding the host's item in the guest's own Mega account. */
export const matchState = writable<MatchState>({ status: 'idle', wanted: null, candidates: [], chosen: null });
/** Guest only: live sync diagnostics. */
export const syncDiag = writable<SyncDiag | null>(null);
/** Display names the room is currently waiting for (buffering policy §4.4). */
export const waitingFor = writable<string[]>([]);
