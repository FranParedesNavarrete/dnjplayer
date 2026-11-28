// Room playback synchronisation maths (spec ROOMS.md §4, tuned by §9 S0.2), as
// pure functions. Ported from the S0.2 spike (`spikes/rooms/sync/`), where these
// parameters were measured: local drift p95 21–42 ms with them, and the spec's
// original band failed one run in two. Do not retune without re-measuring.
//
// Nothing in here touches the DOM, Tauri or mpv; room-service feeds observed
// values in and applies the returned decision.
//
// In the app the network clock offset is estimated in RUST (`clock.rs`) and
// every RoomEvent arrives already on this machine's room clock, so
// ClockOffsetEstimator is not on the hot path; it is kept (with its tests) as the
// reference implementation of §4.1 and for any JS-side estimate that needs it.
//
// Units, everywhere in this file:
//   - clock instants and durations named `*Ms` / `now` / `t*` are MILLISECONDS
//     on the caller's local monotonic clock (performance.now() in the app);
//   - media positions (`*Pos`, `drift`, `seekCost`, thresholds `*S`) are SECONDS,
//     the same clock as mpv's `time-pos`.
//
// Sign convention: drift = localPos − expected; positive = the guest is AHEAD.

// ---------------------------------------------------------------------------
// Parameters
// ---------------------------------------------------------------------------

export const SYNC_PARAMS = {
	/**
	 * Leave correction once |drift| falls under this (s). Spec said 60 ms;
	 * S0.2 lowered it to 30 ms because two mpv instances wander apart by
	 * 0.5–1.2 ms/s (display-resample), so exiting at 60 ms just parks the guest
	 * at 60 ms and lets it creep back up. The guest's drift estimate is good to
	 * ~5 ms p50 / ~20 ms p95, so 30 ms does not chatter.
	 */
	deadBandExitS: 0.03,
	/**
	 * Enter correction once |drift| reaches this (s). Spec said 200 ms; with it
	 * one of two 3-minute runs sat at ~120 ms uncorrected (p95 145 ms, fails
	 * the < 100 ms acceptance). 100 ms passes in every run.
	 */
	deadBandEnterS: 0.1,
	/** Proportional time constant (s of wall time at roomRate 1). */
	tauS: 8,
	/** syncFactor is clamped to [1 − maxFactorDev, 1 + maxFactorDev]. */
	maxFactorDev: 0.04,
	/** At most one `speed` write per this many ms ... */
	speedWriteIntervalMs: 1000,
	/** ... and only when the factor moved at least this much. */
	speedWriteMinDelta: 0.005,
	/** Hard-seek threshold when the target is in cache or the file is local (s). */
	hardSeekCachedS: 1.0,
	/** Hard-seek threshold when the target is outside the cache (s). */
	hardSeekUncachedS: 3.0,
	/**
	 * The hard-seek condition must hold this long (ms) before seeking. Added
	 * after S0.2: a single bad observation (host hiccup under load) produced a
	 * 1.03 s phantom drift, the guest seeked 1 s the wrong way and had to seek
	 * back. Meanwhile the speed band (clamped) already works on it.
	 */
	hardSeekConfirmMs: 500,
	/**
	 * An anchor older than this (ms) while the room "plays" means the host
	 * stopped producing State/time-pos (S0.2: a host mpv froze under load and
	 * the 1 Hz tick kept re-sending its last anchor). Treated as host_buffering.
	 */
	staleAnchorMs: 2500,
	/** While paused, re-seek to the anchor only if further than this (s). */
	pausedSnapS: 0.1,
	/** A backward target counts as cached only this close behind the playhead (s). */
	backCacheS: 10,
	/** A forward target counts as cached only this far inside bufferedUntil (s). */
	forwardCacheMarginS: 1,
} as const;

export type SyncParams = { -readonly [K in keyof typeof SYNC_PARAMS]: number };

// ---------------------------------------------------------------------------
// 4.1 Clock offset (NTP-style, min-RTT filter)
// ---------------------------------------------------------------------------

/** One Ping/Pong exchange. t0/t3 on the guest clock, t1/t2 on the host clock. */
export interface PingPong {
	t0: number;
	t1: number;
	t2: number;
	t3: number;
}

export interface ClockSample {
	/** Round trip minus host processing time (ms). */
	rtt: number;
	/** host clock − guest clock (ms). */
	offset: number;
}

export function clockSample({ t0, t1, t2, t3 }: PingPong): ClockSample {
	return {
		rtt: t3 - t0 - (t2 - t1),
		offset: (t1 - t0 + (t2 - t3)) / 2,
	};
}

