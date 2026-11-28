import { describe, expect, it } from 'vitest';
import {
	basenameNfc,
	bestCalibration,
	calibrationOffsetMs,
	contentKey,
	createPublishCoalescer,
	decideMatch,
	extensionOf,
	guestRequestAllowed,
	freezeState,
	guestStateFor,
	isSameMegaItem,
	isStaleItemError,
	mergePublishReason,
	speedToRestore,
	isPositionJump,
	megaContentFrom,
	normalizeName,
	perfMsToRoomUs,
	readyGateDone,
	roomUsToPerfMs,
	type GateReport,
	type GuestStateInput
} from './room-logic';
import type { HostStateIn, MegaMatch } from '$lib/types/room';

const NFD_E = 'e\u0301'; // "é" as two code points

describe('normalizeName', () => {
	it('NFC, lower case, collapsed and trimmed whitespace', () => {
		expect(normalizeName(`  Caf${NFD_E}   Ep 01.MKV `)).toBe('café ep 01.mkv');
	});
	it('NFD and NFC forms compare equal', () => {
		expect(normalizeName(`Pok${NFD_E}mon.mkv`)).toBe(normalizeName('Pokémon.mkv'));
	});
	it('tabs and newlines count as whitespace', () => {
		expect(normalizeName('a\t\nb')).toBe('a b');
	});
});

describe('descriptor helpers', () => {
	it('basename handles both separators and NFC', () => {
		expect(basenameNfc('/Anime/Ippo/01.mkv')).toBe('01.mkv');
		expect(basenameNfc('C:\\Videos\\a.mkv')).toBe('a.mkv');
		expect(basenameNfc(`/x/Caf${NFD_E}.mkv`)).toBe('Café.mkv');
		expect(basenameNfc('/trailing/')).toBe('trailing');
	});
	it('extension: lower case, none for dotfiles or bare names', () => {
		expect(extensionOf('a.MKV')).toBe('mkv');
		expect(extensionOf('.hidden')).toBe('');
		expect(extensionOf('noext')).toBe('');
		expect(extensionOf('dot.')).toBe('');
	});
	it('megaContentFrom never carries the path', () => {
		const c = megaContentFrom({ name: 'Ep 01.mkv', size: 123, mtimeUtc: 1700000000 }, '/Shared/someone@mail.com/Ep 01.mkv');
		expect(c).toEqual({ kind: 'mega', name: 'Ep 01.mkv', size: 123, mtimeUtc: 1700000000, ext: 'mkv' });
		expect(JSON.stringify(c)).not.toContain('mail.com');
	});
	it('megaContentFrom falls back to the basename and strips separators', () => {
		expect(megaContentFrom({ name: '', size: 1, mtimeUtc: null }, '/a/b.mp4').name).toBe('b.mp4');
		expect(megaContentFrom({ name: 'a/b.mp4', size: 1, mtimeUtc: null }, '/x').name).toBe('a_b.mp4');
	});
	it('contentKey ignores name normalization differences', () => {
		expect(contentKey({ name: `Caf${NFD_E}.mkv`, size: 5 })).toBe(contentKey({ name: 'CAFÉ.mkv', size: 5 }));
		expect(contentKey({ name: 'a', size: 5 })).not.toBe(contentKey({ name: 'a', size: 6 }));
	});
});

describe('decideMatch', () => {
	const m = (path: string, name: string, size = 100): MegaMatch => ({ path, name, size, mtimeUtc: null });
	const wanted = { name: 'Ippo 01.mkv', size: 100 };

	it('empty → none', () => {
		expect(decideMatch(wanted, [])).toEqual({ status: 'none', chosen: null });
	});
	it('exactly one with the same normalized name → found', () => {
		const one = m('/a/ippo  01.MKV', 'ippo  01.MKV');
		expect(decideMatch(wanted, [one])).toEqual({ status: 'found', chosen: one });
	});
	it('one name match among same-size others → found', () => {
		const hit = m('/a/Ippo 01.mkv', 'Ippo 01.mkv');
		expect(decideMatch(wanted, [m('/b/other.mkv', 'other.mkv'), hit]).chosen).toBe(hit);
	});
	it('two with the same name → ambiguous', () => {
		const d = decideMatch(wanted, [m('/a/Ippo 01.mkv', 'Ippo 01.mkv'), m('/b/Ippo 01.mkv', 'Ippo 01.mkv')]);
		expect(d).toEqual({ status: 'ambiguous', chosen: null });
	});
	it('only different names (same size) → ambiguous', () => {
		expect(decideMatch(wanted, [m('/a/x.mkv', 'x.mkv')]).status).toBe('ambiguous');
	});
	it('a name match of a different size does not count', () => {
		expect(decideMatch(wanted, [m('/a/Ippo 01.mkv', 'Ippo 01.mkv', 99)]).status).toBe('ambiguous');
	});
});

