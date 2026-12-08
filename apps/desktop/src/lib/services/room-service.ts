// Rooms (watch together): the frontend half. Spec: docs/internal/ROOMS.md (§9 and
// §10 override the rest: Mega only, no Peer). Contract: ROOMS-CONTRACT.md.
//
// This module is the ONLY writer of stores/room.ts. The UI calls the exported
// functions; Rust talks back through the Channel<RoomEvent> passed at create/join.
// player-service stays room-agnostic: we plug into it through its hooks
// (playback interceptor, follower mode, load listener, sync factor).
//
// Clocks. Every RoomEvent time is already on THIS machine's room clock (µs,
// `room_clock_now`). We map it to performance.now() by calibrating against
// `room_clock_now` (midpoint of the invoke round trip, best of 5, every 30 s),
// and every decision in utils/sync.ts runs on performance.now() milliseconds.
//
// Never log the invite, and never log Mega paths that `mega_find_same_file`
// returned beyond what player-service already logs for any played file.

import { Channel, invoke } from '@tauri-apps/api/core';
import { goto } from '$app/navigation';
import { get, type Unsubscriber } from 'svelte/store';
import {
	connInfo,
	guestControl,
	inviteCode,
	matchState,
	members,
	pendingJoins,
	roomEndedReason,
	roomName,
	roomRole,
	roomStatus,
	selfPeer,
	syncDiag,
	waitingFor
} from '$lib/stores/room';
import {
	bufferedSeconds,
	bufferedUntil,
	coreIdle,
	currentTime,
	duration,
	isBuffering,
	isLoading,
	isPaused,
	isSeeking,
	speed
} from '$lib/stores/player';
import { playerActive, playlist, playlistIndex } from '$lib/stores/player-ui';
import {
	getSyncFactor,
	getUserSpeed,
	isVideoSurfaceShown,
	loadVideo,
	playNext,
	playPrev,
	seekAbsolute,
	seekExact,
	setFollowerMode,
	setLoadListener,
	setPause,
	setPlaybackInterceptor,
	setSpeed,
	setSyncFactor,
	type LoadedItemEvent,
	type PlaybackAction
} from '$lib/services/player-service';
import { resolvePlayableUrl } from '$lib/services/prefetch-service';
import { markWatched, toDbKey } from '$lib/services/db-service';
import { notify } from '$lib/stores/notifications';
import { t } from '$lib/i18n';
import { log } from '$lib/log';
import type {
	GuestControl,
	GuestRequestIn,
	GuestState,
	HostStateIn,
	MegaContent,
	MegaMatch,
	RoomEvent,
	RoomInfo,
	RoomMember
} from '$lib/types/room';
import type { PlaylistItem } from '$lib/types/player';
import {
	BUFFER_PARAMS,
	INITIAL_CORRECTION_STATE,
	decideCorrection,
	expectedPosition,
	isHostCrawling,
	isStalled,
	localPosition,
	shouldPauseRoom,
	updateSeekCostFromLanding,
	type CorrectionState,
	type HostState,
	type PeerBufferState
} from '$lib/utils/sync';
import {
	MEGA_OPEN_COST_S,
	PLAY_LEAD_MS,
	createPublishCoalescer,
	freezeState,
	isSameMegaItem,
	isStaleItemError,
	speedToRestore,
	bestCalibration,
	calibrationOffsetMs,
	contentKey,
	decideMatch,
	guestRequestAllowed,
	guestStateFor,
	isPositionJump,
	megaContentFrom,
	perfMsToRoomUs,
	readyGateDone,
	roomUsToPerfMs,
	type CalibrationSample,
	type GateReport
} from '$lib/utils/room-logic';

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/**
 * Translated text with an English fallback. The i18n proxy returns the KEY for a
 * missing translation, so until the keys below exist in en.ts/es.ts the user
 * would read "room.toast.x"; the fallback keeps that from ever happening.
 */
function msg(key: string, fallback: string, vars: Record<string, string | number> = {}): string {
	const dict = get(t);
	let text = dict[key];
	if (!text || text === key) text = fallback;
	for (const [k, v] of Object.entries(vars)) text = text.replace(`{${k}}`, String(v));
	return text;
}

function errText(e: unknown): string {
	return e instanceof Error ? e.message : String(e);
}

// ---------------------------------------------------------------------------
// Session state
// ---------------------------------------------------------------------------

type Role = 'none' | 'host' | 'guest';

/** Bumped on every create/join/teardown: events and async work of an old session are dropped. */
let session = 0;
let role: Role = 'none';
let channel: Channel<RoomEvent> | null = null;
let myName = '';
let unsubs: Unsubscriber[] = [];
let timers: ReturnType<typeof setInterval>[] = [];
let timeouts = new Set<ReturnType<typeof setTimeout>>();

function later(fn: () => void, ms: number): void {
	const id = setTimeout(() => {
		timeouts.delete(id);
		fn();
	}, Math.max(0, ms));
	timeouts.add(id);
}

// --- Clock mapping (room µs ↔ performance.now() ms) ---------------------------

const CALIBRATION_SAMPLES = 5;
const CALIBRATION_INTERVAL_MS = 30_000;
/** roomMs − perfMs. */
let clockOffsetMs = 0;
let clockCalibrated = false;
/** Network clock RTT to the host, from Rust's `clock` events (guest). */
let networkRttMs: number | null = null;

async function calibrateClock(): Promise<void> {
	const samples: CalibrationSample[] = [];
	for (let i = 0; i < CALIBRATION_SAMPLES; i++) {
		const a = performance.now();
		const roomUs = await invoke<number>('room_clock_now');
		const b = performance.now();
		samples.push({ rttMs: b - a, offsetMs: calibrationOffsetMs(a, b, roomUs) });
	}
	const best = bestCalibration(samples);
	if (best) {
		clockOffsetMs = best.offsetMs;
		clockCalibrated = true;
	}
}

function roomNowUs(): number {
	return perfMsToRoomUs(performance.now(), clockOffsetMs);
}

function toPerfMs(roomUs: number): number {
	return roomUsToPerfMs(roomUs, clockOffsetMs);
}

// --- Local playback observation (both roles) --------------------------------

/** Last observed `time-pos` and the performance.now() it arrived at. */
let lastObs: { pos: number; tObs: number } | null = null;

function isPlayingNow(): boolean {
	return !get(isPaused) && !get(coreIdle);
}