export const CLOCK_PARAMS = {
	window: 8,
	alpha: 0.3,
	/** Samples with rtt > rttRejectFactor × rtt_min are dropped. */
	rttRejectFactor: 3,
	/**
	 * Floor for rtt_min in the reject rule. Without it a loopback / LAN rtt_min
	 * of ~0.1 ms rejects every sample above 0.3 ms, i.e. nearly all of them.
	 */
	rttFloorMs: 5,
	/** A deviation beyond this (ms, on top of the sample's own rtt/2) is a clock jump. */
	jumpMs: 50,
	/** Consecutive deviating samples needed to declare a jump (1 = spec behaviour). */
	jumpConfirm: 2,
} as const;

export type ClockParams = { -readonly [K in keyof typeof CLOCK_PARAMS]: number };

export interface ClockUpdate {
	accepted: boolean;
	/** History was cleared; the caller should run a fresh ping burst. */
	reset: boolean;
	offset: number | null;
}

/**
 * Min-RTT filtered, EWMA-smoothed clock offset estimator.
 *
 * Why min-RTT: with asymmetric queuing the offset error of a sample is
 * (d_up − d_down)/2, bounded by rtt/2. The sample with the smallest RTT has
 * the smallest bound, so picking it is robust to asymmetric jitter. The EWMA
 * then smooths the step when the minimum sample rotates out of the window.
 */
export class ClockOffsetEstimator {
	private samples: ClockSample[] = [];
	private smoothed: number | null = null;
	private deviating = 0;
	/** Samples offered since the last reset (accepted or not): the burst counter. */
	private seen = 0;
	private readonly p: ClockParams;

	constructor(params: Partial<ClockParams> = {}) {
		this.p = { ...CLOCK_PARAMS, ...params };
	}

	get offset(): number | null {
		return this.smoothed;
	}

	/** Uncertainty bound of the current estimate (ms): rtt_min / 2. */
	get errorBoundMs(): number | null {
		if (this.samples.length === 0) return null;
		return Math.min(...this.samples.map((s) => s.rtt)) / 2;
	}

	reset(): void {
		this.samples = [];
		this.smoothed = null;
		this.deviating = 0;
		this.seen = 0;
	}

	add(sample: ClockSample): ClockUpdate {
		if (!Number.isFinite(sample.rtt) || !Number.isFinite(sample.offset) || sample.rtt < 0) {
			return { accepted: false, reset: false, offset: this.smoothed };
		}
		this.seen++;

		// Clock jump (sleep/resume): the new sample disagrees with the estimate
		// by more than its own uncertainty allows. Confirmed over `jumpConfirm`
		// samples so a single unlucky sample cannot wipe a good history.
		if (this.smoothed !== null) {
			const dev = Math.abs(sample.offset - this.smoothed) - sample.rtt / 2;
			if (dev > this.p.jumpMs) {
				this.deviating++;
				if (this.deviating >= this.p.jumpConfirm) {
					this.reset();
					this.seen = 1;
					this.samples.push(sample);
					this.smoothed = sample.offset;
					return { accepted: true, reset: true, offset: this.smoothed };
				}
				return { accepted: false, reset: false, offset: this.smoothed };
			}
			this.deviating = 0;
		}

		const rttMin = this.samples.length
			? Math.min(sample.rtt, ...this.samples.map((s) => s.rtt))
			: sample.rtt;
		if (sample.rtt > this.p.rttRejectFactor * Math.max(rttMin, this.p.rttFloorMs)) {
			return { accepted: false, reset: false, offset: this.smoothed };
		}

		this.samples.push(sample);
		if (this.samples.length > this.p.window) this.samples.shift();

		let best = this.samples[0];
		for (const s of this.samples) if (s.rtt < best.rtt) best = s;

		// During the initial burst (first `window` samples) track the min-RTT
		// sample directly: seeding the EWMA with whatever sample came first
		// would otherwise take ~10 accepted samples to wash out.
		this.smoothed =
			this.smoothed === null || this.seen <= this.p.window
				? best.offset
				: this.smoothed + this.p.alpha * (best.offset - this.smoothed);
		return { accepted: true, reset: false, offset: this.smoothed };
	}
}

// ---------------------------------------------------------------------------
// 4.2 Expected position
// ---------------------------------------------------------------------------

