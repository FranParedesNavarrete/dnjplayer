use crate::mega::{client, matching, process, webdav};
use crate::util::size::format_size;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct MegaEntry {
    pub name: String,
    pub path: String,
    pub size: String,
    pub entry_type: String, // "file" or "folder"
}

#[derive(Debug, Serialize)]
pub struct MegaStatus {
    pub installed: bool,
    pub server_running: bool,
    pub session: process::SessionState,
    pub email: Option<String>,
}

/// Run a blocking MEGAcmd body on the blocking pool.
///
/// Every `client::exec` can block for up to 60 s (and `ensure_server` sleeps),
/// and Tauri runs `async` commands on the shared tokio runtime, so doing that
/// inline would stall unrelated IPC. Same pattern as `commands::local`.
async fn blocking<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| format!("MEGAcmd task failed: {}", e))?
}

#[tauri::command]
pub async fn mega_check_status() -> Result<MegaStatus, String> {
    blocking(check_status_blocking).await
}

fn check_status_blocking() -> Result<MegaStatus, String> {
    let installed = process::is_installed();
    if !installed {
        return Ok(MegaStatus {
            installed: false,
            server_running: false,
            session: process::SessionState::None,
            email: None,
        });
    }

    if let Err(e) = process::ensure_server() {
        log::warn!("[mega] server not available for the status check: {}", e);
        return Ok(MegaStatus {
            installed: true,
            server_running: false,
            session: process::SessionState::Unknown,
            email: None,
        });
    }

    let (session, whoami) = process::session();
    let email = whoami.and_then(|output| parse_whoami_email(&output));

    Ok(MegaStatus {
        installed: true,
        server_running: true,
        session,
        email,
    })
}

#[tauri::command]
pub async fn mega_ensure_server() -> Result<(), String> {
    blocking(process::ensure_server).await
}

/// Identity token of the mega-cmd-server instance we are currently talking to.
///
/// Bumped every time the server is observed to come back up (see
/// `mega::process::server_generation`). The frontend stores the value alongside
/// its WebDAV URL cache and wipes the cache when it changes, because a restarted
/// server invalidates every URL it previously minted. A plain atomic read: safe
/// to call before every cache hit.
#[tauri::command]
pub async fn mega_server_generation() -> Result<u64, String> {
    Ok(process::server_generation())
}

/// Result of a login attempt. `two_factor_required` is not an error: it means the
/// credentials were accepted far enough for MEGA to ask for the account's
/// multifactor code, and the UI should now collect one.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginOutcome {
    pub two_factor_required: bool,
}

/// MEGA's multifactor codes are 6-digit TOTP (`--auth-code=XXXXXX` in
/// `mega-exec login --help`).
const AUTH_CODE_LEN: usize = 6;

/// Validate the code before it reaches the command line.
///
/// Not politeness: the value is interpolated into an argument, so anything that
/// is not plainly six digits has no business being passed through. Rejecting it
/// here also gives the user a better message than MEGAcmd's.
fn clean_auth_code(code: &str) -> Result<String, String> {
    // The UI splits the code across six boxes and browsers like to paste with
    // spaces; those are the user's formatting, not their input.
    let digits: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    if digits.len() == AUTH_CODE_LEN && digits.chars().all(|c| c.is_ascii_digit()) {
        Ok(digits)
    } else {
        Err(format!(
            "The authentication code must be {} digits",
            AUTH_CODE_LEN
        ))
    }
}

/// Log in, optionally with a multifactor code.
///
/// Whether the account HAS multifactor enabled cannot be asked beforehand: MEGA
/// deliberately does not expose that to anyone holding only an email address. So
/// this attempts the login, and if MEGAcmd asks for a code
/// (`ExecError::Prompted`) it reports that back instead of blocking on a stdin
/// nobody writes to — which is what made this time out after 60s once the user
/// turned MFA on.
#[tauri::command]
pub async fn mega_login(
    email: String,
    password: String,
    auth_code: Option<String>,
) -> Result<LoginOutcome, String> {
    blocking(move || login_blocking(email, password, auth_code)).await
}