/** Best estimate of mpv's position right now (s), extrapolated from the last observation. */
function localPosNow(now = performance.now()): number | null {
	if (!lastObs) {
		const ct = get(currentTime);
		return typeof ct === 'number' ? ct : null;
	}
	return localPosition(
		{ pos: lastObs.pos, tObs: lastObs.tObs, effectiveSpeed: getUserSpeed() * getSyncFactor(), playing: isPlayingNow() },
		now
	);
}

function watchLocalPosition(): void {
	unsubs.push(
		currentTime.subscribe((pos) => {
			lastObs = typeof pos === 'number' ? { pos, tObs: performance.now() } : null;
			if (role === 'guest') guestOnTimePos();
			else if (role === 'host') hostOnTimePos();
		})
	);
}

// ---------------------------------------------------------------------------
// Store helpers
// ---------------------------------------------------------------------------

function resetRoomStores(): void {
	roomRole.set('none');
	roomStatus.set('idle');
	roomEndedReason.set(null);
	roomName.set('');
	selfPeer.set(null);
	members.set([]);
	pendingJoins.set([]);
	connInfo.set(null);
	guestControl.set('playpause');
	inviteCode.set(null);
	matchState.set({ status: 'idle', wanted: null, candidates: [], chosen: null });
	syncDiag.set(null);
	waitingFor.set([]);
}

function displayNameOf(peer: string): string {
	return get(members).find((m) => m.peer === peer)?.displayName ?? peer.slice(0, 8);
}

/**
 * Apply a member list from Rust, keeping our own entry in it (the UI relies on
 * `members` containing the host AND the guests, for both roles) and the
 * per-guest fields the host learned from reports.
 */
function applyMembers(list: RoomMember[]): void {
	const prev = new Map(get(members).map((m) => [m.peer, m]));
	const merged = list.map((m) => {
		const old = prev.get(m.peer);
		return old ? { ...old, ...m, state: m.state ?? old.state, driftMs: m.driftMs ?? old.driftMs, direct: m.direct ?? old.direct, rttMs: m.rttMs ?? old.rttMs } : m;
	});
	const self = get(selfPeer);
	if (self && role !== 'none' && !merged.some((m) => m.peer === self)) {
		const me: RoomMember = { peer: self, displayName: myName, role: role === 'host' ? 'host' : 'guest' };
		if (role === 'host') merged.unshift(me);
		else merged.push(me);
	}
	members.set(merged);
}

function updateMember(peer: string, patch: Partial<RoomMember>): void {
	members.update((list) => list.map((m) => (m.peer === peer ? { ...m, ...patch } : m)));
}

// ---------------------------------------------------------------------------
// Public API (ROOMS-CONTRACT.md "Frontend API")
// ---------------------------------------------------------------------------

/** False (with a toast) when a room is already live; an 'ended' room is cleared first. */
function ensureIdle(): boolean {
	if (role !== 'none') {
		notify('info', msg('room.toast.alreadyInRoom', 'You are already in a room.'));
		return false;
	}
	return true;
}

function openChannel(): Channel<RoomEvent> {
	const mySession = session;
	const ch = new Channel<RoomEvent>();
	ch.onmessage = (ev) => {
		if (mySession !== session) return; // a previous room's event
		try {
			handleEvent(ev);
		} catch (e) {
			log.error('[room] event handler failed:', ev.type, e);
		}
	};
	return ch;
}

export async function createRoom(displayName: string): Promise<void> {
	if (!ensureIdle()) return;
	session++;
	const mySession = session;
	resetRoomStores();
	role = 'host';
	myName = displayName;
	roomRole.set('host');
	roomStatus.set('creating');
	try {
		channel = openChannel();
		const info = await invoke<RoomInfo>('room_create', { displayName, onEvent: channel });
		if (mySession !== session) return;
		await calibrateClock();
		if (mySession !== session) return;
		selfPeer.set(info.selfPeer);
		roomName.set(info.roomName);
		applyMembers([{ peer: info.selfPeer, displayName, role: 'host' }]);
		try {
			inviteCode.set(await invoke<string>('room_invite'));
		} catch (e) {
			log.warn('[room] Could not fetch the invitation:', errText(e));
		}
		startHost();
		roomStatus.set('active');
		log.info('[room] Room created (host)');
	} catch (e) {
		if (mySession !== session) return;
		failStart(e, 'room.toast.createFailed', 'Could not create the room.');
	}
}

export async function joinRoom(invite: string, displayName: string): Promise<void> {
	if (!ensureIdle()) return;
	session++;
	const mySession = session;
	resetRoomStores();
	role = 'guest';
	myName = displayName;
	roomRole.set('guest');
	roomStatus.set('connecting');
	try {
		channel = openChannel();
		// The invite goes to Rust only; it is never logged or stored here.
		const info = await invoke<RoomInfo>('room_join', { invite, displayName, onEvent: channel });
		if (mySession !== session) return;
		await calibrateClock();
		if (mySession !== session) return;
		selfPeer.set(info.selfPeer);
		roomName.set(info.roomName);
		// Approval arrives later as `welcome`; until then we are pending.
		if (get(roomStatus) === 'connecting') roomStatus.set('pending');
		startGuest();
		log.info('[room] Joined, waiting for approval (guest)');
	} catch (e) {
		if (mySession !== session) return;
		failStart(e, 'room.toast.joinFailed', 'Could not join the room.');
	}
}

function failStart(e: unknown, key: string, fallback: string): void {
	const detail = errText(e);
	log.error('[room] start failed:', detail);
	teardown();
	roomStatus.set('ended');
	roomEndedReason.set('error');
	notify('error', msg(key, fallback), { detail, persistent: true });
	invoke('room_leave').catch(() => {});
}

/**
 * Leave (guest) or close (host) the room. Idempotent, and also the way out of
 * the 'ended' screen: afterwards status is 'idle' and role 'none'.
 */
export async function leaveRoom(): Promise<void> {
	const wasLive = role !== 'none' && get(roomStatus) !== 'ended';
	teardown();
	resetRoomStores();
	if (wasLive) {
		try {
			await invoke('room_leave');
		} catch (e) {
			log.warn('[room] room_leave failed:', errText(e));
		}
	}
}

export async function copyInvite(): Promise<void> {
	try {
		let code = get(inviteCode);
		if (!code) {
			code = await invoke<string>('room_invite');
			inviteCode.set(code);
		}
		await navigator.clipboard.writeText(code);
		notify('success', msg('room.toast.inviteCopied', 'Invitation copied'));
	} catch (e) {
		notify('error', msg('room.toast.inviteCopyFailed', 'Could not copy the invitation.'), { detail: errText(e) });
	}
}