/** Last `State` from the host, with the anchor already on the local clock. */
export interface HostState {
	anchorPos: number;
	anchorLocal: number;
	/** Room rate (the host's user speed, without any sync factor). */
	rate: number;
	paused: boolean;
	hostBuffering: boolean;
}

export function expectedPosition(s: HostState, now: number): number {
	if (s.paused || s.hostBuffering) return s.anchorPos;
	return s.anchorPos + (s.rate * (now - s.anchorLocal)) / 1000;
}

/** The guest's own last observation of mpv. */
export interface LocalObservation {
	/** Last observed `time-pos` (s). */
	pos: number;
	/** Local instant that observation was received (ms). */
	tObs: number;
	/** Speed mpv is actually running at (roomRate × syncFactor). */
	effectiveSpeed: number;
	/** !coreIdle && !isPaused */
	playing: boolean;
}

export function localPosition(o: LocalObservation, now: number): number {
	if (!o.playing) return o.pos;
	return o.pos + (o.effectiveSpeed * (now - o.tObs)) / 1000;
}

// ---------------------------------------------------------------------------
// 4.3 decideCorrection
// ---------------------------------------------------------------------------

export interface CorrectionState {
	/** Inside the hysteresis loop (entered at deadBandEnter, left at deadBandExit). */
	correcting: boolean;
	/** Last syncFactor written to mpv. */
	factor: number;
	/** Local instant of the last `speed` write (ms), or −Infinity. */
	lastSpeedWriteAt: number;
	/** Since when |drift| has been over the hard-seek threshold (ms), or null. */
	overSince: number | null;
}

export const INITIAL_CORRECTION_STATE: CorrectionState = {
	correcting: false,
	factor: 1,
	lastSpeedWriteAt: -Infinity,
	overSince: null,
};

export interface SeekCost {
	/** Expected seek→playing cost when the target is cached / the file is local (s). */
	cached: number;
	/** Expected cost when the target is outside the cache (s). */
	uncached: number;
}

export interface CorrectionInput {
	now: number;
	host: HostState;
	local: LocalObservation;
	/** Guest's mpv is seeking or rebuffering: its time-pos is not trustworthy. */
	localBusy: boolean;
	/** The guest plays a local file: every target counts as cached. */
	isLocalFile: boolean;
	/** `bufferedUntil` store (absolute s), or null when unknown. */
	bufferedUntil: number | null;
	seekCost: SeekCost;
	state: CorrectionState;
	params?: Partial<SyncParams>;
}

export type CorrectionAction =
	/** Nothing to do (inside the band, or mpv is busy). */
	| { kind: 'none' }
	/** Room is paused / host is buffering: pause locally, optionally snap. */
	| { kind: 'hold'; pause: true; seekTo: number | null }
	/** Write `speed = roomRate × factor` (speed is null when throttled). */
	| { kind: 'speed'; factor: number; speed: number | null }
	/** Hard seek (`absolute+exact`), then reset speed to roomRate. */
	| { kind: 'seek'; target: number; cached: boolean; speed: number };

export interface CorrectionDecision {
	action: CorrectionAction;
	/** Should the guest be playing (pause=no)? */
	play: boolean;
	drift: number;
	state: CorrectionState;
}

export function isTargetCached(
	target: number,
	currentTime: number,
	bufferedUntil: number | null,
	isLocalFile: boolean,
	p: Pick<SyncParams, 'backCacheS' | 'forwardCacheMarginS'> = SYNC_PARAMS
): boolean {
	if (isLocalFile) return true;
	if (target >= currentTime) {
		return bufferedUntil !== null && target <= bufferedUntil - p.forwardCacheMarginS;
	}
	return currentTime - target <= p.backCacheS;
}

const clamp = (x: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, x));

