// Ported from the S0.2 spike (spikes/rooms/sync/sync.test.ts, node:test) to Vitest.
// Every case is kept; the Peer source is gone (§10), so the "resume thresholds"
// case compares Mega against local instead.
import { describe, expect, test } from 'vitest';
import {
	ClockOffsetEstimator,
	clockSample,
	decideCorrection,
	displayedSpeed,
	expectedPosition,
	INITIAL_CORRECTION_STATE,
	isHostCrawling,
	isStalled,
	isTargetCached,
	localPosition,
	shouldPauseRoom,
	updateSeekCost,
	updateSeekCostFromLanding,
	type CorrectionInput,
	type CorrectionState,
	type HostState,
	type PeerBufferState,
} from './sync';

const near = (a: number, b: number, eps = 1e-9) =>
	expect(Math.abs(a - b), `${a} !≈ ${b} (eps ${eps})`).toBeLessThanOrEqual(eps);

const HOST: HostState = { anchorPos: 100, anchorLocal: 0, rate: 1, paused: false, hostBuffering: false };

/** Build an input where the guest sits exactly `drift` s off at `now`. */
function input(drift: number, over: Partial<CorrectionInput> = {}): CorrectionInput {
	const now = over.now ?? 10_000;
	const host = over.host ?? HOST;
	const expected = expectedPosition(host, now);
	return {
		now,
		host,
		local: { pos: expected + drift, tObs: now, effectiveSpeed: host.rate, playing: true },
		localBusy: false,
		isLocalFile: true,
		bufferedUntil: null,
		seekCost: { cached: 0.1, uncached: 2 },
		state: INITIAL_CORRECTION_STATE,
		// Isolate each rule: no seek confirmation, no stale-anchor guard (the
		// fixture's anchor is 10 s old). Tests of those rules pass their own params.
		params: { hardSeekConfirmMs: 0, staleAnchorMs: Infinity },
		...over,
	};
}

describe('clock offset', () => {
	test('sample maths: symmetric path gives the exact offset', () => {
		// host = guest + 500; 10 ms each way; 2 ms processing
		const s = clockSample({ t0: 0, t1: 510, t2: 512, t3: 22 });
		near(s.rtt, 20);
		near(s.offset, 500);
	});

	test('min-RTT filter is robust to asymmetric jitter', () => {
		// True offset 1234 ms. Uplink 5 ms + 0..60 ms of queuing, downlink 5 ms
		// fixed: every queued sample is biased by +q/2.
		const est = new ClockOffsetEstimator();
		let t = 0;
		const qs = [40, 55, 0.5, 30, 60, 45, 20, 50, 35, 58];
		for (const q of qs) {
			const up = 5 + q;
			const down = 5;
			const t0 = t;
			const t1 = t0 + up + 1234;
			const t2 = t1 + 1;
			const t3 = t2 - 1234 + down;
			est.add(clockSample({ t0, t1, t2, t3 }));
			t += 1000;
		}
		// Naive mean would be ~+19 ms off; min-RTT keeps it near the q=0.5 sample.
		const naive = 1234 + qs.reduce((a, q) => a + q / 2, 0) / qs.length;
		expect(naive - 1234 > 15).toBe(true);
		expect(Math.abs(est.offset! - 1234) < 5, `offset ${est.offset}`).toBe(true);
	});

	test('rejects samples with rtt > 3 × rtt_min', () => {
		const est = new ClockOffsetEstimator();
		est.add({ rtt: 20, offset: 100 });
		const r = est.add({ rtt: 61, offset: 100 });
		expect(r.accepted).toBe(false);
		expect(est.add({ rtt: 59, offset: 100 }).accepted).toBe(true);
	});

	test('rtt floor: sub-ms loopback rtt_min does not reject everything', () => {
		const est = new ClockOffsetEstimator();
		est.add({ rtt: 0.1, offset: 7 });
		expect(est.add({ rtt: 2, offset: 7 }).accepted).toBe(true);
	});

	test('EWMA smooths a step of the min-RTT sample (after the burst)', () => {
		const est = new ClockOffsetEstimator({ alpha: 0.3, window: 2 });
		est.add({ rtt: 10, offset: 0 });
		est.add({ rtt: 10, offset: 0 });
		est.add({ rtt: 5, offset: 20 }); // new minimum, 20 ms away
		near(est.offset!, 6); // 0 + 0.3 × 20
	});

	test('during the initial burst the min-RTT sample is used directly', () => {
		const est = new ClockOffsetEstimator();
		est.add({ rtt: 10, offset: 0 });
		est.add({ rtt: 5, offset: 20 });
		near(est.offset!, 20);
	});

	test('clock jump > 50 ms resets after confirmation', () => {
		const est = new ClockOffsetEstimator();
		for (let i = 0; i < 4; i++) est.add({ rtt: 10, offset: 0 });
		const first = est.add({ rtt: 10, offset: 900 });
		expect(first.reset).toBe(false);
		near(est.offset!, 0); // a single outlier does not move it
		const second = est.add({ rtt: 10, offset: 900 });
		expect(second.reset).toBe(true);
		near(est.offset!, 900);
	});
});