describe('guestRequestAllowed', () => {
	it('none blocks everything', () => {
		for (const k of ['toggle_pause', 'seek', 'next', 'prev'] as const) expect(guestRequestAllowed('none', k)).toBe(false);
	});
	it('playpause allows only toggle_pause', () => {
		expect(guestRequestAllowed('playpause', 'toggle_pause')).toBe(true);
		expect(guestRequestAllowed('playpause', 'seek')).toBe(false);
		expect(guestRequestAllowed('playpause', 'next')).toBe(false);
	});
	it('full allows everything', () => {
		for (const k of ['toggle_pause', 'seek', 'next', 'prev'] as const) expect(guestRequestAllowed('full', k)).toBe(true);
	});
});

describe('readyGateDone', () => {
	const reports = (entries: [string, GateReport][]) => new Map(entries);
	it('no guests → done at once', () => {
		expect(readyGateDone([], new Map(), 3, 0, 0)).toBe(true);
	});
	it('waits until every awaited guest is ready for THIS item', () => {
		const r = reports([['a', { itemSeq: 3, state: 'ready' }], ['b', { itemSeq: 2, state: 'ready' }]]);
		expect(readyGateDone(['a', 'b'], r, 3, 0, 1000)).toBe(false);
		r.set('b', { itemSeq: 3, state: 'paused' });
		expect(readyGateDone(['a', 'b'], r, 3, 0, 1000)).toBe(true);
	});
	it('loading / stalled keeps waiting; no_content does not block', () => {
		expect(readyGateDone(['a'], reports([['a', { itemSeq: 1, state: 'loading' }]]), 1, 0, 1)).toBe(false);
		expect(readyGateDone(['a'], reports([['a', { itemSeq: 1, state: 'no_content' }]]), 1, 0, 1)).toBe(true);
	});
	it('times out at 20 s', () => {
		expect(readyGateDone(['a'], new Map(), 1, 1000, 20_999)).toBe(false);
		expect(readyGateDone(['a'], new Map(), 1, 1000, 21_000)).toBe(true);
	});
});

describe('clock calibration', () => {
	it('takes the midpoint of the round trip', () => {
		// perf 100 → 110, Rust answered 5_000_000 µs (5000 ms) → offset 5000 − 105
		expect(calibrationOffsetMs(100, 110, 5_000_000)).toBe(4895);
	});
	it('keeps the smallest round trip and skips garbage', () => {
		const best = bestCalibration([
			{ rttMs: 4, offsetMs: 10 },
			{ rttMs: 0.5, offsetMs: 12 },
			{ rttMs: NaN, offsetMs: 0 },
			{ rttMs: -1, offsetMs: 0 }
		]);
		expect(best).toEqual({ rttMs: 0.5, offsetMs: 12 });
		expect(bestCalibration([])).toBeNull();
	});
	it('round-trips between the two clocks', () => {
		const off = 4895.25;
		expect(roomUsToPerfMs(perfMsToRoomUs(1234.5, off), off)).toBeCloseTo(1234.5, 3);
		expect(Number.isInteger(perfMsToRoomUs(1.23456, off))).toBe(true);
	});
});

describe('guestStateFor', () => {
	const base: GuestStateInput = { loading: false, noContent: false, error: false, stalled: false, readyWaiting: false, paused: false };
	it('priority: error > no_content > loading > stalled > ready > paused/playing', () => {
		expect(guestStateFor({ ...base, error: true, loading: true })).toBe('error');
		expect(guestStateFor({ ...base, noContent: true, loading: true })).toBe('no_content');
		expect(guestStateFor({ ...base, loading: true, stalled: true })).toBe('loading');
		expect(guestStateFor({ ...base, stalled: true, readyWaiting: true })).toBe('stalled');
		expect(guestStateFor({ ...base, readyWaiting: true, paused: true })).toBe('ready');
		expect(guestStateFor({ ...base, paused: true })).toBe('paused');
		expect(guestStateFor(base)).toBe('playing');
	});
});

describe('isPositionJump', () => {
	it('more than 1.5 s off the extrapolation is a seek', () => {
		expect(isPositionJump(100, 101.4)).toBe(false);
		expect(isPositionJump(100, 101.6)).toBe(true);
		expect(isPositionJump(100, 90)).toBe(true);
	});
});

