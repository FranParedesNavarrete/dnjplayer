<script lang="ts">
	// Local playback is entirely independent from MEGAcmd: no status check, no
	// login gate. This page must work with MEGAcmd closed or not installed.
	import LocalFileBrowser from '$lib/components/LocalFileBrowser.svelte';
	import { t } from '$lib/i18n';
	import { roomRole } from '$lib/stores/room';
	import { TriangleAlert } from 'lucide-svelte';
</script>

<div class="local-page">
	<div class="page-header">
		<h2>{$t['local.title']}</h2>
	</div>

	<!-- Hosting a room: local files are never sent to the guests (they would need
	     the same file on their own disk), so say it HERE, before anything is
	     picked. The toast in room-service fires only after playback has started
	     and is easy to miss. Guests are already refused by the browser itself. -->
	{#if $roomRole === 'host'}
		<div class="room-banner" role="status">
			<TriangleAlert size={18} strokeWidth={2} />
			<div class="room-banner-text">
				<strong>{$t['room.localBanner.title']}</strong>
				<span>{$t['room.localBanner.body']}</span>
			</div>
			<a class="room-banner-action" href="/">{$t['room.localBanner.action']}</a>
		</div>
	{/if}

	<LocalFileBrowser />
</div>

<style>
	.local-page {
		max-width: var(--content-max);
		height: 100%;
		display: flex;
		flex-direction: column;
	}

	.page-header {
		margin-bottom: 24px;
	}

	.room-banner {
		display: flex;
		align-items: center;
		gap: 12px;
		margin-bottom: 20px;
		padding: 12px 14px;
		border-radius: 8px;
		border: 1px solid var(--warning, #d29922);
		background: color-mix(in srgb, var(--warning, #d29922) 12%, transparent);
		color: var(--text-primary);
	}

	.room-banner :global(svg) {
		flex-shrink: 0;
		color: var(--warning, #d29922);
	}

	.room-banner-text {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 2px;
		font-size: 0.875rem;
	}

	.room-banner-text span {
		color: var(--text-secondary, var(--text-muted));
	}

	.room-banner-action {
		flex-shrink: 0;
		padding: 6px 12px;
		border-radius: 6px;
		border: 1px solid var(--warning, #d29922);
		color: var(--text-primary);
		font-size: 0.8125rem;
		white-space: nowrap;
	}

	.room-banner-action:hover {
		background: color-mix(in srgb, var(--warning, #d29922) 22%, transparent);
	}

	.page-header h2 {
		font-size: 1.5rem;
		font-weight: 600;
	}
</style>