describe('expectedPosition / localPosition', () => {
	test('extrapolates at rate 1', () => {
		near(expectedPosition(HOST, 2500), 102.5);
	});
	test('extrapolates with rate ≠ 1', () => {
		near(expectedPosition({ ...HOST, rate: 1.5 }, 2000), 103);
		near(expectedPosition({ ...HOST, rate: 0.5 }, 2000), 101);
	});
	test('frozen when paused or host_buffering', () => {
		expect(expectedPosition({ ...HOST, paused: true }, 9999)).toBe(100);
		expect(expectedPosition({ ...HOST, hostBuffering: true }, 9999)).toBe(100);
	});
	test('local extrapolation uses the effective speed, only while playing', () => {
		const o = { pos: 50, tObs: 1000, effectiveSpeed: 1.04, playing: true };
		near(localPosition(o, 2000), 51.04);
		expect(localPosition({ ...o, playing: false }, 2000)).toBe(50);
	});
});

describe('decideCorrection: dead band and hysteresis', () => {
	test('spec values (enter 200 / exit 60) still selectable via params', () => {
		const params = { hardSeekConfirmMs: 0, staleAnchorMs: Infinity, deadBandEnterS: 0.2, deadBandExitS: 0.06 };
		expect(decideCorrection(input(0.15, { params })).action.kind).toBe('none');
		expect(decideCorrection(input(0.2, { params })).state.correcting).toBe(true);
	});

	test('inside the dead band nothing happens', () => {
		const d = decideCorrection(input(0.025));
		expect(d.action.kind).toBe('none');
		expect(d.state.correcting).toBe(false);
	});

	test('between exit and enter, idle stays idle', () => {
		const d = decideCorrection(input(0.09));
		expect(d.action.kind).toBe('none');
		expect(d.state.correcting).toBe(false);
	});

	test('enters at 100 ms', () => {
		const d = decideCorrection(input(0.1001)); // 100 + 0.1 − 100 is 0.0999… in floats
		expect(d.state.correcting).toBe(true);
		expect(d.action.kind).toBe('speed');
	});

	test('once correcting, keeps correcting down to 30 ms', () => {
		const s: CorrectionState = { correcting: true, factor: 0.98, lastSpeedWriteAt: 0, overSince: null };
		const d = decideCorrection(input(0.05, { state: s }));
		expect(d.state.correcting).toBe(true);
		expect(d.action.kind).toBe('speed');
	});

	test('leaves under 30 ms and resets speed immediately, bypassing throttle', () => {
		const now = 10_000;
		const s: CorrectionState = { correcting: true, factor: 0.995, lastSpeedWriteAt: now - 10, overSince: null };
		const d = decideCorrection(input(0.02, { state: s, now }));
		expect(d.state.correcting).toBe(false);
		expect(d.action).toEqual({ kind: 'speed', factor: 1, speed: 1 });
	});

	test('negative drift (guest behind) speeds up', () => {
		const d = decideCorrection(input(-0.24));
		expect(d.action.kind).toBe('speed');
		if (d.action.kind === 'speed') near(d.action.factor, 1 + 0.24 / 8);
	});
});

