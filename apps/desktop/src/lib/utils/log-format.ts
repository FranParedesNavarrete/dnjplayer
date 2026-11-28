/**
 * Message formatting for `$lib/log.ts`.
 *
 * Kept free of Tauri imports so it can be unit-tested under Node. The logger
 * must NEVER throw: it runs inside catch blocks, and a throw there would mask
 * the error being reported. So every path here is defensive.
 */

/** Longest stack we forward; the Rust log file is capped at 5 MiB. */
const MAX_STACK_CHARS = 4000;

/** One argument as text. Never throws. */
export function formatLogArg(arg: unknown): string {
	try {
		if (arg instanceof Error) return formatError(arg);
		if (typeof arg === 'string') return arg;
		if (typeof arg === 'bigint') return `${arg}n`;
		if (typeof arg === 'object' && arg !== null) return stringifySafe(arg);
		return String(arg);
	} catch {
		return '[unserializable]';
	}
}

/** Whole log line from the logger's arguments. */
export function formatLogArgs(args: unknown[]): string {
	return args.map(formatLogArg).join(' ');
}

function formatError(err: Error): string {
	const head = `${err.name}: ${err.message}`;
	const stack = typeof err.stack === 'string' ? err.stack : '';
	if (!stack) return head;
	// V8 stacks start with the "name: message" line already; Safari's do not.
	const body = stack.startsWith(head) ? stack : `${head}\n${stack}`;
	return body.length > MAX_STACK_CHARS ? `${body.slice(0, MAX_STACK_CHARS)}…` : body;
}

/** JSON.stringify that survives circular refs, BigInt and nested Errors. */
function stringifySafe(value: object): string {
	const seen = new WeakSet<object>();
	try {
		const text = JSON.stringify(value, (_key, v: unknown) => {
			if (typeof v === 'bigint') return `${v}n`;
			if (v instanceof Error) {
				return { name: v.name, message: v.message, stack: v.stack };
			}
			if (typeof v === 'object' && v !== null) {
				if (seen.has(v)) return '[Circular]';
				seen.add(v);
			}
			return v;
		});
		// JSON.stringify returns undefined for e.g. a function-only value.
		return text ?? String(value);
	} catch {
		return Object.prototype.toString.call(value);
	}
}
