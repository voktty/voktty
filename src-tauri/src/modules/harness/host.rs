use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use super::fs::expand_home;
use crate::dirs_home;
use crate::modules::control;
use crate::modules::net_proxy;
use crate::modules::workspace::{authorize_spawn_cwd, WorkspaceEnv, WorkspaceRegistry};
use crate::passwd_identity;

const STDOUT_EVENT: &str = "harness-stdout";
const STDERR_EVENT: &str = "harness-stderr";
const EXIT_EVENT: &str = "harness-exit";
const SSE_EVENT: &str = "harness-sse";
const SSE_END_EVENT: &str = "harness-sse-end";

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct HarnessLine {
    session_id: String,
    line: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct HarnessExit {
    session_id: String,
    code: Option<i32>,
    pid: u32,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct HarnessSse {
    session_id: String,
    data: String,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct HarnessSseEnd {
    session_id: String,
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HarnessHttpResponse {
    pub status: u16,
    pub body: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorBinary {
    pub path: String,
}

const DEFAULT_PROVIDER_ACCOUNT_ID: &str = "default";

#[derive(Clone, Debug, serde::Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HarnessAccount {
    pub provider: String,
    pub id: String,
}

pub fn provider_account_dir(
    app: &AppHandle,
    provider: &str,
    account_id: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let Some(account_id) = account_id.filter(|id| *id != DEFAULT_PROVIDER_ACCOUNT_ID) else {
        return Ok(None);
    };
    let dir = provider_account_path(app, provider, account_id)?;
    std::fs::create_dir_all(&dir).map_err(|error| {
        format!(
            "Could not create the {provider} account directory {}: {error}",
            dir.display()
        )
    })?;
    Ok(Some(dir))
}

fn provider_account_path(
    app: &AppHandle,
    provider: &str,
    account_id: &str,
) -> Result<PathBuf, String> {
    if provider != "claude" && provider != "codex" {
        return Err("Provider account profiles are not supported for this provider".into());
    }
    if account_id == DEFAULT_PROVIDER_ACCOUNT_ID {
        return Err("The default provider account cannot be removed".into());
    }
    if account_id.is_empty()
        || account_id.len() > 80
        || !account_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err("Invalid provider account id".into());
    }
    Ok(app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?
        .join("provider-accounts")
        .join(provider)
        .join(account_id))
}

#[tauri::command(async)]
pub fn provider_account_remove(
    app: AppHandle,
    host: State<'_, HarnessHost>,
    provider: String,
    account_id: String,
) -> Result<(), String> {
    let dir = provider_account_path(&app, &provider, &account_id)?;
    host.kill_account(&provider, &account_id);

    #[cfg(target_os = "macos")]
    if provider == "claude" {
        super::rate_limits::delete_claude_keychain_credentials(&dir)?;
    }

    let metadata = match std::fs::symlink_metadata(&dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(format!(
                "Could not inspect the {provider} account directory {}: {error}",
                dir.display()
            ));
        }
    };
    if metadata.file_type().is_symlink() || metadata.is_file() {
        std::fs::remove_file(&dir)
    } else {
        std::fs::remove_dir_all(&dir)
    }
    .map_err(|error| {
        format!(
            "Could not remove the {provider} account directory {}: {error}",
            dir.display()
        )
    })
}

fn apply_provider_account(
    app: &AppHandle,
    cmd: &mut Command,
    account: Option<&HarnessAccount>,
) -> Result<(), String> {
    let Some(account) = account else {
        return Ok(());
    };
    let Some(dir) = provider_account_dir(app, &account.provider, Some(&account.id))? else {
        return Ok(());
    };
    match account.provider.as_str() {
        "claude" => {
            cmd.env("CLAUDE_CONFIG_DIR", &dir)
                .env("CLAUDE_SECURESTORAGE_CONFIG_DIR", &dir)
                .env_remove("ANTHROPIC_API_KEY")
                .env_remove("ANTHROPIC_AUTH_TOKEN")
                .env_remove("CLAUDE_CODE_OAUTH_TOKEN");
        }
        "codex" => {
            cmd.env("CODEX_HOME", &dir)
                .env_remove("OPENAI_API_KEY")
                .env_remove("CODEX_API_KEY")
                .env_remove("CODEX_ACCESS_TOKEN");
        }
        _ => unreachable!("provider_account_dir validates the provider"),
    }
    Ok(())
}

struct LiveChild {
    /// Absent for an agent that runs on a remote host: `remote` carries its input.
    stdin: Mutex<Option<ChildStdin>>,
    /// Real process id for local children; a unique placeholder for remote ones.
    pid: u32,
    account: Option<HarnessAccount>,
    _askpass: Option<super::ssh_askpass::Askpass>,
    remote: Option<Arc<super::remote_agent::RemoteAgent>>,
    local_wait: Option<Arc<local_wait::LocalWaitReceipt>>,
}

impl LiveChild {
    /// Stops the child. A remote agent is stopped on its host, never by pid.
    fn terminate(&self) {
        match &self.remote {
            Some(remote) => remote.kill(),
            None => terminate(self.pid),
        }
    }
}

/// Terminates a batch of children, signalling local pids together.
fn terminate_children(children: &[Arc<LiveChild>]) {
    let deadline = Instant::now() + KILL_ALL_GRACE + KILL_ALL_KILL_WAIT;
    let summary = wait_captured_children(children, deadline, |children| {
        let mut local_pids = Vec::new();
        for child in children {
            match &child.remote {
                Some(remote) => remote.kill(),
                None => local_pids.push(child.pid),
            }
        }
        terminate_all(&local_pids);
    });
    if summary.failed > 0 || summary.expired > 0 {
        log::warn!(
            "[harness] Local wait observations: {} failed, {} expired",
            summary.failed,
            summary.expired
        );
    }
}

fn wait_captured_children(
    children: &[Arc<LiveChild>],
    deadline: Instant,
    signal: impl FnOnce(&[Arc<LiveChild>]),
) -> local_wait::LocalWaitSummary {
    let receipts: Vec<_> = children
        .iter()
        .filter_map(|child| child.local_wait.clone())
        .collect();
    signal(children);
    local_wait::wait_cohort(&receipts, deadline)
}

struct LiveSse {
    stop: Arc<AtomicBool>,
}

struct HarnessInner {
    children: HashMap<String, Arc<LiveChild>>,
    epochs: HashMap<String, u64>,
    /// Unique across IDs so retiring an entry cannot revive a stale stamp.
    next_spawn_epoch: u64,
    /// Network sandbox proxies, one per session that opted in. Torn down
    /// (via `Drop`) whenever the entry is replaced or removed.
    proxies: HashMap<String, net_proxy::ProxyHandle>,
}

pub struct HarnessHost {
    inner: Mutex<HarnessInner>,
    sse: Mutex<HashMap<String, Arc<LiveSse>>>,
    runtime_binary_paths: Mutex<Option<HashMap<String, String>>>,
    /// Bumped by `kill_all` so a spawn that started before quit cannot reinsert.
    kill_all_gen: AtomicU64,
}

impl Default for HarnessHost {
    fn default() -> Self {
        Self::new()
    }
}

impl HarnessHost {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(HarnessInner {
                children: HashMap::new(),
                epochs: HashMap::new(),
                next_spawn_epoch: 0,
                proxies: HashMap::new(),
            }),
            sse: Mutex::new(HashMap::new()),
            runtime_binary_paths: Mutex::new(None),
            kill_all_gen: AtomicU64::new(0),
        }
    }

    pub(crate) fn runtime_binary_path(&self, provider: &str) -> Option<String> {
        self.runtime_binary_paths
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|paths| paths.get(provider).cloned())
            .filter(|path| !path.trim().is_empty())
    }

    fn lock_inner(&self) -> std::sync::MutexGuard<'_, HarnessInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(&self, session_id: &str) -> Option<Arc<LiveChild>> {
        self.lock_inner().children.get(session_id).cloned()
    }

    /// Stamp this spawn and drop any child already registered under the id.
    fn begin_spawn(&self, session_id: &str) -> (u64, u64, Option<Arc<LiveChild>>) {
        let mut inner = self.lock_inner();
        let kill_all = self.kill_all_gen.load(Ordering::SeqCst);
        inner.next_spawn_epoch = inner
            .next_spawn_epoch
            .checked_add(1)
            .expect("Harness spawn epoch exhausted");
        let epoch = inner.next_spawn_epoch;
        inner.epochs.insert(session_id.to_string(), epoch);
        let prev = inner.children.remove(session_id);
        (epoch, kill_all, prev)
    }

    #[cfg(test)]
    fn has_proxy(&self, session_id: &str) -> bool {
        self.lock_inner().proxies.contains_key(session_id)
    }

    #[cfg(test)]
    #[allow(dead_code)]
    fn spawn_stamp_current(&self, session_id: &str, epoch: u64, kill_all: u64) -> bool {
        let inner = self.lock_inner();
        self.kill_all_gen.load(Ordering::SeqCst) == kill_all
            && inner.epochs.get(session_id) == Some(&epoch)
    }

    /// Keep the child only if nothing cancelled this spawn while it was forking.
    fn install_spawn(
        &self,
        session_id: String,
        epoch: u64,
        kill_all: u64,
        live: Arc<LiveChild>,
    ) -> Option<Arc<LiveChild>> {
        let mut inner = self.lock_inner();
        if self.kill_all_gen.load(Ordering::SeqCst) != kill_all {
            return Some(live);
        }
        if inner.epochs.get(&session_id) != Some(&epoch) {
            return Some(live);
        }
        if let Some(prev) = inner.children.insert(session_id, live) {
            prev.terminate();
        }
        None
    }

    fn kill_session(&self, session_id: &str) -> Option<Arc<LiveChild>> {
        let mut inner = self.lock_inner();
        inner.epochs.remove(session_id);
        inner.proxies.remove(session_id);
        inner.children.remove(session_id)
    }

    fn kill_account(&self, provider: &str, account_id: &str) {
        let children: Vec<(String, Arc<LiveChild>)> = {
            let mut inner = self.lock_inner();
            let session_ids: Vec<String> = inner
                .children
                .iter()
                .filter_map(|(session_id, live)| {
                    let account = live.account.as_ref()?;
                    (account.provider == provider && account.id == account_id)
                        .then(|| session_id.clone())
                })
                .collect();
            session_ids
                .into_iter()
                .filter_map(|session_id| {
                    inner.epochs.remove(&session_id);
                    inner.proxies.remove(&session_id);
                    inner
                        .children
                        .remove(&session_id)
                        .map(|child| (session_id, child))
                })
                .collect()
        };
        for (session_id, _) in &children {
            self.stop_sse(session_id);
        }
        let kids: Vec<Arc<LiveChild>> = children.into_iter().map(|(_, child)| child).collect();
        terminate_children(&kids);
    }

    #[cfg(test)]
    fn remove_if_pid(&self, session_id: &str, pid: u32) -> Option<Arc<LiveChild>> {
        let epoch = self.lock_inner().epochs.get(session_id).copied()?;
        self.remove_if_spawn(session_id, epoch, pid)
    }

    /// Numeric PID reuse cannot give an earlier spawn authority over its replacement.
    fn remove_if_spawn(&self, session_id: &str, epoch: u64, pid: u32) -> Option<Arc<LiveChild>> {
        let mut inner = self.lock_inner();
        if inner.epochs.get(session_id) != Some(&epoch)
            || inner.children.get(session_id).map(|live| live.pid) != Some(pid)
        {
            return None;
        }
        inner.epochs.remove(session_id);
        inner.proxies.remove(session_id);
        inner.children.remove(session_id)
    }

    /// Mirrors `install_spawn`'s epoch/kill_all guard for the proxy half of
    /// a spawn, kept separate so proxy support doesn't change
    /// `install_spawn`'s existing contract or tests. Replacing an entry
    /// drops (stops) whatever proxy was there before.
    fn install_proxy(
        &self,
        session_id: &str,
        epoch: u64,
        kill_all: u64,
        proxy: net_proxy::ProxyHandle,
    ) -> Option<net_proxy::ProxyHandle> {
        let mut inner = self.lock_inner();
        if self.kill_all_gen.load(Ordering::SeqCst) != kill_all {
            return Some(proxy);
        }
        if inner.epochs.get(session_id) != Some(&epoch) {
            return Some(proxy);
        }
        inner.proxies.insert(session_id.to_string(), proxy);
        None
    }

    pub(crate) fn kill_all(&self) {
        let kids: Vec<Arc<LiveChild>> = {
            let mut inner = self.lock_inner();
            self.kill_all_gen.fetch_add(1, Ordering::SeqCst);
            inner.epochs.clear();
            inner.proxies.clear();
            inner.children.drain().map(|(_, child)| child).collect()
        };
        self.stop_all_sse();
        // Close stdin before signaling so ACP CLIs that watch the pipe can exit.
        for kid in &kids {
            if let Ok(mut stdin) = kid.stdin.lock() {
                stdin.take();
            }
        }
        terminate_children(&kids);
    }

    fn insert_sse(&self, session_id: String, live: Arc<LiveSse>) -> Option<Arc<LiveSse>> {
        self.sse
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(session_id, live)
    }

    fn stop_sse(&self, session_id: &str) {
        if let Some(live) = self
            .sse
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id)
        {
            live.stop.store(true, Ordering::SeqCst);
        }
    }

    fn stop_all_sse(&self) {
        let streams: Vec<Arc<LiveSse>> = {
            let mut map = self.sse.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().map(|(_, live)| live).collect()
        };
        for live in streams {
            live.stop.store(true, Ordering::SeqCst);
        }
    }
}

impl Drop for HarnessHost {
    fn drop(&mut self) {
        self.kill_all();
    }
}

/// Resolve the Cursor CLI (`cursor-agent`), never Grok's `agent` shim.
#[tauri::command(async)]
pub fn harness_resolve_cursor() -> Result<CursorBinary, String> {
    resolve_cursor_agent()
        .map(|path| CursorBinary {
            path: path.to_string_lossy().into_owned(),
        })
        .ok_or_else(|| "Cursor CLI not found. Install it and run `agent login`, then retry.".into())
}

/// Resolve the Codex CLI (`codex`).
#[tauri::command(async)]
pub fn harness_resolve_codex() -> Result<CursorBinary, String> {
    resolve_codex()
        .map(|path| CursorBinary {
            path: path.to_string_lossy().into_owned(),
        })
        .ok_or_else(|| {
            "Codex CLI not found. Install it from https://developers.openai.com/codex/cli and run `codex login`, then retry."
                .into()
        })
}

/// Resolve the OpenCode CLI (`opencode`).
#[tauri::command(async)]
pub fn harness_resolve_opencode() -> Result<CursorBinary, String> {
    resolve_opencode()
        .map(|path| CursorBinary {
            path: path.to_string_lossy().into_owned(),
        })
        .ok_or_else(|| {
            "OpenCode CLI not found. Install it from https://opencode.ai and run `opencode auth login`, then retry."
                .into()
        })
}

/// Resolve the Claude Code CLI (`claude`).
#[tauri::command(async)]
pub fn harness_resolve_claude() -> Result<CursorBinary, String> {
    resolve_claude()
        .map(|path| CursorBinary {
            path: path.to_string_lossy().into_owned(),
        })
        .ok_or_else(|| {
            "Claude Code CLI not found. Install it from https://claude.com/product/claude-code and run `claude auth login`, then retry."
                .into()
        })
}

/// Resolve the Pi coding agent CLI (`pi`).
#[tauri::command(async)]
pub fn harness_resolve_pi() -> Result<CursorBinary, String> {
    resolve_pi()
        .map(|path| CursorBinary {
            path: path.to_string_lossy().into_owned(),
        })
        .ok_or_else(|| {
            "Pi CLI not found. Install it with `npm install -g @earendil-works/pi-coding-agent` and authenticate, then retry."
                .into()
        })
}

/// Resolve the omp (oh-my-pi) coding agent CLI.
#[tauri::command(async)]
pub fn harness_resolve_omp() -> Result<CursorBinary, String> {
    resolve_omp()
        .map(|path| CursorBinary {
            path: path.to_string_lossy().into_owned(),
        })
        .ok_or_else(|| {
            "omp CLI not found. Install it with `curl -fsSL https://omp.sh/install | sh` and authenticate, then retry."
                .into()
        })
}

/// Resolve the Vercel fx coding agent CLI (`fx`), never the JSON viewer of the same name.
#[tauri::command(async)]
pub fn harness_resolve_fx() -> Result<CursorBinary, String> {
    resolve_fx()
        .map(|path| CursorBinary {
            path: path.to_string_lossy().into_owned(),
        })
        .ok_or_else(|| {
            "fx CLI not found. Install it from https://fx.sh and run `fx login`, then retry.".into()
        })
}

/// Resolve xAI Grok Build (`grok`).
#[tauri::command(async)]
pub fn harness_resolve_grok() -> Result<CursorBinary, String> {
    resolve_grok()
        .map(|path| CursorBinary {
            path: path.to_string_lossy().into_owned(),
        })
        .ok_or_else(|| {
            "Grok Build CLI not found. Install it with `curl -fsSL https://x.ai/cli/install.sh | bash` and run `grok login`, then retry.".into()
        })
}