describe('decideCorrection: factor clamp and write rate', () => {
	test('clamped to 0.96 when far ahead', () => {
		const d = decideCorrection(input(0.9));
		expect(d.action.kind).toBe('speed');
		if (d.action.kind === 'speed') near(d.action.factor, 0.96);
	});
	test('clamped to 1.04 when far behind', () => {
		const d = decideCorrection(input(-0.9));
		if (d.action.kind === 'speed') near(d.action.factor, 1.04);
		else expect.fail('expected speed');
	});
	test('at most one write per second', () => {
		const now = 10_000;
		const s: CorrectionState = { correcting: true, factor: 1.04, lastSpeedWriteAt: now - 500, overSince: null };
		const d = decideCorrection(input(-0.2, { state: s, now }));
		expect(d.action).toEqual({ kind: 'speed', factor: 1.04, speed: null });
	});
	test('no write when the factor moved < 0.005', () => {
		const s: CorrectionState = { correcting: true, factor: 1.025, lastSpeedWriteAt: 0, overSince: null };
		const d = decideCorrection(input(-0.21, { state: s })); // wants 1.02625
		expect(d.action.kind === 'speed' && d.action.speed).toBe(null);
	});
	test('speed written is roomRate × factor; display divides it back', () => {
		const host = { ...HOST, rate: 1.5 };
		const d = decideCorrection(input(-0.6, { host }));
		expect(d.action.kind).toBe('speed');
		if (d.action.kind === 'speed') {
			// τ scaled by rate: 1 + 0.6 / (8 × 1.5) = 1.05 → clamped 1.04
			near(d.action.factor, 1.04);
			near(d.action.speed!, 1.56);
			expect(displayedSpeed(d.action.speed!, d.action.factor)).toBe(1.5);
		}
	});
	test('τ is scaled by the room rate (rate ≠ 1)', () => {
		const d = decideCorrection(input(0.3, { host: { ...HOST, rate: 2 } }));
		if (d.action.kind === 'speed') near(d.action.factor, 1 - 0.3 / 16);
		else expect.fail('expected speed');
	});
});

