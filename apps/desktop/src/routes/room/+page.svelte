<script lang="ts">
	import { onMount } from 'svelte';
	import { Users, ArrowLeft } from 'lucide-svelte';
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
		<p class="hint">{$t['room.sameFileHint']}</p>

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
				<h3>{$t['room.createTitle']}</h3>
				<p class="hint">{$t['room.createHint']}</p>
				<button class="btn-primary" disabled={busy || !nameOk} onclick={onCreate}>
					{$roomStatus === 'creating' ? $t['room.creating'] : $t['room.createBtn']}
				</button>
			</section>

			<section class="card">
				<h3>{$t['room.joinTitle']}</h3>
				<p class="hint">{$t['room.joinHint']}</p>
				<label class="field">
					<span>{$t['room.invite']}</span>
					<textarea
						rows="3"
						bind:value={invite}
						placeholder={$t['room.invitePlaceholder']}
						disabled={busy}
						spellcheck="false"
						autocomplete="off"
					></textarea>
				</label>
				<button class="btn-primary" disabled={busy || !nameOk || invite.trim().length === 0} onclick={onJoin}>
					{$roomStatus === 'connecting' ? $t['room.connecting'] : $t['room.joinBtn']}
				</button>
			</section>
		</div>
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
	.btn-primary:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}
</style>
