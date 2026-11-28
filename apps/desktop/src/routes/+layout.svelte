<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { isConnected, userEmail } from '$lib/stores/mega';
	import { playerActive, playerFullscreen } from '$lib/stores/player-ui';
	import { roomRole, pendingJoins } from '$lib/stores/room';
	import { theme } from '$lib/stores/theme';
	import { megaCheckStatus } from '$lib/services/mega-service';
	import { page } from '$app/stores';
	import { goto } from '$app/navigation';
	import { invoke } from '@tauri-apps/api/core';
	import { t } from '$lib/i18n';
	import { checkForUpdates } from '$lib/services/update-service';
	import UpdateBanner from '$lib/components/UpdateBanner.svelte';
	import ToastHost from '$lib/components/ToastHost.svelte';
	import { Clock, CloudDownload, HardDrive, Zap, Settings, Play, Users, Sun, Moon, PanelLeftClose, PanelLeftOpen } from 'lucide-svelte';

	let { children } = $props();
	let collapsed = $state(false);

	onMount(() => {
		// Signal that Svelte has mounted — remove loading screen
		window.__dnjReady = true;
		document.getElementById('app-loading')?.remove();

		theme.init();

		// Restore sidebar collapsed state
		const saved = localStorage.getItem('dnjplayer-sidebar-collapsed');
		if (saved === 'true') collapsed = true;
		// Check Mega connection status on app startup
		megaCheckStatus().then((status) => {
			isConnected.set(status.logged_in);
			if (status.email) userEmail.set(status.email);
		}).catch(() => {
			// MEGAcmd not running or not installed — stay disconnected
		});

		// Silently check for app updates a few seconds after launch.
		setTimeout(() => {
			checkForUpdates(true).catch(() => {});
		}, 3000);

		// Dev smoke harness: jump straight to the player page, which then loads
		// the DNJ_SMOKE_PLAY file (see routes/player/+page.svelte). No-op unless
		// the env var is set; the command returns null in release builds.
		if (import.meta.env.DEV) {
			invoke<string | null>('dev_smoke_play_path')
				.then((path) => {
					if (path) goto('/player');
				})
				.catch(() => {});
		}
	});

	function toggleSidebar() {
		collapsed = !collapsed;
		localStorage.setItem('dnjplayer-sidebar-collapsed', String(collapsed));
	}

	const navItems = [
		{ href: '/', labelKey: 'nav.browse', icon: CloudDownload },
		{ href: '/local', labelKey: 'nav.local', icon: HardDrive },
		{ href: '/history', labelKey: 'nav.history', icon: Clock },
		{ href: '/player', labelKey: 'nav.player', icon: Play },
		{ href: '/queue', labelKey: 'nav.queue', icon: Zap },
		{ href: '/room', labelKey: 'nav.room', icon: Users },
		{ href: '/settings', labelKey: 'nav.settings', icon: Settings },
	];
</script>

<svelte:head>
	<title>dnjplayer</title>
</svelte:head>

<!-- App-wide toasts. Mounted OUTSIDE `.app-shell`, not inside it: `position: fixed`
     does not rescue an element whose ancestor is `display: none`, and
     `.app-shell.fullscreen .sidebar` hides its whole subtree — which is exactly the
     state where the only toast we raise (a playback failure) matters most. -->
<ToastHost />

<!-- Same reasoning as the toasts above: the update pill is `position: fixed`, so
     mounting it inside `.app-shell` bought nothing and risked it being hidden by
     an ancestor that the layout turns off. It used to be a bar in the page flow
     inside `.content`, which is why it lived there. -->
<UpdateBanner />

