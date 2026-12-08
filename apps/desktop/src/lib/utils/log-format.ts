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

/**
 * JSON.stringify that survives circular refs, BigInt and nested Errors.
 *
 * Only a reference to one of the value's own ANCESTORS is "[Circular]"; the same
 * object appearing twice in different branches is serialized both times.
 */
function stringifySafe(value: object): string {
	// Ancestors of the node being visited: `orig` is the input object, `out` what
	// the replacer returned for it (the holder JSON.stringify passes as `this`).
	const stack: { orig: object; out: object }[] = [];
	try {
		const text = JSON.stringify(value, function (this: unknown, _key: string, v: unknown) {
			if (typeof v === 'bigint') return `${v}n`;
			if (typeof v !== 'object' || v === null) return v;

			// Unwind to the holder of this value.
			while (stack.length > 0 && stack[stack.length - 1].out !== this) stack.pop();
			if (stack.some((a) => a.orig === v)) return '[Circular]';

			let out: object = v;
			if (v instanceof Error) {
				out = { name: v.name, message: v.message, stack: v.stack, cause: v.cause };
			}
			stack.push({ orig: v, out });
			return out;
		});
		// JSON.stringify returns undefined for e.g. a function-only value.
		return text ?? String(value);
	} catch {
		return Object.prototype.toString.call(value);
	}
}
