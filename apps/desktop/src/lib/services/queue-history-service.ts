// Persistent queue history (migration 007). Written at the moment of change, like
// resume positions, so a crash loses at most the last navigation.
//
// Hooked centrally from player-service.ts (`recordQueueState` after playAt()
// commits an index, `markQueueFinished` at the EOF of the last item) instead of
// from every place that builds a queue, so any current or future entry point is
// covered. Single-file playback is not a queue and is never stored.

import { get } from 'svelte/store';
import { getDb, parseSourceKey } from '$lib/services/db-service';
import { playlist, playlistIndex } from '$lib/stores/player-ui';
import { log } from '$lib/log';
import {
	MAX_SAVED_QUEUES,
	deriveQueueTitle,
	idsToPrune,
	isSavableQueue,
	queueKeys,
	queueSignaturePayload,
	hashSignature
} from '$lib/utils/queue-history';
import type { PlaylistItem } from '$lib/types/player';

export interface SavedQueue {
	id: number;
	title: string;
	createdAt: string;
	updatedAt: string;
	currentIndex: number;
	itemCount: number;
	finished: boolean;
}

export interface SavedQueueItem {
	position: number;
	/** Stored key (source-namespaced, see utils/source-key.ts). */
	key: string;
	name: string;
	positionSeconds: number | null;
	durationSeconds: number | null;
}

// Writes are chained: concurrent recordQueueState() calls (n/n/n, auto-advance)
// must not interleave their multi-statement insert of the same new queue.
let chain: Promise<void> = Promise.resolve();
function enqueue(task: () => Promise<void>): Promise<void> {
	const next = chain.then(task).catch((e) => log.warn('[queue-history] write failed:', e));
	chain = next;
	return next;
}

/** Payload + index of the live queue already in the DB, to skip redundant writes. */
let lastWritten: { payload: string; index: number } | null = null;

/**
 * Row the live queue is persisted in. What counts as a NEW queue: a playlist
 * whose item list was not derived from the live one by an edit on the Queue page,
 * i.e. anything a browser or "Resume" sets. It finds-or-creates its row by
 * signature. An EDIT of the live queue (removing items, announced through
 * syncEditedQueue()) rewrites this row in place instead.
 */
let activeId: number | null = null;

/**
 * Persist the live queue (create or update) with its current index. A no-op for
 * a queue of fewer than 2 items. Called once mpv has accepted a load (see
 * `onLoadAccepted` in player-service.ts), which every entry path goes through:
 * browsers call loadVideo() directly, the queue/next/prev/auto-advance go
 * through playAt(). Idempotent, so repeated calls cost nothing.
 */
export function recordQueueState(): Promise<void> {
	const items = [...get(playlist)];
	if (!isSavableQueue(items)) return Promise.resolve();
	const index = get(playlistIndex);
	const payload = queueSignaturePayload(items);
	if (lastWritten?.payload === payload && lastWritten.index === index) return Promise.resolve();
	return enqueue(async () => {
		const signature = await hashSignature(payload);
		const db = await getDb();
		// A new row starts complete = 0; an existing one keeps its flag.
		await db.execute(
			`INSERT INTO saved_queues (signature, title, current_index, item_count, finished, complete)
			 VALUES ($1, $2, $3, $4, 0, 0)
			 ON CONFLICT(signature) DO UPDATE SET
			   current_index = excluded.current_index,
			   finished = 0,
			   updated_at = datetime('now')`,
			[signature, deriveQueueTitle(items), index, items.length]
		);
		const rows: { id: number; complete: number }[] = await db.select(
			'SELECT id, complete FROM saved_queues WHERE signature = $1',
			[signature]
		);
		const row = rows[0];
		if (!row) return;
		activeId = row.id;
		// Repair path too: a crash mid-write leaves complete = 0 (or a short item
		// list), and the same queue started again lands here with the same signature.
		const counts: { n: number }[] = await db.select(
			'SELECT COUNT(*) AS n FROM saved_queue_items WHERE queue_id = $1',
			[row.id]
		);
		if (row.complete !== 1 || counts[0]?.n !== items.length) await rewriteItems(row.id, items);
		lastWritten = { payload, index };
		await prune();
	});
}

/**
 * The live queue was edited on the Queue page (an item removed): rewrite the
 * active row in place (signature, items, index) instead of creating a new one.
 * If the edit makes it identical to another saved queue, that one is merged away.
 */
export function syncEditedQueue(): Promise<void> {
	const items = [...get(playlist)];
	const id = activeId;
	if (id == null || !isSavableQueue(items)) return Promise.resolve();
	const index = get(playlistIndex);
	const payload = queueSignaturePayload(items);
	return enqueue(async () => {
		const signature = await hashSignature(payload);
		const db = await getDb();
		const own: { id: number }[] = await db.select('SELECT id FROM saved_queues WHERE id = $1', [id]);
		if (own.length === 0) return; // the user deleted it meanwhile
		const clash: { id: number }[] = await db.select(
			'SELECT id FROM saved_queues WHERE signature = $1 AND id <> $2',
			[signature, id]
		);
		for (const c of clash) await removeRows(c.id);
		// complete = 0 first: until the new items are all in, readers skip the row.
		await db.execute(
			`UPDATE saved_queues SET signature = $2, title = $3, item_count = $4, current_index = $5,
			   finished = 0, complete = 0, updated_at = datetime('now')
			 WHERE id = $1`,
			[id, signature, deriveQueueTitle(items), items.length, index]
		);
		await rewriteItems(id, items);
		lastWritten = { payload, index };
	});
}

