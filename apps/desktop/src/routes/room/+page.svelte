<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { ArrowLeft, Plus, LogIn, ClipboardPaste, Loader2, CheckCircle2, AlertTriangle } from 'lucide-svelte';
	import { notify } from '$lib/stores/notifications';
	import { t } from '$lib/i18n';
	import { roomRole, roomStatus, roomEndedReason } from '$lib/stores/room';
	import { createRoom, joinRoom, leaveRoom } from '$lib/services/room-service';
	import RoomView from '$lib/components/room/RoomView.svelte';
	import { endedKey } from '$lib/components/room/format';

	const NAME_KEY = 'dnjplayer-room-name';

	let displayName = $state('');
	let invite = $state('');
	// "Back" from the ended screen: hide it locally until a new attempt starts.
	let dismissed = $state(false);
	let joinBtn = $state<HTMLButtonElement>();

	const INVITE_PREFIX = 'dnjroom1:';
	const inviteLooksValid = $derived(invite.trim().startsWith(INVITE_PREFIX));
	const inviteInvalid = $derived(invite.trim().length > 0 && !inviteLooksValid);
	// Live avatar: the first letter of whatever name is typed.
	const initial = $derived(displayName.trim().charAt(0).toUpperCase());

	onMount(() => {
		try {
			displayName = localStorage.getItem(NAME_KEY) ?? '';
		} catch {
			/* storage unavailable: start empty */
		}
	});

	const busy = $derived($roomStatus === 'creating' || $roomStatus === 'connecting');
	const inRoom = $derived($roomRole !== 'none' && $roomStatus !== 'ended' && $roomStatus !== 'idle');
	const showEnded = $derived($roomStatus === 'ended' && !dismissed);
	const nameOk = $derived(displayName.trim().length > 0);

	$effect(() => {
		if ($roomStatus === 'creating' || $roomStatus === 'connecting') dismissed = false;
	});

	function rememberName() {
		try {
			localStorage.setItem(NAME_KEY, displayName.trim());
		} catch {
			/* ignore */
		}
	}

	async function onCreate() {
		rememberName();
		await createRoom(displayName.trim());
	}

	async function onJoin() {
		rememberName();
		await joinRoom(invite.trim(), displayName.trim());
	}

	// Reads the clipboard through the webview. WKWebView may deny it (it only
	// allows a user-gesture read behind a system "Paste" bubble); no Tauri
	// permission is added for this, the fallback is "use Cmd+V".
	async function onPaste() {
		try {
			const text = (await navigator.clipboard.readText()).trim();
			if (!text) throw new Error('empty');
			invite = text;
			if (text.startsWith(INVITE_PREFIX)) {
				await tick();
				joinBtn?.focus();
			}
		} catch {
			notify('info', $t['room.paste.failed']);
		}
	}

	async function onBack() {
		dismissed = true;
		await leaveRoom();
	}
</script>

