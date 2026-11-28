// Pure decisions of the rooms frontend (room-service.ts) that are not sync maths
// (those live in utils/sync.ts). No DOM, no Tauri, no stores: unit tested.
// Spec: docs/internal/ROOMS.md §3.3, §3.4, §4.6; contract: ROOMS-CONTRACT.md.

import type {
	GuestControl,
	GuestRequestIn,
	GuestState,
	HostStateIn,
	MegaContent,
	MegaMatch,
	MatchStatus
} from '$lib/types/room';

// ---------------------------------------------------------------------------
// "The same file" (§3.4)
// ---------------------------------------------------------------------------

/**
 * Name normalization shared with the Rust matcher (mega_find_same_file): NFC,
 * lower case, runs of whitespace collapsed to one space, trimmed. NFC first, so
 * an NFD "é" (two code points) compares equal to the NFC one.
 */
export function normalizeName(name: string): string {
	return name.normalize('NFC').toLowerCase().replace(/\s+/g, ' ').trim();
}

/** Last path segment, either separator, NFC (what the host sends as `name`). */
export function basenameNfc(path: string): string {
	const segments = path.split(/[\\/]/).filter((s) => s.length > 0);
	return (segments[segments.length - 1] ?? '').normalize('NFC');
}

/** Lower-case extension without the dot, or '' when there is none. */
export function extensionOf(name: string): string {
	const dot = name.lastIndexOf('.');
	if (dot <= 0 || dot === name.length - 1) return '';
	return name.slice(dot + 1).toLowerCase();
}

/**
 * The descriptor the host broadcasts for a Mega item. Built from
 * `mega_file_info`, and NEVER carries the path (it can contain a third party's
 * e-mail in a share path): only basename, exact size, mtime and extension.
 */
export function megaContentFrom(info: { name?: string | null; size: number; mtimeUtc: number | null }, path: string): MegaContent {
	const name = (info.name && info.name.length > 0 ? info.name : basenameNfc(path)).normalize('NFC');
	// The contract caps the name at 255 chars and forbids separators.
	const clean = name.replace(/[\\/]/g, '_').slice(0, 255);
	return { kind: 'mega', name: clean, size: info.size, mtimeUtc: info.mtimeUtc ?? null, ext: extensionOf(clean) };
}

export interface MatchDecision {
	status: Extract<MatchStatus, 'found' | 'ambiguous' | 'none'>;
	chosen: MegaMatch | null;
}

/**
 * Guest: what to do with `mega_find_same_file`'s result.
 *  - `found` iff exactly ONE result has the same normalized name (Rust already
 *    filtered to the exact size; the size is re-checked here anyway);
 *  - `ambiguous` for any other non-empty result (the user picks in RoomPanel);
 *  - `none` for an empty result.
 */
export function decideMatch(wanted: Pick<MegaContent, 'name' | 'size'>, results: MegaMatch[]): MatchDecision {
	if (results.length === 0) return { status: 'none', chosen: null };
	const target = normalizeName(wanted.name);
	const same = results.filter((r) => normalizeName(r.name) === target && r.size === wanted.size);
	if (same.length === 1) return { status: 'found', chosen: same[0] };
	return { status: 'ambiguous', chosen: null };
}

/** Session cache key: "this host item" → the guest's own path, so a re-sent LoadItem does not search again. */
export function contentKey(c: Pick<MegaContent, 'name' | 'size'>): string {
	return `${c.size}:${normalizeName(c.name)}`;
}

// ---------------------------------------------------------------------------
// Guest controls (§4.6)
// ---------------------------------------------------------------------------

/** Whether `policy` lets a guest ask the host for `kind`. */
export function guestRequestAllowed(policy: GuestControl, kind: GuestRequestIn['kind']): boolean {
	switch (policy) {
		case 'none':
			return false;
		case 'playpause':
			return kind === 'toggle_pause';
		case 'full':
			return true;
	}
}

