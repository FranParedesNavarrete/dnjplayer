import { megaCheckStatus } from '$lib/services/mega-service';
import { isConnected, megaInstalled, megaSession, userEmail } from '$lib/stores/mega';
import { createSessionWatcher } from '$lib/utils/session-watcher';
import type { MegaStatus } from '$lib/types/mega';

function applyStatus(status: MegaStatus) {
	megaInstalled.set(status.installed);
	megaSession.set(status.session);
	// Sin respuesta fiable se conserva lo último que se supo.
	if (status.session === 'unknown') return;
	isConnected.set(status.session === 'active');
	userEmail.set(status.email);
}

const watcher = createSessionWatcher(megaCheckStatus, applyStatus);

/** Punto único para actualizar el estado de la sesión de Mega en los stores. */
export const refreshMegaSession = watcher.refresh;

export function markMegaSignedOut() {
	watcher.stop();
	megaSession.set('none');
	isConnected.set(false);
	userEmail.set(null);
}