export async function decideJoin(peer: string, accept: boolean): Promise<void> {
	try {
		await invoke('room_decide_join', { peer, accept });
		pendingJoins.update((list) => list.filter((p) => p.peer !== peer));
	} catch (e) {
		notify('error', msg('room.toast.decideFailed', 'Could not answer the join request.'), { detail: errText(e) });
	}
}

export async function kickMember(peer: string): Promise<void> {
	try {
		await invoke('room_kick', { peer });
	} catch (e) {
		notify('error', msg('room.toast.kickFailed', 'Could not remove that person.'), { detail: errText(e) });
	}
}

export async function setGuestControl(p: GuestControl): Promise<void> {
	try {
		await invoke('room_set_policy', { guestControl: p });
		guestControl.set(p);
	} catch (e) {
		notify('error', msg('room.toast.policyFailed', 'Could not change the guest controls.'), { detail: errText(e) });
	}
}

/** Guest: the user picked one of the ambiguous candidates in RoomPanel. */
export async function chooseMatch(path: string): Promise<void> {
	if (role !== 'guest') return;
	const st = get(matchState);
	const chosen = st.candidates.find((c) => c.path === path);
	if (!chosen || !st.wanted || guestItem === null) return;
	matchState.set({ ...st, status: 'found', chosen });
	matchCache.set(contentKey(st.wanted), chosen);
	await loadGuestItem(guestItem.itemSeq, chosen, ++guestLoadToken);
}

// ---------------------------------------------------------------------------
// Teardown
// ---------------------------------------------------------------------------

/** Undo everything a room did to the player and drop every timer/subscription. */
function teardown(): void {
	session++;
	if (channel) channel.onmessage = () => {};
	channel = null;
	for (const u of unsubs) u();
	unsubs = [];
	for (const id of timers) clearInterval(id);
	timers = [];
	for (const id of timeouts) clearTimeout(id);
	timeouts = new Set();
	setPlaybackInterceptor(null);
	setLoadListener(null);
	setFollowerMode(false);
	void setSyncFactor(1);
	if (role === 'guest') {
		const back = speedToRestore(speedBeforeJoin, getUserSpeed());
		if (back !== null) void setSpeed(back).catch(() => {});
	}
	speedBeforeJoin = null;
	role = 'none';
	lastObs = null;
	clockCalibrated = false;
	networkRttMs = null;
	resetHostState();
	resetGuestState();
}

function handleEnded(reason: Extract<RoomEvent, { type: 'ended' }>['reason']): void {
	const wasGuest = role === 'guest';
	const keepRole = role;
	teardown();
	// The ended screen needs the role it ended in; leaveRoom() resets it.
	roomRole.set(keepRole === 'none' ? 'none' : keepRole);
	members.set([]);
	pendingJoins.set([]);
	waitingFor.set([]);
	syncDiag.set(null);
	connInfo.set(null);
	inviteCode.set(null);
	roomStatus.set('ended');
	roomEndedReason.set(reason);
	// §3.6: a guest stays paused where it is, with its file open, in solo mode.
	if (wasGuest) void setPause(true).catch(() => {});
	if (reason !== 'left') {
		const text = msg(`room.ended.${reason}`, 'The room ended.');
		notify(reason === 'error' || reason === 'host_lost' ? 'error' : 'info', text, {
			persistent: reason !== 'host_left'
		});
	}
}

// ---------------------------------------------------------------------------
// Event dispatch
// ---------------------------------------------------------------------------

function handleEvent(ev: RoomEvent): void {
	switch (ev.type) {
		case 'pending':
			roomStatus.set('pending');
			break;
		case 'welcome':
			roomName.set(ev.roomName);
			selfPeer.set(ev.selfPeer);
			guestControl.set(ev.guestControl);
			applyMembers(ev.members);
			roomStatus.set('active');
			break;
		case 'members':
			applyMembers(ev.members);
			if (role === 'host') hostMembersChanged();
			break;
		case 'joinRequested':
			pendingJoins.update((list) => [
				...list.filter((p) => p.peer !== ev.peer),
				{ peer: ev.peer, displayName: ev.displayName, os: ev.os }
			]);
			if (typeof window === 'undefined' || !window.location.pathname.startsWith('/room')) {
				notify('info', msg('room.toast.joinRequest', '{name} wants to join the room', { name: ev.displayName }), {
					durationMs: 8000
				});
			}
			break;
		case 'joinCancelled':
			pendingJoins.update((list) => list.filter((p) => p.peer !== ev.peer));
			break;
		case 'peerLeft': {
			const name = displayNameOf(ev.peer);
			members.update((list) => list.filter((m) => m.peer !== ev.peer));
			if (role === 'host') hostPeerGone(ev.peer);
			notify('info', msg('room.toast.peerLeft', '{name} left the room', { name }));
			break;
		}
		case 'policy':
			guestControl.set(ev.guestControl);
			break;
		case 'connInfo':
			if (ev.peer === null || role === 'guest') connInfo.set({ direct: ev.direct, rttMs: ev.rttMs });
			if (ev.peer !== null) updateMember(ev.peer, { direct: ev.direct, rttMs: ev.rttMs });
			break;
		case 'clock':
			networkRttMs = ev.rttUs / 1000;
			break;
		case 'hostState':
			if (role === 'guest') guestOnHostState(ev);
			break;
		case 'loadItem':
			if (role === 'guest') void guestOnLoadItem(ev);
			break;
		case 'playAt':
			if (role === 'guest') guestOnPlayAt(ev);
			break;
		case 'peerReport':
			if (role === 'host') hostOnReport(ev);
			break;
		case 'guestRequest':
			if (role === 'host') hostOnRequest(ev);
			break;
		case 'ended':
			handleEnded(ev.reason);
			break;
		case 'error':
			log.warn('[room] error event:', ev.code);
			notify('error', msg('room.toast.error', 'Room error'), { detail: `${ev.code}: ${ev.detail}` });
			break;
	}
}

// ===========================================================================
// HOST
// ===========================================================================

/** itemSeq of the Mega item the room is on; null = nothing broadcast (none yet, or a local file). */
let hostItemSeq: number | null = null;
/** Mega path of the announced item (a re-load of the same path is not a new item). */
let hostItemPath: string | null = null;
/** The last state we sent, to freeze it when the host leaves Mega content. */
let lastPublished: HostStateIn | null = null;
/** Bumped per host load, so a slow mega_file_info for an old item is dropped. */
let hostLoadToken = 0;

