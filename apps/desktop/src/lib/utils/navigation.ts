/**
 * Bookkeeping for queue navigation (`playAt` in player-service.ts), pure so the
 * race rules are testable.
 *
 * Resolving a Mega URL takes long enough for the user to press next several
 * times, or for EOF auto-advance to land in the middle of it. The rules:
 *  - the LATEST request wins; an older one that wakes up afterwards must neither
 *    load, nor roll the index back, nor report an error;
 *  - a relative request ("next") is relative to where the queue is HEADING (the
 *    pending target), not to the index of the file currently playing, otherwise
 *    n/n/n computes the same target three times.
 */
export class NavigationTracker {
	private generation = 0;
	private pendingTarget: number | null = null;

	/** Register a new request for `target`; returns its token. Supersedes older ones. */
	begin(target: number): number {
		this.generation += 1;
		this.pendingTarget = target;
		return this.generation;
	}

	/** True while `token` is still the most recent request. */
	isLatest(token: number): boolean {
		return token === this.generation;
	}

	/** Mark `token` done. Only the latest request clears the pending target. */
	finish(token: number): void {
		if (token === this.generation) this.pendingTarget = null;
	}

	/** True while some request has not finished. */
	get inFlight(): boolean {
		return this.pendingTarget !== null;
	}

	/** Index a relative move should start from. */
	baseIndex(currentIndex: number): number {
		return this.pendingTarget ?? currentIndex;
	}
}

/** `base + delta` if it is a valid queue index, else null. */
export function relativeTarget(base: number, delta: number, length: number): number | null {
	const target = base + delta;
	return target >= 0 && target < length ? target : null;
}