fn login_blocking(
    email: String,
    password: String,
    auth_code: Option<String>,
) -> Result<LoginOutcome, String> {
    // Ensure server is running before login
    process::ensure_server()?;

    let code = match auth_code.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        Some(raw) => Some(clean_auth_code(raw)?),
        None => None,
    };

    // `login [--auth-code=XXXXXX] email password` — the flag comes first.
    let flag;
    let mut args: Vec<&str> = vec!["login"];
    if let Some(code) = &code {
        flag = format!("--auth-code={}", code);
        args.push(&flag);
    }
    args.push(&email);
    args.push(&password);

    match client::exec_guarding_prompts(&args) {
        Ok(_) => Ok(LoginOutcome {
            two_factor_required: false,
        }),
        Err(client::ExecError::Prompted) => {
            if code.is_some() {
                // We supplied a code and it is asking again: the code was wrong
                // or has expired. Saying so beats bouncing the user around the
                // same screen with no explanation.
                Err("That authentication code was not accepted. Check your authenticator app and try again.".to_string())
            } else {
                Ok(LoginOutcome {
                    two_factor_required: true,
                })
            }
        }
        Err(e) if login_left_a_session(&e, || process::session().0) => Ok(LoginOutcome {
            two_factor_required: false,
        }),
        Err(
            client::ExecError::Failed(msg)
            | client::ExecError::TimedOut(msg)
            | client::ExecError::Unavailable(msg),
        ) => Err(msg),
    }
}

/// Si un `login` fallido deja de todos modos una sesión que la UI debe adoptar.
///
/// - «Already logged in»: ya había sesión abierta.
/// - «not valid while login in»: el servidor está restaurando la guardada.
/// - Timeout: matamos el cliente, pero el servidor sigue con el login.
///
/// La UI vuelve a consultar el estado tras el login, así que aquí basta con no
/// devolver un error.
fn login_left_a_session(
    error: &client::ExecError,
    session: impl FnOnce() -> process::SessionState,
) -> bool {
    use process::SessionState::{Active, Resuming};
    match error {
        client::ExecError::Failed(msg) => {
            process::is_already_logged_in_error(msg) || process::is_resuming_error(msg)
        }
        client::ExecError::TimedOut(_) => matches!(session(), Active | Resuming),
        _ => false,
    }
}

#[cfg(test)]
mod login_session_tests {
    use super::*;
    use crate::mega::client::ExecError;
    use process::SessionState;

    fn failed(msg: &str) -> ExecError {
        ExecError::Failed(format!("MEGAcmd error: {}", msg))
    }

    #[test]
    fn an_existing_or_resuming_session_is_adopted() {
        for msg in [
            "Already logged in. Please log out first.",
            "Command not valid while login in: login",
        ] {
            assert!(login_left_a_session(&failed(msg), || unreachable!()));
        }
    }

    #[test]
    fn wrong_credentials_are_still_an_error() {
        let e = failed("Login failed: invalid email or password");
        assert!(!login_left_a_session(&e, || unreachable!()));
    }

    #[test]
    fn a_timed_out_login_depends_on_what_the_server_did() {
        let e = ExecError::TimedOut("timed out".into());
        assert!(login_left_a_session(&e, || SessionState::Active));
        assert!(login_left_a_session(&e, || SessionState::Resuming));
        assert!(!login_left_a_session(&e, || SessionState::None));
        assert!(!login_left_a_session(&e, || SessionState::Unknown));
    }
}

#[tauri::command]
pub async fn mega_logout() -> Result<String, String> {
    blocking(|| {
        // Stop all WebDAV before logout
        let _ = webdav::stop_all();
        client::exec(&["logout"])
    })
    .await
}

#[tauri::command]
pub async fn mega_list_files(path: String) -> Result<Vec<MegaEntry>, String> {
    blocking(move || {
        // Try fast listing first (no metadata), fall back to detailed listing.
        // Plain `ls` is much faster for large shared folders because it skips
        // fetching size/date metadata for every entry.
        let output = match client::exec_detailed(&["ls", &path]) {
            Ok(out) => out,
            // A timeout means the listing itself is too slow; `ls -l` is slower
            // still, and would just burn another 60 s.
            Err(e) if !should_retry_ls_long(&e) => return Err(error_message(e)),
            Err(_) => client::exec(&["ls", "-l", &path])?,
        };
        Ok(parse_ls_output(&path, &output))
    })
    .await
}

/// Retry `ls` as `ls -l` only when the first attempt failed quickly. Not on a
/// timeout (it would time out again) and not on a prompt (nothing to answer).
fn should_retry_ls_long(e: &client::ExecError) -> bool {
    matches!(
        e,
        client::ExecError::Failed(_) | client::ExecError::Unavailable(_)
    )
}