interface ReadyGate {
	/** null until room_load_item answers. */
	itemSeq: number | null;
	openedAt: number;
	awaited: string[];
	/** Start the room once the gate opens (auto-play, or the host pressed play meanwhile). */
	wantPlay: boolean;
}
let gate: ReadyGate | null = null;

/** Last report per guest. */
const reports = new Map<string, GateReport & { bufferedAheadS: number }>();
/** Host-side buffering view of each guest (§4.4). */
const peerBuffer = new Map<string, PeerBufferState>();
let roomWaiting: { ids: string[]; since: number } | null = null;
/** Don't publish non-'play' states until this instant (a scheduled start is pending). */
let publishSuppressedUntil = 0;
let lastPublishedSpeed: number | null = null;
let hostCrawling = false;
let crawlSample: { pos: number; at: number } | null = null;

function resetHostState(): void {
	hostItemSeq = null;
	hostItemPath = null;
	lastPublished = null;
	hostLastPos = null;
	publishCoalescer.cancel();
	hostLoadToken++;
	gate = null;
	reports.clear();
	peerBuffer.clear();
	roomWaiting = null;
	publishSuppressedUntil = 0;
	lastPublishedSpeed = null;
	hostCrawling = false;
	crawlSample = null;
}

function guestPeers(): string[] {
	const self = get(selfPeer);
	return get(members)
		.filter((m) => m.role === 'guest' && m.peer !== self)
		.map((m) => m.peer);
}

function startHost(): void {
	watchLocalPosition();
	setLoadListener(hostOnItemLoaded);
	setPlaybackInterceptor(hostInterceptor);

	// State changes → State messages (§4.2 "when the host sends State").
	let first = true;
	unsubs.push(
		isPaused.subscribe((paused) => {
			if (first) return;
			publishState(paused ? 'pause' : 'play');
		})
	);
	unsubs.push(
		speed.subscribe((s) => {
			if (first || s === lastPublishedSpeed) return;
			publishState('rate');
		})
	);
	unsubs.push(
		isSeeking.subscribe((seeking) => {
			if (first || seeking) return;
			publishState('seek');
		})
	);
	unsubs.push(
		isLoading.subscribe(() => {
			if (first) return;
			publishState('tick');
		})
	);
	first = false;

	timers.push(
		setInterval(() => {
			hostCheckCrawl();
			publishState('tick');
			hostEvaluateBuffering();
		}, 1000)
	);
	timers.push(setInterval(hostCheckGate, 250));
	timers.push(setInterval(() => void calibrateClock().catch(() => {}), CALIBRATION_INTERVAL_MS));

	// A room created while something is already playing: announce it as is.
	if (get(playerActive)) {
		const item = get(playlist)[get(playlistIndex)];
		if (item) void hostAnnounce(item, localPosNow() ?? 0, false);
	}
}

/** player-service load listener: every item mpv accepts, whatever the route. */
function hostOnItemLoaded(e: LoadedItemEvent): void {
	if (role !== 'host' || !e.item) return;
	// A stream retry / re-resolve re-opens the file the room is already on:
	// guests keep theirs, only the state follows.
	if (hostItemSeq !== null && isSameMegaItem(hostItemPath, e.item)) {
		publishState('tick');
		return;
	}
	// Nothing may publish until the new item has its seq: the old seq with the
	// new file's position would make guests seek the previous episode.
	publishCoalescer.cancel();
	const previousSeq = hostItemSeq;
	hostItemSeq = null;
	hostLastPos = null;
	if (e.item.source !== 'mega') {
		// Rust keeps heartbeating the last state: hand it a final paused one, or
		// guests (and late joiners) stay synced to a ghost of the old episode.
		if (previousSeq !== null && lastPublished && lastPublished.itemSeq === previousSeq) {
			const frozen = freezeState(lastPublished, roomNowUs());
			lastPublished = frozen;
			invoke('room_publish_state', { state: frozen }).catch((err) => {
				if (!isStaleItemError(err)) log.debug('[room] final paused state failed:', errText(err));
			});
		}
		hostItemPath = null;
		lastPublished = null;
		hostLoadToken++;
		gate = null;
		notify('info', msg('room.toast.megaOnly', 'Rooms only share Mega videos: this local file plays only for you.'), {
			durationMs: 6000
		});
		return;
	}
	// Hold the start until the guests are ready (the warm pre-open path keeps
	// playing through playlist-next, so pause explicitly). Armed synchronously:
	// playAt's auto-play arrives before room_load_item can answer.
	void setPause(true).catch(() => {});
	gate = { itemSeq: null, openedAt: performance.now(), awaited: guestPeers(), wantPlay: false };
	void hostAnnounce(e.item, e.startAt ?? 0, true);
}

/** mega_file_info → room_load_item. */
async function hostAnnounce(item: PlaylistItem, startS: number, gated: boolean): Promise<void> {
	if (item.source !== 'mega') {
		notify('info', msg('room.toast.megaOnly', 'Rooms only share Mega videos: this local file plays only for you.'));
		return;
	}
	const token = ++hostLoadToken;
	const mySession = session;
	try {
		const info = await invoke<{ name: string; size: number; mtimeUtc: number | null }>('mega_file_info', {
			path: item.path
		});
		if (token !== hostLoadToken || mySession !== session) return;
		const content = megaContentFrom(info, item.path);
		const seq = await invoke<number>('room_load_item', {
			content,
			startMs: Math.round(Math.max(0, startS) * 1000),
			autoplayAtLocalUs: null
		});
		if (token !== hostLoadToken || mySession !== session) return;
		hostItemSeq = seq;
		hostItemPath = item.path;
		if (gated && gate) {
			gate.itemSeq = seq;
			gate.openedAt = performance.now();
		}
		roomWaiting = null;
		waitingFor.set([]);
		publishState('load');
		log.info(`[room] Host announced item ${seq}`);
	} catch (e) {
		if (token !== hostLoadToken || mySession !== session) return;
		log.warn('[room] Could not announce the item:', errText(e));
		hostItemSeq = null;
		hostItemPath = null;
		const wanted = gate?.wantPlay ?? false;
		gate = null;
		notify('error', msg('room.toast.announceFailed', 'Could not share this video with the room.'), {
			detail: errText(e)
		});
		// Don't leave the host stuck paused because of us.
		if (wanted) void setPause(false).catch(() => {});
	}
}