<div class="app-shell" class:fullscreen={$playerFullscreen}>
	<nav class="sidebar" class:collapsed={collapsed}>
		<div class="sidebar-header">
			{#if !collapsed}
				<h1 class="logo">dnj<span class="logo-accent">player</span></h1>
			{/if}
			<button class="sidebar-toggle-btn" onclick={toggleSidebar} aria-label="Toggle sidebar">
				{#if collapsed}
					<PanelLeftOpen size={18} strokeWidth={1.8} />
				{:else}
					<PanelLeftClose size={18} strokeWidth={1.8} />
				{/if}
			</button>
		</div>
		<ul class="nav-list">
			{#each navItems as item}
				<li>
					<a
						href={item.href}
						class="nav-item"
						class:active={$page.url.pathname === item.href}
						title={collapsed ? $t[item.labelKey] : ''}
					>
						<span class="nav-icon">
							<item.icon size={18} strokeWidth={1.8} />
							{#if item.href === '/room' && ($roomRole !== 'none' || $pendingJoins.length > 0)}
								<span class="room-dot" class:attention={$pendingJoins.length > 0}></span>
							{/if}
						</span>
						{#if !collapsed}
							<span class="nav-label">{$t[item.labelKey]}</span>
							{#if item.href === '/room' && $pendingJoins.length > 0}
								<span class="room-badge">{$pendingJoins.length}</span>
							{/if}
						{/if}
					</a>
				</li>
			{/each}
		</ul>
		<div class="sidebar-footer">
			<button class="sidebar-theme-btn" onclick={() => theme.toggle()} aria-label="Toggle theme">
				{#if $theme === 'dark'}
					<Sun size={16} strokeWidth={1.8} />
				{:else}
					<Moon size={16} strokeWidth={1.8} />
				{/if}
			</button>
			<div class="connection-status">
				<span class="status-dot" class:online={$isConnected} class:offline={!$isConnected}></span>
				{#if !collapsed}
					{#if $isConnected}
						<span class="status-text">{$userEmail ?? $t['status.connected']}</span>
					{:else}
						<span class="status-text">{$t['status.notConnected']}</span>
					{/if}
				{/if}
			</div>
		</div>
	</nav>
	<main class="content" class:flush={$page.url.pathname === '/player'}>
		<!-- Positioned + z-index so the banner paints ABOVE the video-hole backdrop
		     (`.video-area`'s box-shadow in Player.svelte), which is painted from a
		     positioned ancestor later in tree order and would otherwise cover it. -->
		{@render children()}
	</main>
</div>

<style>
	.app-shell {
		display: flex;
		height: 100vh;
		width: 100vw;
		background: var(--bg-primary);
	}

	.sidebar {
		width: var(--sidebar-width);
		min-width: var(--sidebar-width);
		background: var(--bg-secondary);
		border-right: 1px solid var(--border);
		display: flex;
		flex-direction: column;
		padding: 0;
		transition: width 0.2s ease, min-width 0.2s ease;
	}

	.sidebar.collapsed {
		width: var(--sidebar-collapsed-width);
		min-width: var(--sidebar-collapsed-width);
	}

	.sidebar-header {
		padding: 20px 16px 16px;
		border-bottom: 1px solid var(--border);
		display: flex;
		align-items: center;
		justify-content: space-between;
	}

	.sidebar.collapsed .sidebar-header {
		justify-content: center;
		padding: 20px 8px 16px;
	}

	.logo {
		font-size: 1.3rem;
		font-weight: 700;
		letter-spacing: -0.5px;
	}

	.logo-accent {
		color: var(--accent);
	}

	.sidebar-toggle-btn {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 32px;
		height: 32px;
		background: none;
		border: none;
		border-radius: 6px;
		color: var(--text-secondary);
		transition: all 0.15s ease;
		flex-shrink: 0;
	}

	.sidebar-toggle-btn:hover {
		background: var(--bg-tertiary);
		color: var(--text-primary);
	}

	.nav-list {
		list-style: none;
		padding: 8px;
		flex: 1;
	}

	.sidebar.collapsed .nav-list {
		padding: 8px 6px;
	}

	.nav-item {
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 10px 12px;
		border-radius: 6px;
		color: var(--text-secondary);
		font-size: 0.9rem;
		transition: all 0.15s ease;
	}

	.sidebar.collapsed .nav-item {
		justify-content: center;
		padding: 10px;
		gap: 0;
	}

	.nav-item:hover {
		background: var(--bg-tertiary);
		color: var(--text-primary);
	}

	.nav-item.active {
		background: var(--bg-tertiary);
		color: var(--accent);
	}

	.nav-icon {
		position: relative;
		display: flex;
		align-items: center;
		flex-shrink: 0;
	}

	.room-dot {
		position: absolute;
		top: -2px;
		right: -3px;
		width: 8px;
		height: 8px;
		border-radius: 50%;
		background: var(--success);
		border: 1.5px solid var(--bg-secondary);
	}

	.room-dot.attention {
		background: var(--warning);
	}

	.room-badge {
		margin-left: auto;
		min-width: 18px;
		padding: 0 5px;
		border-radius: 9px;
		background: var(--warning);
		color: var(--bg-primary);
		font-size: 0.7rem;
		font-weight: 700;
		text-align: center;
		line-height: 18px;
	}

	.sidebar-footer {
		padding: 12px 16px;
		border-top: 1px solid var(--border);
	}

	.sidebar.collapsed .sidebar-footer {
		padding: 12px 8px;
		display: flex;
		flex-direction: column;
		align-items: center;
	}

	.connection-status {
		display: flex;
		align-items: center;
		gap: 8px;
		font-size: 0.8rem;
		color: var(--text-muted);
	}

	.sidebar.collapsed .connection-status {
		justify-content: center;
	}

	.status-dot {
		width: 8px;
		height: 8px;
		border-radius: 50%;
	}

	.status-dot.offline {
		background: var(--danger);
	}

	.status-dot.online {
		background: var(--success);
	}

	.status-text {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.sidebar-theme-btn {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 32px;
		height: 32px;
		background: var(--bg-tertiary);
		border: 1px solid var(--border);
		border-radius: 6px;
		color: var(--text-secondary);
		margin-bottom: 8px;
		transition: all 0.15s ease;
	}

	.sidebar-theme-btn:hover {
		color: var(--accent);
		border-color: var(--accent);
	}

	.content {
		flex: 1;
		overflow-y: auto;
		padding: var(--page-pad);
	}

	/* The player page is edge to edge: it draws its own chrome OVER the video, so
	   page padding only creates a frame around it. That frame is not merely ugly —
	   while `html.video-hole` is active every ancestor is transparent, so the
	   padding band is a see-through hole onto whatever is behind the window. */
	.content.flush {
		padding: 0;
	}

	/* macOS video hole (see app.css): the shell must not paint under the video.
	   The sidebar keeps its own background, the content area is repainted by the
	   player's backdrop shadow. */
	:global(html.video-hole) .app-shell {
		background: transparent;
	}

	/* Immersive fullscreen: hide sidebar/chrome so the player fills the screen. */
	.app-shell.fullscreen .sidebar {
		display: none;
	}

	.app-shell.fullscreen .content {
		padding: 0;
		overflow: hidden;
	}
</style>
