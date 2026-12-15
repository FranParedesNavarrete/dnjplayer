<script lang="ts">
	import { onMount } from 'svelte';
	import { Download, RefreshCw, PackageOpen, Copy, Check, ExternalLink } from 'lucide-svelte';
	import { megaCheckStatus, megaOpenInstallPage, megaInstallInfo } from '$lib/services/mega-service';
	import { isConnected, userEmail, megaInstalled } from '$lib/stores/mega';
	import type { MegaCmdPackage } from '$lib/types/mega';
	import { t } from '$lib/i18n';
	import { log } from '$lib/log';

	const PAGE_URL = 'https://mega.nz/cmd';

	let opening = $state(false);
	let rechecking = $state(false);
	/** Paquete para esta distro Linux; null en macOS, Windows o distros sin paquete. */
	let pkg = $state<MegaCmdPackage | null>(null);
	let openFailed = $state(false);
	let copied = $state(false);

	onMount(() => {
		megaInstallInfo()
			.then((info) => (pkg = info))
			.catch((e) => log.warn('[megacmd] install info unavailable:', e));
	});

	async function open(packageFile: boolean) {
		opening = true;
		openFailed = false;
		try {
			await megaOpenInstallPage(packageFile);
		} catch (e) {
			// Antes el error se perdía y el botón parecía no hacer nada (Linux sin
			// navegador por defecto). Ahora se dice y queda el comando a mano.
			log.warn('[megacmd] could not open the browser:', e);
			openFailed = true;
		} finally {
			opening = false;
		}
	}

	async function copyCommand() {
		if (!pkg) return;
		try {
			await navigator.clipboard.writeText(pkg.install_command);
			copied = true;
			setTimeout(() => (copied = false), 2000);
		} catch (e) {
			log.warn('[megacmd] clipboard write failed:', e);
		}
	}

	async function recheck() {
		rechecking = true;
		try {
			const status = await megaCheckStatus();
			megaInstalled.set(status.installed);
			isConnected.set(status.logged_in);
			if (status.email) userEmail.set(status.email);
		} catch {
			megaInstalled.set(false);
		} finally {
			rechecking = false;
		}
	}
</script>

<div class="megacmd-missing">
	<div class="icon">
		<PackageOpen size={44} strokeWidth={1.3} />
	</div>
	<h3>{$t['megacmd.title']}</h3>
	<p>{$t['megacmd.body']}</p>

	{#if pkg}
		<p class="package-label">{$t['megacmd.linuxPackage'].replace('{distro}', pkg.distro)}</p>
		<div class="actions">
			<button class="btn-primary" onclick={() => open(true)} disabled={opening}>
				<Download size={16} strokeWidth={2} />
				{$t['megacmd.download'].replace('{file}', pkg.file_name)}
			</button>
			<button class="btn-secondary" onclick={() => open(false)} disabled={opening}>
				<ExternalLink size={15} strokeWidth={2} />
				{$t['megacmd.otherPage']}
			</button>
		</div>
		<p class="terminal-label">{$t['megacmd.terminal']}</p>
		<div class="command">
			<code>{pkg.install_command}</code>
			<button class="copy" onclick={copyCommand} aria-label={$t['megacmd.copy']} title={$t['megacmd.copy']}>
				{#if copied}
					<Check size={15} strokeWidth={2} />
				{:else}
					<Copy size={15} strokeWidth={2} />
				{/if}
			</button>
		</div>
	{:else}
		<div class="actions">
			<button class="btn-primary" onclick={() => open(false)} disabled={opening}>
				<Download size={16} strokeWidth={2} />
				{$t['megacmd.install']}
			</button>
		</div>
	{/if}

	{#if openFailed}
		<p class="error" role="alert">
			{(pkg ? $t['megacmd.openFailed'] : $t['megacmd.openFailedNoCommand']).replace('{url}', pkg?.url ?? PAGE_URL)}
		</p>
	{/if}

	<div class="actions recheck">
		<button class="btn-secondary" onclick={recheck} disabled={rechecking}>
			<RefreshCw size={15} strokeWidth={2} />
			{rechecking ? $t['megacmd.checking'] : $t['megacmd.recheck']}
		</button>
	</div>
	<p class="hint">{pkg ? $t['megacmd.hintLinux'] : $t['megacmd.hint']}</p>
</div>

<style>
	.megacmd-missing {
		display: flex;
		flex-direction: column;
		align-items: center;
		text-align: center;
		max-width: 520px;
		margin: 0 auto;
		padding: 48px 20px;
	}

	.icon {
		color: var(--text-muted);
		margin-bottom: 16px;
	}

	h3 {
		font-size: 1.3rem;
		font-weight: 600;
		margin-bottom: 8px;
	}

	p {
		color: var(--text-secondary);
		font-size: 0.9rem;
		line-height: 1.5;
		margin-bottom: 20px;
	}

	.actions {
		display: flex;
		gap: 10px;
		flex-wrap: wrap;
		justify-content: center;
	}

	.btn-primary,
	.btn-secondary {
		display: flex;
		align-items: center;
		gap: 7px;
		padding: 10px 18px;
		border-radius: 6px;
		font-weight: 600;
		font-size: 0.88rem;
		cursor: pointer;
		transition: all 0.15s;
	}

	.btn-primary {
		background: var(--accent);
		color: var(--bg-primary);
		border: none;
	}

	.btn-primary:hover:not(:disabled) {
		background: var(--accent-hover);
	}

	.btn-secondary {
		background: transparent;
		color: var(--text-secondary);
		border: 1px solid var(--border);
	}

	.btn-secondary:hover:not(:disabled) {
		color: var(--text-primary);
		border-color: var(--text-secondary);
	}

	.btn-primary:disabled,
	.btn-secondary:disabled {
		opacity: 0.6;
		cursor: not-allowed;
	}

	.package-label,
	.terminal-label {
		margin-bottom: 10px;
	}

	.terminal-label {
		margin-top: 18px;
	}

	.command {
		display: flex;
		align-items: flex-start;
		gap: 8px;
		width: 100%;
		max-width: 100%;
		padding: 10px 12px;
		background: var(--bg-tertiary);
		border: 1px solid var(--border);
		border-radius: 6px;
		text-align: left;
	}

	.command code {
		flex: 1;
		min-width: 0;
		font-size: 0.78rem;
		color: var(--text-primary);
		word-break: break-all;
		user-select: text;
	}

	.copy {
		flex-shrink: 0;
		display: flex;
		padding: 4px;
		background: none;
		border: none;
		border-radius: 4px;
		color: var(--text-secondary);
		cursor: pointer;
	}

	.copy:hover {
		color: var(--accent);
	}

	.error {
		margin: 14px 0 0;
		color: var(--danger);
		font-size: 0.82rem;
		word-break: break-word;
	}

	.recheck {
		margin-top: 18px;
	}

	.hint {
		margin-top: 18px;
		font-size: 0.78rem;
		color: var(--text-muted);
	}
</style>