function hostInterceptor(action: PlaybackAction): boolean {
	switch (action.kind) {
		case 'autoplay':
			if (gate) {
				gate.wantPlay = true;
				return true;
			}
			return false;
		case 'toggle_pause':
			if (gate) {
				// Pressing play during the ready gate = "start as soon as they're ready".
				gate.wantPlay = !gate.wantPlay;
				if (gate.wantPlay) notify('info', msg('room.toast.waitingGuests', 'Waiting for everyone to load…'));
				hostCheckGate();
				return true;
			}
			if (roomWaiting && get(isPaused)) {
				// Play while waiting for a stalled guest = "continue without them".
				hostDetach(roomWaiting.ids);
				roomWaiting = null;
				waitingFor.set([]);
				hostStartPlay();
				return true;
			}
			return false;
		default:
			return false;
	}
}

function hostCheckGate(): void {
	if (!gate || gate.itemSeq === null) return;
	const awaited = gate.awaited.filter((p) => guestPeers().includes(p));
	if (!readyGateDone(awaited, reports, gate.itemSeq, gate.openedAt, performance.now())) return;
	const want = gate.wantPlay;
	gate = null;
	if (want) hostStartPlay();
}

/** room_schedule_play(now + 600 ms) and un-pause ourselves at that instant. */
function hostStartPlay(): void {
	if (hostItemSeq === null) {
		void setPause(false).catch(() => {});
		return;
	}
	const pos = localPosNow() ?? 0;
	const now = performance.now();
	const atPerf = now + PLAY_LEAD_MS;
	publishSuppressedUntil = atPerf;
	invoke('room_schedule_play', {
		itemSeq: hostItemSeq,
		posMs: Math.round(pos * 1000),
		atLocalUs: perfMsToRoomUs(atPerf, clockOffsetMs)
	}).catch((e) => log.warn('[room] room_schedule_play failed:', errText(e)));
	later(() => {
		publishSuppressedUntil = 0;
		void setPause(false).catch(() => {});
	}, atPerf - performance.now());
}

/** At most one State per 100 ms, trailing edge, always the latest (the wire cap is 60 msgs/s). */
const publishCoalescer = createPublishCoalescer({
	now: () => performance.now(),
	setTimer: (fn, ms) => setTimeout(fn, ms),
	clearTimer: (id) => clearTimeout(id as ReturnType<typeof setTimeout>),
	send: (reason) => sendHostState(reason)
});

function publishState(reason: HostStateIn['reason']): void {
	if (role !== 'host' || hostItemSeq === null) return;
	publishCoalescer.request(reason);
}

function sendHostState(reason: HostStateIn['reason']): void {
	if (role !== 'host' || hostItemSeq === null || !clockCalibrated) return;
	const now = performance.now();
	if (now < publishSuppressedUntil && reason !== 'play') return;
	const pos = localPosNow(now);
	if (pos === null) return;
	const rate = getUserSpeed();
	lastPublishedSpeed = get(speed);
	const state: HostStateIn = {
		itemSeq: hostItemSeq,
		anchorPosMs: Math.round(pos * 1000),
		anchorLocalUs: perfMsToRoomUs(now, clockOffsetMs),
		rate,
		paused: get(isPaused),
		hostBuffering: get(isLoading) || get(isBuffering) || hostCrawling,
		reason
	};
	lastPublished = state;
	invoke('room_publish_state', { state }).catch((e) => {
		// The item changed under us: the new item's own state follows.
		if (!isStaleItemError(e)) log.debug('[room] publish failed:', errText(e));
	});
}

/** A `time-pos` that jumps away from the extrapolation is a seek (covers seeks with no `seeking` edge). */
let hostLastPos: { pos: number; at: number } | null = null;
function hostOnTimePos(): void {
	if (!lastObs) {
		hostLastPos = null;
		return;
	}
	const now = lastObs.tObs;
	if (hostLastPos && !get(isPaused)) {
		const expected = hostLastPos.pos + (getUserSpeed() * getSyncFactor() * (now - hostLastPos.at)) / 1000;
		if (isPositionJump(expected, lastObs.pos)) publishState('seek');
	}
	hostLastPos = { pos: lastObs.pos, at: now };
}

function hostCheckCrawl(): void {
	const now = performance.now();
	const pos = get(currentTime);
	if (typeof pos !== 'number' || get(isPaused) || get(isLoading)) {
		crawlSample = null;
		hostCrawling = false;
		return;
	}
	if (crawlSample) {
		const crawling = isHostCrawling(crawlSample.pos, crawlSample.at, pos, now, getUserSpeed());
		if (crawling !== hostCrawling) log.info(`[room] host crawl ${crawling ? 'detected' : 'over'}`);
		hostCrawling = crawling;
	}
	crawlSample = { pos, at: now };
}

function hostOnReport(ev: Extract<RoomEvent, { type: 'peerReport' }>): void {
	reports.set(ev.peer, { itemSeq: ev.itemSeq, state: ev.state, bufferedAheadS: ev.bufferedAheadMs / 1000 });
	updateMember(ev.peer, { state: ev.state, driftMs: ev.driftMs });

	const now = performance.now();
	const sameItem = ev.itemSeq === hostItemSeq;
	const prev = peerBuffer.get(ev.peer);
	const stalled = sameItem && ev.state === 'stalled';
	// The guest only reports `stalled` after 3 s of continuous stall, so it is
	// dated back by that much: the host's own 3 s clock would double the wait.
	const stalledSince = stalled ? (prev?.stalledSince ?? now - BUFFER_PARAMS.stallReportMs - 1) : null;
	let detached = prev?.detached ?? false;
	// A detached guest rejoins the policy once it plays again with a cushion.
	if (detached && ev.state === 'playing' && ev.bufferedAheadMs / 1000 >= BUFFER_PARAMS.resumeAheadS.mega) {
		detached = false;
	}
	peerBuffer.set(ev.peer, {
		id: ev.peer,
		stalledSince,
		bufferedAheadS: ev.bufferedAheadMs / 1000,
		source: 'mega',
		// A guest without the file (or on an old item) never holds the room.
		detached: detached || !sameItem || ev.state === 'no_content' || ev.state === 'error'
	});
	hostCheckGate();
	hostEvaluateBuffering();
}

function hostDetach(ids: string[]): void {
	for (const id of ids) {
		const p = peerBuffer.get(id);
		if (p) peerBuffer.set(id, { ...p, detached: true, stalledSince: null });
	}
}