/// Resolve Nous Research Hermes Agent (`hermes`).
#[tauri::command(async)]
pub fn harness_resolve_hermes() -> Result<CursorBinary, String> {
    resolve_hermes()
        .map(|path| CursorBinary {
            path: path.to_string_lossy().into_owned(),
        })
        .ok_or_else(|| {
            "Hermes Agent CLI not found. Install it from https://hermes-agent.nousresearch.com, run `hermes model`, then retry."
                .into()
        })
}

/// Resolve Antigravity / Gemini CLI (`agy`).
#[tauri::command(async)]
pub fn harness_resolve_gemini() -> Result<CursorBinary, String> {
    resolve_agy()
        .map(|path| CursorBinary {
            path: path.to_string_lossy().into_owned(),
        })
        .ok_or_else(|| {
            "Antigravity (agy) CLI not found. Ensure `agy` is installed and in your PATH, then retry."
                .into()
        })
}

pub(crate) fn resolve_harness_binary_default(provider: &str) -> Option<PathBuf> {
    match provider {
        "claude" => resolve_claude(),
        "codex" => resolve_codex(),
        "opencode" => resolve_opencode(),
        "cursor" => resolve_cursor_agent(),
        "pi" => resolve_pi(),
        "omp" => resolve_omp(),
        "fx" => resolve_fx(),
        "grok" => resolve_grok(),
        "hermes" => resolve_hermes(),
        "antigravity" | "gemini" => resolve_agy(),
        _ => None,
    }
}

fn initialize_runtime_binary_paths(
    runtime_binary_paths: &Mutex<Option<HashMap<String, String>>>,
    paths: HashMap<String, String>,
) -> HashMap<String, String> {
    let mut guard = runtime_binary_paths
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.as_ref() {
        return existing.clone();
    }
    let sanitized: HashMap<String, String> = paths
        .into_iter()
        .filter_map(|(key, value)| {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some((key, trimmed.to_owned()))
            }
        })
        .collect();
    *guard = Some(sanitized.clone());
    sanitized
}

#[tauri::command]
pub fn harness_runtime_binary_paths(
    host: State<'_, HarnessHost>,
    paths: HashMap<String, String>,
) -> HashMap<String, String> {
    initialize_runtime_binary_paths(&host.runtime_binary_paths, paths)
}

/// Bind an ephemeral loopback port for `opencode serve`.
#[tauri::command]
pub fn harness_free_port() -> Result<u16, String> {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .map_err(|e| format!("Failed to reserve a local port: {e}"))
}

#[cfg(windows)]
fn build_exec_command(command: &str, args: &[String]) -> Command {
    let resolved_path = if command == "codex" {
        resolve_codex()
    } else if command == "claude" {
        resolve_claude()
    } else if command == "agy" || command == "gemini" {
        resolve_agy()
    } else if command == "hermes" {
        resolve_hermes()
    } else {
        None
    };

    let resolved_path = resolved_path.or_else(|| {
        let p = Path::new(command);
        if p.is_file() {
            Some(p.to_path_buf())
        } else {
            which_in_path(&gui_search_path(), command)
                .or_else(|| which_in_path(&std::env::var("PATH").unwrap_or_default(), command))
                .or_else(|| which_via_login_shell(command))
        }
    });

    let effective_command = resolved_path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| command.to_string());

    let eff_path = Path::new(&effective_command);
    let lower = effective_command.to_ascii_lowercase();

    if lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs") {
        let node = resolve_node();
        let mut c = Command::new(node);
        c.arg(&effective_command);
        c.args(args);
        apply_gui_env(&mut c);
        crate::modules::proc::hide_console(&mut c);
        c
    } else if lower.ends_with(".cmd") || lower.ends_with(".bat") {
        if let Some(target_js) = extract_js_from_cmd(eff_path) {
            let node = resolve_node();
            let mut c = Command::new(node);
            c.arg(target_js);
            c.args(args);
            apply_gui_env(&mut c);
            crate::modules::proc::hide_console(&mut c);
            c
        } else {
            let comspec = std::env::var("COMSPEC").unwrap_or_else(|_| "cmd.exe".into());
            let mut c = Command::new(comspec);
            c.arg("/c");
            c.arg(&effective_command);
            c.args(args);
            apply_gui_env(&mut c);
            crate::modules::proc::hide_console(&mut c);
            c
        }
    } else {
        let mut c = Command::new(&effective_command);
        c.args(args);
        apply_gui_env(&mut c);
        crate::modules::proc::hide_console(&mut c);
        c
    }
}

#[cfg(windows)]
fn resolve_node() -> PathBuf {
    which_in_path(&gui_search_path(), "node")
        .or_else(|| which_in_path(&std::env::var("PATH").unwrap_or_default(), "node"))
        .or_else(|| which_via_login_shell("node"))
        .or_else(|| {
            let candidates = [
                PathBuf::from("C:\\Program Files\\nodejs\\node.exe"),
                PathBuf::from("C:\\Program Files (x86)\\nodejs\\node.exe"),
            ];
            candidates.into_iter().find(|p| p.is_file())
        })
        .unwrap_or_else(|| PathBuf::from("node.exe"))
}

/// The script an npm `.cmd` shim runs, relative to the shim's folder.
///
/// npm shims mention `%dp0%\node.exe` before the script (to prefer a Node
/// installed next to the shim, as nvm does), so taking the first `%dp0%\`
/// path handed `node.exe` to Node as its script and every launch failed with
/// "SyntaxError: Invalid or unexpected token". Only a JavaScript file counts.
#[cfg_attr(not(windows), allow(dead_code))]
fn cmd_shim_script(content: &str) -> Option<String> {
    const MARKER: &str = "%dp0%\\";
    for line in content.lines() {
        let mut rest = line;
        while let Some(pos) = rest.find(MARKER) {
            rest = &rest[pos + MARKER.len()..];
            let path: String = rest
                .chars()
                .take_while(|&ch| ch != '"' && ch != ' ' && ch != '%' && ch != '\r' && ch != '\n')
                .collect();
            let lower = path.to_ascii_lowercase();
            if [".js", ".mjs", ".cjs"]
                .iter()
                .any(|ext| lower.ends_with(ext))
            {
                return Some(path);
            }
        }
    }
    None
}

#[cfg(windows)]
fn extract_js_from_cmd(cmd_path: &Path) -> Option<PathBuf> {
    let parent = cmd_path.parent()?;

    // 1. Inspect the .cmd file directly to extract the JS file it executes
    if let Ok(content) = std::fs::read_to_string(cmd_path) {
        if let Some(script) = cmd_shim_script(&content)
            .map(|relative| parent.join(relative))
            .filter(|candidate| candidate.is_file())
        {
            return Some(script);
        }
    }

    // 2. Direct npm node_modules inspection by stem
    let stem = cmd_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let npm_candidates = [
        parent.join(format!("node_modules/@openai/{}/bin/{}.js", stem, stem)),
        parent.join(format!("node_modules/{}/bin/{}.js", stem, stem)),
        parent.join(format!("node_modules/{}/dist/index.js", stem)),
        parent.join(format!("node_modules/{}/dist/cli.js", stem)),
        parent.join(format!("node_modules/{}/cli.mjs", stem)),
        parent.join(format!("node_modules/{}/bin/index.js", stem)),
        parent.join("node_modules/@anthropic-ai/claude-code/cli.mjs"),
        parent.join("node_modules/@earendil-works/pi-coding-agent/bin/pi.js"),
    ];
    for candidate in &npm_candidates {
        if candidate.is_file() {
            return Some(candidate.clone());
        }
    }

    None
}

#[cfg(not(windows))]
fn build_exec_command(command: &str, args: &[String]) -> Command {
    let mut c = Command::new(command);
    c.args(args);
    c
}

fn parse_remote_cwd(cwd: &str) -> Option<String> {
    if !cwd.starts_with("remote://") {
        return None;
    }
    let rest = &cwd["remote://".len()..];
    let slash = rest.find('/')?;
    let host_path = &rest[slash + 1..];
    if host_path.is_empty() {
        Some(".".to_string())
    } else if host_path.starts_with('/')
        || (host_path.len() >= 2
            && host_path.as_bytes()[0].is_ascii_alphabetic()
            && host_path.as_bytes()[1] == b':')
    {
        Some(host_path.to_string())
    } else {
        Some(format!("/{host_path}"))
    }
}

fn harness_control_session_id<'a>(
    session_id: &'a str,
    logical_session_id: Option<&'a str>,
) -> Result<&'a str, String> {
    let Some(logical_id) = logical_session_id else {
        return Ok(session_id);
    };
    if logical_id.encode_utf16().take(257).count() > 256
        || logical_id.contains('\0')
        // Match the Session contract's ECMAScript whitespace without normalizing IDs.
        || logical_id.chars().all(|ch| {
            matches!(ch, '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}'
                | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}'
                | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
        })
    {
        return Err("Invalid logical Harness session id".into());
    }
    Ok(logical_id)
}

fn build_remote_agent_command(target_dir: &str, command: &str, args: &[String]) -> String {
    let quoted_dir = super::remote_ssh::shell_quote(target_dir);
    let mut cmd_parts = vec![super::remote_ssh::shell_quote(command)];
    for arg in args {
        cmd_parts.push(super::remote_ssh::shell_quote(arg));
    }
    let exec_cmd = format!("exec {}", cmd_parts.join(" "));

    let script = format!(
        "[ -f \"$HOME/.profile\" ] && . \"$HOME/.profile\" >/dev/null 2>&1; \
         [ -f \"$HOME/.bashrc\" ] && . \"$HOME/.bashrc\" >/dev/null 2>&1; \
         [ -f \"$HOME/.zshrc\" ] && . \"$HOME/.zshrc\" >/dev/null 2>&1; \
         export PATH=\"$HOME/.local/bin:$HOME/.cargo/bin:$HOME/.npm-global/bin:/usr/local/bin:$PATH\"; \
         cd -- {quoted_dir} 2>/dev/null || {{ echo \"voktty: the remote folder does not exist: {quoted_dir}\" >&2; exit 66; }}; \
         {exec_cmd}"
    );

    format!(
        "${{SHELL:-/bin/sh}} -l -c {}",
        super::remote_ssh::shell_quote(&script)
    )
}

/// Off the main thread: fork/exec, and `apply_gui_env` can wait on the first
/// login-shell read. Callers await this before writing to the child. Kill can
/// still race the fork, so a cancelled spawn must not reinsert the child.
#[tauri::command(async)]
#[allow(clippy::too_many_arguments)]
pub fn harness_spawn(
    app: AppHandle,
    host: State<'_, HarnessHost>,
    session_id: String,
    command: String,
    args: Vec<String>,
    cwd: String,
    network_allowlist: Option<Vec<String>>,
    account: Option<HarnessAccount>,
    remote_connection: Option<crate::modules::remote::RemoteSshConnection>,
    remote_cwd: Option<String>,
    remote_session_id: Option<u64>,
    remote_root: Option<String>,
    remote_relative_cwd: Option<String>,
    logical_session_id: Option<String>,
) -> Result<u32, String> {
    let control_session_id =
        harness_control_session_id(&session_id, logical_session_id.as_deref())?;
    let (epoch, kill_all, prev) = host.begin_spawn(&session_id);
    if let Some(prev) = prev {
        prev.terminate();
    }

    if let Some(conn) = remote_connection.as_ref() {
        crate::modules::remote::validate_connection(conn)?;
        remote_agent_restrictions(network_allowlist.as_deref(), account.as_ref())?;
        let target = RemoteTarget {
            connection: conn,
            dir: remote_cwd
                .as_deref()
                .filter(|dir| !dir.trim().is_empty())
                .map(str::to_string)
                .or_else(|| parse_remote_cwd(&cwd))
                .unwrap_or_else(|| ".".to_string()),
            session_id: remote_session_id,
            root: remote_root.clone(),
            relative_dir: remote_relative_cwd.filter(|dir| safe_relative_dir(dir)),
        };
        let stamp = SpawnStamp { epoch, kill_all };
        if let Some(pid) = spawn_persistent_remote(
            &app,
            &host,
            &session_id,
            stamp,
            &target,
            &command,
            &args,
            account.clone(),
        )? {
            return Ok(pid);
        }
        // The host predates persistent agents: use a plain SSH exec below.
    }

    let mut _remote_askpass = None;
    let mut network_proxy: Option<net_proxy::ProxyHandle> = None;

    let (mut child, pid) = if let Some(ref conn) = remote_connection {
        crate::modules::remote::validate_connection(conn)?;
        let remote_state = app
            .try_state::<crate::modules::remote::RemoteState>()
            .ok_or_else(|| "Remote state is unavailable".to_string())?;
        let askpass = crate::modules::remote::start_ssh_askpass(&app, &remote_state)?;

        let parsed_remote_cwd = parse_remote_cwd(&cwd);
        let target_dir = remote_cwd
            .as_deref()
            .filter(|d| !d.trim().is_empty())
            .or(parsed_remote_cwd.as_deref())
            .unwrap_or(".");
        let remote_script = build_remote_agent_command(target_dir, &command, &args);

        let mut ssh_cmd = Command::new("ssh");
        crate::modules::ssh_proxy::configure_proxy(&mut ssh_cmd, conn);
        ssh_cmd
            .args(crate::modules::remote::ssh_args(conn))
            .arg(&remote_script)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        askpass.configure(&mut ssh_cmd)?;
        crate::modules::proc::hide_console(&mut ssh_cmd);

        let child = ssh_cmd
            .spawn()
            .map_err(|e| format!("Failed to start remote harness via SSH ({command}): {e}"))?;
        let pid = child.id();
        _remote_askpass = Some(askpass);
        (child, pid)
    } else {
        let workdir = expand_home(&cwd);
        let workdir = if workdir.is_dir() {
            workdir
        } else {
            crate::modules::workspace::native_spawn_dir(None)
        };
        if !workdir.is_dir() {
            return Err(format!(
                "Working directory does not exist: {}",
                workdir.display()
            ));
        }

        let mut cmd = build_exec_command(&command, &args);

        cmd.current_dir(&workdir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        prepare_child(&mut cmd, &command);
        // After prepare_child: apply_gui_env unconditionally overwrites PATH, so
        // control env (and any PATH prepend for the bundled CLI) must come last.
        if let Some(control) = app.try_state::<control::ControlState>() {
            if let Some(env) = control.harness_env(control_session_id) {
                apply_harness_control_env(&mut cmd, &env);
            }
        }

        apply_provider_account(&app, &mut cmd, account.as_ref())?;

        if let Some(hosts) = &network_allowlist {
            let allowlist = net_proxy::compile_allowlist_hosts(hosts)
                .map_err(|e| format!("invalid network allowlist: {e}"))?;
            let proxy = net_proxy::start(allowlist)
                .map_err(|e| format!("failed to start network sandbox proxy: {e}"))?;
            apply_network_proxy_env(&mut cmd, &proxy);
            network_proxy = Some(proxy);
        }

        let child = cmd
            .spawn()
            .map_err(|e| format!("Failed to start {command}: {e}"))?;
        let pid = child.id();
        (child, pid)
    };

    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Failed to open harness stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to open harness stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed to open harness stderr".to_string())?;

    let live = Arc::new(LiveChild {
        stdin: Mutex::new(Some(stdin)),
        pid,
        account,
        _askpass: _remote_askpass,
        remote: None,
        local_wait: Some(Arc::new(local_wait::LocalWaitReceipt::new(epoch))),
    });
    let wait_receipt = live
        .local_wait
        .as_ref()
        .cloned()
        .expect("Local child wait receipt");
    if let Some(rejected) = host.install_spawn(session_id.clone(), epoch, kill_all, live) {
        // A kill, or a newer spawn, won the race while this one was forking.
        // Returning `Ok` here would hand the caller a dead pid to store as the
        // session's live child, and this child's stdout would be parsed as the
        // stream that replaced it. Reap it without emitting anything.
        rejected.terminate();
        thread::spawn(move || {
            let _ = local_wait::wait_child(&mut child, &wait_receipt);
        });
        return Err(SPAWN_CANCELLED.to_string());
    }
    if let Some(proxy) = network_proxy.take() {
        // Lost the same race as above: nobody references `proxy` past this
        // point, so dropping it here stops it.
        drop(host.install_proxy(&session_id, epoch, kill_all, proxy));
    }

    let stdout_app = app.clone();
    let stdout_id = session_id.clone();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            let _ = stdout_app.emit(
                STDOUT_EVENT,
                HarnessLine {
                    session_id: stdout_id.clone(),
                    line,
                },
            );
        }
    });

    let stderr_app = app.clone();
    let stderr_id = session_id.clone();
    thread::spawn(move || {
        for line in BufReader::new(stderr).lines() {
            let Ok(line) = line else { break };
            let _ = stderr_app.emit(
                STDERR_EVENT,
                HarnessLine {
                    session_id: stderr_id.clone(),
                    line,
                },
            );
        }
    });

    let wait_app = app.clone();
    let wait_id = session_id;
    let wait_pid = pid;
    thread::spawn(move || {
        let code = local_wait::wait_child(&mut child, &wait_receipt);
        if let Some(host) = wait_app.try_state::<HarnessHost>() {
            if host
                .remove_if_spawn(&wait_id, wait_receipt.epoch(), wait_pid)
                .is_some()
            {
                host.stop_sse(&wait_id);
            }
        }
        let _ = wait_app.emit(
            EXIT_EVENT,
            HarnessExit {
                session_id: wait_id,
                code,
                pid: wait_pid,
            },
        );
    });

    Ok(pid)
}

