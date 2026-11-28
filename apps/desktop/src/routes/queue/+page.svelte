<script lang="ts">
	import { onMount } from 'svelte';
	import { Layers, X, Trash2, Play, Music, History, ChevronDown, ChevronUp, RotateCcw } from 'lucide-svelte';
	import { t } from '$lib/i18n';
	import { playlist, playlistIndex, playerActive } from '$lib/stores/player-ui';
	import { invalidate, clearPrefetchCache } from '$lib/services/prefetch-service';
	import { playAt, cancelPreopen } from '$lib/services/player-service';
	import { goto } from '$app/navigation';
	import { notify } from '$lib/stores/notifications';
	import { log } from '$lib/log';
	import {
		getSavedQueues,
		getSavedQueueItems,
		toPlaylistItems,
		deleteSavedQueue,
		clearSavedQueues,
		syncEditedQueue,
		detachQueue,
		type SavedQueue,
		type SavedQueueItem
	} from '$lib/services/queue-history-service';
	import { itemFraction, parseSqlUtc, resumeIndex, summarizeProgress } from '$lib/utils/queue-history';

	let saved = $state<SavedQueue[]>([]);
	let expanded = $state<number | null>(null);
	let expandedItems = $state<SavedQueueItem[]>([]);
	let confirmClearSaved = $state(false);
	let busyId = $state<number | null>(null);

	onMount(() => {
		void loadSaved();
	});

	// Reload when the live queue changes: the service writes a saved queue as soon
	// as playAt() commits, so the list stays current without polling.
	let reloadTimer: ReturnType<typeof setTimeout> | undefined;
	$effect(() => {
		void $playlist;
		void $playlistIndex;
		clearTimeout(reloadTimer);
		reloadTimer = setTimeout(() => void loadSaved(), 400);
		return () => clearTimeout(reloadTimer);
	});

	async function loadSaved() {
		try {
			saved = await getSavedQueues();
			// Keep an open item list in step with a reload (progress, edits).
			if (expanded !== null) {
				if (saved.some((q) => q.id === expanded)) {
					expandedItems = await getSavedQueueItems(expanded);
				} else {
					expanded = null;
				}
			}
		} catch (e) {
			log.warn('[queue] Could not read saved queues:', e);
		}
	}

	function formatDate(value: string): string {
		try {
			return parseSqlUtc(value).toLocaleString(undefined, {
				day: 'numeric',
				month: 'short',
				hour: '2-digit',
				minute: '2-digit'
			});
		} catch {
			return value;
		}
	}

	async function toggleItems(q: SavedQueue) {
		if (expanded === q.id) {
			expanded = null;
			return;
		}
		try {
			expandedItems = await getSavedQueueItems(q.id);
			expanded = q.id;
		} catch (e) {
			notify('error', $t['queue.loadFailed'], {
				detail: e instanceof Error ? e.message : String(e),
				persistent: true
			});
		}
	}

	/**
	 * Rebuild the playlist from the stored keys and start at `start` (default:
	 * where the queue was left). Mega URLs are resolved by playAt(), which raises
	 * its own toast if MEGAcmd is down or logged out; a missing local file fails
	 * in mpv's load and is reported the same way. Per-item resume positions apply
	 * through the normal resume mechanism.
	 */
	async function resumeQueue(q: SavedQueue, start?: number) {
		if (busyId !== null) return;
		busyId = q.id;
		try {
			const items = toPlaylistItems(await getSavedQueueItems(q.id));
			if (items.length === 0) {
				notify('info', $t['queue.emptySaved']);
				return;
			}
			const index = Math.min(
				start ?? resumeIndex(q.currentIndex, items.length, q.finished),
				items.length - 1
			);
			// playAt() snapshots the index it rolls back to from the store, so the
			// index must NOT be pre-set. Keep the live queue so a failed resume
			// leaves what is playing exactly as it was.
			const prevItems = $playlist;
			const prevIndex = $playlistIndex;
			void cancelPreopen();
			clearPrefetchCache();
			playlist.set(items);
			if (await playAt(index)) {
				goto('/player');
			} else {
				playlist.set(prevItems);
				playlistIndex.set(prevIndex);
				void cancelPreopen();
			}
		} catch (e) {
			log.error('[queue] Resume failed:', e);
			notify('error', $t['queue.loadFailed'], {
				detail: e instanceof Error ? e.message : String(e),
				persistent: true
			});
		} finally {
			busyId = null;
		}
	}

	async function removeSaved(q: SavedQueue) {
		await deleteSavedQueue(q.id);
		if (expanded === q.id) expanded = null;
		await loadSaved();
	}

	async function clearSaved() {
		if (!confirmClearSaved) {
			confirmClearSaved = true;
			return;
		}
		confirmClearSaved = false;
		await clearSavedQueues();
		expanded = null;
		await loadSaved();
	}

	async function playItem(index: number) {
		if (index < 0 || index >= $playlist.length) return;
		// playAt() keeps the queue index consistent and reports failures itself.
		if (await playAt(index)) goto('/player');
	}

	function removeItem(index: number) {
		const items = [...$playlist];
		const currentIdx = $playlistIndex;

		const removed = items[index];
		if (removed) invalidate(removed.path);
		// The player may already have handed the item AFTER the current one to mpv
		// for pre-opening (see utils/preopen.ts). Any edit here can change which
		// item that is — or delete it — so drop mpv's copy and let the player
		// re-arm from the new queue. Playback of the current item is unaffected.
		void cancelPreopen();

		items.splice(index, 1);
		playlist.set(items);

		if (items.length === 0) {
			playlistIndex.set(0);
		} else if (index < currentIdx) {
			playlistIndex.set(currentIdx - 1);
		} else if (index === currentIdx && currentIdx >= items.length) {
			playlistIndex.set(items.length - 1);
		}
		// An edit of this queue, not a new one: update its saved row in place.
		void syncEditedQueue();
	}

	function clearQueue() {
		playlist.set([]);
		playlistIndex.set(0);
		detachQueue();
		clearPrefetchCache();
		void cancelPreopen();
	}