/** §4.4: a guest stalled > 3 s pauses the room; after 45 s the room goes on without it. */
function hostEvaluateBuffering(): void {
	if (role !== 'host' || hostItemSeq === null || gate) return;
	const now = performance.now();
	const decision = shouldPauseRoom(
		[...peerBuffer.values()],
		{ playing: !get(isPaused), waitingFor: roomWaiting?.ids ?? [], waitingSince: roomWaiting?.since ?? null },
		now
	);
	switch (decision.kind) {
		case 'none':
			return;
		case 'pause':
			roomWaiting = { ids: decision.waitingFor, since: now };
			waitingFor.set(decision.waitingFor.map(displayNameOf));
			log.info(`[room] Pausing the room for ${decision.waitingFor.length} stalled guest(s)`);
			void setPause(true).catch(() => {});
			return;
		case 'wait':
			if (!roomWaiting) return;
			roomWaiting.ids = decision.waitingFor;
			waitingFor.set(decision.waitingFor.map(displayNameOf));
			if (decision.overLimit) {
				const names = decision.waitingFor.map(displayNameOf).join(', ');
				hostDetach(decision.waitingFor);
				roomWaiting = null;
				waitingFor.set([]);
				notify('info', msg('room.toast.continueWithout', 'Continuing without {names}', { names }), {
					durationMs: 6000
				});
				hostStartPlay();
			}
			return;
		case 'resume':
			roomWaiting = null;
			waitingFor.set([]);
			hostStartPlay();
			return;
	}
}

function hostOnRequest(ev: Extract<RoomEvent, { type: 'guestRequest' }>): void {
	const policy = get(guestControl);
	if (!guestRequestAllowed(policy, ev.kind)) {
		log.info(`[room] Ignoring a guest ${ev.kind} request (policy ${policy})`);
		return;
	}
	switch (ev.kind) {
		case 'toggle_pause':
			hostApplyTogglePause();
			break;
		case 'seek':
			if (typeof ev.posMs === 'number') void seekAbsolute(ev.posMs / 1000);
			break;
		case 'next':
			void playNext();
			break;
		case 'prev':
			void playPrev();
			break;
	}
}

/**
 * A guest's pause/resume. NOT togglePause(): the host interceptor reads that as
 * the host pressing play ("continue without the stalled guest", or "start once
 * ready"), which a guest must not trigger.
 */
function hostApplyTogglePause(): void {
	if (gate) return; // the room starts by itself once everyone is ready
	if (roomWaiting && get(isPaused)) return; // paused for a stalled guest: the room resumes by itself
	void setPause(!get(isPaused)).catch(() => {});
}

function hostMembersChanged(): void {
	const present = new Set(guestPeers());
	for (const id of [...peerBuffer.keys()]) if (!present.has(id)) hostPeerGone(id);
}

function hostPeerGone(peer: string): void {
	reports.delete(peer);
	peerBuffer.delete(peer);
	pendingJoins.update((list) => list.filter((p) => p.peer !== peer));
	if (gate) gate.awaited = gate.awaited.filter((p) => p !== peer);
	if (roomWaiting) {
		roomWaiting.ids = roomWaiting.ids.filter((p) => p !== peer);
		waitingFor.set(roomWaiting.ids.map(displayNameOf));
	}
	hostCheckGate();
	hostEvaluateBuffering();
}

// ===========================================================================
// GUEST
// ===========================================================================

interface GuestItem {
	itemSeq: number;
	content: MegaContent;
	startMs: number;
	/** The file is open in mpv and has a duration. */
	loaded: boolean;
	noContent: boolean;
	error: boolean;
}
let guestItem: GuestItem | null = null;
let guestLoadToken = 0;
/** Session cache: host content → our own file (§3.4 step 1). */
const matchCache = new Map<string, MegaMatch>();

/** Last host state for the current item, on the local perf clock. */
let host: (HostState & { itemSeq: number }) | null = null;
let lastHostRate: number | null = null;
/** Loaded and waiting for the host's cue (reported as `ready`). */
let readyWaiting = false;
/** A scheduled start (playAt) is pending until this perf instant. */
let playAtPendingUntil = 0;
/** Ignore re-sent paused ticks until this perf instant (they predate the playAt). */
let playAtGuardUntil = 0;
let corr: CorrectionState = { ...INITIAL_CORRECTION_STATE };
let seekCost = { cached: 0.05, uncached: 2 };
let lastHardSeekAt: number | null = null;
let pendingLanding: { cached: boolean; at: number } | null = null;
let lastDriftMs = 0;
let stalledSince: number | null = null;
let joinWaitTimer = false;
/** The guest's own speed before joining; restored when the room ends for it. */
let speedBeforeJoin: number | null = null;

function resetGuestState(): void {
	guestItem = null;
	guestLoadToken++;
	host = null;
	lastHostRate = null;
	readyWaiting = false;
	playAtPendingUntil = 0;
	playAtGuardUntil = 0;
	corr = { ...INITIAL_CORRECTION_STATE };
	lastHardSeekAt = null;
	pendingLanding = null;
	lastDriftMs = 0;
	stalledSince = null;
	joinWaitTimer = false;
}

function startGuest(): void {
	// The room's speed is applied as ours (§4.5); leaving gives ours back.
	speedBeforeJoin = getUserSpeed();
	watchLocalPosition();
	setFollowerMode(true);
	setPlaybackInterceptor(guestInterceptor);
	timers.push(setInterval(guestReport, 1000));
	timers.push(setInterval(guestCorrect, 250));
	timers.push(setInterval(() => void calibrateClock().catch(() => {}), CALIBRATION_INTERVAL_MS));
}

function controlledByHost(): void {
	notify('info', msg('room.toast.hostControls', 'Playback is controlled by the host'));
}

function sendRequest(req: GuestRequestIn): void {
	invoke('room_request', { req }).catch((e) =>
		notify('error', msg('room.toast.requestFailed', 'Could not reach the host.'), { detail: errText(e) })
	);
}

function guestInterceptor(action: PlaybackAction): boolean {
	const policy = get(guestControl);
	switch (action.kind) {
		case 'toggle_pause':
			if (guestRequestAllowed(policy, 'toggle_pause')) sendRequest({ kind: 'toggle_pause' });
			else controlledByHost();
			return true;
		case 'seek':
			if (guestRequestAllowed(policy, 'seek')) sendRequest({ kind: 'seek', posMs: Math.round(action.posS * 1000) });
			else controlledByHost();
			return true;
		case 'next':
		case 'prev':
			if (guestRequestAllowed(policy, action.kind)) sendRequest({ kind: action.kind });
			else controlledByHost();
			return true;
		case 'play_at':
		case 'load':
			notify('info', msg('room.toast.leaveToPlay', 'Leave the room to play something else.'));
			return true;
		case 'autoplay':
			// A guest never starts on its own: the host's State/PlayAt does.
			return true;
	}
}