export function decideCorrection(input: CorrectionInput): CorrectionDecision {
	const p: SyncParams = { ...SYNC_PARAMS, ...input.params };
	const { now, host, local, state } = input;
	const rate = host.rate > 0 ? host.rate : 1;

	// Paused room or frozen host: everyone parks on the anchor.
	const stale = now - host.anchorLocal > p.staleAnchorMs;
	if (host.paused || host.hostBuffering || stale) {
		const pos = localPosition(local, now);
		const seekTo = Math.abs(pos - host.anchorPos) > p.pausedSnapS ? host.anchorPos : null;
		return {
			action: { kind: 'hold', pause: true, seekTo },
			play: false,
			drift: pos - host.anchorPos,
			state: { correcting: false, factor: 1, lastSpeedWriteAt: state.lastSpeedWriteAt, overSince: null },
		};
	}

	const expected = expectedPosition(host, now);

	// A seek / rebuffer in progress: time-pos is stale, deciding now would
	// stack a second seek on the first. Keep the factor neutral meanwhile.
	if (input.localBusy) {
		return { action: { kind: 'none' }, play: true, drift: NaN, state };
	}

	const localPos = localPosition(local, now);
	const drift = localPos - expected;
	const absDrift = Math.abs(drift);

	// Hard seek. The target is where the room WILL be once the seek lands,
	// i.e. compensated by the seek's own cost (in media seconds: × rate).
	const cachedTarget = expected + rate * input.seekCost.cached;
	const cached = isTargetCached(cachedTarget, local.pos, input.bufferedUntil, input.isLocalFile, p);
	const threshold = cached ? p.hardSeekCachedS : p.hardSeekUncachedS;
	const overSince = absDrift >= threshold ? (state.overSince ?? now) : null;
	if (overSince !== null && now - overSince >= p.hardSeekConfirmMs) {
		const target = cached ? cachedTarget : expected + rate * input.seekCost.uncached;
		return {
			action: { kind: 'seek', target: Math.max(0, target), cached, speed: rate },
			play: true,
			drift,
			state: { correcting: false, factor: 1, lastSpeedWriteAt: now, overSince: null },
		};
	}

	// Hysteresis band.
	let correcting = state.correcting;
	if (!correcting && absDrift >= p.deadBandEnterS) correcting = true;
	else if (correcting && absDrift < p.deadBandExitS) correcting = false;

	if (!correcting) {
		// Leaving correction: put mpv back on the room rate NOW, bypassing both
		// the rate limit and the min-delta (otherwise a 1.004 factor sticks).
		if (state.factor !== 1) {
			return {
				action: { kind: 'speed', factor: 1, speed: rate },
				play: true,
				drift,
				state: { correcting: false, factor: 1, lastSpeedWriteAt: now, overSince },
			};
		}
		return { action: { kind: 'none' }, play: true, drift, state: { ...state, correcting, overSince } };
	}

	// Proportional: τ scaled by the room rate so the correction takes the same
	// wall time at 2x as at 1x (drift changes by rate·(factor−1) per wall s).
	const factor = clamp(1 - drift / (p.tauS * rate), 1 - p.maxFactorDev, 1 + p.maxFactorDev);
	const due =
		now - state.lastSpeedWriteAt >= p.speedWriteIntervalMs &&
		Math.abs(factor - state.factor) >= p.speedWriteMinDelta;
	if (!due) {
		return {
			action: { kind: 'speed', factor: state.factor, speed: null },
			play: true,
			drift,
			state: { ...state, correcting, overSince },
		};
	}
	return {
		action: { kind: 'speed', factor, speed: rate * factor },
		play: true,
		drift,
		state: { correcting, factor, lastSpeedWriteAt: now, overSince },
	};
}

/** What the `speed` observer stores: the room rate, never the product (§4.3). */
export function displayedSpeed(observedSpeed: number, syncFactor: number): number {
	return Math.round((observedSpeed / syncFactor) * 100) / 100;
}

/**
 * seekCost learned from where the seek LANDED rather than from how long it
 * took. S0.2 measured command→playback-restart at 70–100 ms on a local file,
 * yet seeking to `expected + 0.1` landed ~60 ms AHEAD on average: the
 * room-time cost of a seek is not its wall time. `landingDrift` is the drift
 * measured once playback restarted (positive = landed ahead, so the cost was
 * overestimated). Same EWMA/cap as {@link updateSeekCost}.
 */
export function updateSeekCostFromLanding(prev: number, landingDriftS: number, rate = 1, alpha = 0.3, capS = 8): number {
	if (!Number.isFinite(landingDriftS)) return prev;
	const effective = prev - landingDriftS / (rate > 0 ? rate : 1);
	return Math.max(0, Math.min(capS, prev + alpha * (effective - prev)));
}

/** EWMA update of a measured seek cost, capped (spec: cap 8 s). */
export function updateSeekCost(prev: number, measuredS: number, alpha = 0.3, capS = 8): number {
	if (!Number.isFinite(measuredS) || measuredS < 0) return prev;
	return Math.min(capS, prev + alpha * (measuredS - prev));
}

// ---------------------------------------------------------------------------
// 4.4 Buffering policy
// ---------------------------------------------------------------------------