/// Local controls that cannot follow an agent to another machine. Running
/// without them would silently weaken what the user asked for, so the spawn is
/// refused instead.
fn remote_agent_restrictions(
    network_allowlist: Option<&[String]>,
    account: Option<&HarnessAccount>,
) -> Result<(), String> {
    if network_allowlist.is_some() {
        return Err(
            "The network sandbox cannot be applied to an agent on a remote host. Turn it off for this session or run the agent locally."
                .to_string(),
        );
    }
    // Callers always name an account; `default` means the provider's own login.
    if account.is_some_and(|account| account.id != "default") {
        return Err(
            "Provider accounts are stored on this computer and do not apply to a remote host. Use the default account for remote projects."
                .to_string(),
        );
    }
    Ok(())
}

struct SpawnStamp {
    epoch: u64,
    kill_all: u64,
}

struct RemoteTarget<'a> {
    connection: &'a crate::modules::remote::RemoteSshConnection,
    /// Folder the agent runs in, as a path on the host.
    dir: String,
    /// Helper session the caller already holds, so no new login is needed.
    session_id: Option<u64>,
    /// Root folder of that session, used when it has to be reopened.
    root: Option<String>,
    /// Agent folder relative to the project root. Preferred over `dir`, which
    /// the helper cannot match when the root has symbolic links.
    relative_dir: Option<String>,
}

/// A folder below the project root: no absolute path and no `..` segment.
fn safe_relative_dir(dir: &str) -> bool {
    !dir.is_empty()
        && !dir.starts_with('/')
        && !dir.contains('\\')
        && !dir.chars().any(char::is_control)
        && dir.split('/').all(|part| part != "..")
}

/// Placeholder pids for remote agents. They never reach a signal call and
/// stay far above the range real pids use.
static NEXT_REMOTE_PID: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0xC000_0000);

const LINK_EVENT: &str = "harness-remote-link";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct HarnessLink {
    session_id: String,
    state: &'static str,
}

struct HostAgentEvents {
    app: AppHandle,
    session_id: String,
    pid: u32,
    epoch: u64,
}

impl super::remote_agent::AgentEvents for HostAgentEvents {
    fn stdout(&self, line: String) {
        let _ = self.app.emit(
            STDOUT_EVENT,
            HarnessLine {
                session_id: self.session_id.clone(),
                line,
            },
        );
    }

    fn stderr(&self, line: String) {
        let _ = self.app.emit(
            STDERR_EVENT,
            HarnessLine {
                session_id: self.session_id.clone(),
                line,
            },
        );
    }

    fn link(&self, state: super::remote_agent::AgentLink) {
        let _ = self.app.emit(
            LINK_EVENT,
            HarnessLink {
                session_id: self.session_id.clone(),
                state: match state {
                    super::remote_agent::AgentLink::Reconnecting => "reconnecting",
                    super::remote_agent::AgentLink::Connected => "connected",
                },
            },
        );
    }

    fn exit(&self, code: Option<i32>, reason: Option<String>) {
        if let Some(reason) = reason.filter(|reason| reason != "cancelled") {
            self.stderr(reason);
        }
        if let Some(host) = self.app.try_state::<HarnessHost>() {
            if host
                .remove_if_spawn(&self.session_id, self.epoch, self.pid)
                .is_some()
            {
                host.stop_sse(&self.session_id);
            }
        }
        let _ = self.app.emit(
            EXIT_EVENT,
            HarnessExit {
                session_id: self.session_id.clone(),
                code,
                pid: self.pid,
            },
        );
    }
}

/// Starts an agent CLI on an SSH host through the helper so it survives a
/// dropped connection. `Ok(None)` means the host's helper predates persistent
/// agents and the caller should fall back to a plain SSH exec.
#[allow(clippy::too_many_arguments)]
fn spawn_persistent_remote(
    app: &AppHandle,
    host: &HarnessHost,
    session_id: &str,
    stamp: SpawnStamp,
    target: &RemoteTarget<'_>,
    command: &str,
    args: &[String],
    account: Option<HarnessAccount>,
) -> Result<Option<u32>, String> {
    use super::remote_agent::{
        spawn_params, AgentSession, ReconnectPolicy, RemoteAgent, SshAgentSession,
        SshSessionProvider,
    };
    use crate::modules::remote::{RemoteCallError, RemoteState};

    let state = app
        .try_state::<RemoteState>()
        .ok_or_else(|| "Remote state is unavailable".to_string())?
        .inner()
        .clone();
    let root = target
        .root
        .clone()
        .filter(|root| !root.trim().is_empty())
        .unwrap_or_else(|| target.dir.clone());
    let session = match target.session_id.and_then(|id| state.session(id).ok()) {
        Some(session) => session,
        None => {
            state
                .open_blocking(app.clone(), target.connection.clone(), Some(root.clone()))?
                .1
        }
    };
    let session: Arc<dyn AgentSession> = Arc::new(SshAgentSession::new(session, state.clone()));
    let provider = Arc::new(SshSessionProvider {
        app: app.clone(),
        state,
        connection: target.connection.clone(),
        root,
    });
    let pid = NEXT_REMOTE_PID.fetch_add(1, Ordering::SeqCst);
    let events = Arc::new(HostAgentEvents {
        app: app.clone(),
        session_id: session_id.to_string(),
        pid,
        epoch: stamp.epoch,
    });
    let folder = target.relative_dir.as_deref().unwrap_or(&target.dir);
    let params = spawn_params(command, args, folder, None);
    let agent = match RemoteAgent::start(
        session,
        provider,
        events,
        params,
        ReconnectPolicy::standard(),
    ) {
        Ok(agent) => agent,
        Err(RemoteCallError::Helper { code, .. }) if code == "method_not_found" => return Ok(None),
        Err(RemoteCallError::Helper { message, .. }) => {
            return Err(format!(
                "Failed to start {command} on the remote host: {message}"
            ))
        }
        Err(RemoteCallError::Transport(message)) => {
            return Err(format!(
                "Failed to start {command} on the remote host: {message}"
            ))
        }
    };
    let live = Arc::new(LiveChild {
        stdin: Mutex::new(None),
        pid,
        account,
        _askpass: None,
        remote: Some(agent),
        local_wait: None,
    });
    if let Some(rejected) =
        host.install_spawn(session_id.to_string(), stamp.epoch, stamp.kill_all, live)
    {
        rejected.terminate();
        return Err(SPAWN_CANCELLED.to_string());
    }
    Ok(Some(pid))
}

#[tauri::command]
pub fn harness_write(
    host: State<HarnessHost>,
    session_id: String,
    line: String,
) -> Result<(), String> {
    let live = host
        .get(&session_id)
        .ok_or_else(|| "Harness process is not running".to_string())?;
    if let Some(remote) = &live.remote {
        let mut bytes = line.into_bytes();
        bytes.push(b'\n');
        return remote.write(&bytes);
    }
    let mut guard = live.stdin.lock().unwrap_or_else(|e| e.into_inner());
    let stdin = guard
        .as_mut()
        .ok_or_else(|| "Harness process is not running".to_string())?;
    stdin
        .write_all(line.as_bytes())
        .and_then(|_| stdin.write_all(b"\n"))
        .and_then(|_| stdin.flush())
        .map_err(|e| format!("Failed to write to harness: {e}"))
}

#[tauri::command]
pub fn harness_kill(host: State<HarnessHost>, session_id: String) -> Result<(), String> {
    host.stop_sse(&session_id);
    if let Some(live) = host.kill_session(&session_id) {
        live.terminate();
    }
    Ok(())
}

/// Off the main thread: `kill_all` waits for the children to die before it
/// returns, and a window close calls this while the app keeps running.
#[tauri::command(async)]
pub fn harness_kill_all(host: State<HarnessHost>) -> Result<(), String> {
    host.kill_all();
    Ok(())
}

#[tauri::command]
pub async fn harness_http(
    url: String,
    method: String,
    headers: Option<HashMap<String, String>>,
    body: Option<String>,
    timeout_ms: Option<u64>,
) -> Result<HarnessHttpResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        assert_loopback(&url)?;
        let timeout = Duration::from_millis(timeout_ms.unwrap_or(30_000).max(1));
        let agent = ureq::AgentBuilder::new()
            .timeout(timeout)
            .redirects(0)
            .build();
        let mut request = agent.request(&method, &url);
        if let Some(headers) = &headers {
            for (key, value) in headers {
                request = request.set(key, value);
            }
        }
        let result = match body {
            Some(payload) => request.send_string(&payload),
            None => request.call(),
        };
        match result {
            Ok(response) => read_http_response(response),
            Err(ureq::Error::Status(status, response)) => {
                let body = response.into_string().unwrap_or_default();
                Ok(HarnessHttpResponse { status, body })
            }
            Err(error) => Err(format!("OpenCode HTTP failed: {error}")),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn harness_sse_open(
    app: AppHandle,
    host: State<HarnessHost>,
    session_id: String,
    url: String,
    headers: Option<HashMap<String, String>>,
) -> Result<(), String> {
    assert_loopback(&url)?;
    host.stop_sse(&session_id);
    let stop = Arc::new(AtomicBool::new(false));
    host.insert_sse(
        session_id.clone(),
        Arc::new(LiveSse {
            stop: Arc::clone(&stop),
        }),
    );

    thread::spawn(move || {
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(60 * 60 * 6))
            .timeout_write(Duration::from_secs(30))
            .build();
        let mut request = agent.get(&url).set("Accept", "text/event-stream");
        if let Some(headers) = &headers {
            for (key, value) in headers {
                request = request.set(key, value);
            }
        }
        let result = request.call();
        if stop.load(Ordering::SeqCst) {
            emit_sse_end(&app, &session_id, None);
            return;
        }
        match result {
            Ok(response) => {
                let reader = BufReader::new(response.into_reader());
                read_sse(reader, &app, &session_id, &stop);
                emit_sse_end(&app, &session_id, None);
            }
            Err(error) => {
                emit_sse_end(
                    &app,
                    &session_id,
                    Some(format!("OpenCode event stream failed: {error}")),
                );
            }
        }
    });

    Ok(())
}

#[tauri::command]
pub fn harness_sse_close(host: State<HarnessHost>, session_id: String) -> Result<(), String> {
    host.stop_sse(&session_id);
    Ok(())
}

fn read_http_response(response: ureq::Response) -> Result<HarnessHttpResponse, String> {
    let status = response.status();
    if (300..400).contains(&status) {
        return Err("OpenCode HTTP redirects are not allowed".to_string());
    }
    let body = response
        .into_string()
        .map_err(|e| format!("Failed to read OpenCode response: {e}"))?;
    Ok(HarnessHttpResponse { status, body })
}

fn read_sse<R: BufRead>(reader: R, app: &AppHandle, session_id: &str, stop: &AtomicBool) {
    let mut data = String::new();
    for line in reader.lines() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(line) = line else { break };
        if line.starts_with(':') {
            continue;
        }
        if line.is_empty() {
            if data.is_empty() {
                continue;
            }
            let payload = std::mem::take(&mut data);
            let _ = app.emit(
                SSE_EVENT,
                HarnessSse {
                    session_id: session_id.to_string(),
                    data: payload,
                },
            );
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            let piece = rest.strip_prefix(' ').unwrap_or(rest);
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(piece);
        }
    }
}

fn emit_sse_end(app: &AppHandle, session_id: &str, error: Option<String>) {
    let _ = app.emit(
        SSE_END_EVENT,
        HarnessSseEnd {
            session_id: session_id.to_string(),
            error,
        },
    );
}

fn assert_loopback(url: &str) -> Result<(), String> {
    let parsed = url::Url::parse(url).map_err(|_| "Invalid OpenCode HTTP URL".to_string())?;
    if parsed.scheme() == "http"
        && matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"))
        && parsed.username().is_empty()
        && parsed.password().is_none()
    {
        return Ok(());
    }
    Err("OpenCode HTTP is limited to localhost".into())
}

const EXEC_ALLOWED_ARGS: &[&[&str]] = &[
    &["--version"],
    &["--list-models"],
    &["models", "--verbose"],
    &["models", "--json"],
    &["models"],
    &["status", "--json"],
    &["agent", "list"],
];

const OPENCODE_EXEC_ALLOWED_ARGS: &[&[&str]] = &[
    &["service", "status"],
    &["service", "start"],
    &["service", "get", "password"],
];

fn exec_args_allowed(binary_provider: Option<&str>, args: &[String]) -> bool {
    let matches = |a: &&[&str]| a.len() == args.len() && a.iter().zip(args).all(|(x, y)| x == y);
    EXEC_ALLOWED_ARGS.iter().any(matches)
        || (binary_provider == Some("opencode") && OPENCODE_EXEC_ALLOWED_ARGS.iter().any(matches))
        || (binary_provider == Some("grok")
            && args.len() == 4
            && args[0] == "--no-auto-update"
            && args[1] == "sessions"
            && args[2] == "delete"
            && args[3].len() == 36
            && uuid::Uuid::parse_str(&args[3]).is_ok())
}

fn exec_provider_matches(
    command: &str,
    binary_provider: Option<&str>,
    opencode: Option<PathBuf>,
    grok: Option<PathBuf>,
) -> bool {
    match binary_provider {
        None => true,
        Some("opencode") => opencode.is_some_and(|path| path == Path::new(command)),
        Some("grok") => grok.is_some_and(|path| path == Path::new(command)),
        Some(_) => false,
    }
}

/// Must be a path a resolver would hand back, not an arbitrary binary
/// that merely shares a file name.
pub(crate) fn is_resolved_harness_binary(command: &str) -> bool {
    let path = PathBuf::from(command);
    [
        resolve_cursor_agent(),
        resolve_codex(),
        resolve_opencode(),
        resolve_claude(),
        resolve_pi(),
        resolve_omp(),
        resolve_fx(),
        resolve_grok(),
        resolve_hermes(),
        resolve_agy(),
    ]
    .into_iter()
    .flatten()
    .any(|resolved| resolved == path)
}

/// One-shot capture of stdout (used for `cursor-agent --list-models`).
#[tauri::command]
pub async fn harness_exec(
    app: AppHandle,
    command: String,
    args: Vec<String>,
    cwd: Option<String>,
    binary_provider: Option<String>,
) -> Result<String, String> {
    if !exec_args_allowed(binary_provider.as_deref(), &args) {
        return Err("harness_exec: unsupported arguments".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let opencode = if binary_provider.as_deref() == Some("opencode") {
            resolve_opencode()
        } else {
            None
        };
        let grok = if binary_provider.as_deref() == Some("grok") {
            resolve_grok()
        } else {
            None
        };
        let provider_matches =
            exec_provider_matches(&command, binary_provider.as_deref(), opencode, grok);
        if !provider_matches || (binary_provider.is_none() && !is_resolved_harness_binary(&command))
        {
            return Err("harness_exec: not a resolved harness CLI".to_string());
        }
        let cwd = if binary_provider.as_deref() == Some("opencode")
            && args.first().is_some_and(|arg| arg == "service")
        {
            let registry = app.state::<WorkspaceRegistry>();
            Some(authorized_service_cwd(&registry, cwd.as_deref())?)
        } else {
            cwd
        };
        let shared_service =
            binary_provider.as_deref() == Some("opencode") && args == ["service", "start"];
        exec_capture(&command, &args, cwd.as_deref(), shared_service)
    })
    .await
    .map_err(|e| e.to_string())?
}

const EXEC_TIMEOUT: Duration = Duration::from_secs(15);

fn authorized_service_cwd(
    registry: &WorkspaceRegistry,
    cwd: Option<&str>,
) -> Result<String, String> {
    authorize_spawn_cwd(registry, cwd, &WorkspaceEnv::Local)?
        .map(|path| path.to_string_lossy().into_owned())
        .ok_or_else(|| "OpenCode service commands require an authorized directory".to_string())
}

fn exec_capture(
    command: &str,
    args: &[String],
    cwd: Option<&str>,
    shared_service: bool,
) -> Result<String, String> {
    let output = exec_output_with_ownership(command, args, cwd, EXEC_TIMEOUT, shared_service)?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() || !stdout.trim().is_empty() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(stderr.trim().to_string())
}

pub(crate) fn exec_output(
    command: &str,
    args: &[String],
    cwd: Option<&str>,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    exec_output_with_ownership(command, args, cwd, timeout, false)
}

fn exec_output_with_ownership(
    command: &str,
    args: &[String],
    cwd: Option<&str>,
    timeout: Duration,
    shared_service: bool,
) -> Result<std::process::Output, String> {
    let mut cmd = build_exec_command(command, args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::modules::proc::hide_console(&mut cmd);
    prepare_child(&mut cmd, command);
    preserve_service_ownership(&mut cmd, shared_service);
    if let Some(dir) = cwd {
        let workdir = expand_home(dir);
        if workdir.is_dir() {
            cmd.current_dir(workdir);
        }
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to run {command}: {e}"))?;
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });

    match rx.recv_timeout(timeout) {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(e)) => Err(format!("Failed to run {command}: {e}")),
        Err(_) => {
            terminate(pid);
            Err(format!("{command} timed out"))
        }
    }
}