fn error_message(e: client::ExecError) -> String {
    match e {
        client::ExecError::Failed(m)
        | client::ExecError::TimedOut(m)
        | client::ExecError::Unavailable(m) => m,
        client::ExecError::Prompted => "MEGAcmd asked for input unexpectedly".to_string(),
    }
}

/// Parse `ls` / `ls -l` output into entries under `path`.
///
/// Both formats MEGAcmd can emit are handled:
/// - long (`ls -l`, detected by the `FLAGS ... VERS` header): `FLAGS VERS SIZE DATE TIME NAME`,
///   where folders have `-` as size;
/// - plain (`ls`): names only, folders optionally suffixed with `/`. Without a
///   suffix we fall back to "has a file extension" to tell files from folders.
///
/// Path header lines (shared folders print `//from/user@mail.com:Folder/Sub:`)
/// end with `:` and are skipped.
fn parse_ls_output(path: &str, output: &str) -> Vec<MegaEntry> {
    let mut entries = Vec::new();
    let is_long_format = output.contains("FLAGS") && output.contains("VERS");

    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // Skip path header lines (shared folders output: "//from/user@email.com:Folder/Sub:")
        // These end with ':' or '/:' and typically start with '/' or '//'
        if line.ends_with(':') {
            continue;
        }

        if is_long_format {
            // ls -l format: FLAGS VERS SIZE DATE TIME NAME
            if line.contains("FLAGS") && line.contains("VERS") {
                continue;
            }
            let tokens: Vec<&str> = line.split_whitespace().collect();
            if tokens.len() < 6 {
                continue;
            }

            let size_str = tokens[2];
            let is_folder = size_str == "-";
            let name = tokens[5..].join(" ");
            let clean_name = name.trim_end_matches('/').to_string();

            let full_path = join_remote(path, &clean_name);

            let display_size = if is_folder {
                String::new()
            } else {
                format_size(size_str)
            };

            entries.push(MegaEntry {
                name: clean_name,
                path: full_path,
                size: display_size,
                entry_type: if is_folder {
                    "folder".to_string()
                } else {
                    "file".to_string()
                },
            });
        } else {
            // Plain ls format: names only. Folders may or may not have trailing '/'.
            // Use heuristic: entries with a file extension (e.g. .mkv, .mp4, .srt)
            // are files; everything else is a folder.
            let clean_name = line.trim_end_matches('/').to_string();

            if clean_name.is_empty() {
                continue;
            }

            let has_trailing_slash = line.ends_with('/');
            let is_folder = has_trailing_slash || !has_file_extension(&clean_name);

            let full_path = join_remote(path, &clean_name);

            entries.push(MegaEntry {
                name: clean_name,
                path: full_path,
                size: String::new(),
                entry_type: if is_folder {
                    "folder".to_string()
                } else {
                    "file".to_string()
                },
            });
        }
    }

    entries
}

/// `parent` + `/` + `name`, without doubling the separator when `parent`
/// already ends with one (e.g. the root `/`).
fn join_remote(parent: &str, name: &str) -> String {
    if parent.ends_with('/') {
        format!("{}{}", parent, name)
    } else {
        format!("{}/{}", parent, name)
    }
}

/// Check if a filename has a file extension (e.g. .mkv, .mp4, .txt).
/// Returns false for folder-like names without extensions.
fn has_file_extension(name: &str) -> bool {
    if let Some(dot_pos) = name.rfind('.') {
        let ext = &name[dot_pos + 1..];
        // Extension should be 1-10 alphanumeric chars (e.g. mkv, mp4, srt, tar, gz)
        !ext.is_empty() && ext.len() <= 10 && ext.chars().all(|c| c.is_ascii_alphanumeric())
    } else {
        false
    }
}

#[derive(Debug, Serialize)]
pub struct MegaShare {
    pub name: String,
    pub path: String,
    pub owner: String,
    pub access: String,
}

/// List incoming shares by parsing mega-mount output.
/// Mount lines look like: INSHARE on //from/user@email.com:FolderName (read access)
#[tauri::command]
pub async fn mega_list_shares() -> Result<Vec<MegaShare>, String> {
    blocking(|| {
        let output = client::exec(&["mount"])?;
        Ok(parse_mount_shares(&output))
    })
    .await
}

