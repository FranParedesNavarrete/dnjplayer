import { describe, it, expect } from 'vitest';
import { withFavorite, isFavoriteShortcut, setFavoriteOptimistic } from './favorites';

const key = (over: Partial<Parameters<typeof isFavoriteShortcut>[0]> = {}) => ({
	key: 'f',
	ctrlKey: false,
	metaKey: false,
	altKey: false,
	...over
});

describe('withFavorite', () => {
	it('adds and removes without mutating the input', () => {
		const a = new Set(['x']);
		const b = withFavorite(a, 'y', true);
		expect([...a]).toEqual(['x']);
		expect([...b].sort()).toEqual(['x', 'y']);
		expect([...withFavorite(b, 'x', false)]).toEqual(['y']);
	});
});

describe('isFavoriteShortcut', () => {
	it('accepts plain f', () => {
		expect(isFavoriteShortcut(key())).toBe(true);
		expect(isFavoriteShortcut(key({ key: 'F', shiftKey: true }))).toBe(true);
	});
	it('rejects modifiers, repeats and other keys', () => {
		expect(isFavoriteShortcut(key({ metaKey: true }))).toBe(false);
		expect(isFavoriteShortcut(key({ ctrlKey: true }))).toBe(false);
		expect(isFavoriteShortcut(key({ altKey: true }))).toBe(false);
		expect(isFavoriteShortcut(key({ repeat: true }))).toBe(false);
		expect(isFavoriteShortcut(key({ key: 'g' }))).toBe(false);
	});
});

describe('setFavoriteOptimistic', () => {
	function harness(initial: string[]) {
		let state = new Set(initial);
		return {
			get: () => state,
			opts: (on: boolean, persist: (on: boolean) => Promise<void>) => ({
				key: 'k',
				on,
				current: () => state,
				commit: (n: Set<string>) => {
					state = n;
				},
				persist
			})
		};
	}

	it('shows the target state before the write resolves and passes it to persist', async () => {
		const h = harness([]);
		let release!: () => void;
		let got: boolean | undefined;
		const p = setFavoriteOptimistic(
			h.opts(true, (on) => {
				got = on;
				return new Promise<void>((r) => (release = r));
			})
		);
		expect(h.get().has('k')).toBe(true);
		release();
		await p;
		expect(got).toBe(true);
		expect(h.get().has('k')).toBe(true);
	});

	it('is idempotent: repeating the same target never flips it back', async () => {
		const h = harness(['k']);
		await setFavoriteOptimistic(h.opts(true, async () => {}));
		await setFavoriteOptimistic(h.opts(true, async () => {}));
		expect(h.get().has('k')).toBe(true);
	});

	it('rolls back and rethrows when the write fails', async () => {
		const h = harness(['k']);
		await expect(
			setFavoriteOptimistic(h.opts(false, () => Promise.reject(new Error('db'))))
		).rejects.toThrow('db');
		expect(h.get().has('k')).toBe(true);
	});
});