const KILL_ESCALATE: Duration = Duration::from_secs(2);

fn preserve_service_ownership(cmd: &mut Command, shared_service: bool) {
    if shared_service {
        // The CLI owns its shared daemon; orphan cleanup must not reap it on restart.
        cmd.env_remove(HARNESS_PARENT_ENV);
    }
}
/// Quit and `Drop` cannot wait on a detached escalate thread — the process
/// exits first and isolated harness groups stay behind as PID-1 orphans.
const KILL_ALL_GRACE: Duration = Duration::from_millis(300);
const KILL_ALL_KILL_WAIT: Duration = Duration::from_millis(150);
const HARNESS_PARENT_ENV: &str = "MONOCODE_HARNESS_PARENT";

/// An interactive shell has to source the user's whole rc file; nvm alone can
/// take a second.
#[cfg_attr(windows, allow(dead_code))]
const LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(5);

/// A spawn that was cancelled mid-fork. The session it was starting is already
/// gone or already replaced, so callers must not register this child.
const SPAWN_CANCELLED: &str = "Harness start was cancelled";

/// Its own process group, so one signal reaches the whole tree, plus the
/// marker a later launch reads to recognise what this run left behind. Every
/// harness spawn goes through here, probes included: a `--help` probe that
/// hangs is a `node` process too, and an unmarked one is unreapable.
fn isolate_child(cmd: &mut Command) {
    cmd.env(HARNESS_PARENT_ENV, std::process::id().to_string());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
}

fn terminate(pid: u32) {
    terminate_after(pid, KILL_ESCALATE);
}

fn terminate_after(pid: u32, escalate: Duration) {
    if pid == 0 || pid == 1 {
        return;
    }
    signal_tree(pid, TreeSignal::Term);
    thread::spawn(move || {
        thread::sleep(escalate);
        if tree_alive(pid) {
            signal_tree(pid, TreeSignal::Kill);
        }
    });
}

/// SIGTERM every tree, then SIGKILL whatever is still standing, before return.
pub(crate) fn terminate_all(pids: &[u32]) {
    let pids: Vec<u32> = pids.iter().copied().filter(|pid| *pid > 1).collect();
    if pids.is_empty() {
        return;
    }
    for pid in &pids {
        signal_tree(*pid, TreeSignal::Term);
    }
    wait_until_dead(&pids, Instant::now() + KILL_ALL_GRACE);
    let remaining: Vec<u32> = pids
        .iter()
        .copied()
        .filter(|pid| tree_alive(*pid))
        .collect();
    if remaining.is_empty() {
        return;
    }
    for pid in &remaining {
        signal_tree(*pid, TreeSignal::Kill);
    }
    wait_until_dead(&remaining, Instant::now() + KILL_ALL_KILL_WAIT);
}

/// The thread that owns each `Child` reaps it, so a killed leader stops
/// answering `kill(pid, 0)` within a poll or two. Reaping here instead would
/// race that thread for the exit status and free the pid while we still signal
/// it.
fn wait_until_dead(pids: &[u32], until: Instant) {
    while Instant::now() < until {
        if pids.iter().all(|pid| !tree_alive(*pid)) {
            return;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

enum TreeSignal {
    Term,
    Kill,
}

fn signal_tree(pid: u32, signal: TreeSignal) {
    #[cfg(unix)]
    {
        let sig = match signal {
            TreeSignal::Term => libc::SIGTERM,
            TreeSignal::Kill => libc::SIGKILL,
        };
        let ipid = pid as i32;
        unsafe {
            // Every child is isolated with process_group(0), so its pid is the
            // stable group id even after the leader exits. Signal the group
            // first; looking it up through a dead leader loses descendants
            // that ignored SIGTERM and prevents the SIGKILL escalation.
            libc::kill(-ipid, sig);
            libc::kill(ipid, sig);
        }
    }
    #[cfg(windows)]
    {
        let _ = signal;
        let mut cmd = Command::new("taskkill");
        cmd.args(["/F", "/T", "/PID", &pid.to_string()]);
        crate::modules::proc::hide_console(&mut cmd);
        let _ = cmd.status();
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = signal;
        let _ = pid;
    }
}

fn tree_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let ipid = pid as i32;
        unsafe { libc::kill(ipid, 0) == 0 || libc::kill(-ipid, 0) == 0 }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut exit_code);
            CloseHandle(handle);
            ok != 0 && exit_code == 259
        }
    }
    #[cfg(all(not(unix), not(windows)))]
    {
        let _ = pid;
        false
    }
}

#[cfg(any(unix, test))]
#[allow(dead_code)]
fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }
    #[cfg(not(unix))]
    {
        tree_alive(pid)
    }
}

#[cfg(any(unix, test))]
#[allow(dead_code)]
#[derive(Debug, Clone)]
struct ProcessSnapshot {
    pid: u32,
    ppid: u32,
    args: String,
    harness_parent: Option<u32>,
}

/// Kill harness trees left behind by a previous instance that exited
/// before SIGKILL ran (crash, force-quit, or the detached escalate thread).
/// Off-thread: the sweep shells out to `ps` and then waits on a SIGKILL, and
/// launch would otherwise hold the first window for both. Nothing this run
/// spawns can be caught by it — our own children carry our pid as the marker.
pub(crate) fn reap_orphaned_harness_processes() {
    #[cfg(unix)]
    {
        let our_pid = std::process::id();
        thread::spawn(move || reap_snapshots(&snapshot_processes(), our_pid));
    }
}

#[cfg(unix)]
fn reap_snapshots(rows: &[ProcessSnapshot], our_pid: u32) {
    let pids: Vec<u32> = rows
        .iter()
        .filter(|row| should_reap_process(row, our_pid, process_alive))
        .map(|row| row.pid)
        .collect();
    terminate_all(&pids);
}

#[cfg(any(unix, test))]
#[allow(dead_code)]
fn should_reap_process(
    proc: &ProcessSnapshot,
    our_pid: u32,
    parent_alive: impl Fn(u32) -> bool,
) -> bool {
    if proc.pid == our_pid || proc.pid <= 1 || proc.ppid == our_pid {
        return false;
    }
    if let Some(parent) = proc.harness_parent {
        return looks_like_harness_argv(&proc.args) && parent != our_pid && !parent_alive(parent);
    }
    proc.ppid == 1 && is_legacy_orphaned_cursor_acp(&proc.args)
}

/// Pre-marker leftovers: `cursor-agent acp` reparented to launchd.
#[cfg(any(unix, test))]
#[allow(dead_code)]
fn is_legacy_orphaned_cursor_acp(args: &str) -> bool {
    if !args.contains("cursor-agent") {
        return false;
    }
    args.split_whitespace().any(|part| part == "acp")
}

/// Argv of an agent CLI we spawned — not a shell, tmux, or `npm start`.
/// Used to decide whose environment is worth opening; the marker still
/// decides what actually dies.
#[cfg(any(unix, test))]
#[allow(dead_code)]
fn looks_like_harness_argv(args: &str) -> bool {
    if is_legacy_orphaned_cursor_acp(args) {
        return true;
    }
    args.split_whitespace().any(is_harness_argv_token)
}

#[cfg(any(unix, test))]
#[allow(dead_code)]
fn is_harness_argv_token(part: &str) -> bool {
    let name = Path::new(part)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(part);
    matches!(
        name,
        "cursor-agent"
            | "pi-coding-agent"
            | "claude"
            | "codex"
            | "opencode"
            | "grok"
            | "omp"
            | "fx"
            | "hermes"
            | "pi"
            | "worker-server"
            | "app-server"
    )
}

#[allow(dead_code)]
#[cfg(any(all(unix, not(target_os = "linux")), test))]
fn parse_ps_row(line: &str) -> Option<ProcessSnapshot> {
    let s = line.trim();
    let pid_end = s.find(char::is_whitespace)?;
    let pid: u32 = s[..pid_end].parse().ok()?;
    let rest = s[pid_end..].trim_start();
    let ppid_end = rest.find(char::is_whitespace)?;
    let ppid: u32 = rest[..ppid_end].parse().ok()?;
    let args = rest[ppid_end..].trim_start();
    if args.is_empty() {
        return None;
    }
    Some(ProcessSnapshot {
        pid,
        ppid,
        args: args.to_string(),
        harness_parent: harness_parent_from_bytes(args.as_bytes()),
    })
}

#[cfg(any(unix, test))]
fn harness_parent_from_bytes(buf: &[u8]) -> Option<u32> {
    let mut needle = Vec::with_capacity(HARNESS_PARENT_ENV.len() + 1);
    needle.extend_from_slice(HARNESS_PARENT_ENV.as_bytes());
    needle.push(b'=');
    let pos = buf
        .windows(needle.len())
        .position(|chunk| chunk == needle)?;
    let start = pos + needle.len();
    let digits = buf[start..]
        .iter()
        .take_while(|b| b.is_ascii_digit())
        .copied()
        .collect::<Vec<u8>>();
    std::str::from_utf8(&digits).ok()?.parse().ok()
}

#[cfg(unix)]
fn snapshot_processes() -> Vec<ProcessSnapshot> {
    #[cfg(target_os = "linux")]
    {
        snapshot_from_proc()
    }
    #[cfg(not(target_os = "linux"))]
    {
        snapshot_from_ps()
    }
}

/// `ps -E`/`-e` dumps every process environment; skip that. List argv only,
/// then open environ for agent CLIs. Linux orphans sit under `systemd --user`,
/// not pid 1, so the marker (not ppid) is what identifies them.
#[cfg(all(unix, not(target_os = "linux")))]
fn snapshot_from_ps() -> Vec<ProcessSnapshot> {
    let mut cmd = Command::new("ps");
    #[cfg(target_os = "macos")]
    {
        cmd.args(["-axww", "-o", "pid=", "-o", "ppid=", "-o", "command="]);
    }
    #[cfg(not(target_os = "macos"))]
    {
        cmd.args(["-axww", "-o", "pid=", "-o", "ppid=", "-o", "args="]);
    }
    let Ok(output) = cmd.output() else {
        return Vec::new();
    };
    let mut rows: Vec<ProcessSnapshot> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(parse_ps_row)
        .collect();
    attach_markers_from_env(&mut rows);
    rows
}

#[cfg(target_os = "linux")]
fn snapshot_from_proc() -> Vec<ProcessSnapshot> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut rows: Vec<ProcessSnapshot> = entries
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let dir = entry.path();
            let cmdline = std::fs::read(dir.join("cmdline")).ok()?;
            if cmdline.is_empty() {
                return None;
            }
            Some(ProcessSnapshot {
                pid,
                ppid: proc_ppid(&dir)?,
                args: String::from_utf8_lossy(&cmdline).replace('\0', " "),
                harness_parent: None,
            })
        })
        .collect();
    attach_markers_from_env(&mut rows);
    rows
}