async function guestOnLoadItem(ev: Extract<RoomEvent, { type: 'loadItem' }>): Promise<void> {
	// The host replays its last LoadItem to late joiners; the same item twice is a no-op.
	if (guestItem && guestItem.itemSeq === ev.itemSeq) return;
	const token = ++guestLoadToken;
	const mySession = session;
	guestItem = { itemSeq: ev.itemSeq, content: ev.content, startMs: ev.startMs, loaded: false, noContent: false, error: false };
	readyWaiting = false;
	corr = { ...INITIAL_CORRECTION_STATE };
	void setSyncFactor(1);
	if (host && host.itemSeq !== ev.itemSeq) host = null;
	guestReportNow();

	const wanted = ev.content;
	const cached = matchCache.get(contentKey(wanted));
	if (cached) {
		matchState.set({ status: 'found', wanted, candidates: [cached], chosen: cached });
		await loadGuestItem(ev.itemSeq, cached, token);
		return;
	}
	matchState.set({ status: 'searching', wanted, candidates: [], chosen: null });
	try {
		// Can take ~90 s on a big account: the status stays 'searching' meanwhile.
		const results = await invoke<MegaMatch[]>('mega_find_same_file', { name: wanted.name, size: wanted.size });
		if (token !== guestLoadToken || mySession !== session) return;
		const d = decideMatch(wanted, results);
		matchState.set({ status: d.status, wanted, candidates: results, chosen: d.chosen });
		if (d.status === 'found' && d.chosen) {
			matchCache.set(contentKey(wanted), d.chosen);
			await loadGuestItem(ev.itemSeq, d.chosen, token);
		} else if (d.status === 'ambiguous') {
			notify('info', msg('room.toast.pickMatch', 'Several files could match the host\'s video. Pick one in the room panel.'), {
				durationMs: 8000
			});
		} else {
			guestItem.noContent = true;
			notify('error', msg('room.toast.notFound', '"{name}" was not found in your Mega account.', { name: wanted.name }), {
				persistent: true
			});
			guestReportNow();
		}
	} catch (e) {
		if (token !== guestLoadToken || mySession !== session) return;
		guestItem.error = true;
		matchState.set({ status: 'error', wanted, candidates: [], chosen: null, error: errText(e) });
		notify('error', msg('room.toast.searchFailed', 'Could not look for the host\'s video in your Mega.'), {
			detail: errText(e)
		});
		guestReportNow();
	}
}

/** Where to open the file: the room's expected position (+ open cost when it is playing), via `start`. */
function guestStartPosition(itemSeq: number, fallbackMs: number): number {
	if (host && host.itemSeq === itemSeq) {
		const now = performance.now();
		const running = !host.paused && !host.hostBuffering;
		return expectedPosition(host, now) + (running ? host.rate * MEGA_OPEN_COST_S : 0);
	}
	return fallbackMs / 1000;
}

async function loadGuestItem(itemSeq: number, match: MegaMatch, token: number): Promise<void> {
	const mySession = session;
	const item: PlaylistItem = { source: 'mega', path: match.path, name: match.name };
	try {
		const url = await resolvePlayableUrl(item);
		if (token !== guestLoadToken || mySession !== session || !guestItem || guestItem.itemSeq !== itemSeq) return;
		// loadVideo derives the resume key from the queue: a one-item queue with
		// OUR file, so the guest's own history/resume keep working (§8.1.5). The
		// room's start wins over the stored resume point.
		playlist.set([item]);
		playlistIndex.set(0);
		const startAt = Math.max(0, guestStartPosition(itemSeq, guestItem.startMs));
		await loadVideo(url, match.name, { startAt, bypassInterceptor: true });
		markWatched(toDbKey('mega', match.path), match.name).catch((e) => log.warn('[room] markWatched failed:', e));
		if (typeof window !== 'undefined' && window.location.pathname.startsWith('/room')) {
			void goto('/player');
		}
		await waitForDuration(token);
		if (token !== guestLoadToken || mySession !== session || !guestItem || guestItem.itemSeq !== itemSeq) return;
		guestItem.loaded = true;
		readyWaiting = true;
		guestReportNow();
		guestCorrect();
	} catch (e) {
		if (token !== guestLoadToken || mySession !== session) return;
		if (guestItem) guestItem.error = true;
		log.warn('[room] Guest load failed:', errText(e));
		notify('error', msg('room.toast.loadFailed', 'Could not open the host\'s video.'), { detail: errText(e) });
		guestReportNow();
	}
}

/** Resolve once mpv knows the new file's duration (the file is open), or after 60 s. */
function waitForDuration(token: number): Promise<void> {
	return new Promise((resolve) => {
		let done = false;
		let unsub: Unsubscriber | null = null;
		const finish = () => {
			if (done) return;
			done = true;
			unsub?.();
			resolve();
		};
		unsub = duration.subscribe((d) => {
			if (typeof d === 'number' && d > 0) finish();
			if (token !== guestLoadToken) finish();
		});
		if (done) unsub();
		setTimeout(finish, 60_000);
	});
}

function guestOnHostState(ev: Extract<RoomEvent, { type: 'hostState' }>): void {
	const now = performance.now();
	// A paused tick re-sent before a scheduled start must not cancel that start.
	if (ev.paused && ev.reason === 'tick' && now < playAtGuardUntil) return;
	host = {
		itemSeq: ev.itemSeq,
		anchorPos: ev.anchorPosMs / 1000,
		anchorLocal: toPerfMs(ev.anchorLocalUs),
		rate: ev.rate > 0 ? ev.rate : 1,
		paused: ev.paused,
		hostBuffering: ev.hostBuffering
	};
	// The room's speed is the host's (§4.5); applied as OUR user speed only
	// when it changes, so a local Space-hold boost is not stomped every second.
	if (lastHostRate === null || Math.abs(ev.rate - lastHostRate) > 1e-6) {
		lastHostRate = ev.rate;
		if (Math.abs(getUserSpeed() - ev.rate) > 1e-6) void setSpeed(ev.rate);
	}
	if (!ev.paused) playAtPendingUntil = 0;
	guestCorrect();
}

