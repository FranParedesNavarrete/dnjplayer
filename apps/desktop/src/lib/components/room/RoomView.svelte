<script lang="ts">
	import { Check, X, Copy, LogOut, UserMinus } from 'lucide-svelte';
	import { t } from '$lib/i18n';
	import {
		roomRole,
		roomStatus,
		roomName,
		selfPeer,
		members,
		pendingJoins,
		connInfo,
		guestControl,
		matchState,
		syncDiag,
		waitingFor
	} from '$lib/stores/room';
	import {
		leaveRoom,
		copyInvite,
		decideJoin,
		kickMember,
		setGuestControl,
		chooseMatch
	} from '$lib/services/room-service';
	import type { GuestControl } from '$lib/types/room';
	import { fmt, fmtSize, fmtDate } from './format';

	// The same in-room content for the /room page and the player panel.
	let { compact = false }: { compact?: boolean } = $props();

	const POLICIES: GuestControl[] = ['none', 'playpause', 'full'];
	const isHost = $derived($roomRole === 'host');
	const label = (key: string) => $t[key];
</script>

<div class="room-view" class:compact>
	{#if !compact}
		<div class="room-head">
			<h3>{$roomName}</h3>
			<span class="role">{isHost ? $t['room.roleHost'] : $t['room.roleGuest']}</span>
		</div>
	{/if}

	{#if isHost}
		{#if $pendingJoins.length > 0}
			<section>
				<h4>{$t['room.pendingTitle']}</h4>
				{#each $pendingJoins as j (j.peer)}
					<div class="row pending">
						<span class="name">{j.displayName}<small>{j.os}</small></span>
						<span class="actions">
							<button class="btn ok" onclick={() => void decideJoin(j.peer, true)}>
								<Check size={14} strokeWidth={2.2} />{$t['room.accept']}
							</button>
							<button class="btn" onclick={() => void decideJoin(j.peer, false)}>
								<X size={14} strokeWidth={2.2} />{$t['room.reject']}
							</button>
						</span>
					</div>
				{/each}
			</section>
		{/if}

		<div class="toolbar">
			<button class="btn" onclick={() => void copyInvite()}>
				<Copy size={14} strokeWidth={2} />{$t['room.copyInvite']}
			</button>
			<label class="policy">
				<span>{$t['room.guestControl']}</span>
				<select
					value={$guestControl}
					onchange={(e) => void setGuestControl(e.currentTarget.value as GuestControl)}
				>
					{#each POLICIES as p (p)}
						<option value={p}>{label(`room.guestControl.${p}`)}</option>
					{/each}
				</select>
			</label>
		</div>
	{:else}
		<section>
			<div class="kv">
				<span>{$t['room.host']}</span>
				<b>{$members.find((m) => m.role === 'host')?.displayName ?? $roomName}</b>
			</div>
			{#if $roomStatus === 'pending'}
				<p class="note">{$t['room.waitingApproval']}</p>
			{:else}
				<div class="kv">
					<span>{$t['room.connection']}</span>
					<b>
						{#if $connInfo}
							<span class="badge" class:direct={$connInfo.direct}>
								{$connInfo.direct ? $t['room.direct'] : $t['room.relay']} · {Math.round($connInfo.rttMs)} ms
							</span>
						{:else}
							{$t['room.active']}
						{/if}
					</b>
				</div>
			{/if}
		</section>

		{#if $roomStatus !== 'pending'}
			<section>
				<h4>{$t['room.match.title']}</h4>
				{#if $matchState.wanted}
					<p class="note">{fmt($t['room.match.wanted'], { name: $matchState.wanted.name })}</p>
				{/if}
				{#if $matchState.status === 'searching'}
					<p class="note">{$t['room.match.searching']}</p>
				{:else if $matchState.status === 'found' && $matchState.chosen}
					<p class="note ok-text">{fmt($t['room.match.found'], { name: $matchState.chosen.name })}</p>
				{:else if $matchState.status === 'ambiguous'}
					<p class="note">{$t['room.match.ambiguous']}</p>
					{#each $matchState.candidates as c (c.path)}
						<div class="row">
							<span class="name">
								{c.name}
								<small>{fmtSize(c.size)}{fmtDate(c.mtimeUtc) ? ' · ' + fmtDate(c.mtimeUtc) : ''}</small>
							</span>
							<button class="btn" onclick={() => void chooseMatch(c.path)}>{$t['room.match.use']}</button>
						</div>
					{/each}
				{:else if $matchState.status === 'none'}
					<p class="note warn-text">{$t['room.match.none']}</p>
				{:else if $matchState.status === 'error'}
					<p class="note warn-text">{$t['room.match.error']}</p>
				{:else if $matchState.status === 'idle'}
					<p class="note">{$t['room.match.idle']}</p>
				{/if}
			</section>

			{#if $syncDiag}
				<section>
					<h4>{$t['room.sync.title']}</h4>
					<div class="kv">
						<span>{$t['room.sync.drift']}</span>
						<b>{Math.round($syncDiag.driftMs)} ms</b>
					</div>
					<div class="kv">
						<span>{$t['room.sync.speed']}</span>
						<b>{$syncDiag.factor.toFixed(3)}x</b>
					</div>
				</section>
			{/if}
		{/if}
	{/if}

	{#if $waitingFor.length > 0}
		<p class="note warn-text">{fmt($t['room.waitingFor'], { names: $waitingFor.join(', ') })}</p>
	{/if}

	{#if isHost || $members.length > 0}
		<section>
			<h4>{$t['room.membersTitle']}</h4>
			{#each $members as m (m.peer)}
				<div class="row">
					<span class="name">
						{m.displayName}{m.peer === $selfPeer ? ` (${$t['room.you']})` : ''}
						<small>{m.role === 'host' ? $t['room.roleHost'] : $t['room.roleGuest']}</small>
					</span>
					<span class="meta">
						{#if m.state}<span class="state s-{m.state}">{label(`room.state.${m.state}`)}</span>{/if}
						{#if m.driftMs != null}<span class="mono">{Math.round(m.driftMs)} ms</span>{/if}
						{#if isHost && m.role === 'guest' && m.rttMs != null}
							<span class="badge" class:direct={m.direct}>
								{m.direct ? $t['room.direct'] : $t['room.relay']} · {Math.round(m.rttMs)} ms
							</span>
						{/if}
						{#if isHost && m.role === 'guest' && m.peer !== $selfPeer}
							<button class="btn danger" onclick={() => void kickMember(m.peer)} title={$t['room.kick']}>
								<UserMinus size={14} strokeWidth={2} />{#if !compact}{$t['room.kick']}{/if}
							</button>
						{/if}
					</span>
				</div>
			{:else}
				<p class="note">{$t['room.noMembers']}</p>
			{/each}
		</section>
	{/if}

	<div class="footer">
		<button class="btn danger solid" onclick={() => void leaveRoom()}>
			<LogOut size={14} strokeWidth={2} />{isHost ? $t['room.close'] : $t['room.leave']}
		</button>
	</div>
</div>

<style>
	.room-view {
		display: flex;
		flex-direction: column;
		gap: 16px;
		color: inherit;
	}
	.room-view.compact {
		gap: 10px;
		font-size: 0.78rem;
	}
	.room-head {
		display: flex;
		align-items: baseline;
		gap: 10px;
	}
	.room-head h3 {
		font-size: 1.15rem;
		margin: 0;
	}
	.role {
		font-size: 0.75rem;
		opacity: 0.7;
	}
	section {
		display: flex;
		flex-direction: column;
		gap: 6px;
	}
	h4 {
		margin: 0;
		font-size: 0.72rem;
		text-transform: uppercase;
		letter-spacing: 0.04em;
		opacity: 0.65;
	}
	.row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
		padding: 6px 0;
		border-bottom: 1px solid color-mix(in srgb, currentColor 12%, transparent);
	}
	.name {
		display: flex;
		flex-direction: column;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.name small {
		opacity: 0.6;
		font-size: 0.72rem;
	}
	.meta,
	.actions {
		display: flex;
		align-items: center;
		gap: 8px;
		flex-shrink: 0;
	}
	.kv {
		display: flex;
		justify-content: space-between;
		gap: 10px;
	}
	.kv span {
		opacity: 0.7;
	}
	.mono {
		font-variant-numeric: tabular-nums;
		opacity: 0.8;
	}
	.note {
		margin: 0;
		opacity: 0.8;
	}
	.ok-text {
		color: var(--success, #3fb950);
		opacity: 1;
	}
	.warn-text {
		color: var(--warning, #d29922);
		opacity: 1;
	}
	.badge {
		font-size: 0.7rem;
		padding: 1px 7px;
		border-radius: 10px;
		border: 1px solid color-mix(in srgb, var(--warning, #d29922) 60%, transparent);
		color: var(--warning, #d29922);
		white-space: nowrap;
	}
	.badge.direct {
		border-color: color-mix(in srgb, var(--success, #3fb950) 60%, transparent);
		color: var(--success, #3fb950);
	}
	.state {
		font-size: 0.72rem;
	}
	.s-stalled,
	.s-no_content,
	.s-error {
		color: var(--warning, #d29922);
	}
	.s-playing {
		color: var(--success, #3fb950);
	}
	.toolbar {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
	}
	.policy {
		display: flex;
		align-items: center;
		gap: 8px;
	}
	.policy span {
		opacity: 0.7;
	}
	select {
		background: color-mix(in srgb, currentColor 10%, transparent);
		color: inherit;
		border: 1px solid color-mix(in srgb, currentColor 20%, transparent);
		border-radius: 6px;
		padding: 4px 6px;
		font-size: inherit;
		max-width: 260px;
	}
	select option {
		color: #000;
	}
	.btn {
		display: inline-flex;
		align-items: center;
		gap: 5px;
		padding: 5px 10px;
		border-radius: 6px;
		border: 1px solid color-mix(in srgb, currentColor 22%, transparent);
		background: color-mix(in srgb, currentColor 8%, transparent);
		color: inherit;
		font-size: inherit;
		cursor: pointer;
	}
	.btn:hover {
		background: color-mix(in srgb, currentColor 16%, transparent);
	}
	.btn.ok {
		border-color: var(--success, #3fb950);
		color: var(--success, #3fb950);
	}
	.btn.danger {
		color: var(--danger, #f85149);
		border-color: color-mix(in srgb, var(--danger, #f85149) 50%, transparent);
	}
	.btn.solid {
		background: color-mix(in srgb, var(--danger, #f85149) 18%, transparent);
	}
	.footer {
		display: flex;
		justify-content: flex-end;
	}
</style>
