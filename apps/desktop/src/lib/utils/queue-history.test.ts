import { describe, expect, it } from 'vitest';
import {
	deriveQueueTitle,
	idsToPrune,
	isSavableQueue,
	itemFraction,
	parseSqlUtc,
	hashSignature,
	queueSignaturePayload,
	resumeIndex,
	summarizeProgress
} from './queue-history';
import type { PlaylistItem } from '$lib/types/player';

const mega = (path: string): PlaylistItem => ({ source: 'mega', path, name: path.split('/').pop()! });
const local = (path: string): PlaylistItem => ({
	source: 'local',
	path,
	name: path.split(/[\\/]/).pop()!
});

describe('queueSignaturePayload', () => {
	it('namespaces keys by source and keeps order', () => {
		expect(queueSignaturePayload([mega('/a/1.mkv'), local('/a/1.mkv')])).toBe(
			'8:/a/1.mkv15:file:///a/1.mkv'
		);
	});
	it('differs when order differs', () => {
		const a = mega('/a/1.mkv');
		const b = mega('/a/2.mkv');
		expect(queueSignaturePayload([a, b])).not.toBe(queueSignaturePayload([b, a]));
	});
	it('cannot be forged by a name containing separators', () => {
		expect(queueSignaturePayload([mega('/a\n/b')])).not.toBe(
			queueSignaturePayload([mega('/a'), mega('/b')])
		);
	});
});

describe('hashSignature', () => {
	it('is SHA-256 hex', async () => {
		expect(await hashSignature('abc')).toBe(
			'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad'
		);
	});
});

describe('isSavableQueue', () => {
	it('rejects single files', () => {
		expect(isSavableQueue([mega('/a')])).toBe(false);
		expect(isSavableQueue([mega('/a'), mega('/b')])).toBe(true);
	});
});

describe('deriveQueueTitle', () => {
	it('uses the shared folder name', () => {
		expect(deriveQueueTitle([mega('/Anime/Ippo/01.mkv'), mega('/Anime/Ippo/02.mkv')])).toBe('Ippo');
	});
	it('handles Windows paths', () => {
		expect(deriveQueueTitle([local('C:\\V\\Show\\1.mkv'), local('C:\\V\\Show\\2.mkv')])).toBe(
			'Show'
		);
	});
	it('falls back to the first name for mixed folders', () => {
		expect(deriveQueueTitle([mega('/a/1.mkv'), mega('/b/2.mkv')])).toBe('1.mkv');
	});
	it('falls back when the parent is the root', () => {
		expect(deriveQueueTitle([mega('/1.mkv'), mega('/2.mkv')])).toBe('1.mkv');
	});
	it('is empty for no items', () => {
		expect(deriveQueueTitle([])).toBe('');
	});
});

describe('idsToPrune', () => {
	const q = (id: number, updatedAt: string) => ({ id, updatedAt });
	it('keeps the newest N', () => {
		const rows = [q(1, '2026-01-01 10:00:00'), q(2, '2026-01-03 10:00:00'), q(3, '2026-01-02 10:00:00')];
		expect(idsToPrune(rows, 2)).toEqual([1]);
	});
	it('breaks ties by id', () => {
		expect(idsToPrune([q(1, 'x'), q(2, 'x')], 1)).toEqual([1]);
	});
	it('prunes nothing under the limit', () => {
		expect(idsToPrune([q(1, 'x')], 20)).toEqual([]);
	});
});

describe('itemFraction', () => {
	it('computes and clamps', () => {
		expect(itemFraction(30, 120)).toBe(0.25);
		expect(itemFraction(200, 120)).toBe(1);
		expect(itemFraction(null, 120)).toBeNull();
		expect(itemFraction(5, 0)).toBeNull();
	});
});

describe('summarizeProgress / resumeIndex', () => {
	it('reports episode k of N', () => {
		expect(summarizeProgress(2, 5, false)).toEqual({ episode: 3, total: 5, done: 2, finished: false });
	});
	it('finished counts everything done', () => {
		expect(summarizeProgress(4, 5, true).done).toBe(5);
	});
	it('clamps a stale index', () => {
		expect(summarizeProgress(9, 5, false).episode).toBe(5);
	});
	it('resume restarts a finished queue and clamps', () => {
		expect(resumeIndex(4, 5, true)).toBe(0);
		expect(resumeIndex(2, 5, false)).toBe(2);
		expect(resumeIndex(9, 5, false)).toBe(4);
	});
});

describe('parseSqlUtc', () => {
	it('reads datetime(now) as UTC', () => {
		expect(parseSqlUtc('2026-01-02 03:04:05').toISOString()).toBe('2026-01-02T03:04:05.000Z');
	});
});