function guestOnPlayAt(ev: Extract<RoomEvent, { type: 'playAt' }>): void {
	const at = toPerfMs(ev.atLocalUs);
	// From `at` on, the room plays from posMs: that IS the new host state.
	host = {
		itemSeq: ev.itemSeq,
		anchorPos: ev.posMs / 1000,
		anchorLocal: at,
		rate: lastHostRate ?? host?.rate ?? 1,
		paused: false,
		hostBuffering: false
	};
	playAtGuardUntil = at + 1500;
	if (!guestItem || guestItem.itemSeq !== ev.itemSeq || !guestItem.loaded) return; // joins late
	const mySession = session;
	const pos = localPosNow();
	if (pos === null || Math.abs(pos - ev.posMs / 1000) > 0.1) void seekExact(ev.posMs / 1000).catch(() => {});
	playAtPendingUntil = at;
	// Late timer (> 150 ms): just un-pause, the speed band fixes the rest.
	later(() => {
		if (mySession !== session) return;
		playAtPendingUntil = 0;
		readyWaiting = false;
		if (isVideoSurfaceShown()) void setPause(false).catch(() => {});
	}, at - performance.now());
}

function guestOnTimePos(): void {
	guestCorrect();
}

/** decideCorrection, applied. Runs on every time-pos, every hostState and every 250 ms. */
function guestCorrect(): void {
	if (role !== 'guest' || !host || !guestItem || !guestItem.loaded || host.itemSeq !== guestItem.itemSeq) return;
	const now = performance.now();
	if (playAtPendingUntil && now < playAtPendingUntil) return;

	// A local speed boost (Space hold, SpeedPanel) desyncs on purpose: leave it
	// alone while it lasts, then the band / a hard seek brings us back.
	if (Math.abs(getUserSpeed() - host.rate) > 1e-6) {
		if (getSyncFactor() !== 1) void setSyncFactor(1);
		corr = { ...INITIAL_CORRECTION_STATE };
		return;
	}

	const pos = localPosNow(now);
	if (pos === null) return;
	const paused = get(isPaused);
	const busy = get(isSeeking) || get(isBuffering) || joinWaitTimer;

	// Late join, opened ahead of the room (start = expected + open cost): wait
	// paused until the room reaches us rather than seeking back.
	if (paused && readyWaiting && !host.paused && !host.hostBuffering) {
		const ahead = pos - expectedPosition(host, now);
		if (ahead > 0.05 && ahead < 8 && !joinWaitTimer) {
			joinWaitTimer = true;
			const mySession = session;
			later(() => {
				joinWaitTimer = false;
				if (mySession !== session) return;
				readyWaiting = false;
				if (isVideoSurfaceShown()) void setPause(false).catch(() => {});
			}, (ahead * 1000) / host.rate);
			return;
		}
	}

	const d = decideCorrection({
		now,
		host,
		local: {
			pos: lastObs?.pos ?? pos,
			tObs: lastObs?.tObs ?? now,
			effectiveSpeed: getUserSpeed() * getSyncFactor(),
			playing: isPlayingNow()
		},
		localBusy: busy,
		isLocalFile: false,
		bufferedUntil: get(bufferedUntil),
		seekCost,
		state: corr
	});
	corr = d.state;
	if (Number.isFinite(d.drift)) lastDriftMs = Math.round(d.drift * 1000);

	switch (d.action.kind) {
		case 'hold':
			if (!paused) void setPause(true).catch(() => {});
			// Not while a previous snap is still seeking, or it would stack seeks.
			if (d.action.seekTo !== null && !busy) void seekExact(d.action.seekTo).catch(() => {});
			if (getSyncFactor() !== 1) void setSyncFactor(1);
			break;
		case 'speed':
			if (d.action.speed !== null) void setSyncFactor(d.action.factor);
			break;
		case 'seek':
			void setSyncFactor(1);
			void seekExact(d.action.target).catch(() => {});
			lastHardSeekAt = Date.now();
			pendingLanding = { cached: d.action.cached, at: now };
			log.info(`[room] hard seek, drift ${lastDriftMs} ms (${d.action.cached ? 'cached' : 'uncached'})`);
			break;
		case 'none':
			break;
	}
	if (d.play && paused) {
		readyWaiting = false;
		if (isVideoSurfaceShown()) void setPause(false).catch(() => {});
	}

	// Learn seekCost from where the last hard seek landed (§9 S0.2).
	if (pendingLanding && !busy && isPlayingNow() && now - pendingLanding.at >= 1500 && Number.isFinite(d.drift)) {
		const key = pendingLanding.cached ? 'cached' : 'uncached';
		seekCost = { ...seekCost, [key]: updateSeekCostFromLanding(seekCost[key], d.drift, host.rate) };
		pendingLanding = null;
	}

	syncDiag.set({ driftMs: lastDriftMs, factor: getSyncFactor(), lastHardSeekAt, clockRttMs: networkRttMs });
}

function guestCurrentState(): GuestState {
	const now = performance.now();
	const it = guestItem;
	const roomPlaying = !!host && !host.paused && !host.hostBuffering;
	const stalledNow = !!it?.loaded && (get(isLoading) || get(isBuffering)) && roomPlaying;
	if (stalledNow) stalledSince ??= now;
	else stalledSince = null;
	const st = get(matchState).status;
	return guestStateFor({
		loading: !it || (!it.loaded && !it.noContent && !it.error) || st === 'searching' || st === 'ambiguous',
		noContent: !!it?.noContent,
		error: !!it?.error,
		stalled: isStalled(stalledSince, roomPlaying, now),
		readyWaiting,
		paused: get(isPaused)
	});
}

function guestReportNow(): void {
	if (role !== 'guest' || !clockCalibrated) return;
	const it = guestItem;
	const now = performance.now();
	const state = guestCurrentState();
	const pos = it?.loaded ? (localPosNow(now) ?? 0) : 0;
	invoke('room_report', {
		report: {
			itemSeq: it?.itemSeq ?? 0,
			posMs: Math.round(pos * 1000),
			atLocalUs: perfMsToRoomUs(now, clockOffsetMs),
			state,
			bufferedAheadMs: Math.round(get(bufferedSeconds) * 1000),
			driftMs: lastDriftMs
		}
	}).catch((e) => log.debug('[room] report failed:', errText(e)));
}

/** The 1 s heartbeat report (transitions also report at once, via guestReportNow). */
function guestReport(): void {
	guestReportNow();
}
