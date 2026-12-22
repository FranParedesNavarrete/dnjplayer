import type { MegaStatus } from '$lib/types/mega';

const FAST_POLL_MS = 2_000;
const SLOW_POLL_MS = 10_000;
/** Sondeos rápidos antes de espaciarlos: ~1 minuto. */
const FAST_POLLS = 30;
/** Respuestas `unknown` seguidas que se toleran antes de ofrecer el login. */
export const MAX_UNKNOWN = 15;

const UNREACHABLE: MegaStatus = {
	installed: true,
	server_running: false,
	session: 'unknown',
	email: null,
};

/**
 * Consulta la sesión y sigue preguntando hasta tener una respuesta definitiva.
 *
 * MEGAcmd tarda en restaurar la sesión al arrancar (minutos si no hay red), así
 * que una única consulta al abrir la app dejaba el login en pantalla con la
 * sesión abierta.
 */
export function createSessionWatcher(
	check: () => Promise<MegaStatus>,
	apply: (status: MegaStatus) => void
) {
	// Cada refresh() o stop() invalida lo anterior: una respuesta tardía no debe
	// deshacer un cierre de sesión ni pisar una consulta más reciente.
	let run = 0;
	let timer: ReturnType<typeof setTimeout> | undefined;

	function stop() {
		run++;
		clearTimeout(timer);
	}

	async function poll(id: number, polls: number, unknowns: number): Promise<void> {
		const status = await check().catch(() => UNREACHABLE);
		if (id !== run) return;

		const failures = status.session === 'unknown' ? unknowns + 1 : 0;
		if (failures >= MAX_UNKNOWN) {
			// Se deja de sondear: con el formulario a la vista, un cambio de estado
			// lo desmontaría mientras el usuario escribe.
			apply({ ...status, session: 'none' });
			return;
		}
		apply(status);
		if (!status.installed || status.session === 'active' || status.session === 'none') return;

		timer = setTimeout(
			() => void poll(id, polls + 1, failures),
			polls < FAST_POLLS ? FAST_POLL_MS : SLOW_POLL_MS
		);
	}

	/** Se resuelve con la primera respuesta; los sondeos siguen por su cuenta. */
	function refresh(): Promise<void> {
		stop();
		return poll(run, 0, 0);
	}

	return { refresh, stop };
}