/** The live queue was cleared: the next playlist starts a new saved queue. */
export function detachQueue(): void {
	activeId = null;
	lastWritten = null;
}

/** Replace a queue's items and flag it complete -- the flag is written LAST. */
async function rewriteItems(id: number, items: PlaylistItem[]): Promise<void> {
	const db = await getDb();
	await db.execute('UPDATE saved_queues SET complete = 0 WHERE id = $1', [id]);
	await db.execute('DELETE FROM saved_queue_items WHERE queue_id = $1', [id]);
	const keys = queueKeys(items);
	const CHUNK = 100;
	for (let start = 0; start < items.length; start += CHUNK) {
		const slice = items.slice(start, start + CHUNK);
		const params: (string | number)[] = [];
		const values = slice.map((item, j) => {
			const b = j * 4;
			params.push(id, start + j, keys[start + j], item.name);
			return `($${b + 1}, $${b + 2}, $${b + 3}, $${b + 4})`;
		});
		await db.execute(
			`INSERT INTO saved_queue_items (queue_id, position, source_key, name) VALUES ${values.join(',')}`,
			params
		);
	}
	await db.execute('UPDATE saved_queues SET complete = 1 WHERE id = $1', [id]);
}

/**
 * Keep the newest MAX_SAVED_QUEUES complete rows, and sweep crash leftovers.
 * Writes are serialized, so any complete = 0 row seen here is not in progress.
 */
async function prune(): Promise<void> {
	const db = await getDb();
	const incomplete: { id: number }[] = await db.select(
		'SELECT id FROM saved_queues WHERE complete = 0'
	);
	for (const r of incomplete) await removeRows(r.id);
	const rows: { id: number; updated_at: string }[] = await db.select(
		'SELECT id, updated_at FROM saved_queues WHERE complete = 1'
	);
	for (const id of idsToPrune(
		rows.map((r) => ({ id: r.id, updatedAt: r.updated_at })),
		MAX_SAVED_QUEUES
	)) {
		await removeRows(id);
	}
	await db.execute(
		'DELETE FROM saved_queue_items WHERE queue_id NOT IN (SELECT id FROM saved_queues)'
	);
}

/** Items first, parent last: a crash in between leaves an item-less row, never orphans. */
async function removeRows(id: number): Promise<void> {
	const db = await getDb();
	await db.execute('DELETE FROM saved_queue_items WHERE queue_id = $1', [id]);
	await db.execute('DELETE FROM saved_queues WHERE id = $1', [id]);
}

/** The last item of the live queue reached EOF: flag the saved queue finished. */
export function markQueueFinished(): Promise<void> {
	const items = [...get(playlist)];
	if (!isSavableQueue(items)) return Promise.resolve();
	const payload = queueSignaturePayload(items);
	return enqueue(async () => {
		const signature = await hashSignature(payload);
		const db = await getDb();
		await db.execute(
			`UPDATE saved_queues SET finished = 1, current_index = $2, updated_at = datetime('now')
			 WHERE signature = $1`,
			[signature, items.length - 1]
		);
		lastWritten = null; // the row now differs from "index N, not finished"
	});
}

export async function getSavedQueues(): Promise<SavedQueue[]> {
	const db = await getDb();
	const rows: {
		id: number;
		title: string;
		created_at: string;
		updated_at: string;
		current_index: number;
		item_count: number;
		finished: number;
	}[] = await db.select(
		'SELECT id, title, created_at, updated_at, current_index, item_count, finished FROM saved_queues WHERE complete = 1 ORDER BY updated_at DESC, id DESC'
	);
	return rows.map((r) => ({
		id: r.id,
		title: r.title,
		createdAt: r.created_at,
		updatedAt: r.updated_at,
		currentIndex: r.current_index,
		itemCount: r.item_count,
		finished: r.finished === 1
	}));
}

/** Items of a saved queue with their resume points from `watched_files`. */
export async function getSavedQueueItems(id: number): Promise<SavedQueueItem[]> {
	const db = await getDb();
	const rows: {
		position: number;
		source_key: string;
		name: string;
		position_seconds: number | null;
		duration_seconds: number | null;
	}[] = await db.select(
		`SELECT i.position, i.source_key, i.name, w.position_seconds, w.duration_seconds
		 FROM saved_queue_items i
		 LEFT JOIN watched_files w ON w.mega_path = i.source_key
		 WHERE i.queue_id = $1 ORDER BY i.position`,
		[id]
	);
	return rows.map((r) => ({
		position: r.position,
		key: r.source_key,
		name: r.name,
		positionSeconds: r.position_seconds,
		durationSeconds: r.duration_seconds
	}));
}

/** Rebuild playlist items from stored keys. No URLs: Mega is re-resolved by playAt(). */
export function toPlaylistItems(items: SavedQueueItem[]): PlaylistItem[] {
	return items.map((i) => ({ ...parseSourceKey(i.key), name: i.name }));
}

export async function deleteSavedQueue(id: number): Promise<void> {
	await enqueue(() => removeRows(id));
	if (id === activeId) activeId = null;
	lastWritten = null;
}

export async function clearSavedQueues(): Promise<void> {
	await enqueue(async () => {
		const db = await getDb();
		await db.execute('DELETE FROM saved_queue_items');
		await db.execute('DELETE FROM saved_queues');
	});
	activeId = null;
	lastWritten = null;
}