<!-- A settings-style list, like the rest of the app: one bordered block, one row
     per thing. In a room, RoomView draws the same kind of list (and its own
     header with the room's name), so the page adds nothing around it. -->
<div class="room-page">
	{#if inRoom}
		<RoomView />
	{:else}
		<header class="page-header">
			<h2>{$t['room.title']}</h2>
			<p class="subtitle">{$t['room.subtitle']}</p>
		</header>

		{#if showEnded}
			<section class="list">
				<div class="row">
					<div class="row-text">
						<span class="row-title">{$t['room.ended.title']}</span>
						<span class="row-hint">{$t[endedKey($roomEndedReason)]}</span>
					</div>
					<button class="btn-primary" onclick={onBack}><ArrowLeft size={16} /> {$t['room.back']}</button>
				</div>
			</section>
		{:else}
			<section class="list">
				<div class="row">
					<span class="avatar" class:empty={!initial} aria-hidden="true">{initial || '?'}</span>
					<div class="row-text">
						<label class="row-title" for="room-name">{$t['room.displayName']}</label>
						<span class="row-hint">{$t['room.displayNamePlaceholder']}</span>
					</div>
					<input
						id="room-name"
						class="name-input"
						type="text"
						bind:value={displayName}
						maxlength="40"
						disabled={busy}
					/>
				</div>

				<div class="row">
					<span class="row-icon accent"><Plus size={20} strokeWidth={2.2} /></span>
					<div class="row-text">
						<span class="row-title">{$t['room.createTitle']}</span>
						<span class="row-hint">{$t['room.createHint']}</span>
					</div>
					<button class="btn-primary" disabled={busy || !nameOk} onclick={onCreate}>
						{#if $roomStatus === 'creating'}
							<Loader2 size={16} class="spin" />{$t['room.creating']}
						{:else}
							{$t['room.createBtn']}
						{/if}
					</button>
				</div>

				<div class="row top">
					<span class="row-icon"><LogIn size={20} strokeWidth={2.2} /></span>
					<div class="row-text wide">
						<label class="row-title" for="room-invite">{$t['room.joinWithInvite']}</label>
						<div class="join-line">
							<input
								id="room-invite"
								type="text"
								bind:value={invite}
								placeholder={$t['room.invitePlaceholder']}
								disabled={busy}
								spellcheck="false"
								autocomplete="off"
								class:ok={inviteLooksValid}
								class:bad={inviteInvalid}
							/>
							<button class="btn-ghost" type="button" disabled={busy} onclick={onPaste}>
								<ClipboardPaste size={14} strokeWidth={2} />{$t['room.paste']}
							</button>
							<button
								bind:this={joinBtn}
								class="btn-join"
								class:ready={inviteLooksValid && nameOk}
								disabled={busy || !nameOk || !inviteLooksValid}
								onclick={onJoin}
							>
								{#if $roomStatus === 'connecting'}
									<Loader2 size={16} class="spin" />{$t['room.connecting']}
								{:else}
									{$t['room.joinBtn']}
								{/if}
							</button>
						</div>
						<span class="check">
							{#if inviteLooksValid}
								<span class="valid"><CheckCircle2 size={13} />{$t['room.invite.valid']}</span>
							{:else if inviteInvalid}
								<span class="invalid"><AlertTriangle size={13} />{$t['room.invite.invalid']}</span>
							{/if}
						</span>
					</div>
				</div>
			</section>

			<p class="facts">{$t['room.facts']}</p>
		{/if}
	{/if}
</div>

<style>
	.room-page {
		/* Full content width, like Browse Mega and Local Files: `.content` in the
		   layout already supplies the page padding. */
		max-width: var(--content-max);
		display: flex;
		flex-direction: column;
		gap: 24px;
	}
	.page-header h2 {
		margin: 0;
		font-size: 1.5rem;
		font-weight: 600;
	}
	.subtitle {
		margin: 4px 0 0;
		color: var(--text-secondary);
	}
	.facts {
		margin: 0;
		font-size: 0.8125rem;
		color: var(--text-secondary);
	}

	.list {
		display: flex;
		flex-direction: column;
		border: 1px solid var(--border);
		border-radius: 12px;
		background: var(--bg-secondary);
	}
	.row {
		display: flex;
		align-items: center;
		gap: 16px;
		padding: 18px 20px;
	}
	.row.top {
		align-items: flex-start;
	}
	.row + .row {
		border-top: 1px solid var(--border);
	}
	.row-text {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 2px;
	}
	.row-text.wide {
		gap: 8px;
	}
	.row-title {
		font-size: 0.9375rem;
		font-weight: 600;
		color: var(--text-primary);
	}
	.row-hint {
		font-size: 0.8125rem;
		color: var(--text-secondary);
	}
	.avatar,
	.row-icon {
		display: grid;
		place-items: center;
		flex-shrink: 0;
		width: 40px;
		height: 40px;
	}
	.avatar {
		border-radius: 50%;
		font-weight: 700;
		color: var(--bg-primary);
		background: var(--accent);
	}
	.avatar.empty {
		color: var(--text-secondary);
		background: var(--bg-tertiary);
		border: 1px dashed var(--border);
	}
	.row-icon {
		border-radius: 10px;
		background: var(--bg-tertiary);
		color: var(--text-secondary);
	}
	.row-icon.accent {
		background: color-mix(in srgb, var(--accent) 16%, transparent);
		color: var(--accent);
	}

	input {
		box-sizing: border-box;
		background: var(--bg-primary);
		color: var(--text-primary);
		border: 1px solid var(--border);
		border-radius: 6px;
		padding: 8px 10px;
		font: inherit;
		font-size: 0.875rem;
	}
	input:focus {
		outline: none;
		border-color: var(--accent);
	}
	input.ok {
		border-color: var(--success);
	}
	input.bad {
		border-color: var(--warning);
	}
	.name-input {
		width: 260px;
		max-width: 45%;
	}
	.join-line {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
	}
	.join-line input {
		flex: 1;
		min-width: 160px;
	}
	.check {
		min-height: 16px;
		font-size: 0.8125rem;
	}
	.valid,
	.invalid {
		display: inline-flex;
		align-items: center;
		gap: 5px;
	}
	.valid {
		color: var(--success);
	}
	.invalid {
		color: var(--warning);
	}

	.btn-primary,
	.btn-join,
	.btn-ghost {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		gap: 6px;
		flex-shrink: 0;
		border-radius: 6px;
		font: inherit;
		font-size: 0.875rem;
		cursor: pointer;
	}
	.btn-primary {
		padding: 10px 18px;
		border: none;
		background: var(--accent);
		color: var(--bg-primary);
		font-weight: 600;
	}
	.btn-primary:hover:not(:disabled) {
		background: var(--accent-hover);
	}
	/* Outlined until the invitation is valid, then it becomes the primary action. */
	.btn-join {
		padding: 8px 18px;
		border: 1px solid var(--accent);
		background: transparent;
		color: var(--accent);
		font-weight: 600;
	}
	.btn-join.ready {
		background: var(--accent);
		color: var(--bg-primary);
	}
	.btn-join.ready:hover:not(:disabled) {
		background: var(--accent-hover);
	}
	.btn-ghost {
		padding: 8px 14px;
		border: 1px solid var(--border);
		background: var(--bg-tertiary);
		color: var(--text-primary);
	}
	.btn-ghost:hover:not(:disabled) {
		border-color: var(--accent);
	}
	.btn-primary:disabled,
	.btn-join:disabled,
	.btn-ghost:disabled {
		opacity: 0.45;
		cursor: not-allowed;
	}
	.btn-primary:focus-visible,
	.btn-join:focus-visible,
	.btn-ghost:focus-visible {
		outline: 2px solid var(--accent);
		outline-offset: 2px;
	}

	:global(.room-page .spin) {
		animation: room-page-spin 1s linear infinite;
	}
	@keyframes room-page-spin {
		to {
			transform: rotate(360deg);
		}
	}
	@media (prefers-reduced-motion: reduce) {
		:global(.room-page .spin) {
			animation: none;
		}
	}
</style>