export const BUFFER_PARAMS = {
	/** A guest is "stalled" after this long of continuous isLoading||isBuffering (ms). */
	stallReportMs: 3000,
	/** After this long waiting (ms) the host gets "continue without X / keep waiting". */
	waitLimitMs: 45000,
	/** Resume once each awaited peer has this much buffered ahead (s). */
	resumeAheadS: { mega: 10, local: 0 } as Record<PeerSource, number>,
};

/**
 * Where a member's copy is played from. Rooms are Mega-only (§10: Peer streaming
 * is out), `local` only exists for the seek-cost / cache maths.
 */
export type PeerSource = 'mega' | 'local';

/** Guest side: should this guest send `Report{stalled}` now? */
export function isStalled(
	stalledSince: number | null,
	roomPlaying: boolean,
	now: number,
	stallReportMs = BUFFER_PARAMS.stallReportMs
): boolean {
	return roomPlaying && stalledSince !== null && now - stalledSince > stallReportMs;
}

export interface PeerBufferState {
	id: string;
	/** Local instant the guest's isLoading||isBuffering started, or null. */
	stalledSince: number | null;
	/** Reported seconds buffered ahead. */
	bufferedAheadS: number;
	source: PeerSource;
	/** "Continue without X": excluded from the policy. */
	detached: boolean;
}

export interface RoomBufferState {
	playing: boolean;
	/** Peers the room paused for, empty when not waiting. */
	waitingFor: string[];
	/** When the room paused for them (ms), or null. */
	waitingSince: number | null;
}

export type RoomBufferDecision =
	| { kind: 'none' }
	| { kind: 'pause'; waitingFor: string[] }
	| { kind: 'wait'; waitingFor: string[]; overLimit: boolean }
	| { kind: 'resume' };

/**
 * Host side. The room waits for the slowest guest, with a limit:
 *  - playing and some attached guest stalled > 3 s → pause, wait for them;
 *  - waiting: resume when every awaited (still attached) guest has its
 *    `resumeAheadS` buffered; otherwise keep waiting, flagging `overLimit`
 *    once 45 s have passed so the UI can offer "continue without X".
 */
export function shouldPauseRoom(
	peers: PeerBufferState[],
	room: RoomBufferState,
	now: number,
	params: Partial<typeof BUFFER_PARAMS> = {}
): RoomBufferDecision {
	const p = { ...BUFFER_PARAMS, ...params };
	const attached = peers.filter((x) => !x.detached);

	if (room.waitingSince === null) {
		if (!room.playing) return { kind: 'none' };
		const stalled = attached
			.filter((x) => isStalled(x.stalledSince, true, now, p.stallReportMs))
			.map((x) => x.id);
		return stalled.length ? { kind: 'pause', waitingFor: stalled } : { kind: 'none' };
	}

	const awaited = attached.filter((x) => room.waitingFor.includes(x.id));
	const still = awaited
		.filter((x) => x.stalledSince !== null || x.bufferedAheadS < p.resumeAheadS[x.source])
		.map((x) => x.id);
	if (still.length === 0) return { kind: 'resume' };
	return { kind: 'wait', waitingFor: still, overLimit: now - room.waitingSince >= p.waitLimitMs };
}

// ---------------------------------------------------------------------------
// Host crawl guard (§9 S0.2, "unexplained 0.09× crawl")
// ---------------------------------------------------------------------------

export const CRAWL_PARAMS = {
	/** Compare the host's own progress over at least this window (ms). */
	windowMs: 1000,
	/** Progress below this fraction of the room rate counts as "not advancing". */
	minRatio: 0.5,
} as const;

/**
 * Host side: is the host's own `time-pos` advancing at less than half the room
 * rate? S0.2 saw both mpv instances crawl at 0.09× (possibly a window off the
 * active Space losing vsync); the guests would then extrapolate a position the
 * host never reaches. Flagging it as `hostBuffering` parks everyone on the
 * anchor instead. Inputs: two observations of the host's position (s) taken at
 * local instants (ms). Returns false when the window is too short to judge.
 */
export function isHostCrawling(
	prevPos: number,
	prevAt: number,
	pos: number,
	at: number,
	rate: number,
	p: { windowMs: number; minRatio: number } = CRAWL_PARAMS
): boolean {
	const dt = at - prevAt;
	if (!(dt >= p.windowMs) || !Number.isFinite(pos) || !Number.isFinite(prevPos)) return false;
	const advanced = pos - prevPos;
	const expected = ((rate > 0 ? rate : 1) * dt) / 1000;
	// A backwards jump is a seek, not a crawl.
	if (advanced < 0) return false;
	return advanced < p.minRatio * expected;
}
