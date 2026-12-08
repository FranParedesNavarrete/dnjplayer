// Pure logic behind the persistent queue history (see queue-history-service.ts
// for the DB side and migration 007 for the schema).

import type { PlaylistItem } from '$lib/types/player';
import { toDbKey } from '$lib/utils/source-key';

/** How many saved queues are kept; older ones are pruned. */
export const MAX_SAVED_QUEUES = 20;

/** A queue needs at least this many items to be worth saving. */
export const MIN_QUEUE_ITEMS = 2;

export function isSavableQueue(items: readonly unknown[]): boolean {
	return items.length >= MIN_QUEUE_ITEMS;
}

/** Stored keys of a queue's items, in order (constraint 3: always via toDbKey). */
export function queueKeys(items: readonly PlaylistItem[]): string[] {
	return items.map((i) => toDbKey(i.source, i.path));
}

/**
 * Canonical text of a queue's identity: the ordered keys, each length-prefixed so
 * no filename (newline included) can make two different queues collide. Same
 * items in the same order is the same queue.
 */
export function queueSignaturePayload(items: readonly PlaylistItem[]): string {
	return queueKeys(items)
		.map((k) => `${k.length}:${k}`)
		.join('');
}

/** SHA-256 hex of a signature payload: what is stored in `saved_queues.signature`. */
export async function hashSignature(payload: string): Promise<string> {
	const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(payload));
	return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, '0')).join('');
}

/** Directory part of a Mega (`/`) or local (`/` or `\`) path, or '' if none. */
function parentDir(path: string): string {
	const i = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
	return i > 0 ? path.slice(0, i) : '';
}

function lastSegment(dir: string): string {
	const parts = dir.split(/[\\/]/).filter(Boolean);
	return parts[parts.length - 1] ?? '';
}

/**
 * Display title: the folder name when every item lives in the same folder (the
 * usual "season folder" queue), otherwise the first item's name.
 */
export function deriveQueueTitle(items: readonly PlaylistItem[]): string {
	if (items.length === 0) return '';
	const dir = parentDir(items[0].path);
	if (dir && items.every((i) => parentDir(i.path) === dir)) {
		const name = lastSegment(dir);
		if (name) return name;
	}
	return items[0].name;
}

/** Ids to delete so that only the `keep` most recently updated remain. */
export function idsToPrune(
	queues: readonly { id: number; updatedAt: string }[],
	keep: number = MAX_SAVED_QUEUES
): number[] {
	const sorted = [...queues].sort((a, b) =>
		a.updatedAt === b.updatedAt ? b.id - a.id : a.updatedAt < b.updatedAt ? 1 : -1
	);
	return sorted.slice(Math.max(0, keep)).map((q) => q.id);
}

/** Item fraction watched (0..1) from a stored resume point, or null if unknown. */
export function itemFraction(
	positionSeconds: number | null,
	durationSeconds: number | null
): number | null {
	if (positionSeconds == null || durationSeconds == null || durationSeconds <= 0) return null;
	return Math.min(1, Math.max(0, positionSeconds / durationSeconds));
}

export interface QueueProgress {
	/** 1-based episode the queue is on (clamped to the item count). */
	episode: number;
	total: number;
	/** Items fully behind the current one. */
	done: number;
	finished: boolean;
}

export function summarizeProgress(
	currentIndex: number,
	itemCount: number,
	finished: boolean
): QueueProgress {
	const total = Math.max(0, itemCount);
	const idx = Math.min(Math.max(0, currentIndex), Math.max(0, total - 1));
	return {
		episode: total === 0 ? 0 : idx + 1,
		total,
		done: finished ? total : idx,
		finished
	};
}

/** Index "Resume" should start from: a finished queue starts over. */
export function resumeIndex(currentIndex: number, itemCount: number, finished: boolean): number {
	if (finished || itemCount <= 0) return 0;
	return Math.min(Math.max(0, currentIndex), itemCount - 1);
}

/** SQLite `datetime('now')` values are UTC without a zone marker. */
export function parseSqlUtc(value: string): Date {
	return new Date(value.replace(' ', 'T') + 'Z');
}
