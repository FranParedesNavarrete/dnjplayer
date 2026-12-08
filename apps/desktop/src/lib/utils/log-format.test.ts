import { describe, expect, it } from 'vitest';
import { formatLogArg, formatLogArgs } from './log-format';

describe('formatLogArg', () => {
	it('passes strings through and stringifies primitives', () => {
		expect(formatLogArg('hi')).toBe('hi');
		expect(formatLogArg(3)).toBe('3');
		expect(formatLogArg(undefined)).toBe('undefined');
		expect(formatLogArg(null)).toBe('null');
	});

	it('serializes an Error with name, message and stack (not "{}")', () => {
		const err = new TypeError('boom');
		const out = formatLogArg(err);
		expect(out).toContain('TypeError: boom');
		expect(out).not.toBe('{}');
	});

	it('serializes an Error without a stack', () => {
		const err = new Error('nostack');
		err.stack = undefined;
		expect(formatLogArg(err)).toBe('Error: nostack');
	});

	it('serializes Errors nested in objects', () => {
		const out = formatLogArg({ cause: new Error('inner') });
		expect(out).toContain('"message":"inner"');
	});

	it('survives circular references', () => {
		const a: Record<string, unknown> = { name: 'a' };
		a.self = a;
		const out = formatLogArg(a);
		expect(out).toContain('[Circular]');
		expect(out).toContain('"name":"a"');
	});

	it('does not mark a repeated, non-circular reference as circular', () => {
		const shared = { n: 1 };
		const out = formatLogArg({ a: shared, b: shared, list: [shared, shared] });
		expect(out).not.toContain('[Circular]');
		expect(out).toBe('{"a":{"n":1},"b":{"n":1},"list":[{"n":1},{"n":1}]}');
	});

	it('serializes Error.cause', () => {
		const err = new Error('outer', { cause: new Error('root cause') });
		expect(formatLogArg({ err })).toContain('root cause');
	});

	it('survives BigInt, top-level and nested', () => {
		expect(formatLogArg(10n)).toBe('10n');
		expect(formatLogArg({ n: 5n })).toBe('{"n":"5n"}');
	});

	it('never throws on hostile objects', () => {
		const hostile = {
			get boom(): never {
				throw new Error('getter');
			},
		};
		expect(() => formatLogArg(hostile)).not.toThrow();
		const revoked = Proxy.revocable({}, {});
		revoked.revoke();
		expect(() => formatLogArg(revoked.proxy)).not.toThrow();
	});
});

describe('formatLogArgs', () => {
	it('joins with spaces', () => {
		expect(formatLogArgs(['a', 1, { b: 2 }])).toBe('a 1 {"b":2}');
	});
});