/// Parse `mount` output. Only `INSHARE` lines matter:
///   `INSHARE on //from/user@email.com:FolderName (read access)`
fn parse_mount_shares(output: &str) -> Vec<MegaShare> {
    let mut shares = Vec::new();

    for line in output.lines() {
        let line = line.trim();
        if !line.starts_with("INSHARE") {
            continue;
        }
        // Format: INSHARE on //from/user@email.com:FolderName (access_level access)
        let rest = match line.strip_prefix("INSHARE on ") {
            Some(r) => r,
            None => continue,
        };

        // Split path from access info: "//from/user:Folder (read access)"
        let (path, access) = match rest.rfind('(') {
            Some(idx) => {
                let p = rest[..idx].trim();
                let a = rest[idx..].trim_matches(|c| c == '(' || c == ')').trim();
                (p.to_string(), a.to_string())
            }
            None => (rest.to_string(), String::new()),
        };

        // Extract owner and folder name from path like //from/user@email.com:FolderName
        let after_from = path.strip_prefix("//from/").unwrap_or(&path);
        let (owner, folder_name) = match after_from.split_once(':') {
            Some((o, f)) => (o.to_string(), f.to_string()),
            None => (String::new(), after_from.to_string()),
        };

        shares.push(MegaShare {
            name: folder_name,
            path,
            owner,
            access,
        });
    }

    shares
}

/// Maximum folder depth (relative to each search root) returned by `mega_search`.
/// Keeps result sets small and avoids matching deeply buried folders.
const SEARCH_MAX_DEPTH: usize = 4;

/// Recursively search the given roots for **folders** whose name matches `query`.
///
/// Only folders are returned (not individual files): the user navigates into a
/// matching folder to pick episodes, which keeps result sets small. `find` still
/// recurses fully, so we cap depth to `SEARCH_MAX_DEPTH` levels below each root.
///
/// `roots` is the list of starting paths to search:
/// - Cloud drive: `["/"]`
/// - Shared folders: one entry per incoming share, e.g.
///   `["//from/user@mail.com:Folder 1", ...]` (MEGAcmd cannot search `//from`
///   directly, so each share must be searched individually).
///
/// Uses `find <root> --pattern=*query* --type=d -l`, whose output looks like:
///   `/path/to/folder (folder)`
/// For results inside a share, MEGAcmd drops the `//from/` prefix, so we
/// re-prepend it to keep paths usable for navigation/playback.
#[tauri::command]
pub async fn mega_search(query: String, roots: Vec<String>) -> Result<Vec<MegaEntry>, String> {
    blocking(move || search_blocking(query, roots)).await
}

fn search_blocking(query: String, roots: Vec<String>) -> Result<Vec<MegaEntry>, String> {
    let pattern = format!("--pattern=*{}*", query);
    let mut entries = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut last_err: Option<String> = None;

    for root in &roots {
        let output = match client::exec(&["find", root, &pattern, "--type=d", "-l"]) {
            Ok(out) => out,
            Err(e) => {
                // Skip roots that fail (e.g. a revoked share) but remember the
                // error in case every root fails.
                last_err = Some(e);
                continue;
            }
        };

        for entry in parse_find_output(root, &output) {
            // The same folder can be reached from several roots.
            if seen.insert(entry.path.clone()) {
                entries.push(entry);
            }
        }
    }

    // Only surface an error if we got nothing AND at least one root failed.
    if entries.is_empty() {
        if let Some(e) = last_err {
            return Err(e);
        }
    }

    Ok(entries)
}

