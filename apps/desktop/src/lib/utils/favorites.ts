// Pure helpers for the favorite hearts in the file browsers. Nothing here imports
// the SQL plugin (it cannot load under Node), so the persistence step is injected.

/** A copy of `set` with `key` present (`on`) or absent. */
export function withFavorite(set: ReadonlySet<string>, key: string, on: boolean): Set<string> {
	const next = new Set(set);
	if (on) next.add(key);
	else next.delete(key);
	return next;
}

/** Minimal shape of the keyboard event the shortcut needs. */
export interface KeyLike {
	key: string;
	ctrlKey: boolean;
	metaKey: boolean;
	altKey: boolean;
	shiftKey?: boolean;
	repeat?: boolean;
}

/**
 * Plain `f` (any layout, any case without modifiers) on a focused row toggles its
 * favorite. Modifier combos (Cmd+F, Ctrl+F...) are left to the app/OS and a held key
 * does not flip the heart back and forth. The caller only attaches this to row
 * buttons, so typing `f` in the search input never reaches it.
 */
export function isFavoriteShortcut(e: KeyLike): boolean {
	if (e.ctrlKey || e.metaKey || e.altKey || e.repeat) return false;
	return e.key === 'f' || e.key === 'F';
}

/**
 * Set a favorite to `on` optimistically: the UI state changes at once, `persist` writes
 * it, and a failure puts the previous state back and rethrows so the caller can notify.
 * The target state is explicit (not a toggle), so repeating the call is harmless.
 */
export async function setFavoriteOptimistic(opts: {
	key: string;
	on: boolean;
	current: () => ReadonlySet<string>;
	commit: (next: Set<string>) => void;
	persist: (on: boolean) => Promise<void>;
}): Promise<void> {
	const { key, on, current, commit, persist } = opts;
	const was = current().has(key);
	commit(withFavorite(current(), key, on));
	try {
		await persist(on);
	} catch (e) {
		commit(withFavorite(current(), key, was));
		throw e;
	}
}
