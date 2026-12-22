import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { MegaSession, MegaStatus } from '$lib/types/mega';
import { createSessionWatcher, MAX_UNKNOWN } from './session-watcher';

function status(session: MegaSession, installed = true): MegaStatus {
	return {
		installed,
		server_running: true,
		session,
		email: session === 'active' ? 'user@example.com' : null,
	};
}

/** Devuelve las respuestas en orden y repite la última. */
function setup(...answers: MegaStatus[]) {
	const check = vi.fn(async () => (answers.length > 1 ? answers.shift()! : answers[0]));
	const seen: MegaSession[] = [];
	const watcher = createSessionWatcher(check, (s) => seen.push(s.session));
	return { check, seen, watcher };
}

describe('createSessionWatcher', () => {
	beforeEach(() => void vi.useFakeTimers());
	afterEach(() => void vi.useRealTimers());

	it('waits for a session being restored instead of reporting a logout', async () => {
		const { check, seen, watcher } = setup(
			status('resuming'),
			status('resuming'),
			status('active')
		);
		await watcher.refresh();
		expect(seen).toEqual(['resuming']);
		await vi.advanceTimersByTimeAsync(60_000);
		expect(seen).toEqual(['resuming', 'resuming', 'active']);
		expect(check).toHaveBeenCalledTimes(3);
	});

	it('keeps waiting however long the restore takes', async () => {
		const { seen, watcher } = setup(status('resuming'));
		await watcher.refresh();
		await vi.advanceTimersByTimeAsync(10 * 60_000);
		expect(new Set(seen)).toEqual(new Set(['resuming']));
	});

	it.each([status('active'), status('none'), status('none', false)])(
		'stops at a definitive answer (%o)',
		async (answer) => {
			const { check, watcher } = setup(answer);
			await watcher.refresh();
			await vi.advanceTimersByTimeAsync(60_000);
			expect(check).toHaveBeenCalledTimes(1);
		}
	);

	it('offers the login only after several unanswered checks', async () => {
		const { check, seen, watcher } = setup(status('unknown'));
		await watcher.refresh();
		await vi.advanceTimersByTimeAsync(5 * 60_000);
		expect(check).toHaveBeenCalledTimes(MAX_UNKNOWN);
		expect(seen.slice(0, -1).every((s) => s === 'unknown')).toBe(true);
		expect(seen.at(-1)).toBe('none');
	});

	it('treats a rejected check as unknown and recovers', async () => {
		const seen: MegaSession[] = [];
		const check = vi
			.fn<() => Promise<MegaStatus>>()
			.mockRejectedValueOnce(new Error('ipc'))
			.mockResolvedValue(status('active'));
		await createSessionWatcher(check, (s) => seen.push(s.session)).refresh();
		await vi.advanceTimersByTimeAsync(60_000);
		expect(seen).toEqual(['unknown', 'active']);
	});

	it('ignores an answer that arrives after stop()', async () => {
		let answer!: (s: MegaStatus) => void;
		const apply = vi.fn();
		const watcher = createSessionWatcher(() => new Promise((r) => (answer = r)), apply);
		const pending = watcher.refresh();
		watcher.stop();
		answer(status('active'));
		await pending;
		expect(apply).not.toHaveBeenCalled();
	});
});