/// Parse one root's `find ... --type=d -l` output into folder entries.
///
/// Lines look like `/path/to/folder (folder)`. Share results come back
/// relative to `//from/`, which is re-prepended. Entries deeper than
/// `SEARCH_MAX_DEPTH` below `root` (or equal to the root itself) are dropped.
/// Duplicates are NOT removed here; the caller dedupes across roots.
fn parse_find_output(root: &str, output: &str) -> Vec<MegaEntry> {
    let mut entries = Vec::new();

    for line in output.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        // Strip the trailing " (folder)" metadata to get the raw path.
        let raw_path = match (line.rfind(" ("), line.ends_with(')')) {
            (Some(idx), true) => &line[..idx],
            _ => line,
        };

        // Rebuild an absolute path. Cloud results already start with '/';
        // share results are relative to `//from/`.
        let abs_path = if raw_path.starts_with('/') {
            raw_path.to_string()
        } else {
            format!("//from/{}", raw_path)
        };

        // Enforce the depth cap relative to the root being searched.
        let relative = abs_path.strip_prefix(root).unwrap_or(&abs_path);
        let depth = relative.split('/').filter(|s| !s.is_empty()).count();
        if depth == 0 || depth > SEARCH_MAX_DEPTH {
            continue;
        }

        let name = abs_path
            .rsplit('/')
            .next()
            .unwrap_or(&abs_path)
            .to_string();

        entries.push(MegaEntry {
            name,
            path: abs_path,
            size: String::new(),
            entry_type: "folder".to_string(),
        });
    }

    entries
}

// ---------------------------------------------------------------------------
// Rooms: file identity across accounts (ROOMS 3.4 / 9)
//
// Error strings carry the `megacmd:` code prefix and NEVER argv, paths or
// names. Nothing below logs `find` output (it can print export links + keys).
// ---------------------------------------------------------------------------

/// Exact facts about one Mega file, as the host publishes them to a room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MegaFileInfo {
    pub name: String,
    pub size: u64,
    pub mtime_utc: Option<i64>,
}

/// One same-size file in the guest's account. `mtime_utc` is `None` only when
/// the follow-up `ls -l` failed or its date was unreadable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MegaMatch {
    pub path: String,
    pub name: String,
    pub size: u64,
    pub mtime_utc: Option<i64>,
}

/// Whole-search budget. Each MEGAcmd call has its own 60 s cap in the runner;
/// this stops us from starting yet another root once the total is spent.
const FIND_BUDGET: std::time::Duration = std::time::Duration::from_secs(90);
/// Cap on `ls -l` follow-ups (one process each) for the ambiguous case.
const MAX_MATCHES: usize = 12;

fn megacmd_err(e: client::ExecError) -> String {
    match e {
        client::ExecError::TimedOut(_) => "megacmd: timeout".to_string(),
        client::ExecError::Unavailable(_) => "megacmd: unavailable".to_string(),
        client::ExecError::Prompted => "megacmd: needs_input".to_string(),
        client::ExecError::Failed(_) => "megacmd: command_failed".to_string(),
    }
}

/// `ls -l` of one file: exact bytes and UTC mtime.
fn ls_file(path: &str) -> Result<matching::LsEntry, String> {
    // A leading '-' would be parsed as an option, and nothing here is a
    // legitimate Mega path anyway (they start with '/').
    if path.is_empty() || path.starts_with('-') {
        return Err("megacmd: bad_path".to_string());
    }
    let out = client::exec_detailed(&["ls", "-l", "--time-format=ISO6081_WITH_TIME", path])
        .map_err(megacmd_err)?;
    let want = matching::base_name(path);
    let files: Vec<matching::LsEntry> = out
        .lines()
        .filter_map(matching::parse_ls_long_line)
        .filter(|e| e.is_file && e.size_bytes.is_some())
        .collect();
    // `ls` accepts globs, so a path with `*`/`?` can list several files.
    let exact = files.iter().position(|e| e.name == want);
    match (exact, files.len()) {
        (Some(i), _) => Ok(files[i].clone()),
        (None, 1) => Ok(files[0].clone()),
        _ => Err("megacmd: not_found".to_string()),
    }
}

/// Exact size and UTC mtime of a Mega file (host side).
#[tauri::command]
pub async fn mega_file_info(path: String) -> Result<MegaFileInfo, String> {
    blocking(move || {
        let e = ls_file(&path)?;
        Ok(MegaFileInfo {
            name: e.name,
            size: e.size_bytes.unwrap_or(0),
            mtime_utc: e.mtime_utc,
        })
    })
    .await
}

/// Find files of the guest's account that could be the host's file.
///
/// Size-first (the byte count is exact, `find --size=+NB-NB`), over the cloud
/// drive (`/`) plus every incoming share (MEGAcmd's `find /` does not cover
/// `//from`, and each share has to be searched on its own, like `mega_search`).
/// Then names are compared normalized (NFC, case, whitespace).
///
/// Result, best first: if some candidates are name-equal, only those (the
/// frontend says "found" for exactly one, "choose" for several); otherwise all
/// same-size files sorted by name similarity, which the frontend shows as
/// "ambiguous". Empty = nothing with that size.
#[tauri::command]
pub async fn mega_find_same_file(name: String, size: u64) -> Result<Vec<MegaMatch>, String> {
    blocking(move || find_same_file_blocking(&name, size)).await
}