describe('decideCorrection: hard seek', () => {
	test('local file: seeks at 1 s', () => {
		expect(decideCorrection(input(0.99)).action.kind).toBe('speed');
		const d = decideCorrection(input(1.0));
		expect(d.action.kind).toBe('seek');
		if (d.action.kind === 'seek') expect(d.action.cached).toBe(true);
	});

	test('remote, target in cache: seeks at 1 s', () => {
		// guest behind by 1.5 s, cache reaches well past the target
		const d = decideCorrection(input(-1.5, { isLocalFile: false, bufferedUntil: 200 }));
		expect(d.action.kind).toBe('seek');
		if (d.action.kind === 'seek') expect(d.action.cached).toBe(true);
	});

	test('remote, target outside cache: no seek until 3 s', () => {
		const opts = { isLocalFile: false, bufferedUntil: 101 } as const; // cache ends right here
		const a = decideCorrection(input(-2.5, opts));
		expect(a.action.kind).toBe('speed');
		const b = decideCorrection(input(-3.0, opts));
		expect(b.action.kind).toBe('seek');
		if (b.action.kind === 'seek') expect(b.action.cached).toBe(false);
	});

	test('remote, backward target within 10 s counts as cached', () => {
		const d = decideCorrection(input(1.5, { isLocalFile: false, bufferedUntil: null }));
		expect(d.action.kind).toBe('seek');
		if (d.action.kind === 'seek') expect(d.action.cached).toBe(true);
	});

	test('cache predicate edges', () => {
		expect(isTargetCached(105, 100, 106, false)).toBe(true);
		expect(isTargetCached(105.5, 100, 106, false)).toBe(false); // 1 s margin
		expect(isTargetCached(89, 100, null, false)).toBe(false); // > 10 s back
		expect(isTargetCached(1e6, 0, null, true)).toBe(true); // local
	});

	test('target is compensated by seekCost (cached)', () => {
		const d = decideCorrection(input(-1.2));
		if (d.action.kind !== 'seek') return expect.fail('expected seek');
		near(d.action.target, expectedPosition(HOST, 10_000) + 0.1);
	});

	test('target is compensated by seekCost (uncached), × rate', () => {
		const host = { ...HOST, rate: 1.5 };
		const d = decideCorrection(input(-4, { host, isLocalFile: false, bufferedUntil: 0 }));
		if (d.action.kind !== 'seek') return expect.fail('expected seek');
		near(d.action.target, expectedPosition(host, 10_000) + 1.5 * 2);
		expect(d.action.speed).toBe(1.5);
		expect(d.state.factor).toBe(1);
	});

	test('hard seek needs the condition to hold for 500 ms (default params)', () => {
		const params = { staleAnchorMs: Infinity };
		const a = decideCorrection(input(-1.5, { now: 10_000, params }));
		expect(a.action.kind).toBe('speed'); // speed band works meanwhile
		expect(a.state.overSince).toBe(10_000);
		const b = decideCorrection(input(-1.5, { now: 10_300, params, state: a.state }));
		expect(b.action.kind).toBe('speed');
		const c = decideCorrection(input(-1.5, { now: 10_500, params, state: b.state }));
		expect(c.action.kind).toBe('seek');
		expect(c.state.overSince).toBe(null);
	});

	test('a one-off phantom drift does not seek', () => {
		const params = { staleAnchorMs: Infinity };
		const a = decideCorrection(input(1.03, { now: 10_000, params }));
		const b = decideCorrection(input(0.12, { now: 10_040, params, state: a.state }));
		expect(b.state.overSince).toBe(null);
		const c = decideCorrection(input(0.12, { now: 10_600, params, state: b.state }));
		expect(c.action.kind).not.toBe('seek');
	});

	test('no decision while the guest is seeking / rebuffering', () => {
		const d = decideCorrection(input(-5, { localBusy: true }));
		expect(d.action.kind).toBe('none');
	});
});

describe('decideCorrection: paused / host_buffering', () => {
	test('host_buffering: hold at anchor, snap if > 100 ms away', () => {
		const host = { ...HOST, hostBuffering: true };
		const d = decideCorrection(input(0, { host, local: { pos: 100.5, tObs: 10_000, effectiveSpeed: 1, playing: true } }));
		expect(d.action).toEqual({ kind: 'hold', pause: true, seekTo: 100 });
		expect(d.play).toBe(false);
		expect(d.state.factor).toBe(1);
	});
	test('stale anchor (> 2.5 s, host stopped reporting) is treated as host_buffering', () => {
		const host = { ...HOST, anchorLocal: 0 };
		const fresh = decideCorrection(input(0, { host, now: 2400, params: {} }));
		expect(fresh.action.kind).not.toBe('hold');
		const stale = decideCorrection(input(0, { host, now: 2600, params: {} }));
		expect(stale.action.kind).toBe('hold');
	});
	test('paused within 100 ms: hold without seeking', () => {
		const host = { ...HOST, paused: true };
		const d = decideCorrection(input(0, { host, local: { pos: 100.05, tObs: 10_000, effectiveSpeed: 1, playing: false } }));
		expect(d.action).toEqual({ kind: 'hold', pause: true, seekTo: null });
	});
});