</script>

<div class="queue-page">
	<div class="page-header">
		<div class="header-row">
			<div>
				<h2>{$t['queue.title']}</h2>
				<p class="subtitle">{$t['queue.subtitle']}</p>
			</div>
			{#if $playlist.length > 0}
				<button class="clear-btn" onclick={clearQueue}>
					<Trash2 size={14} />
					{$t['queue.clear']}
				</button>
			{/if}
		</div>
	</div>

	{#if $playlist.length === 0}
		<div class="empty-state" class:compact={saved.length > 0}>
			<div class="empty-icon">
				<Layers size={48} strokeWidth={1.2} />
			</div>
			<h3>{$t['queue.empty']}</h3>
			<p>{$t['queue.emptyHint']}</p>
			<a href="/" class="btn-primary">{$t['nav.browse']}</a>
		</div>
	{:else}
		<h3 class="section-title">{$t['queue.current']}</h3>
		<div class="queue-list">
			{#each $playlist as item, i}
				{@const isCurrent = i === $playlistIndex && $playerActive}
				{@const isPast = i < $playlistIndex && $playerActive}
				<div class="queue-item" class:current={isCurrent} class:past={isPast}>
					<button class="item-play" onclick={() => playItem(i)} title={$t['browser.play']}>
						{#if isCurrent}
							<Music size={16} />
						{:else}
							<Play size={16} />
						{/if}
					</button>
					<div class="item-info">
						<span class="item-index">{i + 1}</span>
						<span class="item-name">{item.name}</span>
						{#if isCurrent}
							<span class="now-playing-badge">{$t['queue.nowPlaying']}</span>
						{/if}
					</div>
					<button
						class="item-remove"
						onclick={() => removeItem(i)}
						title={$t['queue.removeItem']}
					>
						<X size={14} />
					</button>
				</div>
			{/each}
		</div>
	{/if}

	<section class="recent">
		<div class="header-row recent-head">
			<div>
				<h3 class="section-title">
					<History size={16} />
					{$t['queue.recent']}
				</h3>
				<p class="subtitle">{$t['queue.recentHint']}</p>
			</div>
			{#if saved.length > 0}
				<button class="clear-btn" class:confirm={confirmClearSaved} onclick={clearSaved}>
					{#if confirmClearSaved}
						{$t['queue.clearSavedConfirm']}
					{:else}
						<Trash2 size={14} />
						{$t['queue.clearSaved']}
					{/if}
				</button>
			{/if}
		</div>

		{#if saved.length === 0}
			<p class="recent-empty">{$t['queue.recentEmpty']}</p>
		{:else}
			<div class="saved-list">
				{#each saved as q (q.id)}
					{@const prog = summarizeProgress(q.currentIndex, q.itemCount, q.finished)}
					<div class="saved-card">
						<div class="saved-row">
							<div class="saved-info">
								<span class="saved-title">{q.title}</span>
								<span class="saved-meta">
									{$t['queue.itemCount'].replace('{count}', String(q.itemCount))}
									·
									{#if q.finished}
										{$t['queue.finished']}
									{:else}
										{$t['queue.episodeOf']
											.replace('{k}', String(prog.episode))
											.replace('{n}', String(prog.total))}
									{/if}
									· {$t['queue.lastPlayed'].replace('{date}', formatDate(q.updatedAt))}
								</span>
								<div class="saved-bar">
									<div
										class="saved-bar-fill"
										style="width: {prog.total ? (prog.done / prog.total) * 100 : 0}%"
									></div>
								</div>
							</div>
							<div class="saved-actions">
								<button
									class="btn-resume"
									disabled={busyId !== null}
									onclick={() => resumeQueue(q)}
								>
									{#if q.finished}
										<RotateCcw size={14} />
										{$t['queue.restart']}
									{:else}
										<Play size={14} />
										{$t['queue.resume']}
									{/if}
								</button>
								<button
									class="icon-btn"
									onclick={() => toggleItems(q)}
									title={expanded === q.id ? $t['queue.hideItems'] : $t['queue.showItems']}
								>
									{#if expanded === q.id}<ChevronUp size={16} />{:else}<ChevronDown size={16} />{/if}
								</button>
								<button
									class="icon-btn danger"
									onclick={() => removeSaved(q)}
									title={$t['queue.deleteSaved']}
								>
									<X size={16} />
								</button>
							</div>
						</div>
						{#if expanded === q.id}
							<div class="saved-items">
								{#each expandedItems as it (it.position)}
									{@const frac = itemFraction(it.positionSeconds, it.durationSeconds)}
									{@const isPastItem = q.finished || it.position < q.currentIndex}
									<div class="queue-item" class:current={!q.finished && it.position === q.currentIndex} class:past={isPastItem}>
										<button
											class="item-play"
											disabled={busyId !== null}
											onclick={() => resumeQueue(q, it.position)}
											title={$t['queue.playFromHere']}
										>
											<Play size={16} />
										</button>
										<div class="item-info">
											<span class="item-index">{it.position + 1}</span>
											<span class="item-name">{it.name}</span>
											{#if frac !== null && !isPastItem}
												<span class="item-frac">{Math.round(frac * 100)}%</span>
											{/if}
										</div>
									</div>
								{/each}
							</div>
						{/if}
					</div>
				{/each}
			</div>
		{/if}
	</section>
</div>

<style>
	.section-title {
		display: flex;
		align-items: center;
		gap: 8px;
		font-size: 1.05rem;
		font-weight: 600;
		margin-bottom: 8px;
	}

	.recent {
		margin-top: 36px;
	}

	.recent-head {
		margin-bottom: 12px;
	}

	.recent-empty {
		color: var(--text-secondary);
		font-size: 0.9rem;
	}

	.empty-state.compact {
		padding: 28px 20px;
	}

	.clear-btn.confirm {
		color: var(--danger, #ef4444);
		border-color: var(--danger, #ef4444);
	}

	.saved-list {
		display: flex;
		flex-direction: column;
		gap: 8px;
	}

	.saved-card {
		background: var(--bg-secondary);
		border: 1px solid var(--border);
		border-radius: 8px;
		padding: 10px 12px;
	}

	.saved-row {
		display: flex;
		align-items: center;
		gap: 12px;
	}

	.saved-info {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 4px;
	}

	.saved-title {
		font-size: 0.95rem;
		font-weight: 600;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.saved-meta {
		color: var(--text-secondary);
		font-size: 0.78rem;
	}

	.saved-bar {
		height: 3px;
		border-radius: 2px;
		background: var(--bg-tertiary);
		overflow: hidden;
	}

	.saved-bar-fill {
		height: 100%;
		background: var(--accent);
	}

	.saved-actions {
		display: flex;
		align-items: center;
		gap: 4px;
		flex-shrink: 0;
	}

	.btn-resume {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 6px 12px;
		border-radius: 6px;
		border: none;
		background: var(--accent);
		color: var(--bg-primary);
		font-size: 0.8rem;
		font-weight: 600;
		cursor: pointer;
		white-space: nowrap;
	}

	.btn-resume:hover:not(:disabled) {
		background: var(--accent-hover);
	}

	.btn-resume:disabled,
	.item-play:disabled {
		opacity: 0.5;
		cursor: default;
	}

	.icon-btn {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 30px;
		height: 30px;
		border-radius: 6px;
		border: none;
		background: transparent;
		color: var(--text-muted);
		cursor: pointer;
	}

	.icon-btn:hover {
		background: var(--bg-tertiary);
		color: var(--text-primary);
	}

	.icon-btn.danger:hover {
		color: var(--danger, #ef4444);
	}

	.saved-items {
		margin-top: 8px;
		padding-top: 8px;
		border-top: 1px solid var(--border);
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	.item-frac {
		font-size: 0.72rem;
		color: var(--text-secondary);
		flex-shrink: 0;
	}

	.queue-page {
		max-width: var(--content-max);
	}

	.page-header {
		margin-bottom: 24px;
	}

	.header-row {
		display: flex;
		align-items: flex-start;
		justify-content: space-between;
		gap: 16px;
	}

	.page-header h2 {
		font-size: 1.5rem;
		font-weight: 600;
	}

	.subtitle {
		color: var(--text-secondary);
		font-size: 0.9rem;
		margin-top: 4px;
	}

	.clear-btn {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 6px 12px;
		border-radius: 6px;
		background: transparent;
		color: var(--text-secondary);
		font-size: 0.8rem;
		border: 1px solid var(--border);
		cursor: pointer;
		transition: all 0.15s;
		white-space: nowrap;
	}

	.clear-btn:hover {
		color: var(--danger, #ef4444);
		border-color: var(--danger, #ef4444);
	}

	.empty-state {
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		padding: 80px 20px;
		text-align: center;
	}

	.empty-icon {
		color: var(--text-muted);
		margin-bottom: 16px;
	}

	.empty-state h3 {
		font-size: 1.2rem;
		margin-bottom: 8px;
	}

	.empty-state p {
		color: var(--text-secondary);
		margin-bottom: 20px;
	}

	.btn-primary {
		background: var(--accent);
		color: var(--bg-primary);
		padding: 10px 20px;
		border-radius: 6px;
		font-weight: 600;
		font-size: 0.9rem;
		transition: background 0.15s;
	}

	.btn-primary:hover {
		background: var(--accent-hover);
	}

	.queue-list {
		display: flex;
		flex-direction: column;
		gap: 2px;
	}

	.queue-item {
		display: flex;
		align-items: center;
		gap: 8px;
		padding: 8px 12px;
		border-radius: 6px;
		transition: background 0.15s;
	}

	.queue-item:hover {
		background: var(--bg-hover, var(--bg-tertiary));
	}

	.queue-item.current {
		background: rgba(88, 166, 255, 0.1);
	}

	.queue-item.past {
		opacity: 0.5;
	}

	.item-play {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 32px;
		height: 32px;
		border-radius: 6px;
		background: transparent;
		color: var(--text-secondary);
		border: none;
		cursor: pointer;
		flex-shrink: 0;
		transition: all 0.15s;
	}

	.item-play:hover {
		background: var(--bg-tertiary);
		color: var(--accent);
	}

	.queue-item.current .item-play {
		color: var(--accent);
	}

	.item-info {
		display: flex;
		align-items: center;
		gap: 8px;
		flex: 1;
		min-width: 0;
	}

	.item-index {
		color: var(--text-muted);
		font-size: 0.8rem;
		min-width: 20px;
		text-align: right;
	}

	.item-name {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
		font-size: 0.9rem;
	}

	.now-playing-badge {
		font-size: 0.7rem;
		padding: 2px 6px;
		border-radius: 4px;
		background: var(--accent);
		color: var(--bg-primary);
		white-space: nowrap;
		flex-shrink: 0;
	}

	.item-remove {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 28px;
		height: 28px;
		border-radius: 4px;
		background: transparent;
		color: var(--text-muted);
		border: none;
		cursor: pointer;
		flex-shrink: 0;
		opacity: 0;
		transition: all 0.15s;
	}

	.queue-item:hover .item-remove {
		opacity: 1;
	}

	.item-remove:hover {
		background: var(--bg-tertiary);
		color: var(--danger, #ef4444);
	}
</style>
