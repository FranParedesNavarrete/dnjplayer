<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { Users, ArrowLeft, Plus, LogIn, ClipboardPaste, Loader2, CheckCircle2, AlertTriangle } from 'lucide-svelte';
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

<div class="room-page">
	<div class="page-header">
		<h2><Users size={22} strokeWidth={1.8} /> {$t['room.title']}</h2>
		<p class="subtitle">{$t['room.subtitle']}</p>
	</div>

	{#if inRoom}
		<div class="card"><RoomView /></div>
	{:else if showEnded}
		<div class="card ended">
			<h3>{$t['room.ended.title']}</h3>
			<p>{$t[endedKey($roomEndedReason)]}</p>
			<button class="btn-primary" onclick={onBack}><ArrowLeft size={16} /> {$t['room.back']}</button>
		</div>
	{:else}
		<label class="field name-field">
			<span>{$t['room.displayName']}</span>
			<input
				type="text"
				bind:value={displayName}
				maxlength="40"
				placeholder={$t['room.displayNamePlaceholder']}
				disabled={busy}
			/>
		</label>

		<div class="cards">
			<section class="card">
				<span class="card-icon"><Plus size={20} strokeWidth={2} /></span>
				<h3>{$t['room.createTitle']}</h3>
				<p class="hint">{$t['room.createHint']}</p>
				<button class="btn-primary" disabled={busy || !nameOk} onclick={onCreate}>
					{#if $roomStatus === 'creating'}
						<Loader2 size={16} class="spin" />{$t['room.creating']}
					{:else}
						<Plus size={16} strokeWidth={2.2} />{$t['room.createBtn']}
					{/if}
				</button>
			</section>

			<section class="card">
				<span class="card-icon alt"><LogIn size={20} strokeWidth={2} /></span>
				<h3>{$t['room.joinTitle']}</h3>
				<p class="hint">{$t['room.joinHint']}</p>
				<div class="field">
					<div class="field-row">
						<label for="room-invite">{$t['room.invite']}</label>
						<button class="btn-ghost" type="button" disabled={busy} onclick={onPaste}>
							<ClipboardPaste size={14} strokeWidth={2} />{$t['room.paste']}
						</button>
					</div>
					<textarea
						id="room-invite"
						rows="3"
						bind:value={invite}
						placeholder={$t['room.invitePlaceholder']}
						disabled={busy}
						spellcheck="false"
						autocomplete="off"
					></textarea>
					{#if inviteLooksValid}
						<span class="valid"><CheckCircle2 size={13} />{$t['room.invite.valid']}</span>
					{:else if inviteInvalid}
						<span class="invalid"><AlertTriangle size={13} />{$t['room.invite.invalid']}</span>
					{/if}
				</div>
				<button
					bind:this={joinBtn}
					class="btn-secondary"
					disabled={busy || !nameOk || !inviteLooksValid}
					onclick={onJoin}
				>
					{#if $roomStatus === 'connecting'}
						<Loader2 size={16} class="spin" />{$t['room.connecting']}
					{:else}
						<LogIn size={16} strokeWidth={2.2} />{$t['room.joinBtn']}
					{/if}
				</button>
			</section>
		</div>

		<section class="how">
			<h4>{$t['room.how.title']}</h4>
			<ol>
				{#each [1, 2, 3] as n (n)}
					<li>
						<span class="step-n">{n}</span>
						<div>
							<b>{$t[`room.how.${n}.title`]}</b>
							<p>{$t[`room.how.${n}.desc`]}</p>
						</div>
					</li>
				{/each}
			</ol>
			<p class="hint">{$t['room.sameFileHint']}</p>
		</section>
	{/if}
</div>

<style>
	.room-page {
		max-width: var(--content-max-narrow, 900px);
		margin: 0 auto;
		padding: var(--page-pad, 24px);
		display: flex;
		flex-direction: column;
		gap: 18px;
	}
	.page-header h2 {
		display: flex;
		align-items: center;
		gap: 8px;
		font-size: 1.5rem;
		margin: 0;
	}
	.subtitle {
		margin: 4px 0 0;
		color: var(--text-secondary);
	}
	.hint {
		margin: 0;
		color: var(--text-secondary);
		font-size: 0.85rem;
	}
	.cards {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(300px, 1fr));
		gap: var(--gap, 16px);
	}
	.card {
		background: var(--bg-secondary);
		border: 1px solid var(--border);
		border-radius: 10px;
		padding: 18px;
		display: flex;
		flex-direction: column;
		gap: 12px;
		color: var(--text-primary);
	}
	.card-icon {
		display: grid;
		place-items: center;
		width: 38px;
		height: 38px;
		border-radius: 10px;
		background: color-mix(in srgb, var(--accent) 18%, transparent);
		color: var(--accent);
	}
	.card-icon.alt {
		background: var(--bg-tertiary);
		color: var(--text-secondary);
	}
	.card h3 {
		margin: 0;
		font-size: 1.05rem;
	}
	.card.ended p {
		margin: 0;
	}
	.field {
		display: flex;
		flex-direction: column;
		gap: 4px;
		font-size: 0.8rem;
		color: var(--text-secondary);
	}
	.name-field {
		max-width: 360px;
	}
	input,
	textarea {
		background: var(--bg-primary);
		color: var(--text-primary);
		border: 1px solid var(--border);
		border-radius: 6px;
		padding: 8px 10px;
		font: inherit;
		font-size: 0.9rem;
		resize: vertical;
	}
	input:focus,
	textarea:focus {
		outline: none;
		border-color: var(--accent);
	}
	.btn-primary {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		gap: 6px;
		align-self: flex-start;
		background: var(--accent);
		color: var(--bg-primary);
		padding: 9px 18px;
		border-radius: 6px;
		font-weight: 600;
		font-size: 0.9rem;
		border: none;
		cursor: pointer;
	}
	.btn-primary:hover:not(:disabled) {
		background: var(--accent-hover);
	}
	.btn-secondary {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		gap: 6px;
		align-self: flex-start;
		background: transparent;
		color: var(--accent);
		border: 1px solid var(--accent);
		padding: 8px 18px;
		border-radius: 6px;
		font-weight: 600;
		font-size: 0.9rem;
		cursor: pointer;
	}
	.btn-secondary:hover:not(:disabled) {
		background: color-mix(in srgb, var(--accent) 12%, transparent);
	}
	.btn-secondary:disabled {
		opacity: 0.45;
		cursor: not-allowed;
	}
	.btn-ghost {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		background: var(--bg-tertiary);
		color: var(--text-primary);
		border: 1px solid var(--border);
		padding: 3px 9px;
		border-radius: 6px;
		font-size: 0.78rem;
		cursor: pointer;
	}
	.btn-ghost:hover:not(:disabled) {
		border-color: var(--accent);
	}
	.btn-ghost:disabled {
		opacity: 0.5;
	}
	.btn-primary:focus-visible,
	.btn-secondary:focus-visible,
	.btn-ghost:focus-visible {
		outline: 2px solid var(--accent);
		outline-offset: 2px;
	}
	.field-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
	}
	.valid,
	.invalid {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		font-size: 0.78rem;
	}
	.valid {
		color: var(--success);
	}
	.invalid {
		color: var(--warning);
	}
	.how {
		display: flex;
		flex-direction: column;
		gap: 10px;
	}
	.how h4 {
		margin: 0;
		font-size: 0.85rem;
		font-weight: 600;
		color: var(--text-secondary);
	}
	.how ol {
		list-style: none;
		margin: 0;
		padding: 0;
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
		gap: 12px;
	}
	.how li {
		display: flex;
		gap: 10px;
		align-items: flex-start;
	}
	.how p {
		margin: 2px 0 0;
		font-size: 0.82rem;
		color: var(--text-secondary);
	}
	.step-n {
		display: grid;
		place-items: center;
		width: 24px;
		height: 24px;
		border-radius: 50%;
		background: var(--bg-tertiary);
		border: 1px solid var(--border);
		font-size: 0.78rem;
		font-weight: 700;
		flex-shrink: 0;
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
	.btn-primary:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}
</style>