describe('shouldPauseRoom', () => {
	const peer = (o: Partial<PeerBufferState> = {}): PeerBufferState => ({
		id: 'x', stalledSince: null, bufferedAheadS: 0, source: 'mega', detached: false, ...o,
	});
	const playing = { playing: true, waitingFor: [], waitingSince: null };

	test('stall of 3 s or less does not pause; just over does', () => {
		expect(shouldPauseRoom([peer({ stalledSince: 0 })], playing, 3000).kind).toBe('none');
		expect(shouldPauseRoom([peer({ stalledSince: 0 })], playing, 3001)).toEqual({
			kind: 'pause', waitingFor: ['x'],
		});
	});
	test('guest-side report only while the room plays', () => {
		expect(isStalled(0, false, 10_000)).toBe(false);
		expect(isStalled(0, true, 10_000)).toBe(true);
	});
	test('detached guests are ignored', () => {
		expect(shouldPauseRoom([peer({ stalledSince: 0, detached: true })], playing, 9000).kind).toBe('none');
	});
	test('waiting: keeps waiting, flags overLimit at 45 s', () => {
		const room = { playing: false, waitingFor: ['x'], waitingSince: 1000 };
		const p = [peer({ bufferedAheadS: 4 })];
		expect(shouldPauseRoom(p, room, 45_999)).toEqual({ kind: 'wait', waitingFor: ['x'], overLimit: false });
		expect(shouldPauseRoom(p, room, 46_000)).toEqual({ kind: 'wait', waitingFor: ['x'], overLimit: true });
	});
	test('resumes when every awaited peer has its threshold (mega 10 s)', () => {
		const room = { playing: false, waitingFor: ['a', 'b'], waitingSince: 0 };
		const a = peer({ id: 'a', bufferedAheadS: 10 });
		const b = peer({ id: 'b', bufferedAheadS: 9.5 });
		expect(shouldPauseRoom([a, b], room, 5000).kind).toBe('wait');
		expect(shouldPauseRoom([a, { ...b, bufferedAheadS: 10 }], room, 5000).kind).toBe('resume');
	});
	test('a still-stalled peer keeps the room waiting whatever it reports buffered', () => {
		const room = { playing: false, waitingFor: ['x'], waitingSince: 0 };
		expect(shouldPauseRoom([peer({ stalledSince: 0, bufferedAheadS: 30 })], room, 5000).kind).toBe('wait');
	});
	test('"continue without X" (detach) releases the room', () => {
		const room = { playing: false, waitingFor: ['x'], waitingSince: 0 };
		expect(shouldPauseRoom([peer({ detached: true })], room, 50_000).kind).toBe('resume');
	});
});

describe('seekCost EWMA', () => {
	test('landing-based: landed ahead → cost was overestimated', () => {
		near(updateSeekCostFromLanding(0.1, 0.06), 0.1 + 0.3 * (0.04 - 0.1));
		near(updateSeekCostFromLanding(0.1, -0.05), 0.1 + 0.3 * 0.05);
		expect(updateSeekCostFromLanding(0.01, 1)).toBe(0); // floor
	});
	test('moves by α and caps at 8 s', () => {
		near(updateSeekCost(2, 4), 2.6);
		expect(updateSeekCost(7.9, 100)).toBe(8);
		expect(updateSeekCost(2, NaN)).toBe(2);
	});
});

describe('isHostCrawling', () => {
	test('normal progress is not a crawl', () => {
		expect(isHostCrawling(100, 0, 101, 1000, 1)).toBe(false);
	});
	test('advancing at 0.09x is a crawl', () => {
		expect(isHostCrawling(100, 0, 100.09, 1000, 1)).toBe(true);
	});
	test('the threshold scales with the room rate', () => {
		expect(isHostCrawling(100, 0, 100.8, 1000, 2)).toBe(true);
		expect(isHostCrawling(100, 0, 101.2, 1000, 2)).toBe(false);
	});
	test('too short a window, or a backwards seek, never counts', () => {
		expect(isHostCrawling(100, 0, 100, 500, 1)).toBe(false);
		expect(isHostCrawling(100, 0, 50, 2000, 1)).toBe(false);
	});
});