fn find_same_file_blocking(name: &str, size: u64) -> Result<Vec<MegaMatch>, String> {
    let started = std::time::Instant::now();
    let size_arg = matching::size_exact_arg(size);

    let mut roots = vec!["/".to_string()];
    // Shares are best effort: a failing `mount` just means cloud-only search.
    if let Ok(out) = client::exec(&["mount"]) {
        roots.extend(parse_mount_shares(&out).into_iter().map(|s| s.path));
    }

    let mut candidates = Vec::new();
    let mut ok_roots = 0usize;
    let mut last_err: Option<String> = None;
    for root in &roots {
        if started.elapsed() > FIND_BUDGET {
            last_err.get_or_insert_with(|| "megacmd: timeout".to_string());
            break;
        }
        match client::exec_detailed(&["find", root, "--type=f", &size_arg]) {
            Ok(out) => {
                ok_roots += 1;
                for path in out.lines().filter_map(matching::parse_find_path_line) {
                    let name = matching::base_name(&path).to_string();
                    candidates.push(matching::Candidate { path, name });
                }
            }
            // A revoked share must not sink the search; keep the error in case
            // every root fails.
            Err(e) => last_err = Some(megacmd_err(e)),
        }
    }
    if ok_roots == 0 {
        return Err(last_err.unwrap_or_else(|| "megacmd: command_failed".to_string()));
    }

    let (ranked, _name_equal) = matching::rank_candidates(candidates, name);
    Ok(ranked
        .into_iter()
        .take(MAX_MATCHES)
        .map(|c| {
            // Best effort: a missing date does not make the match invalid.
            let mtime_utc = ls_file(&c.path).ok().and_then(|e| e.mtime_utc);
            MegaMatch {
                path: c.path,
                name: c.name,
                size,
                mtime_utc,
            }
        })
        .collect())
}

#[tauri::command]
pub async fn mega_get_webdav_url(remote_path: String) -> Result<String, String> {
    blocking(move || {
        // Ensure server is running
        process::ensure_server()?;
        webdav::serve(&remote_path)
    })
    .await
}

/// Paquete oficial de MEGAcmd para esta distro Linux, con su comando de
/// instalación. `None` en macOS y Windows, o en una distro sin paquete de MEGA.
#[tauri::command]
pub fn mega_install_info() -> Option<crate::mega::install::MegaCmdPackage> {
    crate::mega::install::current_package()
}

/// Abre en el navegador la página oficial de descarga de MEGAcmd, que detecta el
/// sistema. En Linux con `package = true` abre en su lugar el paquete de
/// `mega_install_info` (los alias estables del repo de MEGA, ver mega::install).
/// La URL nunca llega del webview, así que el comando no abre direcciones
/// arbitrarias.
#[tauri::command]
pub fn mega_open_install_page(package: Option<bool>) -> Result<(), String> {
    const URL: &str = "https://mega.nz/cmd";
    let url = if package.unwrap_or(false) {
        crate::mega::install::current_package()
            .map(|p| p.url)
            .unwrap_or_else(|| URL.to_string())
    } else {
        URL.to_string()
    };
    open_in_browser(&url)
}

#[cfg(target_os = "macos")]
fn open_in_browser(url: &str) -> Result<(), String> {
    use crate::util::command::hidden_command;
    hidden_command("open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open browser: {}", e))
}

#[cfg(target_os = "windows")]
fn open_in_browser(url: &str) -> Result<(), String> {
    use crate::util::command::hidden_command;
    hidden_command("cmd")
        .args(["/C", "start", "", url])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to open browser: {}", e))
}

