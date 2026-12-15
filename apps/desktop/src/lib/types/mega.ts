/**
 * A filesystem-like entry, source-neutral: the same shape describes a Mega
 * remote entry and a local filesystem entry.
 *
 * `size` is a STRING already formatted by the Rust side (`format_size()`),
 * not a number of bytes.
 */
export interface FsEntry {
	name: string;
	path: string;
	size: string;
	entry_type: 'file' | 'folder';
}

/** @deprecated Alias kept for existing callers; prefer {@link FsEntry}. */
export type MegaEntry = FsEntry;

export interface MegaStatus {
	installed: boolean;
	server_running: boolean;
	logged_in: boolean;
	email: string | null;
}

/** Paquete oficial de MEGAcmd para la distro Linux actual (`mega_install_info`). */
export interface MegaCmdPackage {
	distro: string;
	url: string;
	file_name: string;
	install_command: string;
}

export interface MegaShare {
	name: string;
	path: string;
	owner: string;
	access: string;
}
