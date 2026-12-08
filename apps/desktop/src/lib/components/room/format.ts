// Display helpers for the room UI (no stores, no Tauri).

export function fmt(template: string, vars: Record<string, string | number>): string {
	return template.replace(/\{(\w+)\}/g, (_, k: string) => String(vars[k] ?? ''));
}

export function fmtSize(bytes: number): string {
	if (bytes < 1024) return `${bytes} B`;
	const units = ['KB', 'MB', 'GB', 'TB'];
	let v = bytes / 1024;
	let i = 0;
	while (v >= 1024 && i < units.length - 1) {
		v /= 1024;
		i++;
	}
	return `${v.toFixed(v >= 100 ? 0 : 1)} ${units[i]}`;
}

export function fmtDate(mtimeUtc: number | null): string {
	if (mtimeUtc == null) return '';
	// Accept seconds or milliseconds.
	const ms = mtimeUtc < 1e12 ? mtimeUtc * 1000 : mtimeUtc;
	try {
		return new Date(ms).toLocaleDateString(undefined, { day: 'numeric', month: 'short', year: 'numeric' });
	} catch {
		return '';
	}
}

const KNOWN_ENDED = ['host_left', 'host_lost', 'kicked', 'rejected', 'bad_secret', 'full', 'version', 'left', 'error'];

/** i18n key for a roomEndedReason code. */
export function endedKey(reason: string | null): string {
	return reason && KNOWN_ENDED.includes(reason) ? `room.ended.${reason}` : 'room.ended.unknown';
}