/// Linux: xdg-open y, si no está, `gio open`. Se espera un momento a que el
/// lanzador termine: sin navegador configurado ambos salen con error enseguida, y
/// antes ese error se perdía y el botón parecía no hacer nada.
#[cfg(target_os = "linux")]
fn open_in_browser(url: &str) -> Result<(), String> {
    use crate::util::command::hidden_command;
    use std::time::{Duration, Instant};

    let mut errors = Vec::new();
    for (program, args) in [("xdg-open", vec![url]), ("gio", vec!["open", url])] {
        let mut child = match hidden_command(program).args(&args).spawn() {
            Ok(child) => child,
            Err(e) => {
                errors.push(format!("{program}: {e}"));
                continue;
            }
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => {
                    errors.push(format!("{program}: {status}"));
                    break;
                }
                // Sigue vivo pasado el margen: el navegador se está abriendo.
                Ok(None) if Instant::now() >= deadline => return Ok(()),
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => {
                    errors.push(format!("{program}: {e}"));
                    break;
                }
            }
        }
    }
    Err(format!("No browser could be opened ({})", errors.join("; ")))
}

/// Parse email from mega-whoami output.
/// Output format: "Account e-mail: user@example.com"
fn parse_whoami_email(output: &str) -> Option<String> {
    output
        .lines()
        .find(|l| l.contains("mail"))
        .and_then(|l| l.split(':').nth(1))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(entries: &[MegaEntry]) -> Vec<(&str, &str)> {
        entries
            .iter()
            .map(|e| (e.name.as_str(), e.entry_type.as_str()))
            .collect()
    }

    #[test]
    fn ls_long_retry_skips_timeouts_and_prompts() {
        assert!(should_retry_ls_long(&client::ExecError::Failed("x".into())));
        assert!(should_retry_ls_long(&client::ExecError::Unavailable("x".into())));
        assert!(!should_retry_ls_long(&client::ExecError::TimedOut("x".into())));
        assert!(!should_retry_ls_long(&client::ExecError::Prompted));
    }

    #[test]
    fn file_extension_heuristic() {
        assert!(has_file_extension("episode.mkv"));
        assert!(has_file_extension("archive.tar.gz"));
        assert!(has_file_extension("subs.SRT"));
        assert!(has_file_extension("clip.m4v"));
        // Folder-like names
        assert!(!has_file_extension("Season 1"));
        assert!(!has_file_extension("Mr. Robot")); // ext would contain a space
        assert!(!has_file_extension("trailing."));
        assert!(!has_file_extension("no-ext"));
        assert!(!has_file_extension("x.toolongextension")); // > 10 chars
        assert!(!has_file_extension("v.1-2")); // non-alphanumeric ext
    }

    #[test]
    fn whoami_email_is_extracted() {
        assert_eq!(
            parse_whoami_email("Account e-mail: user@example.com"),
            Some("user@example.com".to_string())
        );
        assert_eq!(
            parse_whoami_email("[some notice]\nAccount e-mail:   user@example.com  \nOther: x"),
            Some("user@example.com".to_string())
        );
    }

    #[test]
    fn whoami_without_email_is_none() {
        assert_eq!(parse_whoami_email("Not logged in."), None);
        assert_eq!(parse_whoami_email("Account e-mail:"), None);
        assert_eq!(parse_whoami_email(""), None);
    }

    #[test]
    fn plain_ls_uses_slash_or_extension_to_classify() {
        let out = "Season 1/\nExtras\nep01.mkv\nep01.srt\n\n";
        let entries = parse_ls_output("/Anime/Show", out);
        assert_eq!(
            names(&entries),
            vec![
                ("Season 1", "folder"),
                ("Extras", "folder"),
                ("ep01.mkv", "file"),
                ("ep01.srt", "file"),
            ]
        );
        assert_eq!(entries[0].path, "/Anime/Show/Season 1");
        assert_eq!(entries[2].path, "/Anime/Show/ep01.mkv");
        assert!(entries.iter().all(|e| e.size.is_empty()));
    }

    #[test]
    fn plain_ls_at_root_does_not_double_the_slash() {
        let entries = parse_ls_output("/", "Movies/");
        assert_eq!(entries[0].path, "/Movies");
    }

    #[test]
    fn plain_ls_skips_share_header_lines() {
        let out = "//from/user@mail.com:Folder/Sub:\nep01.mkv\n";
        let entries = parse_ls_output("//from/user@mail.com:Folder/Sub", out);
        assert_eq!(names(&entries), vec![("ep01.mkv", "file")]);
        assert_eq!(entries[0].path, "//from/user@mail.com:Folder/Sub/ep01.mkv");
    }

    #[test]
    fn long_ls_reads_size_and_folder_marker() {
        let out = "\
FLAGS  VERS      SIZE  DATE        TIME  NAME
d---    -            -  01Jan2024  10:00  Season 1
----    1    734003200  01Jan2024  10:00  ep01 v2.mkv
----    1         2048  01Jan2024  10:00  ep01.srt
garbage line
";
        let entries = parse_ls_output("/Show", out);
        assert_eq!(
            names(&entries),
            vec![
                ("Season 1", "folder"),
                ("ep01 v2.mkv", "file"),
                ("ep01.srt", "file"),
            ]
        );
        assert_eq!(entries[0].size, "");
        assert_eq!(entries[1].size, "700.0 MB");
        assert_eq!(entries[2].size, "2 KB");
        assert_eq!(entries[1].path, "/Show/ep01 v2.mkv");
    }

    #[test]
    fn mount_output_yields_incoming_shares() {
        let out = "\
ROOT on /
INBOX on //in
RUBBISH on //bin
INSHARE on //from/friend@mail.com:Anime (read access)
INSHARE on //from/other@mail.com:Movies HD (full access)
";
        let shares = parse_mount_shares(out);
        assert_eq!(shares.len(), 2);
        assert_eq!(shares[0].name, "Anime");
        assert_eq!(shares[0].owner, "friend@mail.com");
        assert_eq!(shares[0].path, "//from/friend@mail.com:Anime");
        assert_eq!(shares[0].access, "read access");
        assert_eq!(shares[1].name, "Movies HD");
        assert_eq!(shares[1].access, "full access");
    }

    #[test]
    fn mount_without_access_suffix_still_parses() {
        let shares = parse_mount_shares("INSHARE on //from/a@b.c:Folder");
        assert_eq!(shares.len(), 1);
        assert_eq!(shares[0].name, "Folder");
        assert_eq!(shares[0].owner, "a@b.c");
        assert_eq!(shares[0].access, "");
    }

    #[test]
    fn find_output_strips_marker_and_caps_depth() {
        let out = "\
/Anime (folder)
/Anime/Naruto (folder)
/Anime/Naruto/Season 1 (folder)
/Anime/a/b/c/d (folder)
/Anime/a/b/c/d/e (folder)
";
        let entries = parse_find_output("/Anime", out);
        let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
        // Root itself (depth 0) and depth 5 are excluded; depth 4 is kept.
        assert_eq!(paths, vec!["/Anime/Naruto", "/Anime/Naruto/Season 1", "/Anime/a/b/c/d"]);
        assert_eq!(entries[1].name, "Season 1");
        assert!(entries.iter().all(|e| e.entry_type == "folder"));
    }

    #[test]
    fn find_output_in_shares_gets_from_prefix_back() {
        let root = "//from/friend@mail.com:Anime";
        let out = "friend@mail.com:Anime/Naruto (folder)\n";
        let entries = parse_find_output(root, out);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, "//from/friend@mail.com:Anime/Naruto");
        assert_eq!(entries[0].name, "Naruto");
    }
}