#[cfg(unix)]
fn attach_markers_from_env(rows: &mut [ProcessSnapshot]) {
    let pids: Vec<u32> = rows
        .iter()
        .filter(|row| row.harness_parent.is_none() && looks_like_harness_argv(&row.args))
        .map(|row| row.pid)
        .collect();
    if pids.is_empty() {
        return;
    }
    let parents = read_harness_parents(&pids);
    for row in rows {
        if row.harness_parent.is_some() {
            continue;
        }
        if let Some(parent) = parents.get(&row.pid).copied() {
            row.harness_parent = Some(parent);
        }
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn read_harness_parents(pids: &[u32]) -> HashMap<u32, u32> {
    let mut found = HashMap::new();
    if pids.is_empty() {
        return found;
    }
    let list = pids
        .iter()
        .map(|pid| pid.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let mut cmd = Command::new("ps");
    #[cfg(target_os = "macos")]
    {
        cmd.args(["-Eww", "-p", &list, "-o", "pid=", "-o", "command="]);
    }
    #[cfg(not(target_os = "macos"))]
    {
        cmd.args(["-eww", "-p", &list, "-o", "pid=", "-o", "args="]);
    }
    let Ok(output) = cmd.output() else {
        return found;
    };
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        let Some((pid, command)) = parse_ps_pid_command(line) else {
            continue;
        };
        if let Some(parent) = harness_parent_from_bytes(command.as_bytes()) {
            found.insert(pid, parent);
        }
    }
    found
}

#[allow(dead_code)]
#[cfg(any(all(unix, not(target_os = "linux")), test))]
fn parse_ps_pid_command(line: &str) -> Option<(u32, String)> {
    let s = line.trim();
    let pid_end = s.find(char::is_whitespace)?;
    let pid: u32 = s[..pid_end].parse().ok()?;
    let command = s[pid_end..].trim_start();
    if command.is_empty() {
        return None;
    }
    Some((pid, command.to_string()))
}

#[cfg(target_os = "linux")]
fn read_harness_parents(pids: &[u32]) -> HashMap<u32, u32> {
    pids.iter()
        .filter_map(|pid| {
            let buf = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
            Some((*pid, harness_parent_from_bytes(&buf)?))
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn proc_ppid(dir: &Path) -> Option<u32> {
    parse_proc_ppid(&std::fs::read_to_string(dir.join("stat")).ok()?)
}

/// Field 4 of `stat`, counted from the last closing paren: `comm` is unquoted
/// and can hold spaces and parens of its own.
#[cfg(any(target_os = "linux", test))]
#[allow(dead_code)]
fn parse_proc_ppid(stat: &str) -> Option<u32> {
    stat.get(stat.rfind(')')? + 1..)?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

fn resolve_cursor_agent() -> Option<PathBuf> {
    let home = dirs_home().map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();

    // Stable shims first. `command -v` often returns a versioned path
    // (`…/versions/<build>/cursor-agent`); macOS TCC then treats each
    // upgrade as a new binary.
    if let Some(home) = &home {
        candidates.push(home.join(".local/bin/cursor-agent"));
        candidates.push(home.join(".local/bin/agent"));
        candidates.push(home.join(".cargo/bin/cursor-agent"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/cursor-agent"));
    candidates.push(PathBuf::from("/usr/local/bin/cursor-agent"));
    candidates.push(PathBuf::from("/usr/bin/cursor-agent"));
    candidates.push(PathBuf::from("/snap/bin/cursor-agent"));
    #[cfg(windows)]
    push_windows_npm_candidates(&mut candidates, "cursor-agent");
    if let Some(from_shell) = which_via_login_shell("cursor-agent") {
        candidates.push(from_shell);
    }

    first_binary_matching(candidates, is_cursor_agent)
}

fn resolve_codex() -> Option<PathBuf> {
    #[cfg_attr(windows, allow(unused_variables))]
    let home = dirs_home().map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            candidates.push(appdata.join("npm\\node_modules\\@openai\\codex\\bin\\codex.js"));
            candidates.push(appdata.join("npm\\codex.cmd"));
            candidates.push(appdata.join("npm\\codex.exe"));
        }
        if let Some(localappdata) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            candidates.push(localappdata.join("Programs\\codex\\codex.exe"));
            candidates.push(localappdata.join("codex\\codex.exe"));
        }
        if let Some(userprofile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            candidates.push(userprofile.join(".bun\\bin\\codex.exe"));
            candidates.push(userprofile.join(".bun\\bin\\codex.cmd"));
            candidates.push(userprofile.join(".bun\\bin\\codex.ps1"));
            candidates.push(userprofile.join(".cargo\\bin\\codex.exe"));
            candidates.push(userprofile.join(".cargo\\bin\\codex.cmd"));
            candidates.push(userprofile.join(".local\\bin\\codex.exe"));
            candidates.push(userprofile.join(".local\\bin\\codex.cmd"));
            candidates.push(userprofile.join("scoop\\shims\\codex.cmd"));
            candidates.push(userprofile.join("scoop\\shims\\codex.exe"));
        }
    }

    #[cfg(not(windows))]
    {
        if let Some(home) = &home {
            candidates.push(home.join(".local/bin/codex"));
            candidates.push(home.join(".bun/bin/codex"));
            candidates.push(home.join(".npm-global/bin/codex"));
            candidates.push(home.join(".cargo/bin/codex"));
            candidates.push(home.join("n/bin/codex"));
        }
        candidates.push(PathBuf::from("/opt/homebrew/bin/codex"));
        candidates.push(PathBuf::from("/usr/local/bin/codex"));
        candidates.push(PathBuf::from("/usr/bin/codex"));
        candidates.push(PathBuf::from("/snap/bin/codex"));
    }
    if let Some(from_gui) = resolve_gui_binary("codex") {
        candidates.push(from_gui);
    }

    resolve_codex_candidates(which_via_login_shell("codex"), candidates)
}

fn resolve_codex_candidates(
    preferred: Option<PathBuf>,
    fallbacks: Vec<PathBuf>,
) -> Option<PathBuf> {
    first_binary(preferred.into_iter().chain(fallbacks).collect())
}

fn resolve_opencode() -> Option<PathBuf> {
    let home = dirs_home().map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Some(home) = &home {
        candidates.push(home.join(".opencode/bin/opencode"));
        candidates.push(home.join(".local/bin/opencode"));
        candidates.push(home.join(".bun/bin/opencode"));
        candidates.push(home.join(".npm-global/bin/opencode"));
        candidates.push(home.join(".cargo/bin/opencode"));
        candidates.push(home.join("n/bin/opencode"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/opencode"));
    candidates.push(PathBuf::from("/usr/local/bin/opencode"));
    candidates.push(PathBuf::from("/usr/bin/opencode"));
    candidates.push(PathBuf::from("/snap/bin/opencode"));
    #[cfg(windows)]
    push_windows_npm_candidates(&mut candidates, "opencode");
    if let Some(from_shell) = which_via_login_shell("opencode") {
        candidates.push(from_shell);
    }

    first_binary(candidates)
}

fn resolve_claude() -> Option<PathBuf> {
    let home = dirs_home().map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            candidates.push(appdata.join("npm\\node_modules\\@anthropic-ai\\claude-code\\cli.mjs"));
            candidates.push(appdata.join("npm\\claude.cmd"));
            candidates.push(appdata.join("npm\\claude.exe"));
        }
        if let Some(localappdata) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            candidates.push(localappdata.join("Programs\\claude\\claude.exe"));
        }
        if let Some(userprofile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            candidates.push(userprofile.join(".cargo\\bin\\claude.exe"));
            candidates.push(userprofile.join("scoop\\shims\\claude.exe"));
            candidates.push(userprofile.join("scoop\\shims\\claude.cmd"));
        }
    }

    if let Some(home) = &home {
        candidates.push(home.join(".local/bin/claude"));
        candidates.push(home.join(".bun/bin/claude"));
        candidates.push(home.join(".claude/local/claude"));
        candidates.push(home.join(".local/share/claude/claude"));
        candidates.push(home.join(".npm-global/bin/claude"));
        candidates.push(home.join(".cargo/bin/claude"));
        candidates.push(home.join("n/bin/claude"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/claude"));
    candidates.push(PathBuf::from("/usr/local/bin/claude"));
    candidates.push(PathBuf::from("/usr/bin/claude"));
    candidates.push(PathBuf::from("/snap/bin/claude"));
    if let Some(from_shell) = which_via_login_shell("claude") {
        candidates.push(from_shell);
    }

    first_binary(candidates)
}

fn resolve_pi() -> Option<PathBuf> {
    let home = dirs_home().map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Some(home) = &home {
        for name in ["pi-coding-agent", "pi"] {
            candidates.push(home.join(".local/bin").join(name));
            candidates.push(home.join(".bun/bin").join(name));
            candidates.push(home.join(".npm-global/bin").join(name));
            candidates.push(home.join(".cargo/bin").join(name));
            candidates.push(home.join("n/bin").join(name));
        }
    }
    for name in ["pi-coding-agent", "pi"] {
        #[cfg(target_os = "macos")]
        candidates.push(PathBuf::from("/opt/homebrew/bin").join(name));
        candidates.push(PathBuf::from("/usr/local/bin").join(name));
        candidates.push(PathBuf::from("/usr/bin").join(name));
        candidates.push(PathBuf::from("/snap/bin").join(name));
        #[cfg(windows)]
        push_windows_npm_candidates(&mut candidates, name);
    }
    if let Some(from_shell) = which_via_login_shell("pi-coding-agent") {
        candidates.push(from_shell);
    }
    if let Some(from_shell) = which_via_login_shell("pi") {
        candidates.push(from_shell);
    }

    first_binary_matching(candidates, is_pi_coding_agent)
}

fn resolve_omp() -> Option<PathBuf> {
    let home = dirs_home().map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();

    // Installer default first, then bun/brew, then anything on the login PATH.
    if let Some(home) = &home {
        candidates.push(home.join(".local/bin/omp"));
        candidates.push(home.join(".bun/bin/omp"));
        candidates.push(home.join(".npm-global/bin/omp"));
        candidates.push(home.join(".cargo/bin/omp"));
        candidates.push(home.join("n/bin/omp"));
    }
    #[cfg(target_os = "macos")]
    candidates.push(PathBuf::from("/opt/homebrew/bin/omp"));
    candidates.push(PathBuf::from("/usr/local/bin/omp"));
    candidates.push(PathBuf::from("/usr/bin/omp"));
    candidates.push(PathBuf::from("/snap/bin/omp"));
    #[cfg(windows)]
    push_windows_npm_candidates(&mut candidates, "omp");
    if let Some(from_shell) = which_via_login_shell("omp") {
        candidates.push(from_shell);
    }

    first_binary_matching(candidates, is_omp_agent)
}

/// omp ships as a ~126MB compiled binary, so the cheap string scan that
/// identifies the npm-installed Pi CLI finds nothing in its Mach-O header.
/// Identify it by name plus a `--help` probe instead.
fn is_omp_agent(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if !binary_name_eq(path, "omp") {
        return false;
    }
    help_mentions_rpc_mode(path)
}

fn resolve_fx() -> Option<PathBuf> {
    let home = dirs_home().map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();

    // Installer default first so a Homebrew JSON-viewer `fx` does not win.
    if let Some(home) = &home {
        candidates.push(home.join(".local/bin/fx"));
        candidates.push(home.join(".fx/bin/fx"));
        candidates.push(home.join(".npm-global/bin/fx"));
        candidates.push(home.join(".cargo/bin/fx"));
        candidates.push(home.join("n/bin/fx"));
    }
    #[cfg(target_os = "macos")]
    candidates.push(PathBuf::from("/opt/homebrew/bin/fx"));
    candidates.push(PathBuf::from("/usr/local/bin/fx"));
    candidates.push(PathBuf::from("/usr/bin/fx"));
    candidates.push(PathBuf::from("/snap/bin/fx"));
    #[cfg(windows)]
    push_windows_npm_candidates(&mut candidates, "fx");
    if let Some(from_shell) = which_via_login_shell("fx") {
        candidates.push(from_shell);
    }

    first_binary_matching(candidates, is_fx_agent)
}

fn resolve_grok() -> Option<PathBuf> {
    let home = dirs_home().map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Some(home) = &home {
        candidates.push(home.join(".grok/bin/grok"));
        candidates.push(home.join(".local/bin/grok"));
        candidates.push(home.join(".npm-global/bin/grok"));
        candidates.push(home.join(".cargo/bin/grok"));
        candidates.push(home.join("n/bin/grok"));
    }
    #[cfg(target_os = "macos")]
    candidates.push(PathBuf::from("/opt/homebrew/bin/grok"));
    candidates.push(PathBuf::from("/usr/local/bin/grok"));
    candidates.push(PathBuf::from("/usr/bin/grok"));
    candidates.push(PathBuf::from("/snap/bin/grok"));
    #[cfg(windows)]
    push_windows_npm_candidates(&mut candidates, "grok");
    if let Some(from_shell) = which_via_login_shell("grok") {
        candidates.push(from_shell);
    }

    first_binary_matching(candidates, is_grok_agent)
}

fn resolve_hermes() -> Option<PathBuf> {
    let home = dirs_home().map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Some(home) = &home {
        // Official per-user installer, then its underlying virtualenv in case
        // the launcher symlink has not been added to PATH yet.
        candidates.push(home.join(".local/bin/hermes"));
        candidates.push(home.join(".hermes/hermes-agent/venv/bin/hermes"));
        candidates.push(home.join(".hermes/hermes-agent/.venv/bin/hermes"));
        candidates.push(home.join(".npm-global/bin/hermes"));
        candidates.push(home.join(".cargo/bin/hermes"));
        candidates.push(home.join("n/bin/hermes"));
    }
    #[cfg(windows)]
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        // Native Windows installer launchers, then the underlying virtualenv.
        candidates.push(local_app_data.join("hermes/bin/hermes.exe"));
        candidates.push(local_app_data.join("hermes/hermes-agent/venv/Scripts/hermes.exe"));
    }
    #[cfg(target_os = "macos")]
    candidates.push(PathBuf::from("/opt/homebrew/bin/hermes"));
    candidates.push(PathBuf::from("/usr/local/bin/hermes"));
    candidates.push(PathBuf::from("/usr/bin/hermes"));
    candidates.push(PathBuf::from("/snap/bin/hermes"));
    if let Some(from_shell) = which_via_login_shell("hermes") {
        candidates.push(from_shell);
    }

    first_binary(candidates)
}

fn resolve_agy() -> Option<PathBuf> {
    let home = dirs_home().map(PathBuf::from);
    let mut candidates: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        if let Some(localappdata) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            candidates.push(localappdata.join("agy\\bin\\agy.exe"));
            candidates.push(localappdata.join("Programs\\agy\\agy.exe"));
        }
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            candidates.push(appdata.join("npm\\agy.cmd"));
            candidates.push(appdata.join("npm\\agy.exe"));
        }
        if let Some(userprofile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            candidates.push(userprofile.join(".cargo\\bin\\agy.exe"));
            candidates.push(userprofile.join(".cargo\\bin\\agy.cmd"));
            candidates.push(userprofile.join(".local\\bin\\agy.exe"));
            candidates.push(userprofile.join("scoop\\shims\\agy.exe"));
        }
    }

    if let Some(home) = &home {
        candidates.push(home.join(".local/bin/agy"));
        candidates.push(home.join(".cargo/bin/agy"));
        candidates.push(home.join(".npm-global/bin/agy"));
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin/agy"));
    candidates.push(PathBuf::from("/usr/local/bin/agy"));
    candidates.push(PathBuf::from("/usr/bin/agy"));
    if let Some(from_shell) = which_via_login_shell("agy") {
        candidates.push(from_shell);
    }
    if let Some(from_shell) = which_via_login_shell("gemini") {
        candidates.push(from_shell);
    }

    first_binary(candidates)
}

fn is_pi_coding_agent(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if binary_name_eq(path, "pi-coding-agent") {
        return true;
    }
    if !binary_name_eq(path, "pi") {
        return false;
    }
    file_mentions_pi_coding_agent(path)
        || super::pi_package::is_pi_npm_package(path)
        || help_mentions_rpc_mode(path)
}

fn file_mentions_pi_coding_agent(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = vec![0u8; 64 * 1024];
    let Ok(n) = file.read(&mut buf) else {
        return false;
    };
    let text = String::from_utf8_lossy(&buf[..n]);
    text.contains("pi-coding-agent")
        || text.contains("@earendil-works/pi")
        || text.contains("@mariozechner/pi-coding-agent")
        || text.contains("PI_CODING_AGENT")
}

fn help_mentions_rpc_mode(path: &Path) -> bool {
    let mut cmd = build_exec_command(&path.to_string_lossy(), &[String::from("--help")]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // npm-installed harnesses are `#!/usr/bin/env node` scripts, so this probe
    // fails outright without a PATH that has node on it.
    apply_gui_env(&mut cmd);
    isolate_child(&mut cmd);
    let Ok(child) = cmd.spawn() else {
        return false;
    };
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(Ok(output)) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
            .to_ascii_lowercase();
            text.contains("--mode") && text.contains("rpc")
        }
        _ => {
            terminate(pid);
            false
        }
    }
}

fn is_fx_agent(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if !binary_name_eq(path, "fx") {
        return false;
    }
    file_mentions_fx_agent(path) || fx_help_mentions_acp(path)
}

fn is_grok_agent(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if !binary_name_eq(path, "grok") {
        return false;
    }
    // Official installer: ~/.grok/bin/grok
    if path_has_component(path, ".grok") {
        return true;
    }
    file_mentions_grok_agent(path) || grok_help_mentions_agent(path)
}

/// The fx markers sit megabytes into the compiled binary, so a small head-read
/// never matched and every resolve fell through to spawning `fx --help`. Scan
/// the whole file in chunks instead, overlapping enough to catch a marker that
/// straddles a boundary.
fn file_mentions_fx_agent(path: &Path) -> bool {
    const MARKERS: [&str; 4] = ["vercel-labs/fx", "FX_MODEL", "createFxAgent", "fx acp"];
    const CHUNK: usize = 1024 * 1024;
    const OVERLAP: usize = 64;

    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut reader = BufReader::new(file);
    let mut buf = vec![0u8; CHUNK + OVERLAP];
    let mut carry = 0usize;
    loop {
        let Ok(n) = reader.read(&mut buf[carry..]) else {
            return false;
        };
        if n == 0 {
            return false;
        }
        let filled = carry + n;
        let text = String::from_utf8_lossy(&buf[..filled]);
        if MARKERS.iter().any(|marker| text.contains(marker)) {
            return true;
        }
        carry = filled.min(OVERLAP);
        buf.copy_within(filled - carry..filled, 0);
    }
}

fn fx_help_mentions_acp(path: &Path) -> bool {
    let mut cmd = build_exec_command(&path.to_string_lossy(), &[String::from("--help")]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // npm-installed harnesses are `#!/usr/bin/env node` scripts, so this probe
    // fails outright without a PATH that has node on it.
    apply_gui_env(&mut cmd);
    isolate_child(&mut cmd);
    let Ok(child) = cmd.spawn() else {
        return false;
    };
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(Ok(output)) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
            .to_ascii_lowercase();
            text.contains("acp") && (text.contains("ask") || text.contains("gateway"))
        }
        _ => {
            terminate(pid);
            false
        }
    }
}

fn file_mentions_grok_agent(path: &Path) -> bool {
    const MARKERS: [&str; 4] = ["xai-grok", "Grok Build", "docs.x.ai/build", "grok agent"];
    const CHUNK: usize = 1024 * 1024;
    const OVERLAP: usize = 64;

    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut reader = BufReader::new(file);
    let mut buf = vec![0u8; CHUNK + OVERLAP];
    let mut carry = 0usize;
    loop {
        let Ok(n) = reader.read(&mut buf[carry..]) else {
            return false;
        };
        if n == 0 {
            return false;
        }
        let filled = carry + n;
        let text = String::from_utf8_lossy(&buf[..filled]);
        if MARKERS.iter().any(|marker| text.contains(marker)) {
            return true;
        }
        carry = filled.min(OVERLAP);
        buf.copy_within(filled - carry..filled, 0);
    }
}

fn grok_help_mentions_agent(path: &Path) -> bool {
    let mut cmd = build_exec_command(&path.to_string_lossy(), &[String::from("--help")]);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    apply_gui_env(&mut cmd);
    isolate_child(&mut cmd);
    let Ok(child) = cmd.spawn() else {
        return false;
    };
    let pid = child.id();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });
    match rx.recv_timeout(Duration::from_secs(2)) {
        Ok(Ok(output)) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
            .to_ascii_lowercase();
            text.contains("grok build") || (text.contains("agent") && text.contains("stdio"))
        }
        _ => {
            terminate(pid);
            false
        }
    }
}

fn is_cursor_agent(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    if path_has_component(path, ".grok") {
        return false;
    }
    if binary_name_eq(path, "cursor-agent") {
        return true;
    }
    if binary_name_eq(path, "agent") {
        // One symlink hop. canonicalize() can walk into another .app
        // and trip macOS "data from other apps" TCC.
        if let Ok(target) = std::fs::read_link(path) {
            let resolved = if target.is_absolute() {
                target
            } else {
                path.parent().unwrap_or(path).join(target)
            };
            return path_has_component(&resolved, "cursor-agent")
                || resolved
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains("cursor-agent");
        }
    }
    false
}

/// Look `name` up in the interactive login shell's PATH.
///
/// Reads the cached PATH rather than spawning a shell per lookup: six
/// resolvers each asking `command -v` meant six shell startups per probe.
fn which_via_login_shell(name: &str) -> Option<PathBuf> {
    which_in_path(&login_shell_path()?, name)
}

fn which_in_path(path: &str, name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let has_known_ext = [".exe", ".cmd", ".bat"]
            .iter()
            .any(|ext| name.to_ascii_lowercase().ends_with(ext));

        for dir in std::env::split_paths(path) {
            if has_known_ext {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            } else {
                for ext in [".exe", ".cmd", ".bat"] {
                    let candidate = dir.join(format!("{name}{ext}"));
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        path.split(':')
            .filter(|dir| !dir.is_empty())
            .map(|dir| Path::new(dir).join(name))
            .find(|candidate| is_executable_file(candidate))
    }
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ["exe", "cmd", "bat", "com"]
                        .iter()
                        .any(|allowed| ext.eq_ignore_ascii_case(allowed))
                })
    }
}

/// A resolver's candidate is often extensionless (`.cargo/bin/grok`), because
/// the same list is shared with Unix where that is the real file. On Windows
/// the actual install is `grok.cmd`/`grok.exe`; try the common launcher
/// extensions before giving up on a bare candidate.
fn existing_binary(path: PathBuf) -> Option<PathBuf> {
    #[cfg(windows)]
    if path.extension().is_none() {
        for ext in ["exe", "cmd", "bat", "com"] {
            let candidate = path.with_extension(ext);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    is_executable_file(&path).then_some(path)
}

fn first_binary(candidates: Vec<PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find_map(existing_binary)
}

fn first_binary_matching(
    candidates: Vec<PathBuf>,
    pred: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    candidates.into_iter().find_map(|path| {
        let path = existing_binary(path)?;
        pred(&path).then_some(path)
    })
}

/// Compares a resolved binary's stem against `expected`, so a Windows launcher
/// extension (`grok.cmd`, `grok.exe`) never fails an identity check that a
/// Unix build would pass on the bare name.
fn binary_name_eq(path: &Path, expected: &str) -> bool {
    path.file_stem()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            if cfg!(windows) {
                name.eq_ignore_ascii_case(expected)
            } else {
                name == expected
            }
        })
}

