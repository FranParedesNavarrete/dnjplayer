import { describe, expect, it } from 'vitest';
import { NavigationTracker, relativeTarget } from './navigation';

describe('relativeTarget', () => {
	it('stays inside the queue', () => {
		expect(relativeTarget(0, 1, 3)).toBe(1);
		expect(relativeTarget(2, 1, 3)).toBeNull();
		expect(relativeTarget(0, -1, 3)).toBeNull();
		expect(relativeTarget(1, -1, 3)).toBe(0);
	});
});

describe('NavigationTracker', () => {
	it('the latest request wins', () => {
		const nav = new NavigationTracker();
		const a = nav.begin(1);
		const b = nav.begin(2);
		expect(nav.isLatest(a)).toBe(false);
		expect(nav.isLatest(b)).toBe(true);
	});

	it('n/n/n computes distinct targets from the pending one', () => {
		const nav = new NavigationTracker();
		const current = 4;
		const t1 = relativeTarget(nav.baseIndex(current), 1, 10)!;
		nav.begin(t1);
		const t2 = relativeTarget(nav.baseIndex(current), 1, 10)!;
		nav.begin(t2);
		const t3 = relativeTarget(nav.baseIndex(current), 1, 10)!;
		expect([t1, t2, t3]).toEqual([5, 6, 7]);
	});

	it('a superseded request finishing does not clear the pending target', () => {
		const nav = new NavigationTracker();
		const a = nav.begin(1);
		const b = nav.begin(2);
		nav.finish(a);
		expect(nav.inFlight).toBe(true);
		expect(nav.baseIndex(0)).toBe(2);
		nav.finish(b);
		expect(nav.inFlight).toBe(false);
		expect(nav.baseIndex(7)).toBe(7);
	});
});