#[cfg(test)]
mod auth_code_tests {
    use super::clean_auth_code;

    #[test]
    fn accepts_six_digits() {
        assert_eq!(clean_auth_code("123456").unwrap(), "123456");
    }

    #[test]
    fn strips_whitespace_from_a_paste() {
        // Authenticator apps render codes as "123 456" and that is what gets
        // copied; the spaces are presentation, not input.
        assert_eq!(clean_auth_code("123 456").unwrap(), "123456");
        assert_eq!(clean_auth_code(" 123456\n").unwrap(), "123456");
    }

    #[test]
    fn rejects_wrong_length() {
        assert!(clean_auth_code("12345").is_err());
        assert!(clean_auth_code("1234567").is_err());
        assert!(clean_auth_code("").is_err());
    }

    #[test]
    fn rejects_non_digits() {
        // The value is interpolated into a command-line argument, so anything
        // that is not plainly a digit must not get through.
        assert!(clean_auth_code("12345a").is_err());
        assert!(clean_auth_code("--foo=").is_err());
        assert!(clean_auth_code("12;rm").is_err());
    }

    #[test]
    fn error_message_carries_no_input() {
        // The code is short-lived but it is still a credential: it must not be
        // echoed back into a string that reaches the UI or the log.
        let err = clean_auth_code("hunter2!").unwrap_err();
        assert!(!err.contains("hunter2"));
    }
}