/// Component-wise path containment, unlike a raw substring check this is not
/// tripped up by Windows' `\` separator or partial-name collisions.
fn path_has_component(path: &Path, needle: &str) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|name| name == needle)
    })
}

/// npm's Windows global prefix (`%APPDATA%\npm`) and Scoop's shim directory
/// are not the same location as any Unix candidate a resolver already lists,
/// so a resolver relying only on those plus the inherited PATH misses a CLI
/// installed there before this process last refreshed its environment.
/// `existing_binary` appends the launcher extension, so the bare name is
/// enough here.
#[cfg(windows)]
fn push_windows_npm_candidates(candidates: &mut Vec<PathBuf>, name: &str) {
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        candidates.push(appdata.join("npm").join(name));
    }
    if let Some(userprofile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        candidates.push(userprofile.join(".bun").join("bin").join(name));
        candidates.push(userprofile.join("scoop").join("shims").join(name));
    }
}

/// Resolve `name` the way a terminal would, then fall back to common install
/// dirs. Finder-launched apps inherit launchd's PATH (`/usr/bin:/bin/…`), so
/// Homebrew / mise / `~/.local/bin` tools look missing unless we search here.
pub(crate) fn resolve_gui_binary(name: &str) -> Option<PathBuf> {
    which_in_path(&gui_search_path(), name)
}

fn gui_search_path() -> String {
    gui_search_path_from(login_shell_path(), dirs_home(), std::env::var("PATH").ok())
}

fn gui_search_path_from(
    login_path: Option<String>,
    home: Option<String>,
    existing: Option<String>,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    // Login-shell PATH first so Homebrew, mise, nvm, and custom dirs match
    // the user's terminal. The fixed list is a fallback when that read fails.
    if let Some(path) = login_path {
        parts.push(path);
    }
    if let Some(home) = home {
        parts.push(format!("{home}/.local/bin"));
        parts.push(format!("{home}/.bun/bin"));
        parts.push(format!("{home}/.cargo/bin"));
        parts.push(format!("{home}/.claude/local"));
        parts.push(format!("{home}/.local/share/claude"));
        parts.push(format!("{home}/.opencode/bin"));
        parts.push(format!("{home}/.grok/bin"));
        parts.push(format!("{home}/.npm-global/bin"));
    }
    parts.push("/opt/homebrew/bin".into());
    parts.push("/usr/local/bin".into());
    parts.push("/usr/bin".into());
    parts.push("/bin".into());
    parts.push("/snap/bin".into());
    if let Some(existing) = existing {
        parts.push(existing);
    }
    #[cfg(windows)]
    let sep = ";";
    #[cfg(not(windows))]
    let sep = ":";
    parts.join(sep)
}

fn apply_gui_path(cmd: &mut Command) {
    cmd.env("PATH", gui_search_path());
}

pub(crate) fn apply_gui_env(cmd: &mut Command) {
    apply_gui_path(cmd);
    if let Some(id) = passwd_identity() {
        if std::env::var_os("HOME").is_none() {
            cmd.env("HOME", &id.home);
        }
        if std::env::var_os("USER").is_none() {
            cmd.env("USER", &id.user);
            cmd.env("LOGNAME", &id.user);
        }
        if std::env::var_os("SHELL").is_none() && !id.shell.is_empty() {
            cmd.env("SHELL", &id.shell);
        }
    } else if let Some(home) = dirs_home() {
        cmd.env("HOME", home);
    }
    if std::env::var_os("LANG").is_none() && std::env::var_os("LC_ALL").is_none() {
        cmd.env("LANG", "en_US.UTF-8");
    }
}

/// Explicit list of Claude Code runtime session markers removed from spawned child sessions.
/// These variables identify an active/child Claude Code session instance and could inhibit
/// independent child conversation persistence if inherited from an outer session.
///
/// Verified markers:
/// - `CLAUDECODE`: internal marker set by Claude Code CLI to identify execution environment.
/// - `CLAUDE_CODE_ENTRYPOINT`: indicates parent entrypoint invocation mechanism.
///
/// Defensive markers (scrubbed to prevent inheritance from interactive/wrapped parent sessions):
/// - `CLAUDE_CODE_CHILD_SESSION`
/// - `CLAUDE_CODE_SESSION_ID`
/// - `CLAUDE_CODE_SESSION_ATTENDED`
/// - `CLAUDE_CODE_MESSAGING_SOCKET`
/// - `CLAUDE_CODE_MESSAGING_TOKEN`
/// - `CLAUDE_PID`
///
/// Note: Legitimate user configuration variables (e.g. `CLAUDE_CODE_GIT_BASH_PATH` on Windows,
/// `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`, `CLAUDE_CODE_MAX_OUTPUT_TOKENS`)
/// MUST be preserved and are intentionally NOT removed.
const CLAUDE_SESSION_MARKERS: &[&str] = &[
    "CLAUDECODE",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_PID",
];

fn clean_claude_heritage_env(cmd: &mut Command) {
    for var in CLAUDE_SESSION_MARKERS {
        cmd.env_remove(var);
    }
}

fn prepare_child(cmd: &mut Command, command: &str) {
    apply_gui_env(cmd);
    clean_claude_heritage_env(cmd);
    if command_basename(command) == "fx" {
        apply_fx_env(cmd);
    }
    if command_basename(command) == "grok" {
        apply_grok_env(cmd);
    }
    isolate_child(cmd);
}

const HARNESS_CLI_HELP: &str = "Voktty control CLI: $VOKTTY_CLI (or `voktty` on PATH). \
    Read $VOKTTY_SESSION_ID for this session's id. Useful: \
    `voktty harness status <id>`, `voktty harness result <id>`, \
    `voktty harness send <id> <text>`, \
    `voktty harness wait <id> --state done --timeout <seconds>`.";

/// Gives an agent spawned as a harness session the same control-plane access
/// a terminal pane gets via `ShellControlEnv`, keyed by session id instead of
/// pane id so `voktty harness *` can target this session from inside it.
fn apply_harness_control_env(cmd: &mut Command, env: &control::HarnessControlEnv) {
    cmd.env("VOKTTY_CONTROL_ADDR", &env.address);
    cmd.env("VOKTTY_CONTROL_TOKEN", &env.token);
    cmd.env("VOKTTY_SESSION_ID", &env.session_id);
    cmd.env("VOKTTY_CLI_HELP", HARNESS_CLI_HELP);
    if let Some(agent_token) = &env.agent_token {
        cmd.env("VOKTTY_AGENT_TOKEN", agent_token);
    }
    if let Some(path) = &env.cli_path {
        cmd.env("VOKTTY_CLI", path);
    }
    if let Some(bin_dir) = &env.cli_bin_dir {
        // `prepare_child` (via `apply_gui_env`) already staged this command's
        // PATH; read that staged value back rather than the host process's
        // own PATH, or this would undo the GUI-launch PATH fix on macOS.
        let existing = cmd
            .get_envs()
            .find(|(key, _)| *key == std::ffi::OsStr::new("PATH"))
            .and_then(|(_, value)| value.map(|v| v.to_os_string()))
            .or_else(|| std::env::var_os("PATH"));
        let paths = std::iter::once(bin_dir.clone()).chain(
            existing
                .as_deref()
                .into_iter()
                .flat_map(std::env::split_paths),
        );
        if let Ok(path) = std::env::join_paths(paths) {
            cmd.env("PATH", path);
        }
    }
}

/// Points the child's HTTP(S) traffic at the session's network sandbox
/// proxy. Sets both cases since tooling is split on which it reads (most
/// Node/Windows tooling expects uppercase, many POSIX tools expect
/// lowercase).
fn apply_network_proxy_env(cmd: &mut Command, proxy: &net_proxy::ProxyHandle) {
    let proxy_url = format!("http://{}", proxy.addr());
    for key in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        cmd.env(key, &proxy_url);
    }
}

/// fx keeps its Gateway credential in the macOS Keychain and reads it by
/// shelling out to `osascript`. From a bundled app that read can block on a
/// SecurityAgent prompt nobody ever sees, and fx then rejects `initialize`
/// outright. Forwarding an API key from the login shell skips the Keychain
/// entirely for users who have one set.
fn apply_fx_env(cmd: &mut Command) {
    for key in [
        "AI_GATEWAY_API_KEY",
        "FX_AI_GATEWAY_API_KEY",
        "VERCEL_OIDC_TOKEN",
    ] {
        if std::env::var_os(key).is_some() {
            continue;
        }
        if let Some(value) = login_shell_env(key) {
            cmd.env(key, value);
        }
    }
}

fn apply_grok_env(cmd: &mut Command) {
    for key in ["XAI_API_KEY", "GROK_CODE_XAI_API_KEY"] {
        if std::env::var_os(key).is_some() {
            continue;
        }
        if let Some(value) = login_shell_env(key) {
            cmd.env(key, value);
        }
    }
}

static LOGIN_SHELL_ENV: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Keys worth keeping out of `printenv`. PATH is the important one: a
/// Finder-launched app inherits only launchd's bare PATH.
const LOGIN_SHELL_KEYS: [&str; 6] = [
    "PATH",
    "AI_GATEWAY_API_KEY",
    "FX_AI_GATEWAY_API_KEY",
    "VERCEL_OIDC_TOKEN",
    "XAI_API_KEY",
    "GROK_CODE_XAI_API_KEY",
];

fn login_shell_path() -> Option<String> {
    #[cfg(windows)]
    {
        std::env::var("PATH").ok()
    }
    #[cfg(not(windows))]
    login_shell_env("PATH")
}

fn login_shell_env(name: &str) -> Option<String> {
    let mut cache = LOGIN_SHELL_ENV.lock().ok()?;
    if cache.is_none() {
        *cache = Some(load_login_shell_env());
    }
    cache
        .as_ref()
        .and_then(|map| map.get(name).cloned())
        .filter(|value| !value.is_empty())
}

/// Read the environment the user actually gets in a terminal.
///
/// `-lic`, not `-lc`: zsh reads `.zshrc` only for *interactive* shells, and
/// version managers (nvm, fnm, mise, volta) all initialize from there. A
/// login-but-not-interactive shell sees `.zshenv`/`.zprofile` only, so every
/// nvm-managed CLI looks uninstalled.
fn load_login_shell_env() -> HashMap<String, String> {
    #[cfg(windows)]
    {
        std::env::vars()
            .filter(|(k, v)| LOGIN_SHELL_KEYS.contains(&k.as_str()) && !v.is_empty())
            .collect()
    }
    #[cfg(not(windows))]
    {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| {
            if cfg!(target_os = "macos") {
                "/bin/zsh".into()
            } else {
                "/bin/bash".into()
            }
        });
        let mut cmd = Command::new(&shell);
        cmd.args(["-lic", "printenv"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        isolate_child(&mut cmd);
        let Ok(child) = cmd.spawn() else {
            return HashMap::new();
        };
        let pid = child.id();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        let output = match rx.recv_timeout(LOGIN_SHELL_TIMEOUT) {
            Ok(Ok(output)) => output,
            _ => {
                terminate(pid);
                return HashMap::new();
            }
        };
        let mut map = HashMap::new();
        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if LOGIN_SHELL_KEYS.contains(&key) && !value.is_empty() {
                map.insert(key.to_string(), value.to_string());
            }
        }
        map
    }
}

fn command_basename(command: &str) -> &str {
    Path::new(command)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(command)
}

