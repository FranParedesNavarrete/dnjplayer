<script lang="ts">
	import {
		Check,
		X,
		Copy,
		LogOut,
		UserMinus,
		Users,
		Loader2,
		CheckCircle2,
		AlertTriangle,
		SearchX,
		Film,
		Crown,
		Wifi,
		Radio
	} from 'lucide-svelte';
	import { t } from '$lib/i18n';
	import {
		roomRole,
		roomStatus,
		roomName,
		inviteCode,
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
	const initial = (name: string) => (name.trim().charAt(0) || '?').toUpperCase();
	const hostName = $derived($members.find((m) => m.role === 'host')?.displayName ?? $roomName);
</script>

{#snippet connBadge(direct: boolean, rttMs: number)}
	<span class="badge" class:direct>
		{#if direct}<Wifi size={11} strokeWidth={2.2} />{:else}<Radio size={11} strokeWidth={2.2} />{/if}
		{direct ? $t['room.direct'] : $t['room.relay']} · {Math.round(rttMs)} ms
	</span>
{/snippet}

<div class="room-view" class:compact>
	<header class="head">
		<div class="head-top">
			{#if compact}<span class="head-icon"><Users size={15} strokeWidth={1.9} /></span>{/if}
			<div class="head-text">
				<h3>{isHost ? $roomName : hostName}</h3>
				<div class="chips">
					<span class="chip role" class:host={isHost}>
						{#if isHost}<Crown size={11} strokeWidth={2.2} />{/if}
						{isHost ? $t['room.roleHost'] : $t['room.roleGuest']}
					</span>
					<span class="chip">{fmt($t['room.membersCount'], { n: Math.max($members.length, 1) })}</span>
					{#if !isHost && $connInfo}{@render connBadge($connInfo.direct, $connInfo.rttMs)}{/if}
				</div>
			</div>
			<!-- On the page the way out sits with the title, where "close" is
			     expected; the player panel keeps it at the bottom (see .footer). -->
			{#if !compact}
				<button class="btn leave" onclick={() => void leaveRoom()}>
					<LogOut size={14} strokeWidth={2} />{isHost ? $t['room.close'] : $t['room.leave']}
				</button>
			{/if}
		</div>
	</header>

	<!-- One list, one row per thing (same shape as the lobby on /room). In the
	     compact player panel `.rows` dissolves and its children stack as before. -->
	<div class="rows">
	{#if isHost}
		<div class="row">
			<div class="row-text">
				<b>{$t['room.invite']}</b>
				{#if !compact && $inviteCode}<span class="code">{$inviteCode}</span>{/if}
			</div>
			<button class="btn primary" onclick={() => void copyInvite()}>
				<Copy size={14} strokeWidth={2} />{$t['room.copyInvite']}
			</button>
		</div>
		<label class="row">
			<span class="row-text"><b>{$t['room.guestControl']}</b></span>
			<select
				value={$guestControl}
				onchange={(e) => void setGuestControl(e.currentTarget.value as GuestControl)}
			>
				{#each POLICIES as p (p)}
					<option value={p}>{label(`room.guestControl.${p}`)}</option>
				{/each}
			</select>
		</label>
	{/if}

	{#if isHost && $pendingJoins.length > 0}
		<section class="pending-card">
			<h4>{$t['room.pendingTitle']} · {$pendingJoins.length}</h4>
			{#each $pendingJoins as j (j.peer)}
				<div class="person">
					<span class="avatar warn">{initial(j.displayName)}</span>
					<span class="name">
						{j.displayName}
						<small>{$t['room.pendingHint']} · {j.os}</small>
					</span>
					<span class="actions">
						<button class="btn ok solid" onclick={() => void decideJoin(j.peer, true)}>
							<Check size={14} strokeWidth={2.4} />{$t['room.accept']}
						</button>
						<button class="btn" onclick={() => void decideJoin(j.peer, false)}>
							<X size={14} strokeWidth={2.4} />{compact ? '' : $t['room.reject']}
						</button>
					</span>
				</div>
			{/each}
		</section>
	{/if}

	{#if !isHost}
		{#if $roomStatus === 'pending'}
			<section class="status-card">
				<span class="status-icon spin"><Loader2 size={18} strokeWidth={2} /></span>
				<div>
					<b>{$t['room.waitingHostTitle']}</b>
					<p>{$t['room.waitingApproval']}</p>
				</div>
			</section>
		{:else}
			<section class="status-card" class:ok={$matchState.status === 'found'} class:bad={$matchState.status === 'none' || $matchState.status === 'error'}>
				<span class="status-icon" class:spin={$matchState.status === 'searching'}>
					{#if $matchState.status === 'searching'}<Loader2 size={18} strokeWidth={2} />
					{:else if $matchState.status === 'found'}<CheckCircle2 size={18} strokeWidth={2} />
					{:else if $matchState.status === 'ambiguous'}<AlertTriangle size={18} strokeWidth={2} />
					{:else if $matchState.status === 'none' || $matchState.status === 'error'}<SearchX size={18} strokeWidth={2} />
					{:else}<Film size={18} strokeWidth={2} />{/if}
				</span>
				<div class="status-body">
					<b>
						{#if $matchState.status === 'searching'}{$t['room.matchTitleSearching']}
						{:else if $matchState.status === 'found'}{$t['room.matchTitleFound']}
						{:else if $matchState.status === 'ambiguous'}{$t['room.matchTitlePick']}
						{:else if $matchState.status === 'none' || $matchState.status === 'error'}{$t['room.matchTitleNone']}
						{:else}{$t['room.match.title']}{/if}
					</b>
					{#if $matchState.wanted}
						<p class="file">{$matchState.wanted.name}</p>
					{/if}
					{#if $matchState.status === 'searching'}
						<p>{$t['room.match.searching']}</p>
					{:else if $matchState.status === 'found' && $matchState.chosen}
						<p>{fmt($t['room.match.found'], { name: $matchState.chosen.name })}</p>
					{:else if $matchState.status === 'ambiguous'}
						<p>{$t['room.match.ambiguous']}</p>
						{#each $matchState.candidates as c (c.path)}
							<div class="cand">
								<span class="name">
									{c.name}
									<small>{fmtSize(c.size)}{fmtDate(c.mtimeUtc) ? ' · ' + fmtDate(c.mtimeUtc) : ''}</small>
								</span>
								<button class="btn" onclick={() => void chooseMatch(c.path)}>{$t['room.match.use']}</button>
							</div>
						{/each}
					{:else if $matchState.status === 'none'}
						<p>{$t['room.match.none']}</p>
					{:else if $matchState.status === 'error'}
						<p>{$t['room.match.error']}</p>
					{:else if $matchState.status === 'idle'}
						<p>{$t['room.match.idle']}</p>
					{/if}
					{#if $syncDiag}
						<p class="sync">
							{$t['room.sync.drift']} <b class="mono">{Math.round($syncDiag.driftMs)} ms</b>
							· {$t['room.sync.speed']} <b class="mono">{$syncDiag.factor.toFixed(3)}x</b>
						</p>
					{/if}
				</div>
			</section>
		{/if}
	{/if}

	{#if $waitingFor.length > 0}
		<p class="waiting"><Loader2 size={13} class="spin" />{fmt($t['room.waitingFor'], { names: $waitingFor.join(', ') })}</p>
	{/if}

	<section class="members">
		<h4>{$t['room.membersTitle']}</h4>
		{#each $members as m (m.peer)}
			<div class="person">
				<span class="avatar" class:host={m.role === 'host'}>{initial(m.displayName)}</span>
				<span class="name">
					{m.displayName}{m.peer === $selfPeer ? ` (${$t['room.you']})` : ''}
					<small>{m.role === 'host' ? $t['room.roleHost'] : $t['room.roleGuest']}</small>
				</span>
				<span class="meta">
					{#if m.state}<span class="pill s-{m.state}">{label(`room.state.${m.state}`)}</span>{/if}
					{#if m.driftMs != null}<span class="mono dim">{Math.round(m.driftMs)} ms</span>{/if}
					{#if isHost && m.role === 'guest' && m.rttMs != null && !compact}
						{@render connBadge(!!m.direct, m.rttMs)}
					{/if}
					{#if isHost && m.role === 'guest' && m.peer !== $selfPeer}
						<button class="btn danger" onclick={() => void kickMember(m.peer)} title={$t['room.kick']}>
							<UserMinus size={14} strokeWidth={2} />{#if !compact}{$t['room.kick']}{/if}
						</button>
					{/if}
				</span>
			</div>
		{:else}
			<p class="empty">{$t['room.noMembers']}</p>
		{/each}
	</section>
	</div>

	{#if compact}
		<div class="footer">
			<button class="btn leave" onclick={() => void leaveRoom()}>
				<LogOut size={14} strokeWidth={2} />{isHost ? $t['room.close'] : $t['room.leave']}
			</button>
		</div>
	{/if}
</div>

<style>
	.room-view {
		--soft: color-mix(in srgb, currentColor 6%, transparent);
		--line: color-mix(in srgb, currentColor 14%, transparent);
		display: flex;
		flex-direction: column;
		gap: 14px;
		color: inherit;
	}
	.room-view.compact {
		gap: 10px;
		font-size: 0.78rem;
	}
	.head {
		display: flex;
		flex-direction: column;
		gap: 12px;
	}
	.head-top {
		display: flex;
		align-items: center;
		gap: 12px;
	}
	.head-icon {
		display: grid;
		place-items: center;
		width: 40px;
		height: 40px;
		border-radius: 10px;
		background: color-mix(in srgb, var(--accent, #58a6ff) 18%, transparent);
		color: var(--accent, #58a6ff);
		flex-shrink: 0;
	}
	.compact .head-icon {
		width: 28px;
		height: 28px;
		border-radius: 8px;
	}
	.head-text {
		min-width: 0;
	}
	.head h3 {
		margin: 0;
		font-size: 1.15rem;
		overflow-wrap: anywhere;
	}
	.compact .head h3 {
		font-size: 0.9rem;
	}
	.chips {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
		margin-top: 4px;
	}
	.chip {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		font-size: 0.72rem;
		padding: 1px 8px;
		border-radius: 10px;
		background: var(--soft);
		border: 1px solid var(--line);
	}
	.chip.role.host {
		color: var(--accent, #58a6ff);
		border-color: color-mix(in srgb, var(--accent, #58a6ff) 45%, transparent);
	}
	.badge {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		font-size: 0.7rem;
		padding: 1px 8px;
		border-radius: 10px;
		border: 1px solid color-mix(in srgb, var(--warning, #d29922) 55%, transparent);
		color: var(--warning, #d29922);
		white-space: nowrap;
	}
	.badge.direct {
		border-color: color-mix(in srgb, var(--success, #3fb950) 55%, transparent);
		color: var(--success, #3fb950);
	}
	h4 {
		margin: 0 0 6px;
		font-size: 0.78rem;
		font-weight: 600;
		opacity: 0.7;
	}
	.pending-card,
	.status-card,
	.members {
		border: 1px solid var(--line);
		border-radius: 10px;
		padding: 12px;
		background: var(--soft);
	}
	.compact .pending-card,
	.compact .status-card,
	.compact .members {
		padding: 8px;
	}
	.pending-card {
		border-color: color-mix(in srgb, var(--warning, #d29922) 60%, transparent);
		background: color-mix(in srgb, var(--warning, #d29922) 10%, transparent);
	}
	.status-card {
		display: flex;
		gap: 12px;
		align-items: flex-start;
	}
	.status-card.ok {
		border-color: color-mix(in srgb, var(--success, #3fb950) 50%, transparent);
	}
	.status-card.bad {
		border-color: color-mix(in srgb, var(--danger, #f85149) 50%, transparent);
	}
	.status-icon {
		display: flex;
		margin-top: 1px;
		opacity: 0.85;
	}
	.status-card.ok .status-icon {
		color: var(--success, #3fb950);
	}
	.status-card.bad .status-icon {
		color: var(--danger, #f85149);
	}
	.status-card p {
		margin: 3px 0 0;
		opacity: 0.8;
	}
	.status-card .file {
		opacity: 1;
		font-weight: 500;
		overflow-wrap: anywhere;
	}
	.status-card .sync {
		font-size: 0.78rem;
	}
	.status-body {
		min-width: 0;
		flex: 1;
	}
	.spin,
	:global(.room-view .spin) {
		animation: room-spin 1s linear infinite;
	}
	@keyframes room-spin {
		to {
			transform: rotate(360deg);
		}
	}
	.waiting {
		display: flex;
		align-items: center;
		gap: 6px;
		margin: 0;
		color: var(--warning, #d29922);
	}
	.person {
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 6px 0;
	}
	.person + .person {
		border-top: 1px solid var(--line);
	}
	.avatar {
		display: grid;
		place-items: center;
		width: 30px;
		height: 30px;
		border-radius: 50%;
		font-weight: 700;
		font-size: 0.85rem;
		background: var(--soft);
		border: 1px solid var(--line);
		flex-shrink: 0;
	}
	.compact .avatar {
		width: 24px;
		height: 24px;
		font-size: 0.72rem;
	}
	.avatar.host {
		background: color-mix(in srgb, var(--accent, #58a6ff) 20%, transparent);
		border-color: color-mix(in srgb, var(--accent, #58a6ff) 55%, transparent);
		color: var(--accent, #58a6ff);
	}
	.avatar.warn {
		background: color-mix(in srgb, var(--warning, #d29922) 22%, transparent);
		border-color: color-mix(in srgb, var(--warning, #d29922) 55%, transparent);
		color: var(--warning, #d29922);
	}
	.name {
		display: flex;
		flex-direction: column;
		min-width: 0;
		flex: 1;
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
	.pill {
		font-size: 0.7rem;
		padding: 2px 9px;
		border-radius: 10px;
		background: var(--soft);
		border: 1px solid var(--line);
		white-space: nowrap;
	}
	.s-playing,
	.s-ready {
		color: var(--success, #3fb950);
		border-color: color-mix(in srgb, var(--success, #3fb950) 50%, transparent);
		background: color-mix(in srgb, var(--success, #3fb950) 12%, transparent);
	}
	.s-loading {
		color: var(--accent, #58a6ff);
		border-color: color-mix(in srgb, var(--accent, #58a6ff) 50%, transparent);
		background: color-mix(in srgb, var(--accent, #58a6ff) 12%, transparent);
	}
	.s-stalled {
		color: var(--warning, #d29922);
		border-color: color-mix(in srgb, var(--warning, #d29922) 50%, transparent);
		background: color-mix(in srgb, var(--warning, #d29922) 12%, transparent);
	}
	.s-no_content,
	.s-error {
		color: var(--danger, #f85149);
		border-color: color-mix(in srgb, var(--danger, #f85149) 50%, transparent);
		background: color-mix(in srgb, var(--danger, #f85149) 12%, transparent);
	}
	.mono {
		font-variant-numeric: tabular-nums;
	}
	.dim {
		opacity: 0.7;
		font-size: 0.75rem;
	}
	.empty {
		margin: 0;
		padding: 6px 0;
		opacity: 0.65;
	}
	.cand {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 10px;
		margin-top: 8px;
	}
	.row {
		display: flex;
		align-items: center;
		gap: 16px;
	}
	.row-text {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
		gap: 2px;
	}
	.code {
		font-family: ui-monospace, SFMono-Regular, Consolas, monospace;
		font-size: 0.8rem;
		color: var(--text-secondary);
		white-space: nowrap;
		overflow: hidden;
		text-overflow: ellipsis;
	}
	/* Player panel: no list chrome, the rows simply stack with the rest. */
	.compact .rows {
		display: contents;
	}
	.compact .row {
		gap: 8px;
	}
	.compact .row-text b {
		font-weight: 400;
		opacity: 0.7;
	}
	/* /room page: one bordered list, a divider between rows. */
	.room-view:not(.compact) {
		gap: 24px;
	}
	.room-view:not(.compact) .head-top {
		justify-content: space-between;
	}
	.room-view:not(.compact) .head h3 {
		font-size: 1.5rem;
		font-weight: 600;
	}
	.room-view:not(.compact) .chips {
		margin-top: 6px;
	}
	.room-view:not(.compact) .rows {
		display: flex;
		flex-direction: column;
		border: 1px solid var(--border);
		border-radius: 12px;
		background: var(--bg-secondary);
	}
	.room-view:not(.compact) .rows > :global(*) {
		margin: 0;
		padding: 16px 20px;
		border: 0;
		border-radius: 0;
		background: transparent;
	}
	.room-view:not(.compact) .rows > :global(* + *) {
		border-top: 1px solid var(--border);
	}
	.room-view:not(.compact) .rows > .pending-card {
		background: color-mix(in srgb, var(--warning, #d29922) 10%, transparent);
	}
	.room-view:not(.compact) .row-text b {
		font-size: 0.9375rem;
	}
	/* Same control size as the lobby's buttons and inputs. */
	.room-view:not(.compact) .btn,
	.room-view:not(.compact) select {
		font-size: 0.875rem;
	}
	.room-view:not(.compact) select {
		width: 260px;
		padding: 8px 10px;
		background: var(--bg-primary);
		border-color: var(--border);
	}
	.btn.primary {
		padding: 8px 16px;
		border-color: transparent;
		background: var(--accent, #58a6ff);
		color: var(--bg-primary, #0d1117);
		font-weight: 600;
	}
	.btn.primary:hover {
		background: var(--accent-hover, #79c0ff);
	}
	.compact .btn.primary {
		padding: 5px 10px;
	}
	select {
		background: var(--soft);
		color: inherit;
		border: 1px solid var(--line);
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
		border: 1px solid var(--line);
		background: var(--soft);
		color: inherit;
		font-size: inherit;
		cursor: pointer;
	}
	.btn:hover {
		background: color-mix(in srgb, currentColor 14%, transparent);
	}
	.btn:focus-visible,
	select:focus-visible {
		outline: 2px solid var(--accent, #58a6ff);
		outline-offset: 1px;
	}
	.btn.ok {
		border-color: var(--success, #3fb950);
		color: var(--success, #3fb950);
	}
	.btn.ok.solid {
		background: color-mix(in srgb, var(--success, #3fb950) 18%, transparent);
	}
	.btn.danger {
		color: var(--danger, #f85149);
		border-color: color-mix(in srgb, var(--danger, #f85149) 45%, transparent);
	}
	.btn.leave {
		background: transparent;
		color: var(--danger, #f85149);
		border-color: color-mix(in srgb, var(--danger, #f85149) 40%, transparent);
	}
	.btn.leave:hover {
		background: color-mix(in srgb, var(--danger, #f85149) 12%, transparent);
	}
	.footer {
		display: flex;
		justify-content: flex-end;
	}
	@media (prefers-reduced-motion: reduce) {
		.spin,
		:global(.room-view .spin) {
			animation: none;
		}
	}
</style>
