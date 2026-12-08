// Per-folder scroll restoration shared by both file browsers.
//
// Each browser owns one memory at MODULE scope, so positions also survive leaving the
// browser (play a file, come back) and going up to a parent folder lands where the
// user left it. The key is whatever identifies a listing (a path, a section).

export interface ScrollMemory {
	/** Remember the container's offset under `key`. */
	save(key: string, el: HTMLElement | null): void;
	/** Put the container back at `key`'s offset (top if never seen). */
	restore(key: string, el: HTMLElement | null): void;
	/** The element that actually scrolls: the list under `root`, else the first scrollable ancestor. */
	find(root: HTMLElement | undefined | null): HTMLElement | null;
}

export function createScrollMemory(listSelector = '.file-list'): ScrollMemory {
	const positions = new Map<string, number>();
	return {
		save(key, el) {
			if (el) positions.set(key, el.scrollTop);
		},
		restore(key, el) {
			if (el) el.scrollTop = positions.get(key) ?? 0;
		},
		find(root) {
			let el: HTMLElement | null = root?.querySelector<HTMLElement>(listSelector) ?? root ?? null;
			while (el) {
				const { overflowY } = getComputedStyle(el);
				if ((overflowY === 'auto' || overflowY === 'scroll') && el.scrollHeight > el.clientHeight) {
					return el;
				}
				el = el.parentElement;
			}
			return null;
		}
	};
}