#[cfg(unix)]
#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;

    fn spawn_group(script: &str) -> std::process::Child {
        Command::new("sh")
            .args(["-c", script])
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn test process")
    }

    fn wait_dead(pid: u32, child: &mut std::process::Child) -> bool {
        for _ in 0..40 {
            let _ = child.try_wait();
            let leader_gone = unsafe { libc::kill(pid as i32, 0) != 0 };
            let group_gone = unsafe { libc::kill(-(pid as i32), 0) != 0 };
            if leader_gone && group_gone {
                return true;
            }
            thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// A real child so `install_spawn` can be exercised directly, rather than
    /// through a helper that re-states its condition.
    fn live_child() -> (Arc<LiveChild>, std::process::Child) {
        let mut child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn test process");
        let pid = child.id();
        let stdin = child.stdin.take().expect("test child stdin");
        (
            Arc::new(LiveChild {
                stdin: Mutex::new(Some(stdin)),
                pid,
                account: None,
                _askpass: None,
                remote: None,
                local_wait: None,
            }),
            child,
        )
    }

    fn reap(mut child: std::process::Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn install_spawn_keeps_a_child_nothing_cancelled() {
        let host = HarnessHost::new();
        let (epoch, kill_all, _) = host.begin_spawn("s1");
        let (live, child) = live_child();
        let pid = live.pid;
        assert!(host
            .install_spawn("s1".into(), epoch, kill_all, live)
            .is_none());
        assert_eq!(host.get("s1").map(|live| live.pid), Some(pid));
        reap(child);
    }

    #[test]
    fn install_spawn_rejects_a_child_killed_mid_spawn() {
        let host = HarnessHost::new();
        let (epoch, kill_all, _) = host.begin_spawn("s1");
        host.kill_session("s1");
        let (live, child) = live_child();
        assert!(host
            .install_spawn("s1".into(), epoch, kill_all, live)
            .is_some());
        assert!(host.get("s1").is_none());
        reap(child);
    }

    #[test]
    fn install_spawn_rejects_a_child_after_kill_all() {
        let host = HarnessHost::new();
        let (epoch, kill_all, _) = host.begin_spawn("s1");
        host.kill_all();
        let (live, child) = live_child();
        assert!(host
            .install_spawn("s1".into(), epoch, kill_all, live)
            .is_some());
        assert!(host.get("s1").is_none());
        reap(child);
    }

    #[test]
    fn kill_during_spawn_invalidates_the_stamp() {
        let host = HarnessHost::new();
        let (epoch, kill_all, prev) = host.begin_spawn("s1");
        assert!(prev.is_none());
        assert!(host.spawn_stamp_current("s1", epoch, kill_all));
        host.kill_session("s1");
        assert!(!host.spawn_stamp_current("s1", epoch, kill_all));
    }

    #[test]
    fn overlapping_spawn_invalidates_the_earlier_one() {
        let host = HarnessHost::new();
        let first = host.begin_spawn("s1");
        let second = host.begin_spawn("s1");
        assert!(!host.spawn_stamp_current("s1", first.0, first.1));
        assert!(host.spawn_stamp_current("s1", second.0, second.1));
    }

    #[test]
    fn kill_all_rejects_an_in_flight_spawn() {
        let host = HarnessHost::new();
        let (epoch, kill_all, _) = host.begin_spawn("s1");
        host.kill_all();
        assert!(!host.spawn_stamp_current("s1", epoch, kill_all));
    }

    #[test]
    fn terminate_reaps_the_process_group() {
        let mut child = spawn_group("sleep 30 & sleep 30");
        let pid = child.id();
        assert!(tree_alive(pid));
        terminate_after(pid, Duration::from_millis(100));
        if !wait_dead(pid, &mut child) {
            let _ = child.kill();
            panic!("process group survived terminate");
        }
    }

    #[test]
    fn terminate_escalates_to_sigkill() {
        let mut child = spawn_group("trap '' TERM; while true; do sleep 1; done");
        let pid = child.id();
        assert!(tree_alive(pid));
        terminate_after(pid, Duration::from_millis(150));
        if !wait_dead(pid, &mut child) {
            let _ = child.kill();
            panic!("SIGTERM-ignoring process survived SIGKILL escalate");
        }
    }

    #[test]
    fn terminate_escalates_after_group_leader_exits() {
        let mut child = spawn_group(
            "trap 'exit 0' TERM; sh -c 'trap \"\" TERM; while true; do sleep 1; done' & wait",
        );
        let pid = child.id();
        assert!(tree_alive(pid));
        terminate_after(pid, Duration::from_millis(150));
        if !wait_dead(pid, &mut child) {
            let _ = child.kill();
            panic!("process group survived after its leader exited");
        }
    }

    #[test]
    fn which_in_path_takes_the_first_executable_hit() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("monocode-which-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (empty, unreadable, real) = (dir.join("a"), dir.join("b"), dir.join("c"));
        for sub in [&empty, &unreadable, &real] {
            std::fs::create_dir_all(sub).unwrap();
        }

        // A same-named file that is not executable must not win.
        let decoy = unreadable.join("claude");
        std::fs::write(&decoy, b"not a program\n").unwrap();
        std::fs::set_permissions(&decoy, std::fs::Permissions::from_mode(0o644)).unwrap();

        let target = real.join("claude");
        std::fs::write(&target, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path = format!(
            "{}::{}:{}",
            empty.display(),
            unreadable.display(),
            real.display()
        );
        assert_eq!(which_in_path(&path, "claude"), Some(target));
        assert_eq!(which_in_path(&path, "codex"), None);
        assert_eq!(which_in_path("", "claude"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gui_search_path_puts_login_path_ahead_of_fallbacks() {
        let path = gui_search_path_from(
            Some("/custom/gh-dir:/usr/bin".into()),
            Some("/tmp/home".into()),
            Some("/bin".into()),
        );
        let parts: Vec<&str> = path.split(':').collect();
        assert_eq!(parts[0], "/custom/gh-dir");
        assert!(parts.contains(&"/tmp/home/.local/bin"));
        assert!(parts.contains(&"/tmp/home/.grok/bin"));
        assert!(parts.contains(&"/opt/homebrew/bin"));
        assert!(parts.contains(&"/usr/local/bin"));
        assert_eq!(*parts.last().unwrap(), "/bin");
    }

    #[test]
    fn resolve_gui_binary_finds_a_binary_on_the_gui_path() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("monocode-gui-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("gh");
        std::fs::write(&target, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path = gui_search_path_from(Some(dir.to_string_lossy().into_owned()), None, None);
        assert_eq!(which_in_path(&path, "gh"), Some(target));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cursor_agent_accepts_symlink_named_agent() {
        let dir = std::env::temp_dir().join(format!("monocode-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("cursor-agent-pack")).unwrap();
        let target = dir.join("cursor-agent-pack/cursor-agent");
        std::fs::write(&target, b"#!/bin/sh\n").unwrap();
        let agent = dir.join("agent");
        std::os::unix::fs::symlink(&target, &agent).unwrap();
        assert!(is_cursor_agent(&agent));
        assert!(!is_cursor_agent(&dir.join("missing")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pi_accepts_coding_agent_and_rejects_other_pi() {
        let dir = std::env::temp_dir().join(format!("monocode-pi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let named = dir.join("pi-coding-agent");
        std::fs::write(&named, b"#!/bin/sh\n").unwrap();
        assert!(is_pi_coding_agent(&named));

        let shim = dir.join("pi");
        std::fs::write(
            &shim,
            b"#!/usr/bin/env node\nrequire('@earendil-works/pi-coding-agent/cli.js');\n",
        )
        .unwrap();
        assert!(is_pi_coding_agent(&shim));

        let other = dir.join("pi");
        std::fs::write(&other, b"#!/bin/sh\necho 3.14159\n").unwrap();
        // Overwrite the shim: a calculator named `pi` must not match.
        assert!(!file_mentions_pi_coding_agent(&other));
        assert!(!is_pi_coding_agent(&other));

        assert!(!is_pi_coding_agent(&dir.join("missing")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pi_accepts_npm_launcher_through_its_package_manifest() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let dir = tempfile::tempdir().unwrap();
        let package = dir
            .path()
            .join("lib/node_modules/@earendil-works/pi-coding-agent");
        let bundle = package.join("dist/bundle");
        std::fs::create_dir_all(&bundle).unwrap();
        let target = bundle.join("cli.js");
        std::fs::write(
            &target,
            b"#!/usr/bin/env node\nimport { createRequire } from 'node:module';\ncreateRequire(import.meta.url)('./cli-runtime.js');\n",
        )
        .unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            package.join("package.json"),
            br#"{"name":"@earendil-works/pi-coding-agent"}"#,
        )
        .unwrap();

        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let candidate = bin.join("pi");
        symlink(&target, &candidate).unwrap();

        assert!(is_pi_coding_agent(&candidate));
    }

    #[test]
    fn pi_rejects_an_unrelated_npm_package_named_pi() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("lib/node_modules/pi-coding-agent-tools");
        let bundle = package.join("dist");
        std::fs::create_dir_all(&bundle).unwrap();
        let target = bundle.join("cli.js");
        std::fs::write(&target, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(
            package.join("package.json"),
            br#"{"name":"pi-coding-agent-tools"}"#,
        )
        .unwrap();

        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let candidate = bin.join("pi");
        symlink(&target, &candidate).unwrap();

        assert!(!is_pi_coding_agent(&candidate));
    }

    #[test]
    fn omp_accepts_rpc_capable_binary_and_rejects_other_names() {
        let dir = std::env::temp_dir().join(format!("monocode-omp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // omp is a compiled binary, so identification leans on the --help probe.
        // A shell stub that answers `--help` the same way stands in for it here.
        let agent = dir.join("omp");
        std::fs::write(
            &agent,
            b"#!/bin/sh\necho '--mode=<value> Output mode: text, json, rpc, or rpc-ui'\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[cfg(unix)]
        assert!(is_omp_agent(&agent));

        // oh-my-posh and friends must not win the name.
        let other = dir.join("oh-my-posh");
        std::fs::write(&other, b"#!/bin/sh\necho prompt theme engine\n").unwrap();
        assert!(!is_omp_agent(&other));

        assert!(!is_omp_agent(&dir.join("missing")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fx_accepts_vercel_agent_and_rejects_json_viewer() {
        let dir = std::env::temp_dir().join(format!("monocode-fx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let agent = dir.join("fx");
        std::fs::write(&agent, b"#!/bin/sh\necho vercel-labs/fx\n# FX_MODEL\n").unwrap();
        assert!(is_fx_agent(&agent));

        let viewer = dir.join("fx-viewer");
        std::fs::write(&viewer, b"#!/bin/sh\necho Terminal JSON viewer\n").unwrap();
        assert!(!is_fx_agent(&viewer));

        let other = dir.join("fx");
        std::fs::write(&other, b"#!/bin/sh\necho json viewer\n").unwrap();
        assert!(!file_mentions_fx_agent(&other));
        assert!(!is_fx_agent(&other));

        assert!(!is_fx_agent(&dir.join("missing")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The real fx binary carries its markers megabytes in. A head-only read
    /// missed them and silently fell back to spawning `fx --help`.
    #[test]
    fn fx_marker_is_found_past_the_first_chunk() {
        let dir = std::env::temp_dir().join(format!("monocode-fx-deep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let agent = dir.join("fx");
        let mut blob = vec![b'\0'; 6 * 1024 * 1024];
        blob.extend_from_slice(b"https://github.com/vercel-labs/fx");
        std::fs::write(&agent, &blob).unwrap();
        assert!(file_mentions_fx_agent(&agent));

        // A marker straddling a chunk boundary must still be caught.
        let split = dir.join("fx-split");
        let mut edge = vec![b'\0'; 1024 * 1024 - 4];
        edge.extend_from_slice(b"vercel-labs/fx");
        std::fs::write(&split, &edge).unwrap();
        assert!(file_mentions_fx_agent(&split));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn grok_accepts_official_install_path_and_markers() {
        let dir = std::env::temp_dir().join(format!("monocode-grok-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = dir.join(".grok/bin");
        std::fs::create_dir_all(&home).unwrap();

        let agent = home.join("grok");
        std::fs::write(&agent, b"#!/bin/sh\necho other grok\n").unwrap();
        assert!(is_grok_agent(&agent));

        let marked = dir.join("grok");
        std::fs::write(&marked, b"#!/bin/sh\n# Grok Build\n# xai-grok\n").unwrap();
        assert!(is_grok_agent(&marked));

        let other = dir.join("grok-cli");
        std::fs::write(&other, b"#!/bin/sh\necho not grok\n").unwrap();
        assert!(!is_grok_agent(&other));

        assert!(!is_grok_agent(&dir.join("missing")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_basename_strips_path() {
        assert_eq!(command_basename("/Users/me/.local/bin/fx"), "fx");
        assert_eq!(command_basename("fx"), "fx");
        assert_eq!(command_basename("/Users/me/.grok/bin/grok"), "grok");
    }

    #[test]
    fn passwd_identity_resolves_the_current_user() {
        let id = passwd_identity().expect("passwd");
        assert!(!id.user.is_empty());
        assert!(PathBuf::from(&id.home).is_dir());
    }
}

#[cfg(test)]
mod exec_allowlist_tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn authenticated_transport_stays_on_loopback_without_url_credentials() {
        for valid in [
            "http://127.0.0.1:4096/api/event",
            "http://localhost/session",
        ] {
            assert!(assert_loopback(valid).is_ok());
        }
        for invalid in [
            "http://127.0.0.1:4096@remote.example/api/event",
            "http://localhost:4096@remote.example/api/event",
            "http://user:password@localhost:4096/api/event",
            "https://127.0.0.1:4096/api/event",
            "http://remote.example:4096/api/event",
            "http://localhost.remote.example:4096/api/event",
        ] {
            assert!(assert_loopback(invalid).is_err());
        }
    }

    #[tokio::test]
    async fn authenticated_http_does_not_follow_redirects() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = [0_u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            stream
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: http://remote.example/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
        });
        let response = harness_http(
            format!("http://{address}/api/model"),
            "GET".into(),
            Some(HashMap::from([(
                "Authorization".into(),
                "Basic test".into(),
            )])),
            None,
            Some(2000),
        )
        .await;
        server.join().unwrap();
        assert!(matches!(response, Err(error) if error.contains("redirects are not allowed")));
    }

    #[test]
    fn allows_known_catalog_args() {
        assert!(exec_args_allowed(None, &args(&["--version"])));
        assert!(exec_args_allowed(None, &args(&["--list-models"])));
        assert!(exec_args_allowed(None, &args(&["models", "--verbose"])));
        assert!(exec_args_allowed(None, &args(&["models", "--json"])));
        assert!(exec_args_allowed(None, &args(&["models"])));
        assert!(exec_args_allowed(None, &args(&["status", "--json"])));
        assert!(exec_args_allowed(None, &args(&["agent", "list"])));
    }

    #[test]
    fn rejects_other_args() {
        assert!(!exec_args_allowed(None, &args(&[])));
        assert!(!exec_args_allowed(None, &args(&["--help"])));
        assert!(!exec_args_allowed(None, &args(&["--version", "--json"])));
        assert!(!exec_args_allowed(None, &args(&["-c", "id"])));
        assert!(!exec_args_allowed(
            None,
            &args(&["agent", "list", "--json"])
        ));
    }

    #[test]
    fn service_commands_require_the_resolved_opencode_provider() {
        for service in [
            &["service", "status"][..],
            &["service", "start"][..],
            &["service", "get", "password"][..],
        ] {
            assert!(exec_args_allowed(Some("opencode"), &args(service)));
            assert!(!exec_args_allowed(None, &args(service)));
            assert!(!exec_args_allowed(Some("codex"), &args(service)));
        }
        for rejected in [
            &["service", "stop"][..],
            &["service", "get"][..],
            &["service", "status", "--json"][..],
        ] {
            assert!(!exec_args_allowed(Some("opencode"), &args(rejected)));
        }
        let resolved = PathBuf::from("/resolved/opencode");
        assert!(exec_provider_matches(
            "/resolved/opencode",
            Some("opencode"),
            Some(resolved.clone()),
            None,
        ));
        assert!(!exec_provider_matches(
            "/other/opencode",
            Some("opencode"),
            Some(resolved),
            None,
        ));
        assert!(!exec_provider_matches(
            "opencode",
            Some("opencode"),
            None,
            None
        ));
        assert!(!exec_provider_matches("codex", Some("codex"), None, None));
    }

    #[test]
    fn grok_cleanup_is_limited_to_a_resolved_binary_and_valid_session_id() {
        let cleanup = args(&[
            "--no-auto-update",
            "sessions",
            "delete",
            "550e8400-e29b-41d4-a716-446655440000",
        ]);
        assert!(exec_args_allowed(Some("grok"), &cleanup));
        for provider in [None, Some("cursor"), Some("opencode")] {
            assert!(!exec_args_allowed(provider, &cleanup));
        }
        for id in ["", "--all", "../sessions", "invalid"] {
            let mut rejected = cleanup.clone();
            rejected[3] = id.to_string();
            assert!(!exec_args_allowed(Some("grok"), &rejected));
        }
        let mut extra = cleanup;
        extra.push("--all".to_string());
        assert!(!exec_args_allowed(Some("grok"), &extra));

        let resolved = PathBuf::from("/resolved/grok");
        assert!(exec_provider_matches(
            "/resolved/grok",
            Some("grok"),
            None,
            Some(resolved.clone()),
        ));
        assert!(!exec_provider_matches(
            "/other/grok",
            Some("grok"),
            None,
            Some(resolved.clone()),
        ));
        assert!(!exec_provider_matches(
            "/resolved/grok",
            Some("grok"),
            Some(resolved),
            None,
        ));
    }

    #[test]
    fn shared_service_daemons_do_not_inherit_harness_cleanup_ownership() {
        for shared in [false, true] {
            let mut cmd = Command::new("opencode");
            isolate_child(&mut cmd);
            preserve_service_ownership(&mut cmd, shared);
            let marker = cmd
                .get_envs()
                .find(|(key, _)| *key == std::ffi::OsStr::new(HARNESS_PARENT_ENV))
                .unwrap()
                .1;
            assert_eq!(marker.is_none(), shared);
        }
    }

    #[test]
    fn service_commands_require_an_existing_authorized_directory() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().to_string_lossy().into_owned();
        let registry = WorkspaceRegistry::default();
        assert!(authorized_service_cwd(&registry, Some(&cwd)).is_err());
        registry.authorize(dir.path()).unwrap();
        assert_eq!(
            authorized_service_cwd(&registry, Some(&cwd)).unwrap(),
            std::fs::canonicalize(dir.path()).unwrap().to_string_lossy(),
        );
        assert!(authorized_service_cwd(&registry, None).is_err());
        assert!(authorized_service_cwd(&registry, Some(" ")).is_err());
        let missing = dir.path().join("missing");
        assert!(authorized_service_cwd(&registry, Some(&missing.to_string_lossy())).is_err());
    }

    #[test]
    #[cfg(windows)]
    fn test_windows_exec_no_powershell_and_spawns_codex() {
        let cmd = build_exec_command("codex", &[String::from("--version")]);
        let program = cmd.get_program().to_string_lossy().to_string();
        assert!(
            !program.to_lowercase().contains("powershell"),
            "Exec command should not use powershell wrapper: {program}"
        );
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        assert!(
            args.iter().any(|a| a == "--version"),
            "Exec command should contain --version argument: {:?}",
            args
        );
    }
}

#[cfg(test)]
mod harness_control_env_tests {
    use super::*;

    #[test]
    fn control_session_id_defaults_to_the_native_id_without_validation() {
        for native_id in ["native-opaque", "", " ", "legacy\0id"] {
            assert_eq!(
                harness_control_session_id(native_id, None).unwrap(),
                native_id
            );
        }
    }

    #[test]
    fn control_session_id_preserves_exact_logical_unicode_identity() {
        for logical_id in [
            "logical-42",
            " Session é e\u{301} 界 ",
            "\u{85}",
            "\u{200b}",
        ] {
            assert_eq!(
                harness_control_session_id("native-opaque", Some(logical_id)).unwrap(),
                logical_id,
            );
        }
    }

    #[test]
    fn control_session_id_rejects_blank_and_nul_without_echoing_content() {
        for invalid in ["", " \t\r\n", "\u{feff}\u{a0}\u{3000}", "logical\0secret"] {
            assert_eq!(
                harness_control_session_id("native-opaque", Some(invalid)).unwrap_err(),
                "Invalid logical Harness session id",
            );
        }
    }

    #[test]
    fn control_session_id_limits_utf16_units_not_bytes_or_unicode_scalars() {
        for valid in ["界".repeat(256), "\u{1f680}".repeat(128)] {
            assert_eq!(
                harness_control_session_id("native-opaque", Some(&valid)).unwrap(),
                valid,
            );
        }
        for invalid in ["a".repeat(257), "\u{1f680}".repeat(129)] {
            assert!(harness_control_session_id("native-opaque", Some(&invalid)).is_err());
        }
    }

    fn env_value(cmd: &Command, key: &str) -> Option<String> {
        cmd.get_envs().find_map(|(k, v)| {
            if k == std::ffi::OsStr::new(key) {
                v.map(|v| v.to_string_lossy().into_owned())
            } else {
                None
            }
        })
    }

    #[test]
    fn injects_control_credentials_and_session_id() {
        let mut cmd = Command::new("true");
        let env = control::HarnessControlEnv {
            address: "127.0.0.1:4312".into(),
            token: "a".repeat(64),
            session_id: "session-42".into(),
            cli_path: Some("/opt/voktty/bin/voktty".into()),
            cli_bin_dir: None,
            agent_token: None,
        };
        apply_harness_control_env(&mut cmd, &env);

        assert_eq!(
            env_value(&cmd, "VOKTTY_CONTROL_ADDR").as_deref(),
            Some("127.0.0.1:4312")
        );
        assert_eq!(
            env_value(&cmd, "VOKTTY_CONTROL_TOKEN").as_deref(),
            Some(env.token.as_str())
        );
        assert_eq!(
            env_value(&cmd, "VOKTTY_SESSION_ID").as_deref(),
            Some("session-42")
        );
        assert_eq!(
            env_value(&cmd, "VOKTTY_CLI").as_deref(),
            Some("/opt/voktty/bin/voktty")
        );
        assert!(env_value(&cmd, "VOKTTY_CLI_HELP").is_some());
        assert!(env_value(&cmd, "VOKTTY_AGENT_TOKEN").is_none());
    }

    #[test]
    fn injects_agent_token_when_present() {
        let mut cmd = Command::new("true");
        let env = control::HarnessControlEnv {
            address: "127.0.0.1:4312".into(),
            token: "a".repeat(64),
            session_id: "session-42".into(),
            cli_path: None,
            cli_bin_dir: None,
            agent_token: Some("secret_agent_token_123".into()),
        };
        apply_harness_control_env(&mut cmd, &env);

        assert_eq!(
            env_value(&cmd, "VOKTTY_AGENT_TOKEN").as_deref(),
            Some("secret_agent_token_123")
        );
    }

    #[test]
    fn prepends_the_bundled_cli_dir_to_the_staged_path_not_the_host_path() {
        let mut cmd = Command::new("true");
        #[cfg(windows)]
        let staged = "C:\\staged\\gui\\path";
        #[cfg(not(windows))]
        let staged = "/staged/gui/path";
        cmd.env("PATH", staged);

        let env = control::HarnessControlEnv {
            address: "127.0.0.1:4312".into(),
            token: "a".repeat(64),
            session_id: "session-42".into(),
            cli_path: None,
            cli_bin_dir: Some(PathBuf::from("/opt/voktty/launcher")),
            agent_token: None,
        };
        apply_harness_control_env(&mut cmd, &env);

        let path = env_value(&cmd, "PATH").expect("path set");
        let parts: Vec<_> = std::env::split_paths(&path).collect();
        assert_eq!(parts[0], PathBuf::from("/opt/voktty/launcher"));
        assert!(
            parts.contains(&PathBuf::from(staged)),
            "expected the staged PATH to survive, got {parts:?}"
        );
    }
}

#[cfg(test)]
mod epoch_lifecycle_tests {
    use super::*;

    fn inert_child(pid: u32, account: Option<HarnessAccount>) -> Arc<LiveChild> {
        assert!(pid <= 1);
        Arc::new(LiveChild {
            stdin: Mutex::new(None),
            pid,
            account,
            _askpass: None,
            remote: None,
            local_wait: None,
        })
    }

    #[test]
    fn stopped_fresh_ids_leave_no_epoch_history() {
        let host = HarnessHost::new();
        for index in 0..1024 {
            let id = format!("native-{index}");
            host.begin_spawn(&id);
            host.kill_session(&id);
            assert!(host.lock_inner().epochs.is_empty());
        }
    }

    #[test]
    fn killing_unknown_ids_does_not_allocate_epochs() {
        let host = HarnessHost::new();
        for index in 0..1024 {
            assert!(host.kill_session(&format!("unknown-{index}")).is_none());
        }
        assert!(host.lock_inner().epochs.is_empty());
    }

    #[test]
    fn current_exits_leave_no_epoch_history() {
        let host = HarnessHost::new();
        for index in 0..1024 {
            let id = format!("native-{index}");
            let (epoch, kill_all, _) = host.begin_spawn(&id);
            assert!(host
                .install_spawn(id.clone(), epoch, kill_all, inert_child(0, None))
                .is_none());
            assert!(host.remove_if_pid(&id, 0).is_some());
            assert!(host.lock_inner().epochs.is_empty());
        }
    }

    #[test]
    fn kill_all_clears_live_and_pending_epochs() {
        let host = HarnessHost::new();
        for index in 0..256 {
            let id = format!("native-{index}");
            let (epoch, kill_all, _) = host.begin_spawn(&id);
            if index % 2 == 0 {
                assert!(host
                    .install_spawn(id, epoch, kill_all, inert_child(0, None))
                    .is_none());
            }
        }
        host.kill_all();
        assert!(host.lock_inner().epochs.is_empty());
    }

    #[test]
    fn recreated_ids_reject_retired_child_and_proxy_stamps() {
        let host = HarnessHost::new();
        let (old_epoch, kill_all, _) = host.begin_spawn("s1");
        host.kill_session("s1");
        assert!(host.lock_inner().epochs.is_empty());
        let (new_epoch, new_kill_all, _) = host.begin_spawn("s1");
        assert_ne!(old_epoch, new_epoch);
        assert!(host
            .install_spawn("s1".into(), old_epoch, kill_all, inert_child(0, None))
            .is_some());
        let proxy = net_proxy::start(Vec::new()).expect("start proxy");
        assert!(host
            .install_proxy("s1", old_epoch, kill_all, proxy)
            .is_some());
        assert!(!host.has_proxy("s1"));
        assert!(host.spawn_stamp_current("s1", new_epoch, new_kill_all));
        assert!(host
            .install_spawn("s1".into(), new_epoch, new_kill_all, inert_child(1, None))
            .is_none());
    }

    #[test]
    fn stale_pid_exit_preserves_a_new_pending_stamp() {
        let host = HarnessHost::new();
        let (epoch, kill_all, _) = host.begin_spawn("s1");
        assert!(host
            .install_spawn("s1".into(), epoch, kill_all, inert_child(0, None))
            .is_none());
        let (new_epoch, new_kill_all, _) = host.begin_spawn("s1");
        assert!(host.remove_if_pid("s1", 0).is_none());
        assert!(host.spawn_stamp_current("s1", new_epoch, new_kill_all));
    }

    #[test]
    fn account_cleanup_reclaims_only_its_current_epoch() {
        let host = HarnessHost::new();
        let account = HarnessAccount {
            provider: "codex".into(),
            id: "work".into(),
        };
        let (epoch, kill_all, _) = host.begin_spawn("account-child");
        assert!(host
            .install_spawn(
                "account-child".into(),
                epoch,
                kill_all,
                inert_child(0, Some(account))
            )
            .is_none());
        let (pending_epoch, pending_kill_all, _) = host.begin_spawn("other-pending");
        host.kill_account("codex", "work");
        assert!(!host.lock_inner().epochs.contains_key("account-child"));
        assert!(host.spawn_stamp_current("other-pending", pending_epoch, pending_kill_all));
    }
}

/// Cross-platform on purpose (unlike the unix-only `mod tests` above, which
/// signal-tests real process groups): this exercises `HarnessInner`'s proxy
/// bookkeeping directly, needing only real pids/handles, not process-group
/// semantics.
#[cfg(test)]
mod proxy_lifecycle_tests {
    use super::*;

    fn live_child() -> (Arc<LiveChild>, std::process::Child) {
        #[cfg(windows)]
        let mut child = Command::new("cmd")
            .args(["/C", "ping -n 31 127.0.0.1 >NUL"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn test process");
        #[cfg(not(windows))]
        let mut child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn test process");
        let pid = child.id();
        let stdin = child.stdin.take().expect("test child stdin");
        (
            Arc::new(LiveChild {
                stdin: Mutex::new(Some(stdin)),
                pid,
                account: None,
                _askpass: None,
                remote: None,
                local_wait: None,
            }),
            child,
        )
    }

    fn reap(mut child: std::process::Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn install_proxy_keeps_the_handle_when_nothing_cancelled() {
        let host = HarnessHost::new();
        let (epoch, kill_all, _) = host.begin_spawn("s1");
        let proxy = net_proxy::start(Vec::new()).expect("start proxy");
        assert!(host.install_proxy("s1", epoch, kill_all, proxy).is_none());
        assert!(host.has_proxy("s1"));
    }

    #[test]
    fn install_proxy_rejects_and_returns_it_after_kill_all() {
        let host = HarnessHost::new();
        let (epoch, kill_all, _) = host.begin_spawn("s1");
        host.kill_all();
        let proxy = net_proxy::start(Vec::new()).expect("start proxy");
        assert!(host.install_proxy("s1", epoch, kill_all, proxy).is_some());
        assert!(!host.has_proxy("s1"));
    }

    #[test]
    fn kill_session_stops_its_proxy() {
        let host = HarnessHost::new();
        let (epoch, kill_all, _) = host.begin_spawn("s1");
        let proxy = net_proxy::start(Vec::new()).expect("start proxy");
        host.install_proxy("s1", epoch, kill_all, proxy);
        assert!(host.has_proxy("s1"));
        host.kill_session("s1");
        assert!(!host.has_proxy("s1"));
    }

    #[test]
    fn kill_all_stops_every_proxy() {
        let host = HarnessHost::new();
        let (epoch, kill_all, _) = host.begin_spawn("s1");
        let proxy = net_proxy::start(Vec::new()).expect("start proxy");
        host.install_proxy("s1", epoch, kill_all, proxy);
        assert!(host.has_proxy("s1"));
        host.kill_all();
        assert!(!host.has_proxy("s1"));
    }

    #[test]
    fn a_stale_exit_does_not_clobber_a_fresher_respawns_proxy() {
        let host = HarnessHost::new();

        let (epoch1, kill_all, _) = host.begin_spawn("s1");
        let (live1, child1) = live_child();
        let pid1 = live1.pid;
        assert!(host
            .install_spawn("s1".into(), epoch1, kill_all, live1)
            .is_none());
        let proxy1 = net_proxy::start(Vec::new()).expect("start proxy 1");
        assert!(host.install_proxy("s1", epoch1, kill_all, proxy1).is_none());

        // A respawn replaces both the child and the proxy under the same id.
        let (epoch2, kill_all, prev) = host.begin_spawn("s1");
        assert_eq!(prev.map(|live| live.pid), Some(pid1));
        let (live2, child2) = live_child();
        let pid2 = live2.pid;
        assert!(host
            .install_spawn("s1".into(), epoch2, kill_all, live2)
            .is_none());
        let proxy2 = net_proxy::start(Vec::new()).expect("start proxy 2");
        assert!(host.install_proxy("s1", epoch2, kill_all, proxy2).is_none());

        // The old child's exit-wait thread finally runs with the stale pid:
        // it must not touch the fresher proxy.
        assert!(host.remove_if_pid("s1", pid1).is_none());
        assert!(host.has_proxy("s1"));

        // The real current child exiting does clean it up.
        assert!(host.remove_if_pid("s1", pid2).is_some());
        assert!(!host.has_proxy("s1"));

        reap(child1);
        reap(child2);
    }
}

#[cfg(test)]
mod binary_resolution_tests {
    use super::*;

    #[test]
    fn npm_cmd_shim_resolves_to_its_script_not_the_sibling_node() {
        // npm's shim as nvm installs it, with node.exe next to the shim.
        let shim = "IF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n) ELSE (\r\n  SET \"_prog=node\"\r\n)\r\nendLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*";
        assert_eq!(
            cmd_shim_script(shim).as_deref(),
            Some("node_modules\\@openai\\codex\\bin\\codex.js")
        );
        assert_eq!(cmd_shim_script("\"%dp0%\\node.exe\" %*"), None);
    }

    #[test]
    fn codex_prefers_the_shell_binary_and_keeps_install_fallbacks() {
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let name = "codex.exe";
        #[cfg(not(windows))]
        let name = "codex";
        let shell = dir.path().join("shell").join(name);
        let installed = dir.path().join("installed").join(name);
        for path in [&shell, &installed] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"test executable").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        assert_eq!(
            resolve_codex_candidates(Some(shell.clone()), vec![installed.clone()]),
            Some(shell)
        );
        assert_eq!(
            resolve_codex_candidates(None, vec![installed.clone()]),
            Some(installed.clone())
        );
        assert_eq!(
            resolve_codex_candidates(Some(dir.path().join("missing")), vec![installed.clone()]),
            Some(installed)
        );
    }

    #[test]
    fn binary_name_eq_matches_bare_name() {
        assert!(binary_name_eq(Path::new("/usr/local/bin/grok"), "grok"));
        assert!(!binary_name_eq(Path::new("/usr/local/bin/grok"), "fx"));
    }

    #[cfg(windows)]
    #[test]
    fn binary_name_eq_strips_windows_launcher_extension() {
        // A Windows npm shim (`grok.cmd`) must still identify as `grok`, the
        // exact regression that left resolve_grok() unable to select an
        // otherwise correctly discovered binary.
        assert!(binary_name_eq(Path::new("C:\\npm\\grok.cmd"), "grok"));
        assert!(binary_name_eq(Path::new("C:\\npm\\grok.exe"), "grok"));
    }

    #[test]
    fn path_has_component_requires_exact_segment() {
        let path = Path::new("/home/user/.grok/bin/other-tool");
        assert!(path_has_component(path, ".grok"));
        assert!(!path_has_component(path, "grok"));
        // A component-based check must not be tripped up by a name that only
        // partially matches a path segment, unlike a raw substring search.
        assert!(!path_has_component(
            Path::new("/home/user/.grokfoo/bin"),
            ".grok"
        ));
    }

    #[cfg(windows)]
    #[test]
    fn existing_binary_finds_launcher_extension_for_bare_candidate() {
        let dir = std::env::temp_dir().join(format!(
            "voktty-harness-launcher-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let bare = dir.join("hermes");
        let cmd = bare.with_extension("cmd");
        std::fs::write(&cmd, b"@echo off\n").unwrap();

        assert_eq!(existing_binary(bare.clone()), Some(cmd.clone()));

        std::fs::remove_file(&cmd).unwrap();
        assert_eq!(existing_binary(bare), None);
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn parse_remote_cwd_extracts_host_path() {
        assert_eq!(
            parse_remote_cwd("remote://env-123/workspace/project"),
            Some("/workspace/project".to_string())
        );
        assert_eq!(
            parse_remote_cwd("remote://env-123/C:/work/project"),
            Some("C:/work/project".to_string())
        );
        assert_eq!(parse_remote_cwd("/local/path"), None);
        assert_eq!(parse_remote_cwd("C:\\local\\path"), None);
    }

    #[test]
    fn build_remote_agent_command_constructs_login_shell_exec() {
        let cmd =
            build_remote_agent_command("/workspace/project", "codex", &["app-server".to_string()]);
        assert!(cmd.starts_with("${SHELL:-/bin/sh} -l -c "));
        assert!(cmd.contains("/workspace/project"));
        assert!(cmd.contains("exec"));
        assert!(cmd.contains("codex"));
        assert!(cmd.contains("app-server"));
        assert!(cmd.contains("PATH="));
    }

    #[test]
    fn legacy_remote_command_fails_on_a_missing_folder_instead_of_creating_or_leaving_it() {
        let cmd = build_remote_agent_command("/srv/missing", "codex", &[]);
        assert!(!cmd.contains("mkdir"));
        assert!(!cmd.contains("|| cd;"));
        assert!(cmd.contains("exit 66"));
    }

    #[test]
    fn relative_agent_folders_cannot_leave_the_project() {
        for ok in [".", "src", "src/app", "a b/c"] {
            assert!(safe_relative_dir(ok), "{ok}");
        }
        for bad in ["", "/etc", "../x", "a/../b", "a\\b", "a\nb"] {
            assert!(!safe_relative_dir(bad), "{bad:?}");
        }
    }

    #[test]
    fn remote_agents_refuse_local_only_controls() {
        assert!(remote_agent_restrictions(None, None).is_ok());
        let sandbox = vec!["api.openai.com".to_string()];
        let error = remote_agent_restrictions(Some(&sandbox), None).unwrap_err();
        assert!(error.contains("network sandbox"));
        let default = HarnessAccount {
            provider: "codex".to_string(),
            id: "default".to_string(),
        };
        assert!(remote_agent_restrictions(None, Some(&default)).is_ok());
        let account = HarnessAccount {
            provider: "codex".to_string(),
            id: "work".to_string(),
        };
        let error = remote_agent_restrictions(None, Some(&account)).unwrap_err();
        assert!(error.contains("Provider accounts"));
    }

    #[test]
    fn cleans_inherited_claude_heritage_markers() {
        let mut cmd = Command::new("claude");
        cmd.env("CLAUDECODE", "1")
            .env("CLAUDE_CODE_CHILD_SESSION", "true")
            .env("CLAUDE_CODE_ENTRYPOINT", "cli")
            .env("CLAUDE_CODE_SESSION_ID", "parent_123")
            .env("CLAUDE_PID", "4567")
            .env(
                "CLAUDE_CODE_GIT_BASH_PATH",
                "C:\\Program Files\\Git\\bin\\bash.exe",
            )
            .env("CLAUDE_CODE_USE_BEDROCK", "1")
            .env("CUSTOM_VAR", "keep_me");

        clean_claude_heritage_env(&mut cmd);

        let envs: std::collections::HashMap<_, _> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|s| s.to_string_lossy().into_owned()),
                )
            })
            .collect();

        // Session markers must be removed
        assert_eq!(envs.get("CLAUDECODE"), Some(&None));
        assert_eq!(envs.get("CLAUDE_CODE_CHILD_SESSION"), Some(&None));
        assert_eq!(envs.get("CLAUDE_CODE_ENTRYPOINT"), Some(&None));
        assert_eq!(envs.get("CLAUDE_CODE_SESSION_ID"), Some(&None));
        assert_eq!(envs.get("CLAUDE_PID"), Some(&None));

        // Configuration variables must be preserved intact (B4)
        assert_eq!(
            envs.get("CLAUDE_CODE_GIT_BASH_PATH"),
            Some(&Some("C:\\Program Files\\Git\\bin\\bash.exe".to_string()))
        );
        assert_eq!(
            envs.get("CLAUDE_CODE_USE_BEDROCK"),
            Some(&Some("1".to_string()))
        );
        assert_eq!(envs.get("CUSTOM_VAR"), Some(&Some("keep_me".to_string())));
    }
}

#[cfg(test)]
#[path = "host_exit_ownership_tests.rs"]
mod exit_ownership_tests;

#[path = "host_local_wait.rs"]
mod local_wait;

#[cfg(test)]
pub(crate) use local_wait::tests::LocalChildFixture;