// ---------------------------------------------------------------------------
// Ready gate (§3.3 "Cambio de elemento")
// ---------------------------------------------------------------------------

export const READY_GATE_TIMEOUT_MS = 20_000;
/** The host schedules the room start this far ahead of "now". */
export const PLAY_LEAD_MS = 600;
/**
 * Estimated cost of opening a Mega stream (s): a late-joining guest starts this
 * far ahead of the expected position so it lands where the room will be.
 */
export const MEGA_OPEN_COST_S = 4;

/** Guest states that count as "loaded, can start on cue". */
export function isReadyState(state: GuestState): boolean {
	return state === 'ready' || state === 'playing' || state === 'paused';
}

/** States in which a guest cannot be waited for (it has nothing to load). */
export function isOutOfPlay(state: GuestState): boolean {
	return state === 'no_content' || state === 'error';
}

export interface GateReport {
	itemSeq: number;
	state: GuestState;
}

/**
 * Host: is the ready gate done? Every awaited guest has reported a ready state
 * for THIS item (or cannot play it at all), or the timeout passed. Guests that
 * joined after the gate opened are not awaited: they join late (§3.3).
 */
export function readyGateDone(
	awaited: string[],
	reports: ReadonlyMap<string, GateReport>,
	itemSeq: number,
	openedAt: number,
	now: number,
	timeoutMs = READY_GATE_TIMEOUT_MS
): boolean {
	if (now - openedAt >= timeoutMs) return true;
	return awaited.every((peer) => {
		const r = reports.get(peer);
		return r !== undefined && r.itemSeq === itemSeq && (isReadyState(r.state) || isOutOfPlay(r.state));
	});
}

// ---------------------------------------------------------------------------
// Clocks
// ---------------------------------------------------------------------------

/**
 * One calibration sample of performance.now() against the Rust room clock:
 * `a`/`b` are performance.now() before/after `invoke('room_clock_now')`, `roomUs`
 * its reply. The reply is assumed to be taken at the midpoint of the round trip.
 * Returns `roomMs − perfMs` (add it to performance.now() to get room ms).
 */
export function calibrationOffsetMs(a: number, b: number, roomUs: number): number {
	return roomUs / 1000 - (a + b) / 2;
}

export interface CalibrationSample {
	rttMs: number;
	offsetMs: number;
}

/** Keep the sample with the smallest round trip (its midpoint error is bounded by rtt/2). */
export function bestCalibration(samples: CalibrationSample[]): CalibrationSample | null {
	let best: CalibrationSample | null = null;
	for (const s of samples) {
		if (!Number.isFinite(s.rttMs) || !Number.isFinite(s.offsetMs) || s.rttMs < 0) continue;
		if (best === null || s.rttMs < best.rttMs) best = s;
	}
	return best;
}

/** Room-clock µs → local performance.now() ms. */
export function roomUsToPerfMs(roomUs: number, offsetMs: number): number {
	return roomUs / 1000 - offsetMs;
}

/** Local performance.now() ms → room-clock µs (integer, as Rust expects). */
export function perfMsToRoomUs(perfMs: number, offsetMs: number): number {
	return Math.round((perfMs + offsetMs) * 1000);
}

// ---------------------------------------------------------------------------
// Guest reporting
// ---------------------------------------------------------------------------

export interface GuestStateInput {
	/** Still resolving/opening the room item (no file of ours playing yet). */
	loading: boolean;
	noContent: boolean;
	error: boolean;
	/** Stalled for longer than the report threshold (utils/sync.ts isStalled). */
	stalled: boolean;
	/** Waiting for the host's cue after a load. */
	readyWaiting: boolean;
	paused: boolean;
}

/** The `GuestState` a guest reports, by priority. */
export function guestStateFor(i: GuestStateInput): GuestState {
	if (i.error) return 'error';
	if (i.noContent) return 'no_content';
	if (i.loading) return 'loading';
	if (i.stalled) return 'stalled';
	if (i.readyWaiting) return 'ready';
	return i.paused ? 'paused' : 'playing';
}

