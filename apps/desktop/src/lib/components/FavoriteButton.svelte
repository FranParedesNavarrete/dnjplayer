<script lang="ts">
	import { Heart } from 'lucide-svelte';

	interface Props {
		active: boolean;
		/** Tooltip and accessible name, already translated and already describing the ACTION. */
		label: string;
		onToggle: () => void;
	}

	let { active, label, onToggle }: Props = $props();

	function handleClick(e: MouseEvent) {
		// The button lives inside a row whose own click navigates/plays.
		e.stopPropagation();
		onToggle();
	}
</script>

<!--
	Revealed by the enclosing `.file-entry-row` (hover / focus-within); a favorite is
	always visible. tabindex=-1: with a row focused, `f` is the keyboard route, so Tab
	still walks one stop per row.
-->
<button
	type="button"
	class="fav-btn"
	class:is-fav={active}
	title={label}
	aria-label={label}
	aria-pressed={active}
	tabindex="-1"
	onclick={handleClick}
>
	<Heart size={15} strokeWidth={1.8} fill={active ? 'currentColor' : 'none'} />
</button>

<style>
	.fav-btn {
		display: flex;
		align-items: center;
		justify-content: center;
		width: 30px;
		height: 30px;
		flex-shrink: 0;
		background: none;
		border: none;
		border-radius: 6px;
		color: var(--text-muted);
		cursor: pointer;
		opacity: 0;
		transition:
			color 0.15s,
			opacity 0.15s,
			transform 0.1s;
	}

	:global(.file-entry-row:hover) .fav-btn,
	:global(.file-entry-row:focus-within) .fav-btn,
	.fav-btn:focus-visible {
		opacity: 1;
	}

	.fav-btn:hover {
		color: var(--danger);
		transform: scale(1.12);
	}

	.fav-btn.is-fav {
		color: var(--danger);
		opacity: 1;
	}
</style>