describe('createPublishCoalescer', () => {
	function harness() {
		let t = 0;
		const timers: { at: number; fn: () => void; id: number }[] = [];
		let nextId = 1;
		const sent: { at: number; reason: string }[] = [];
		const c = createPublishCoalescer({
			now: () => t,
			setTimer: (fn, ms) => {
				const id = nextId++;
				timers.push({ at: t + ms, fn, id });
				return id;
			},
			clearTimer: (id) => {
				const i = timers.findIndex((x) => x.id === id);
				if (i >= 0) timers.splice(i, 1);
			},
			send: (reason) => sent.push({ at: t, reason })
		});
		const advance = (to: number) => {
			for (;;) {
				const due = timers.filter((x) => x.at <= to).sort((a, b) => a.at - b.at)[0];
				if (!due) break;
				timers.splice(timers.indexOf(due), 1);
				t = due.at;
				due.fn();
			}
			t = to;
		};
		return { c, sent, advance, now: () => t };
	}

	it('first request leads, a burst collapses into one trailing send', () => {
		const h = harness();
		h.c.request('seek');
		h.advance(10);
		h.c.request('seek');
		h.advance(20);
		h.c.request('pause');
		expect(h.sent).toEqual([{ at: 0, reason: 'seek' }]);
		h.advance(100);
		expect(h.sent).toEqual([
			{ at: 0, reason: 'seek' },
			{ at: 100, reason: 'pause' }
		]);
	});

	it('a held seek survives a later tick', () => {
		const h = harness();
		h.c.request('tick');
		h.advance(5);
		h.c.request('seek');
		h.advance(6);
		h.c.request('tick');
		h.advance(200);
		expect(h.sent.map((s) => s.reason)).toEqual(['tick', 'seek']);
	});

	it('never exceeds ~10 sends per second under a 3-per-10ms burst', () => {
		const h = harness();
		for (let ms = 0; ms < 1000; ms += 10) {
			h.advance(ms);
			h.c.request('seek');
			h.c.request('seek');
			h.c.request('tick');
		}
		h.advance(1200);
		expect(h.sent.filter((s) => s.at < 1000).length).toBeLessThanOrEqual(11);
		expect(h.sent.length).toBeGreaterThanOrEqual(10);
	});

	it('cancel drops the held state', () => {
		const h = harness();
		h.c.request('seek');
		h.advance(1);
		h.c.request('seek');
		h.c.cancel();
		h.advance(500);
		expect(h.sent).toHaveLength(1);
		h.c.request('play');
		expect(h.sent).toHaveLength(2);
	});

	it('mergePublishReason keeps the significant reason over a tick', () => {
		expect(mergePublishReason('seek', 'tick')).toBe('seek');
		expect(mergePublishReason('seek', 'pause')).toBe('pause');
		expect(mergePublishReason(null, 'tick')).toBe('tick');
	});
});

describe('freezeState', () => {
	const base: HostStateIn = {
		itemSeq: 3,
		anchorPosMs: 10_000,
		anchorLocalUs: 1_000_000,
		rate: 2,
		paused: false,
		hostBuffering: false,
		reason: 'tick'
	};
	it('advances a playing state to now and pauses it on the same item', () => {
		const f = freezeState(base, 2_000_000);
		expect(f).toMatchObject({ itemSeq: 3, anchorPosMs: 12_000, anchorLocalUs: 2_000_000, paused: true, reason: 'pause' });
	});
	it('does not move a paused or buffering state', () => {
		expect(freezeState({ ...base, paused: true }, 5_000_000).anchorPosMs).toBe(10_000);
		expect(freezeState({ ...base, hostBuffering: true }, 5_000_000).anchorPosMs).toBe(10_000);
	});
});

describe('isSameMegaItem / isStaleItemError / speedToRestore', () => {
	it('same Mega path is a retry, anything else is a new item', () => {
		expect(isSameMegaItem('/a/b.mkv', { source: 'mega', path: '/a/b.mkv' })).toBe(true);
		expect(isSameMegaItem('/a/b.mkv', { source: 'mega', path: '/a/c.mkv' })).toBe(false);
		expect(isSameMegaItem('/a/b.mkv', { source: 'local', path: '/a/b.mkv' })).toBe(false);
		expect(isSameMegaItem(null, { source: 'mega', path: '/a/b.mkv' })).toBe(false);
	});
	it('recognises the stale_item error from Rust', () => {
		expect(isStaleItemError('stale_item: that item is no longer the current one')).toBe(true);
		expect(isStaleItemError(new Error('stale_item: x'))).toBe(true);
		expect(isStaleItemError('not_in_room: x')).toBe(false);
	});
	it('restores the pre-join speed only when it changed', () => {
		expect(speedToRestore(1, 1.5)).toBe(1);
		expect(speedToRestore(1.25, 1.25)).toBeNull();
		expect(speedToRestore(null, 2)).toBeNull();
		expect(speedToRestore(0, 2)).toBeNull();
	});
});