/** Whether a host `time-pos` change is a seek rather than playback (§4.2: a jump > 1.5 s off the extrapolation). */
export const SEEK_JUMP_S = 1.5;
export function isPositionJump(expected: number, observed: number, thresholdS = SEEK_JUMP_S): boolean {
	return Math.abs(observed - expected) > thresholdS;
}

// ---------------------------------------------------------------------------
// Host publishing
// ---------------------------------------------------------------------------

/** Min spacing between State publishes; the wire carries ~10/s at most. */
export const PUBLISH_MIN_GAP_MS = 100;

/** A held seek/pause/load must not be downgraded to a heartbeat by a later tick. */
export function mergePublishReason(
	held: HostStateIn['reason'] | null,
	next: HostStateIn['reason']
): HostStateIn['reason'] {
	return held !== null && next === 'tick' ? held : next;
}

export interface PublishCoalescerDeps {
	now: () => number;
	setTimer: (fn: () => void, ms: number) => unknown;
	clearTimer: (id: unknown) => void;
	/** Builds and sends the state from the CURRENT player data. */
	send: (reason: HostStateIn['reason']) => void;
	minGapMs?: number;
}

/**
 * Leading + trailing edge coalescer: the first request goes out at once, the
 * rest inside the gap collapse into one trailing send (the latest wins, because
 * `send` reads live state). Holding an arrow key therefore costs ~10 msgs/s.
 */
export function createPublishCoalescer(deps: PublishCoalescerDeps) {
	const gap = deps.minGapMs ?? PUBLISH_MIN_GAP_MS;
	let lastSent = -Infinity;
	let held: HostStateIn['reason'] | null = null;
	let timer: unknown = null;

	const fire = (reason: HostStateIn['reason']) => {
		lastSent = deps.now();
		deps.send(reason);
	};
	const onTimer = () => {
		timer = null;
		const reason = held;
		held = null;
		if (reason !== null) fire(reason);
	};
	return {
		request(reason: HostStateIn['reason']): void {
			const merged = mergePublishReason(held, reason);
			const wait = lastSent + gap - deps.now();
			if (timer === null && wait <= 0) {
				held = null;
				fire(merged);
				return;
			}
			held = merged;
			if (timer === null) timer = deps.setTimer(onTimer, Math.max(0, wait));
		},
		/** Drop anything held (the item changed: a held state would be for the old one). */
		cancel(): void {
			held = null;
			if (timer !== null) deps.clearTimer(timer);
			timer = null;
		}
	};
}

/** A host state turned into a paused one at `nowUs` (same item, position where it was). */
export function freezeState(s: HostStateIn, nowUs: number): HostStateIn {
	const running = !s.paused && !s.hostBuffering;
	const elapsedMs = Math.max(0, nowUs - s.anchorLocalUs) / 1000;
	return {
		...s,
		anchorPosMs: Math.round(s.anchorPosMs + (running ? elapsedMs * s.rate : 0)),
		anchorLocalUs: nowUs,
		paused: true,
		hostBuffering: false,
		reason: 'pause'
	};
}

/** A stream retry / re-resolve re-loads the SAME Mega file: that is not a new item. */
export function isSameMegaItem(currentPath: string | null, next: { source: string; path: string }): boolean {
	return currentPath !== null && next.source === 'mega' && next.path === currentPath;
}

/** `stale_item` is the host actor saying the state lost a race with a load: expected, not an error. */
export function isStaleItemError(e: unknown): boolean {
	const text = e instanceof Error ? e.message : String(e);
	return text.startsWith('stale_item');
}

/** The speed to put back when leaving a room, or null when nothing changed. */
export function speedToRestore(before: number | null, current: number): number | null {
	if (before === null || !Number.isFinite(before) || before <= 0) return null;
	return Math.abs(before - current) > 1e-6 ? before : null;
}
