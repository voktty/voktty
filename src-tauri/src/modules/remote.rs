use std::collections::HashMap;
use std::fs;
use std::io::{BufReader, BufWriter, Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::modules::harness::ssh_askpass::Askpass;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::ipc::{Channel, Response};
use tauri::{AppHandle, Emitter, Manager, State};
use voktty_remote_protocol::{
    read_frame, write_frame, Frame, RemoteRequest, RemoteResponse, METHOD_GIT_EXEC,
    METHOD_HANDSHAKE, METHOD_PTY_CLOSE, METHOD_PTY_GET_CWD, METHOD_PTY_OPEN, METHOD_PTY_RESIZE,
    METHOD_READ_FILE, METHOD_WATCH_ADD, METHOD_WATCH_REMOVE, METHOD_WATCH_TREE_ADD,
    METHOD_WATCH_TREE_REMOVE, PROTOCOL_VERSION, REMOTE_SHELL_INTEGRATION_VERSION,
};

const REMOTE_OS: &str = "linux";
const REMOTE_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_REMOTE_TUNNELS_PER_SESSION: usize = 8;
const REMOTE_TUNNEL_START_TIMEOUT: Duration = Duration::from_secs(60);

const REMOTE_BASHRC: &str = include_str!("pty/scripts/bashrc.bash");
const REMOTE_ZSHENV: &str = include_str!("pty/scripts/zshenv.zsh");
const REMOTE_ZPROFILE: &str = include_str!("pty/scripts/zprofile.zsh");
const REMOTE_ZLOGIN: &str = include_str!("pty/scripts/zlogin.zsh");
const REMOTE_ZSHRC: &str = include_str!("pty/scripts/zshrc.zsh");
const REMOTE_FISH_INIT: &str = include_str!("pty/scripts/init.fish");
const BUNDLED_LINUX_X86_64_HELPER: &[u8] =
    include_bytes!("../../resources/remote/linux-x86_64/voktty-remote");

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSshProxy {
    #[serde(default)]
    pub enabled: bool,
    #[serde(rename = "type", alias = "proxyType", default = "default_proxy_type")]
    pub proxy_type: String,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
}

fn default_proxy_type() -> String {
    "http".to_string()
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct RemoteSshConnection {
    pub host: String,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(rename = "authType", default)]
    pub auth_type: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
    #[serde(rename = "identityFile", default)]
    pub identity_file: Option<String>,
    #[serde(default)]
    pub proxy: Option<RemoteSshProxy>,
    #[serde(rename = "extraArgs", default)]
    pub extra_args: Option<String>,
    #[serde(rename = "initialDirectory", default)]
    pub initial_directory: Option<String>,
    #[serde(rename = "multiplexerMode", default)]
    pub multiplexer_mode: Option<String>,
    #[serde(rename = "tmuxSessionName", default)]
    pub tmux_session_name: Option<String>,
    #[serde(rename = "activeMultiplexerSession", default)]
    pub active_multiplexer_session: Option<String>,
    #[serde(rename = "multiplexerAction", default)]
    pub multiplexer_action: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RemoteSessionInfo {
    pub session_id: u64,
    pub architecture: String,
    pub workspace_root: String,
    pub helper_version: String,
    pub capabilities: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteTunnelInfo {
    pub tunnel_id: u64,
    pub local_port: u16,
    pub remote_port: u16,
}

#[path = "remote_attachments.rs"]
pub mod attachments;
#[path = "remote_bootstrap.rs"]
mod bootstrap;
use bootstrap::{AuthBinding, BootstrapPermit, BootstrapRegistry, CLEANUP_PENDING};

static GLOBAL_REMOTE: OnceLock<RemoteState> = OnceLock::new();
static GLOBAL_BOOTSTRAP_STATE: OnceLock<(Arc<BootstrapRegistry>, Arc<AtomicU64>)> = OnceLock::new();

#[derive(Clone)]
pub struct RemoteState {
    sessions: Arc<Mutex<HashMap<u64, Arc<RemoteSession>>>>,
    bootstrap: Arc<BootstrapRegistry>,
    next_id: Arc<AtomicU64>,
    next_pty_id: Arc<AtomicU64>,
    next_attach_id: Arc<AtomicU64>,
    next_tunnel_id: Arc<AtomicU64>,
    next_request_id: Arc<AtomicU64>,
    ssh_prompts: Arc<Mutex<HashMap<String, mpsc::SyncSender<Option<String>>>>>,
}

impl Default for RemoteState {
    fn default() -> Self {
        let (bootstrap, next_id) = GLOBAL_BOOTSTRAP_STATE.get_or_init(|| {
            (
                Arc::new(BootstrapRegistry::default()),
                Arc::new(AtomicU64::new(1)),
            )
        });
        let state = Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
            bootstrap: bootstrap.clone(),
            next_id: next_id.clone(),
            next_pty_id: Arc::new(AtomicU64::new(1)),
            next_attach_id: Arc::new(AtomicU64::new(1)),
            next_tunnel_id: Arc::new(AtomicU64::new(1)),
            next_request_id: Arc::new(AtomicU64::new(1)),
            ssh_prompts: Arc::new(Mutex::new(HashMap::new())),
        };
        let _ = GLOBAL_REMOTE.set(state.clone());
        state
    }
}

impl RemoteState {
    pub fn global() -> Option<RemoteState> {
        GLOBAL_REMOTE.get().cloned()
    }

    pub(crate) fn exec_git(
        &self,
        session_id: u64,
        cwd: Option<&str>,
        args: &[std::ffi::OsString],
        timeout_secs: u64,
    ) -> Result<crate::modules::git::types::GitOutput, String> {
        let session = self
            .sessions
            .lock()
            .map_err(|_| "remote session state is poisoned".to_string())?
            .get(&session_id)
            .cloned()
            .ok_or_else(|| format!("remote session {session_id} not found"))?;

        let string_args: Vec<String> = args
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();

        let req_id = format!(
            "git-{}",
            self.next_request_id.fetch_add(1, Ordering::Relaxed)
        );
        let request = RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: req_id,
            method: METHOD_GIT_EXEC.to_string(),
            params: serde_json::json!({
                "cwd": cwd,
                "args": string_args,
                "timeoutSecs": timeout_secs,
            }),
        };

        let response = session.request(&request)?;
        if !response.ok {
            let err_msg = response
                .error
                .map(|e| e.message)
                .unwrap_or_else(|| "remote git execution failed".to_string());
            return Err(err_msg);
        }

        let result = response
            .result
            .ok_or_else(|| "missing result payload from remote git execution".to_string())?;

        let stdout_b64 = result
            .get("stdout")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let stdout = base64::engine::general_purpose::STANDARD
            .decode(stdout_b64)
            .map_err(|e| format!("failed to decode remote git stdout base64: {e}"))?;

        let stderr = result
            .get("stderr")
            .and_then(|v| v.as_str())
            .map(|s| s.as_bytes().to_vec())
            .unwrap_or_default();

        let exit_code = result
            .get("exitCode")
            .and_then(|v| v.as_i64())
            .map(|code| code as i32);

        let timed_out = result
            .get("timedOut")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        Ok(crate::modules::git::types::GitOutput {
            stdout,
            stderr,
            exit_code,
            timed_out,
            truncated: false,
        })
    }

    pub(crate) fn read_file_text(
        &self,
        session_id: u64,
        path: &str,
    ) -> Result<crate::modules::git::types::TextSource, String> {
        let session = self
            .sessions
            .lock()
            .map_err(|_| "remote session state is poisoned".to_string())?
            .get(&session_id)
            .cloned()
            .ok_or_else(|| format!("remote session {session_id} not found"))?;

        let req_id = format!(
            "read-{}",
            self.next_request_id.fetch_add(1, Ordering::Relaxed)
        );
        let request = RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: req_id,
            method: METHOD_READ_FILE.to_string(),
            params: serde_json::json!({
                "path": path,
            }),
        };

        let response = session.request(&request)?;
        if !response.ok {
            if let Some(err) = &response.error {
                if err.code == "binary_file" {
                    return Ok(crate::modules::git::types::TextSource::Binary);
                }
            }
            return Ok(crate::modules::git::types::TextSource::Missing);
        }

        let content = response
            .result
            .as_ref()
            .and_then(|r| r.get("content"))
            .and_then(|c| c.as_str())
            .map(|s| s.to_string());

        match content {
            Some(text) => Ok(crate::modules::git::types::TextSource::Text(text)),
            None => Ok(crate::modules::git::types::TextSource::Missing),
        }
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct SshPromptEvent {
    id: String,
    message: String,
    confirm: bool,
}

#[path = "remote_auth.rs"]
mod auth;

pub(crate) fn start_ssh_askpass_with_conn(
    app: &AppHandle,
    state: &RemoteState,
    connection: Option<&RemoteSshConnection>,
) -> Result<Askpass, String> {
    connection_askpass(app, state, connection, auth::Interaction::Interactive)
}

fn connection_askpass(
    app: &AppHandle,
    state: &RemoteState,
    connection: Option<&RemoteSshConnection>,
    interaction: auth::Interaction,
) -> Result<Askpass, String> {
    let app = app.clone();
    let prompts = Arc::clone(&state.ssh_prompts);
    let saved_password = connection.and_then(|c| c.password.clone());
    let saved_passphrase = connection.and_then(|c| c.passphrase.clone());
    Askpass::start(move |message, confirm| {
        if !confirm {
            let lower = message.to_ascii_lowercase();
            if lower.contains("passphrase") {
                if let Some(passphrase) = &saved_passphrase {
                    if !passphrase.is_empty() {
                        return Some(passphrase.clone());
                    }
                }
            } else if lower.contains("password") {
                if let Some(password) = &saved_password {
                    if !password.is_empty() {
                        return Some(password.clone());
                    }
                }
            }
        }
        interaction.answer(&message, confirm, || {
            let id = uuid::Uuid::new_v4().to_string();
            let (sender, receiver) = mpsc::sync_channel(1);
            prompts.lock().ok()?.insert(id.clone(), sender);
            let emitted = app.emit(
                "voktty:ssh-prompt",
                SshPromptEvent {
                    id: id.clone(),
                    message: message.clone(),
                    confirm,
                },
            );
            let answer = if emitted.is_ok() {
                receiver
                    .recv_timeout(Duration::from_secs(120))
                    .ok()
                    .flatten()
            } else {
                None
            };
            if let Ok(mut pending) = prompts.lock() {
                pending.remove(&id);
            }
            answer
        })
    })
}

pub(crate) fn start_ssh_askpass(app: &AppHandle, state: &RemoteState) -> Result<Askpass, String> {
    start_ssh_askpass_with_conn(app, state, None)
}

#[tauri::command]
pub fn remote_ssh_prompt_answer(
    state: State<'_, RemoteState>,
    id: String,
    answer: Option<String>,
) -> Result<(), String> {
    if answer.as_ref().is_some_and(|value| {
        value.len() > 8192 || value.chars().any(|c| c == '\r' || c == '\n' || c == '\0')
    }) {
        return Err("SSH answer is invalid".to_string());
    }
    let sender = state
        .ssh_prompts
        .lock()
        .map_err(|_| "SSH prompt state is poisoned")?
        .remove(&id)
        .ok_or_else(|| "SSH prompt expired".to_string())?;
    sender
        .send(answer)
        .map_err(|_| "SSH prompt expired".to_string())
}

/// Output of a persistent remote process, delivered on the helper reader thread.
pub(crate) enum ProcEvent {
    Output {
        stream: u8,
        next_offset: u64,
        data: Vec<u8>,
    },
    Exit {
        code: Option<i32>,
        signal: Option<i32>,
        reason: String,
    },
    /// The SSH channel ended; the process may still be running on the host.
    Lost,
}

pub(crate) type ProcListener = Arc<dyn Fn(ProcEvent) + Send + Sync>;

pub(crate) struct RemoteSession {
    resources: RemoteResources,
    stdin: Mutex<Option<BufWriter<ChildStdin>>>,
    routing: Arc<RemoteRouting>,
    connection: RemoteSshConnection,
    _askpass: Mutex<Option<Arc<Askpass>>>,
}

const REMOTE_PROCESS_STOP_TIMEOUT: Duration = Duration::from_secs(2);

trait ProcessControl: Send {
    fn exited(&mut self) -> std::io::Result<bool>;
    fn kill_owned(&mut self) -> std::io::Result<()>;
}

impl ProcessControl for Child {
    fn exited(&mut self) -> std::io::Result<bool> {
        self.try_wait().map(|status| status.is_some())
    }

    fn kill_owned(&mut self) -> std::io::Result<()> {
        self.kill()
    }
}

fn stop_owned_process(child: &mut impl ProcessControl, timeout: Duration) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    if matches!(child.exited(), Ok(true)) {
        return Ok(());
    }
    if child.kill_owned().is_err() {
        return if matches!(child.exited(), Ok(true)) {
            Ok(())
        } else {
            Err("could not stop owned remote SSH process".to_string())
        };
    }
    loop {
        match child.exited() {
            Ok(true) => return Ok(()),
            Err(_) => return Err("could not confirm owned remote SSH process exit".to_string()),
            Ok(false) => {}
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("timed out confirming owned remote SSH process exit".to_string());
        }
        std::thread::sleep(remaining.min(Duration::from_millis(20)));
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum RemoteTunnelOpenError {
    Message(String),
    CleanupPending {
        code: &'static str,
        #[serde(rename = "sessionId")]
        session_id: u64,
        #[serde(rename = "tunnelId")]
        tunnel_id: u64,
        message: &'static str,
    },
}

impl From<String> for RemoteTunnelOpenError {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

struct RemoteTunnel<P = Child> {
    child: P,
}

fn finish_tunnel_start<P: ProcessControl>(
    tunnels: &mut HashMap<u64, RemoteTunnel<P>>,
    session_id: u64,
    tunnel_id: u64,
    result: Result<RemoteTunnelInfo, String>,
    timeout: Duration,
) -> Result<RemoteTunnelInfo, RemoteTunnelOpenError> {
    if result.is_err() {
        let tunnel = tunnels
            .get_mut(&tunnel_id)
            .expect("registered opening tunnel");
        if stop_owned_process(&mut tunnel.child, timeout).is_err() {
            return Err(RemoteTunnelOpenError::CleanupPending {
                code: "REMOTE_TUNNEL_CLEANUP_PENDING",
                session_id,
                tunnel_id,
                message: "Remote SSH tunnel cleanup is pending.",
            });
        }
        tunnels.remove(&tunnel_id);
    }
    result.map_err(Into::into)
}

struct RemoteResources<P = Child> {
    child: Mutex<P>,
    tunnels: Mutex<HashMap<u64, RemoteTunnel<P>>>,
    retired: Arc<AtomicBool>,
    close_lock: Mutex<()>,
}

impl<P: ProcessControl> RemoteResources<P> {
    fn ensure_active(&self) -> Result<(), String> {
        if self.retired.load(Ordering::Acquire) {
            Err("remote SSH session is retired".to_string())
        } else {
            Ok(())
        }
    }

    fn check_tunnel_admission(
        &self,
        tunnels: &HashMap<u64, RemoteTunnel<P>>,
    ) -> Result<(), String> {
        self.ensure_active()?;
        if tunnels.len() >= MAX_REMOTE_TUNNELS_PER_SESSION {
            return Err(format!(
                "remote session already has the maximum of {MAX_REMOTE_TUNNELS_PER_SESSION} tunnels"
            ));
        }
        Ok(())
    }

    fn close_tunnel_with_timeout(&self, tunnel_id: u64, timeout: Duration) -> Result<(), String> {
        let mut tunnels = self
            .tunnels
            .lock()
            .map_err(|_| "remote tunnel state is poisoned")?;
        if let Some(tunnel) = tunnels.get_mut(&tunnel_id) {
            stop_owned_process(&mut tunnel.child, timeout)?;
            tunnels.remove(&tunnel_id);
        }
        Ok(())
    }

    fn close_with_timeout(&self, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        self.retired.store(true, Ordering::Release);
        let _close = loop {
            match self.close_lock.try_lock() {
                Ok(guard) => break guard,
                Err(std::sync::TryLockError::Poisoned(error)) => break error.into_inner(),
                Err(_) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err("remote SSH resource close is pending".to_string());
                    }
                    std::thread::sleep(remaining.min(Duration::from_millis(20)));
                }
            }
        };
        let mut failed = false;
        let mut tunnels = match self.tunnels.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(error)) => Some(error.into_inner()),
            Err(_) => {
                failed = true;
                None
            }
        };
        if let Some(tunnels) = tunnels.as_mut() {
            tunnels.retain(|_, tunnel| {
                let uncertain = stop_owned_process(
                    &mut tunnel.child,
                    deadline.saturating_duration_since(Instant::now()),
                )
                .is_err();
                failed |= uncertain;
                uncertain
            });
        }
        drop(tunnels);
        let mut child = match self.child.try_lock() {
            Ok(guard) => Some(guard),
            Err(std::sync::TryLockError::Poisoned(error)) => Some(error.into_inner()),
            Err(_) => {
                failed = true;
                None
            }
        };
        if let Some(child) = child.as_mut() {
            failed |= stop_owned_process(
                &mut **child,
                deadline.saturating_duration_since(Instant::now()),
            )
            .is_err();
        }
        if failed {
            Err("could not confirm owned remote SSH resource retirement".to_string())
        } else {
            Ok(())
        }
    }
}

fn tunnel_child_status(child: &mut Child) -> Result<Option<std::process::ExitStatus>, String> {
    child
        .try_wait()
        .map_err(|_| "could not inspect remote SSH tunnel".to_string())
}

#[derive(Clone)]
struct RemotePtyHandlers {
    on_data: Channel<Response>,
    on_exit: Channel<i32>,
}

struct RemoteRouting {
    pending: Mutex<HashMap<String, mpsc::Sender<Result<RemoteResponse, String>>>>,
    ptys: Mutex<HashMap<u64, RemotePtyHandlers>>,
    procs: Mutex<HashMap<u64, ProcListener>>,
    app: AppHandle,
    session_id: AtomicU64,
    retired: Arc<AtomicBool>,
    /// Set once the helper's SSH channel ends. The session stays registered
    /// until the frontend closes it, so every later request must report the
    /// loss in a form the frontend recognizes and recovers from, instead of
    /// the raw OS pipe error of writing into a dead `ssh` process.
    channel_lost: AtomicBool,
}

/// Recognized by the frontend (`isSessionLostError`) as a lost session.
const REMOTE_CHANNEL_LOST: &str = "remote helper closed the SSH channel";

/// A broken pipe into the helper means its `ssh` process is gone; any other
/// write error (an oversized frame, say) keeps its own message.
fn helper_write_error(error: std::io::Error) -> String {
    // ERROR_BROKEN_PIPE (109) and ERROR_NO_DATA (232), "the pipe is being closed".
    let broken = error.kind() == std::io::ErrorKind::BrokenPipe
        || (cfg!(windows) && matches!(error.raw_os_error(), Some(109 | 232)));
    if broken {
        format!("{REMOTE_CHANNEL_LOST}: {error}")
    } else {
        error.to_string()
    }
}

#[derive(Clone, Serialize)]
struct RemoteChangedPayload {
    paths: Vec<String>,
    #[serde(rename = "sessionId")]
    session_id: u64,
}

impl Drop for RemoteSession {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

impl RemoteSession {
    fn close(&self) -> Result<(), String> {
        self.resources.retired.store(true, Ordering::Release);
        self.routing.fail_all("remote SSH session closed");
        self.resources
            .close_with_timeout(REMOTE_PROCESS_STOP_TIMEOUT)
    }

    fn set_id(&self, session_id: u64) {
        self.routing.session_id.store(session_id, Ordering::Release);
    }

    fn request(&self, request: &RemoteRequest) -> Result<RemoteResponse, String> {
        self.resources.ensure_active()?;
        self.routing.ensure_channel()?;
        let (sender, receiver) = mpsc::channel();
        {
            let mut pending = self
                .routing
                .pending
                .lock()
                .map_err(|_| "remote request state is poisoned".to_string())?;
            self.resources.ensure_active()?;
            // Checked under the lock `fail_all` drains, so a request cannot
            // slip in after the drain and wait out its whole timeout.
            self.routing.ensure_channel()?;
            if pending.insert(request.id.clone(), sender).is_some() {
                return Err("duplicate remote request id".to_string());
            }
        }
        if let Err(error) = self.send(&Frame::Request(request.clone())) {
            if let Ok(mut pending) = self.routing.pending.lock() {
                pending.remove(&request.id);
            }
            return Err(error);
        }
        let timeout = request.response_timeout();
        let response = receiver.recv_timeout(timeout);
        if response.is_err() {
            if let Ok(mut pending) = self.routing.pending.lock() {
                pending.remove(&request.id);
            }
        }
        response.map_err(|_| {
            format!(
                "remote helper did not reply within {} seconds",
                timeout.as_secs()
            )
        })?
    }

    fn open_tunnel(
        &self,
        session_id: u64,
        tunnel_id: u64,
        remote_port: u16,
        preferred_local_port: Option<u16>,
    ) -> Result<RemoteTunnelInfo, RemoteTunnelOpenError> {
        if remote_port == 0 {
            return Err("remote port must be greater than zero".to_string().into());
        }

        self.resources.ensure_active()?;
        let mut tunnels = self
            .resources
            .tunnels
            .lock()
            .map_err(|_| "remote tunnel state is poisoned".to_string())?;
        self.resources.check_tunnel_admission(&tunnels)?;
        if tunnels.contains_key(&tunnel_id) {
            return Err("duplicate remote tunnel id".to_string().into());
        }

        let local_port = pick_tunnel_local_port(preferred_local_port)?;
        let args = build_tunnel_ssh_args(&self.connection, local_port, remote_port)?;
        let mut command = Command::new("ssh");
        crate::modules::ssh_proxy::configure_proxy(&mut command, &self.connection);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        self._askpass
            .lock()
            .map_err(|_| "remote authentication state is poisoned".to_string())?
            .as_ref()
            .ok_or_else(|| "remote SSH session is retired".to_string())?
            .configure(&mut command)?;
        crate::modules::proc::hide_console(&mut command);
        let child = command
            .spawn()
            .map_err(|error| format!("could not start remote SSH tunnel: {error}"))?;
        tunnels.insert(tunnel_id, RemoteTunnel { child });
        let child = &mut tunnels.get_mut(&tunnel_id).expect("inserted tunnel").child;

        let address = SocketAddr::from(([127, 0, 0, 1], local_port));
        let started = Instant::now();
        let mut occupied_since = None;
        let result = (|| loop {
            self.resources.ensure_active()?;
            if let Some(status) = tunnel_child_status(child)? {
                return Err(format!(
                    "remote SSH tunnel exited before becoming active (code {})",
                    status.code().unwrap_or(-1)
                ));
            }

            match TcpListener::bind(address) {
                Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                    let since = occupied_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= Duration::from_millis(150) {
                        if let Some(status) = tunnel_child_status(child)? {
                            return Err(format!(
                                "remote SSH tunnel exited before becoming active (code {})",
                                status.code().unwrap_or(-1)
                            ));
                        }
                        let info = RemoteTunnelInfo {
                            tunnel_id,
                            local_port,
                            remote_port,
                        };
                        self.resources.ensure_active()?;
                        return Ok(info);
                    }
                }
                Ok(listener) => {
                    drop(listener);
                    occupied_since = None;
                }
                Err(_) => {
                    return Err("could not verify remote SSH tunnel listener".to_string());
                }
            }

            if started.elapsed() >= REMOTE_TUNNEL_START_TIMEOUT {
                return Err("timed out waiting for the remote SSH tunnel to listen".to_string());
            }
            std::thread::sleep(Duration::from_millis(30));
        })();
        finish_tunnel_start(
            &mut tunnels,
            session_id,
            tunnel_id,
            result,
            REMOTE_PROCESS_STOP_TIMEOUT,
        )
    }

    fn close_tunnel(&self, tunnel_id: u64) -> Result<(), String> {
        self.resources
            .close_tunnel_with_timeout(tunnel_id, REMOTE_PROCESS_STOP_TIMEOUT)
    }

    fn send(&self, frame: &Frame) -> Result<(), String> {
        self.resources.ensure_active()?;
        let mut stdin = self
            .stdin
            .lock()
            .map_err(|_| "remote helper input is poisoned".to_string())?;
        self.resources.ensure_active()?;
        self.routing.ensure_channel()?;
        let stdin = stdin
            .as_mut()
            .ok_or_else(|| "remote helper input is closed".to_string())?;
        // A failed write means the `ssh` process is gone (on Windows the raw
        // error is "the pipe is being closed", os error 232), so report it as
        // a lost channel the frontend can recover from.
        write_frame(stdin, frame).map_err(helper_write_error)?;
        stdin.flush().map_err(helper_write_error)
    }

    fn register_pty(
        &self,
        pty_id: u64,
        on_data: Channel<Response>,
        on_exit: Channel<i32>,
    ) -> Result<(), String> {
        let mut ptys = self
            .routing
            .ptys
            .lock()
            .map_err(|_| "remote PTY state is poisoned".to_string())?;
        self.resources.ensure_active()?;
        if ptys
            .insert(pty_id, RemotePtyHandlers { on_data, on_exit })
            .is_some()
        {
            return Err("duplicate remote PTY id".to_string());
        }
        Ok(())
    }

    fn unregister_pty(&self, pty_id: u64) {
        if let Ok(mut ptys) = self.routing.ptys.lock() {
            ptys.remove(&pty_id);
        }
    }

    pub(crate) fn register_proc(
        &self,
        attach_id: u64,
        listener: ProcListener,
    ) -> Result<(), String> {
        let mut procs = self
            .routing
            .procs
            .lock()
            .map_err(|_| "remote process state is poisoned".to_string())?;
        self.resources.ensure_active()?;
        if procs.insert(attach_id, listener).is_some() {
            return Err("duplicate remote process attachment".to_string());
        }
        Ok(())
    }

    pub(crate) fn unregister_proc(&self, attach_id: u64) {
        if let Ok(mut procs) = self.routing.procs.lock() {
            procs.remove(&attach_id);
        }
    }

    /// Sends stdin bytes to a persistent process in bounded frames.
    pub(crate) fn proc_write(&self, attach_id: u64, data: &[u8]) -> Result<(), String> {
        self.resources.ensure_active()?;
        const CHUNK: usize = 256 * 1024;
        for chunk in data.chunks(CHUNK) {
            self.send(&Frame::ProcInput {
                attach_id,
                data: chunk.to_vec(),
            })?;
        }
        Ok(())
    }

    /// Runs a helper request and returns its result, or the helper error as `code: message`.
    pub(crate) fn call(
        &self,
        id: String,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, RemoteCallError> {
        let request = RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id,
            method: method.to_string(),
            params,
        };
        let response = self.request(&request).map_err(RemoteCallError::Transport)?;
        if response.ok {
            return Ok(response.result.unwrap_or(serde_json::Value::Null));
        }
        let error = response.error;
        Err(RemoteCallError::Helper {
            code: error.as_ref().map(|e| e.code.clone()).unwrap_or_default(),
            message: error
                .map(|e| e.message)
                .unwrap_or_else(|| "remote helper rejected the request".to_string()),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RemoteCallError {
    /// The SSH channel failed or the helper did not answer.
    Transport(String),
    Helper {
        code: String,
        message: String,
    },
}

impl std::fmt::Display for RemoteCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(message) => f.write_str(message),
            Self::Helper { code, message } => write!(f, "{code}: {message}"),
        }
    }
}

fn published_channel_lost(id: u64, retired: bool) -> bool {
    id != 0 && !retired
}

impl RemoteRouting {
    fn new(app: AppHandle, retired: Arc<AtomicBool>) -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            ptys: Mutex::new(HashMap::new()),
            procs: Mutex::new(HashMap::new()),
            app,
            session_id: AtomicU64::new(0),
            retired,
            channel_lost: AtomicBool::new(false),
        }
    }

    fn ensure_channel(&self) -> Result<(), String> {
        if self.channel_lost.load(Ordering::Acquire) {
            Err(REMOTE_CHANNEL_LOST.to_string())
        } else {
            Ok(())
        }
    }

    /// The helper's SSH channel ended: refuse new work, then fail what waits.
    fn mark_channel_lost(&self, message: &str) {
        let first = !self.channel_lost.swap(true, Ordering::AcqRel);
        let id = self.session_id.load(Ordering::Acquire);
        if first && published_channel_lost(id, self.retired.load(Ordering::Acquire)) {
            let _ = self.app.emit("voktty:ssh-channel-lost", id);
        }
        self.fail_all(message);
    }

    fn route(&self, frame: Frame) -> Result<(), String> {
        if self.retired.load(Ordering::Acquire) {
            return Ok(());
        }
        match frame {
            Frame::Response(response) => {
                let sender = self
                    .pending
                    .lock()
                    .map_err(|_| "remote request state is poisoned".to_string())?
                    .remove(&response.id);
                if let Some(sender) = sender.filter(|_| !self.retired.load(Ordering::Acquire)) {
                    let _ = sender.send(Ok(response));
                }
                Ok(())
            }
            Frame::PtyOutput { pty_id, data } => {
                let handlers = self
                    .ptys
                    .lock()
                    .map_err(|_| "remote PTY state is poisoned".to_string())?
                    .get(&pty_id)
                    .cloned();
                if let Some(handlers) = handlers.filter(|_| !self.retired.load(Ordering::Acquire)) {
                    if handlers.on_data.send(Response::new(data)).is_err() {
                        if let Ok(mut ptys) = self.ptys.lock() {
                            ptys.remove(&pty_id);
                        }
                    }
                }
                Ok(())
            }
            Frame::PtyExit { pty_id, code } => {
                let handlers = self
                    .ptys
                    .lock()
                    .map_err(|_| "remote PTY state is poisoned".to_string())?
                    .remove(&pty_id);
                if let Some(handlers) = handlers.filter(|_| !self.retired.load(Ordering::Acquire)) {
                    let _ = handlers.on_exit.send(code);
                }
                Ok(())
            }
            Frame::FsChanged(changed) => {
                let session_id = self.session_id.load(Ordering::Acquire);
                if session_id != 0 && !self.retired.load(Ordering::Acquire) {
                    let _ = self.app.emit(
                        "fs:changed",
                        RemoteChangedPayload {
                            paths: changed.paths,
                            session_id,
                        },
                    );
                }
                Ok(())
            }
            Frame::ProcOutput {
                attach_id,
                stream,
                next_offset,
                data,
            } => {
                let listener = self
                    .procs
                    .lock()
                    .map_err(|_| "remote process state is poisoned".to_string())?
                    .get(&attach_id)
                    .cloned();
                if let Some(listener) = listener.filter(|_| !self.retired.load(Ordering::Acquire)) {
                    listener(ProcEvent::Output {
                        stream,
                        next_offset,
                        data,
                    });
                }
                Ok(())
            }
            Frame::ProcExit {
                attach_id,
                code,
                signal,
                reason,
                ..
            } => {
                let listener = self
                    .procs
                    .lock()
                    .map_err(|_| "remote process state is poisoned".to_string())?
                    .remove(&attach_id);
                if let Some(listener) = listener.filter(|_| !self.retired.load(Ordering::Acquire)) {
                    listener(ProcEvent::Exit {
                        code: (code != voktty_remote_protocol::PROC_NO_EXIT_CODE).then_some(code),
                        signal: (signal != 0).then_some(signal),
                        reason,
                    });
                }
                Ok(())
            }
            Frame::Request(_) | Frame::PtyInput { .. } | Frame::ProcInput { .. } => {
                Err("remote helper sent a client-only frame".to_string())
            }
        }
    }

    fn fail_all(&self, message: &str) {
        if let Ok(mut pending) = self.pending.lock() {
            for (_, sender) in pending.drain() {
                let _ = sender.send(Err(message.to_string()));
            }
        }
        if let Ok(mut ptys) = self.ptys.lock() {
            for (_, handlers) in ptys.drain() {
                let _ = handlers.on_exit.send(-1);
            }
        }
        let listeners: Vec<ProcListener> = self
            .procs
            .lock()
            .map(|mut procs| procs.drain().map(|(_, listener)| listener).collect())
            .unwrap_or_default();
        for listener in listeners {
            listener(ProcEvent::Lost);
        }
    }
}

#[tauri::command]
pub async fn remote_open(
    app: AppHandle,
    state: State<'_, RemoteState>,
    connection: RemoteSshConnection,
    workspace_root: Option<String>,
    install_shell_integration: bool,
) -> Result<RemoteSessionInfo, String> {
    validate_connection(&connection)?;
    let state_for_task = state.inner().clone();
    let permit = state.reserve_bootstrap(&connection)?;
    let mut delivery = BootstrapDelivery {
        owner: permit.owner.clone(),
        delivered: false,
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let result = open_remote_session(
            app,
            state_for_task.clone(),
            connection,
            workspace_root,
            install_shell_integration,
            &permit,
        )
        .and_then(|(session, info)| state_for_task.publish_bootstrap(&permit, session, info));
        permit.finish(result)
    })
    .await
    .map_err(|_| "remote bootstrap task failed".to_string())?;
    delivery.delivered = result.is_ok();
    result.map(|(_, info)| info)
}

#[tauri::command]
pub async fn remote_request(
    state: State<'_, RemoteState>,
    session_id: u64,
    request: RemoteRequest,
) -> Result<RemoteResponse, String> {
    let session = state
        .sessions
        .lock()
        .map_err(|_| "remote session state is poisoned".to_string())?
        .get(&session_id)
        .cloned()
        .ok_or_else(|| "remote session not found".to_string())?;
    tauri::async_runtime::spawn_blocking(move || session.request(&request))
        .await
        .map_err(|error| format!("remote request task failed: {error}"))?
}

#[tauri::command]
pub async fn remote_tunnel_open(
    state: State<'_, RemoteState>,
    session_id: u64,
    remote_port: u16,
    preferred_local_port: Option<u16>,
) -> Result<RemoteTunnelInfo, RemoteTunnelOpenError> {
    let session = remote_session(&state, session_id)?;
    let tunnel_id = state.next_tunnel_id.fetch_add(1, Ordering::Relaxed);
    tauri::async_runtime::spawn_blocking(move || {
        session.open_tunnel(session_id, tunnel_id, remote_port, preferred_local_port)
    })
    .await
    .map_err(|error| {
        RemoteTunnelOpenError::Message(format!("remote tunnel startup task failed: {error}"))
    })?
}

#[tauri::command]
pub async fn remote_tunnel_close(
    state: State<'_, RemoteState>,
    session_id: u64,
    tunnel_id: u64,
) -> Result<(), String> {
    let Some(session) = find_remote_session(&state, session_id)? else {
        return if allocated_remote_session_id(session_id, state.next_id.load(Ordering::Acquire)) {
            Ok(())
        } else {
            Err("remote session not found".to_string())
        };
    };
    tauri::async_runtime::spawn_blocking(move || session.close_tunnel(tunnel_id))
        .await
        .map_err(|error| format!("remote tunnel close task failed: {error}"))?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn remote_pty_open(
    state: State<'_, RemoteState>,
    session_id: u64,
    cols: u16,
    rows: u16,
    cwd: Option<String>,
    blocks: Option<bool>,
    multiplexer_mode: Option<String>,
    tmux_session_name: Option<String>,
    multiplexer_action: Option<String>,
    on_data: Channel<Response>,
    on_exit: Channel<i32>,
) -> Result<u64, String> {
    let session = remote_session(&state, session_id)?;
    let pty_id = state.next_pty_id.fetch_add(1, Ordering::Relaxed);
    session.register_pty(pty_id, on_data, on_exit)?;

    let mode = multiplexer_mode.or_else(|| session.connection.multiplexer_mode.clone());
    let session_name = tmux_session_name
        .or_else(|| session.connection.active_multiplexer_session.clone())
        .or_else(|| session.connection.tmux_session_name.clone());
    let action = multiplexer_action.or_else(|| session.connection.multiplexer_action.clone());

    let request = RemoteRequest {
        protocol: PROTOCOL_VERSION,
        id: state.next_request_id("pty-open"),
        method: METHOD_PTY_OPEN.to_string(),
        params: serde_json::json!({
            "ptyId": pty_id,
            "cols": cols,
            "rows": rows,
            "cwd": cwd,
            "blocks": blocks.unwrap_or(false),
            "multiplexerMode": mode,
            "tmuxSessionName": session_name,
            "multiplexerAction": action,
        }),
    };
    let request_session = session.clone();
    let response = tauri::async_runtime::spawn_blocking(move || request_session.request(&request))
        .await
        .map_err(|error| format!("remote PTY open task failed: {error}"))?;
    match response.and_then(response_result) {
        Ok(_) => Ok(pty_id),
        Err(error) => {
            session.unregister_pty(pty_id);
            Err(error)
        }
    }
}

#[tauri::command]
pub fn remote_pty_write(
    state: State<'_, RemoteState>,
    request: tauri::ipc::Request,
) -> Result<(), String> {
    let session_id = request_header_u64(&request, "x-remote-session-id")?;
    let pty_id = request_header_u64(&request, "x-pty-id")?;
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err("remote_pty_write: expected raw body".to_string());
    };
    remote_session(&state, session_id)?.send(&Frame::PtyInput {
        pty_id,
        data: data.clone(),
    })
}

#[tauri::command]
pub async fn remote_pty_resize(
    state: State<'_, RemoteState>,
    session_id: u64,
    pty_id: u64,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    let request = RemoteRequest {
        protocol: PROTOCOL_VERSION,
        id: state.next_request_id("pty-resize"),
        method: METHOD_PTY_RESIZE.to_string(),
        params: serde_json::json!({ "ptyId": pty_id, "cols": cols, "rows": rows }),
    };
    response_result(
        remote_request_for_session(remote_session(&state, session_id)?, request).await?,
    )?;
    Ok(())
}

#[tauri::command]
pub async fn remote_pty_close(
    state: State<'_, RemoteState>,
    session_id: u64,
    pty_id: u64,
) -> Result<(), String> {
    let session = remote_session(&state, session_id)?;
    let request = RemoteRequest {
        protocol: PROTOCOL_VERSION,
        id: state.next_request_id("pty-close"),
        method: METHOD_PTY_CLOSE.to_string(),
        params: serde_json::json!({ "ptyId": pty_id }),
    };
    let result = remote_request_for_session(session.clone(), request)
        .await
        .and_then(response_result)
        .map(|_| ());
    session.unregister_pty(pty_id);
    result
}

#[tauri::command]
pub async fn remote_pty_get_cwd(
    state: State<'_, RemoteState>,
    session_id: u64,
    pty_id: u64,
) -> Result<String, String> {
    let session = remote_session(&state, session_id)?;
    let request = RemoteRequest {
        protocol: PROTOCOL_VERSION,
        id: state.next_request_id("pty-get-cwd"),
        method: METHOD_PTY_GET_CWD.to_string(),
        params: serde_json::json!({ "ptyId": pty_id }),
    };
    let response = remote_request_for_session(session, request).await?;
    let res = response_result(response)?;
    res.get("cwd")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| "no cwd in response".to_string())
}

#[tauri::command]
pub async fn remote_watch_add(
    state: State<'_, RemoteState>,
    session_id: u64,
    paths: Vec<String>,
) -> Result<(), String> {
    remote_watch_request(&state, session_id, METHOD_WATCH_ADD, paths).await
}

#[tauri::command]
pub async fn remote_watch_remove(
    state: State<'_, RemoteState>,
    session_id: u64,
    paths: Vec<String>,
) -> Result<(), String> {
    remote_watch_request(&state, session_id, METHOD_WATCH_REMOVE, paths).await
}

#[tauri::command]
pub async fn remote_watch_add_tree(
    state: State<'_, RemoteState>,
    session_id: u64,
    root: String,
) -> Result<(), String> {
    remote_watch_tree_request(&state, session_id, METHOD_WATCH_TREE_ADD, root).await
}

#[tauri::command]
pub async fn remote_watch_remove_tree(
    state: State<'_, RemoteState>,
    session_id: u64,
    root: String,
) -> Result<(), String> {
    remote_watch_tree_request(&state, session_id, METHOD_WATCH_TREE_REMOVE, root).await
}

impl RemoteState {
    fn next_request_id(&self, operation: &str) -> String {
        let id = self.next_request_id.fetch_add(1, Ordering::Relaxed);
        format!("{operation}-{id}")
    }
}

fn reserve_global_bootstrap(connection: &RemoteSshConnection) -> Result<BootstrapPermit, String> {
    let binding = AuthBinding::new(connection)?;
    let (registry, next_id) = GLOBAL_BOOTSTRAP_STATE.get_or_init(|| {
        (
            Arc::new(BootstrapRegistry::default()),
            Arc::new(AtomicU64::new(1)),
        )
    });
    registry.reserve(next_id.fetch_add(1, Ordering::Relaxed), binding)
}

async fn run_bootstrap_task<T: Send + 'static>(
    permit: BootstrapPermit,
    work: impl FnOnce(&BootstrapPermit) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let mut delivery = BootstrapDelivery {
        owner: permit.owner.clone(),
        delivered: false,
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let result = work(&permit);
        permit.finish(result)
    })
    .await
    .map_err(|_| "remote bootstrap task failed".to_string())?;
    delivery.delivered = result.is_ok();
    result
}

struct BootstrapDelivery {
    owner: Arc<bootstrap::BootstrapOwner>,
    delivered: bool,
}
impl Drop for BootstrapDelivery {
    fn drop(&mut self) {
        if !self.delivered {
            self.owner.retire();
        }
    }
}

impl RemoteState {
    fn reserve_bootstrap(
        &self,
        connection: &RemoteSshConnection,
    ) -> Result<BootstrapPermit, String> {
        self.bootstrap.reserve(
            self.next_id.fetch_add(1, Ordering::Relaxed),
            AuthBinding::new(connection)?,
        )
    }

    fn publish_bootstrap(
        &self,
        permit: &BootstrapPermit,
        session: Arc<RemoteSession>,
        mut info: RemoteSessionInfo,
    ) -> Result<(Arc<RemoteSession>, RemoteSessionInfo), String> {
        permit.prepare()?;
        let owners = self
            .bootstrap
            .owners
            .lock()
            .map_err(|_| "remote bootstrap state is poisoned")?;
        permit.owner.ensure_active()?;
        if !owners
            .get(&permit.owner.id)
            .is_some_and(|owner| Arc::ptr_eq(owner, &permit.owner))
        {
            return Err(CLEANUP_PENDING.to_string());
        }
        session.set_id(permit.owner.id);
        session.routing.ensure_channel()?;
        info.session_id = permit.owner.id;
        *permit
            .owner
            .ready_registry
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(Arc::downgrade(&self.sessions));
        self.sessions
            .lock()
            .map_err(|_| "remote session state is poisoned")?
            .insert(permit.owner.id, session.clone());
        permit.owner.published.store(true, Ordering::Release);
        Ok((session, info))
    }

    pub(crate) fn session(&self, session_id: u64) -> Result<Arc<RemoteSession>, String> {
        remote_session(self, session_id)
    }

    pub(crate) fn next_attach_id(&self) -> u64 {
        self.next_attach_id.fetch_add(1, Ordering::Relaxed)
    }

    pub(crate) fn request_id(&self, operation: &str) -> String {
        self.next_request_id(operation)
    }

    /// Opens a session on the calling thread and registers it like `remote_open`.
    pub(crate) fn open_blocking(
        &self,
        app: AppHandle,
        connection: RemoteSshConnection,
        workspace_root: Option<String>,
    ) -> Result<(u64, Arc<RemoteSession>), String> {
        validate_connection(&connection)?;
        let permit = self.reserve_bootstrap(&connection)?;
        let result = open_remote_session(
            app,
            self.clone(),
            connection,
            workspace_root,
            false,
            &permit,
        )
        .and_then(|(session, info)| self.publish_bootstrap(&permit, session, info));
        permit
            .finish(result)
            .map(|(session, info)| (info.session_id, session))
    }
}

fn allocated_remote_session_id(session_id: u64, next_id: u64) -> bool {
    session_id > 0 && session_id < next_id
}

fn remote_session(state: &RemoteState, session_id: u64) -> Result<Arc<RemoteSession>, String> {
    let session = find_remote_session(state, session_id)?
        .ok_or_else(|| "remote session not found".to_string())?;
    session.resources.ensure_active()?;
    Ok(session)
}

fn find_remote_session(
    state: &RemoteState,
    session_id: u64,
) -> Result<Option<Arc<RemoteSession>>, String> {
    Ok(state
        .sessions
        .lock()
        .map_err(|_| "remote session state is poisoned")?
        .get(&session_id)
        .cloned())
}

fn close_registered_owner<T>(
    registry: &Mutex<HashMap<u64, Arc<T>>>,
    id: u64,
    owner: Option<Arc<T>>,
    close: impl FnOnce(&T) -> Result<(), String>,
) -> Result<(), String> {
    let Some(owner) = owner else {
        return Ok(());
    };
    close(&owner)?;
    let removed = {
        let mut registry = registry
            .lock()
            .map_err(|_| "remote session state is poisoned")?;
        if registry
            .get(&id)
            .is_some_and(|current| Arc::ptr_eq(current, &owner))
        {
            registry.remove(&id)
        } else {
            None
        }
    };
    drop(removed);
    Ok(())
}

async fn remote_request_for_session(
    session: Arc<RemoteSession>,
    request: RemoteRequest,
) -> Result<RemoteResponse, String> {
    tauri::async_runtime::spawn_blocking(move || session.request(&request))
        .await
        .map_err(|error| format!("remote request task failed: {error}"))?
}

fn response_result(response: RemoteResponse) -> Result<serde_json::Value, String> {
    if response.ok {
        Ok(response.result.unwrap_or(serde_json::Value::Null))
    } else {
        Err(response_error(response))
    }
}

fn request_header_u64(request: &tauri::ipc::Request, name: &str) -> Result<u64, String> {
    request
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| format!("remote_pty_write: missing {name} header"))
}

async fn remote_watch_request(
    state: &RemoteState,
    session_id: u64,
    method: &str,
    paths: Vec<String>,
) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let request = RemoteRequest {
        protocol: PROTOCOL_VERSION,
        id: state.next_request_id(if method == METHOD_WATCH_ADD {
            "watch-add"
        } else {
            "watch-remove"
        }),
        method: method.to_string(),
        params: serde_json::json!({ "paths": paths }),
    };
    response_result(
        remote_request_for_session(remote_session(state, session_id)?, request).await?,
    )?;
    Ok(())
}

async fn remote_watch_tree_request(
    state: &RemoteState,
    session_id: u64,
    method: &str,
    root: String,
) -> Result<(), String> {
    let request = RemoteRequest {
        protocol: PROTOCOL_VERSION,
        id: state.next_request_id(if method == METHOD_WATCH_TREE_ADD {
            "watch-tree-add"
        } else {
            "watch-tree-remove"
        }),
        method: method.to_string(),
        params: serde_json::json!({ "root": root }),
    };
    response_result(
        remote_request_for_session(remote_session(state, session_id)?, request).await?,
    )?;
    Ok(())
}

#[tauri::command]
pub async fn remote_close(state: State<'_, RemoteState>, session_id: u64) -> Result<(), String> {
    let owner = find_remote_session(&state, session_id)?;
    let bootstrap = state.bootstrap.clone();
    let captured = bootstrap
        .owners
        .lock()
        .map_err(|_| "remote bootstrap state is poisoned")?
        .get(&session_id)
        .cloned();
    if let Some(captured) = &captured {
        captured.retire();
    } else if let Some(owner) = &owner {
        owner.resources.retired.store(true, Ordering::Release);
        owner.routing.fail_all("remote SSH session closed");
    }
    let registry = state.sessions.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(captured) = captured {
            captured.cleanup(Instant::now() + REMOTE_PROCESS_STOP_TIMEOUT)?;
            bootstrap.remove(&captured);
            Ok(())
        } else {
            close_registered_owner(&registry, session_id, owner, RemoteSession::close)
        }
    })
    .await
    .map_err(|_| "remote close task failed".to_string())?
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SshPingResult {
    pub host: String,
    pub port: u16,
    pub online: bool,
    #[serde(rename = "latencyMs")]
    pub latency_ms: Option<u64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SshServerMetrics {
    #[serde(rename = "osName")]
    pub os_name: String,
    #[serde(rename = "cpuPercent")]
    pub cpu_percent: f32,
    #[serde(rename = "memUsedBytes")]
    pub mem_used_bytes: u64,
    #[serde(rename = "memTotalBytes")]
    pub mem_total_bytes: u64,
    #[serde(rename = "diskUsedBytes")]
    pub disk_used_bytes: u64,
    #[serde(rename = "diskTotalBytes")]
    pub disk_total_bytes: u64,
    #[serde(rename = "netRxBytes")]
    pub net_rx_bytes: u64,
    #[serde(rename = "netTxBytes")]
    pub net_tx_bytes: u64,
    #[serde(rename = "tcpConnections")]
    pub tcp_connections: u32,
    #[serde(rename = "usersCount")]
    pub users_count: u32,
    #[serde(rename = "loadAvg")]
    pub load_avg: Vec<f32>,
    #[serde(rename = "pingMs")]
    pub ping_ms: Option<u64>,
}

pub const METRICS_PROBE_SCRIPT: &str = r#"sh -c '
os=$(grep -oP "(?<=PRETTY_NAME=).*" /etc/os-release 2>/dev/null | tr -d "\"" || uname -sr)
[ -z "$os" ] && os=$(uname -sr)
load=$(cat /proc/loadavg 2>/dev/null | awk "{print \$1,\$2,\$3}")
mem=$(cat /proc/meminfo 2>/dev/null | awk "/MemTotal/{t=\$2} /MemAvailable/{a=\$2} END{print t, a}")
disk=$(df -k / 2>/dev/null | tail -1 | awk "{print \$2,\$3}")
tcp=$(grep -c "^[0-9 ]*:" /proc/net/tcp 2>/dev/null || ss -t -a 2>/dev/null | wc -l)
users=$(who 2>/dev/null | wc -l)
net=$(cat /proc/net/dev 2>/dev/null | awk "NR>2 {rx+=\$2; tx+=\$10} END{print rx, tx}")
stat=$(cat /proc/stat 2>/dev/null | head -1 | awk "{print \$2,\$3,\$4,\$5,\$6,\$7,\$8}")
echo "VOKTTY_METRICS|$os|$load|$mem|$disk|$tcp|$users|$net|$stat"
'"#;

pub fn parse_metrics_line(line: &str, ping_ms: Option<u64>) -> Option<SshServerMetrics> {
    let raw = line.trim();
    let marker = "VOKTTY_METRICS|";
    let idx = raw.find(marker)?;
    let payload = &raw[idx + marker.len()..];

    let parts: Vec<&str> = payload.split('|').collect();
    if parts.len() < 8 {
        return None;
    }

    let os_name = if parts[0].trim().is_empty() {
        "Linux".to_string()
    } else {
        parts[0].trim().to_string()
    };

    let load_avg: Vec<f32> = parts[1]
        .split_whitespace()
        .filter_map(|s| s.parse::<f32>().ok())
        .collect();

    let mem_parts: Vec<u64> = parts[2]
        .split_whitespace()
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    let (mem_total_bytes, mem_used_bytes) = if mem_parts.len() >= 2 {
        let total = mem_parts[0] * 1024;
        let avail = mem_parts[1] * 1024;
        (total, total.saturating_sub(avail))
    } else {
        (0, 0)
    };

    let disk_parts: Vec<u64> = parts[3]
        .split_whitespace()
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    let (disk_total_bytes, disk_used_bytes) = if disk_parts.len() >= 2 {
        (disk_parts[0] * 1024, disk_parts[1] * 1024)
    } else {
        (0, 0)
    };

    let tcp_connections = parts[4].trim().parse::<u32>().unwrap_or(0);
    let users_count = parts[5].trim().parse::<u32>().unwrap_or(0);

    let net_parts: Vec<u64> = parts[6]
        .split_whitespace()
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    let (net_rx_bytes, net_tx_bytes) = if net_parts.len() >= 2 {
        (net_parts[0], net_parts[1])
    } else {
        (0, 0)
    };

    let stat_parts: Vec<f32> = parts[7]
        .split_whitespace()
        .filter_map(|s| s.parse::<f32>().ok())
        .collect();
    let cpu_percent = if stat_parts.len() >= 4 {
        let user = stat_parts[0];
        let nice = stat_parts[1];
        let system = stat_parts[2];
        let idle = stat_parts[3];
        let iowait = stat_parts.get(4).copied().unwrap_or(0.0);
        let irq = stat_parts.get(5).copied().unwrap_or(0.0);
        let softirq = stat_parts.get(6).copied().unwrap_or(0.0);
        let total_idle = idle + iowait;
        let total_busy = user + nice + system + irq + softirq;
        let total = total_idle + total_busy;
        if total > 0.0 {
            ((total_busy / total) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    Some(SshServerMetrics {
        os_name,
        cpu_percent,
        mem_used_bytes,
        mem_total_bytes,
        disk_used_bytes,
        disk_total_bytes,
        net_rx_bytes,
        net_tx_bytes,
        tcp_connections,
        users_count,
        load_avg,
        ping_ms,
    })
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMultiplexerSession {
    pub name: String,
    pub windows_count: u32,
    pub attached_count: u32,
    pub created_at: Option<u64>,
    pub last_activity: Option<u64>,
    pub is_attached: bool,
    pub multiplexer: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RemoteMultiplexerProbe {
    pub supported: bool,
    pub multiplexer: Option<String>,
    pub sessions: Vec<RemoteMultiplexerSession>,
}

pub const MULTIPLEXER_PROBE_SCRIPT: &str = r#"sh -c '
if command -v tmux >/dev/null 2>&1; then
    printf "VOKTTY_MUX|tmux\n"
    tmux list-sessions -F "VOKTTY_SES|#{session_name}|#{session_windows}|#{session_attached}|#{session_created}|#{session_activity}" 2>/dev/null || true
elif command -v screen >/dev/null 2>&1; then
    printf "VOKTTY_MUX|screen\n"
    screen -ls 2>/dev/null | grep -E "^[[:space:]]*[0-9]+\." | while read -r line; do
        name=$(echo "$line" | awk "{print \$1}" | cut -d"." -f2-)
        [ -z "$name" ] && name=$(echo "$line" | awk "{print \$1}")
        att=0
        echo "$line" | grep -qi "Attached" && att=1
        printf "VOKTTY_SES|%s|1|%d|0|0\n" "$name" "$att"
    done || true
else
    printf "VOKTTY_MUX|none\n"
fi
'"#;

pub fn parse_multiplexer_probe(output: &str) -> RemoteMultiplexerProbe {
    let mut multiplexer = None;
    let mut sessions = Vec::new();

    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(mux_type) = trimmed.strip_prefix("VOKTTY_MUX|") {
            let clean = mux_type.trim();
            if clean != "none" && !clean.is_empty() {
                multiplexer = Some(clean.to_string());
            }
        } else if let Some(ses_payload) = trimmed.strip_prefix("VOKTTY_SES|") {
            let parts: Vec<&str> = ses_payload.split('|').collect();
            if parts.is_empty() || parts[0].trim().is_empty() {
                continue;
            }
            let name = parts[0].trim().to_string();
            let windows_count = parts
                .get(1)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(1);
            let attached_count = parts
                .get(2)
                .and_then(|s| s.parse::<u32>().ok())
                .unwrap_or(0);
            let created_at = parts
                .get(3)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|v| *v > 0);
            let last_activity = parts
                .get(4)
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|v| *v > 0);
            let is_attached = attached_count > 0;
            let mux = multiplexer.clone().unwrap_or_else(|| "tmux".to_string());

            sessions.push(RemoteMultiplexerSession {
                name,
                windows_count,
                attached_count,
                created_at,
                last_activity,
                is_attached,
                multiplexer: mux,
            });
        }
    }

    RemoteMultiplexerProbe {
        supported: multiplexer.is_some(),
        multiplexer,
        sessions,
    }
}

#[tauri::command]
pub async fn ssh_ping(host: String, port: Option<u16>) -> Result<SshPingResult, String> {
    let p = port.unwrap_or(22);
    let host_clone = host.clone();

    tokio::task::spawn_blocking(move || {
        let target = format!("{}:{}", host_clone.trim(), p);
        let start = std::time::Instant::now();
        let timeout = std::time::Duration::from_millis(1500);

        use std::net::ToSocketAddrs;
        let addrs: Vec<_> = match target.to_socket_addrs() {
            Ok(iter) => iter.collect(),
            Err(e) => {
                return Ok(SshPingResult {
                    host: host_clone,
                    port: p,
                    online: false,
                    latency_ms: None,
                    error: Some(e.to_string()),
                });
            }
        };

        for addr in addrs {
            if std::net::TcpStream::connect_timeout(&addr, timeout).is_ok() {
                let latency_ms = start.elapsed().as_millis() as u64;
                return Ok(SshPingResult {
                    host: host_clone,
                    port: p,
                    online: true,
                    latency_ms: Some(latency_ms),
                    error: None,
                });
            }
        }

        Ok(SshPingResult {
            host: host_clone,
            port: p,
            online: false,
            latency_ms: None,
            error: Some("Host unreachable or port closed".to_string()),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn ssh_fetch_metrics(
    app: AppHandle,
    state: State<'_, RemoteState>,
    connection: RemoteSshConnection,
) -> Result<SshServerMetrics, String> {
    validate_connection(&connection)?;
    let conn_clone = connection.clone();
    let state = state.inner().clone();

    let permit = state.reserve_bootstrap(&connection)?;
    run_bootstrap_task(permit, move |permit| {
        let p = conn_clone.port.unwrap_or(22);
        let target = format!("{}:{}", conn_clone.host.trim(), p);
        let start = std::time::Instant::now();
        let timeout = std::time::Duration::from_millis(1500);

        use std::net::ToSocketAddrs;
        let mut ping_ms = None;
        if let Ok(addrs) = target.to_socket_addrs() {
            for addr in addrs {
                if std::net::TcpStream::connect_timeout(&addr, timeout).is_ok() {
                    ping_ms = Some(start.elapsed().as_millis() as u64);
                    break;
                }
            }
        }

        permit.prepare()?;
        let askpass = Arc::new(connection_askpass(
            &app,
            &state,
            Some(&connection),
            auth::Interaction::Background,
        )?);
        *permit
            .owner
            .askpass
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(askpass.clone());
        let output =
            run_ssh_capture_with_askpass(&conn_clone, METRICS_PROBE_SCRIPT, &askpass, permit)?;
        parse_metrics_line(&output, ping_ms)
            .ok_or_else(|| "Failed to parse remote server metrics".to_string())
    })
    .await
}

#[tauri::command]
pub async fn ssh_upload_files(
    app: AppHandle,
    state: State<'_, RemoteState>,
    connection: RemoteSshConnection,
    sources: Vec<String>,
    dest_dir: String,
) -> Result<(), String> {
    validate_connection(&connection)?;
    if sources.is_empty() {
        return Ok(());
    }
    let state = state.inner().clone();

    tokio::task::spawn_blocking(move || {
        let askpass = start_ssh_askpass_with_conn(&app, &state, Some(&connection))?;
        let mut cmd = std::process::Command::new("scp");
        cmd.arg("-r");
        let user_extra = connection
            .extra_args
            .as_deref()
            .map(parse_extra_args)
            .unwrap_or_default();

        if !has_ssh_option(&user_extra, "BatchMode") {
            cmd.arg("-o").arg("BatchMode=no");
        }
        if !has_ssh_option(&user_extra, "ServerAliveInterval") {
            cmd.arg("-o").arg("ServerAliveInterval=15");
        }
        if !has_ssh_option(&user_extra, "ServerAliveCountMax") {
            cmd.arg("-o").arg("ServerAliveCountMax=3");
        }
        if !has_ssh_option(&user_extra, "StrictHostKeyChecking") {
            cmd.arg("-o").arg("StrictHostKeyChecking=ask");
        }

        if let Some(port) = connection.port.filter(|p| *p != 22) {
            cmd.arg("-P").arg(port.to_string());
        }

        if let Some(identity_file) = connection
            .identity_file
            .as_deref()
            .filter(|p| !p.trim().is_empty())
        {
            cmd.arg("-i").arg(expand_tilde(identity_file));
        }

        crate::modules::ssh_proxy::configure_proxy(&mut cmd, &connection);
        cmd.args(authentication_args(&connection, &user_extra));
        for arg in user_extra {
            cmd.arg(arg);
        }

        for source in &sources {
            cmd.arg(source);
        }

        let dest_host = ssh_destination(&connection);
        let clean_dest = dest_dir.replace('\\', "/");
        cmd.arg(format!("{}:{}", dest_host, clean_dest));

        askpass.configure(&mut cmd)?;
        crate::modules::proc::hide_console(&mut cmd);
        let output = cmd
            .output()
            .map_err(|e| format!("Failed to execute scp: {e}"))?;

        if !output.status.success() {
            return Err(command_error(&output.stderr));
        }

        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn ssh_download_files(
    app: AppHandle,
    state: State<'_, RemoteState>,
    connection: RemoteSshConnection,
    remote_sources: Vec<String>,
    local_dest_dir: String,
) -> Result<(), String> {
    validate_connection(&connection)?;
    if remote_sources.is_empty() {
        return Ok(());
    }
    let state = state.inner().clone();

    tokio::task::spawn_blocking(move || {
        let askpass = start_ssh_askpass_with_conn(&app, &state, Some(&connection))?;
        let mut cmd = std::process::Command::new("scp");
        cmd.arg("-r");
        cmd.arg("-o").arg("BatchMode=no");
        cmd.arg("-o").arg("ServerAliveInterval=15");
        cmd.arg("-o").arg("ServerAliveCountMax=3");
        cmd.arg("-o").arg("StrictHostKeyChecking=ask");

        if let Some(port) = connection.port.filter(|p| *p != 22) {
            cmd.arg("-P").arg(port.to_string());
        }

        if let Some(identity_file) = connection
            .identity_file
            .as_deref()
            .filter(|p| !p.trim().is_empty())
        {
            cmd.arg("-i").arg(expand_tilde(identity_file));
        }

        let user_extra = connection.extra_args.as_deref().map(parse_extra_args).unwrap_or_default();
        crate::modules::ssh_proxy::configure_proxy(&mut cmd, &connection);
        cmd.args(authentication_args(&connection, &user_extra));
        cmd.args(user_extra);

        let dest_host = ssh_destination(&connection);
        for source in &remote_sources {
            let clean_src = source.replace('\\', "/");
            cmd.arg(format!("{}:{}", dest_host, clean_src));
        }

        cmd.arg(&local_dest_dir);

        askpass.configure(&mut cmd)?;
        crate::modules::proc::hide_console(&mut cmd);
        let output = cmd
            .output()
            .map_err(|e| format!("Failed to execute scp: {e}"))?;

        if !output.status.success() {
            return Err(command_error(&output.stderr));
        }

        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn ssh_list_multiplexer_sessions(
    app: AppHandle,
    state: State<'_, RemoteState>,
    connection: RemoteSshConnection,
) -> Result<RemoteMultiplexerProbe, String> {
    validate_connection(&connection)?;
    let conn_clone = connection.clone();
    let state = state.inner().clone();

    let permit = state.reserve_bootstrap(&connection)?;
    run_bootstrap_task(permit, move |permit| {
        permit.prepare()?;
        let askpass = Arc::new(start_ssh_askpass_with_conn(
            &app,
            &state,
            Some(&connection),
        )?);
        *permit
            .owner
            .askpass
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(askpass.clone());
        let output =
            run_ssh_capture_with_askpass(&conn_clone, MULTIPLEXER_PROBE_SCRIPT, &askpass, permit)?;
        Ok(parse_multiplexer_probe(&output))
    })
    .await
}

#[tauri::command]
pub fn host_local_metrics() -> Result<SshServerMetrics, String> {
    #[cfg(windows)]
    {
        let (mem_total_bytes, mem_used_bytes) = get_windows_memory();
        let (disk_total_bytes, disk_used_bytes) = get_windows_disk();
        let cpu_percent = get_windows_cpu();

        Ok(SshServerMetrics {
            os_name: "Windows Local".to_string(),
            cpu_percent,
            mem_used_bytes,
            mem_total_bytes,
            disk_used_bytes,
            disk_total_bytes,
            net_rx_bytes: 0,
            net_tx_bytes: 0,
            tcp_connections: 0,
            users_count: 1,
            load_avg: vec![],
            ping_ms: Some(0),
        })
    }

    #[cfg(target_os = "linux")]
    {
        let output = match std::process::Command::new("sh")
            .arg("-c")
            .arg(METRICS_PROBE_SCRIPT)
            .output()
        {
            Ok(out) => String::from_utf8_lossy(&out.stdout).into_owned(),
            Err(_) => String::new(),
        };
        if let Some(metrics) = parse_metrics_line(&output, Some(0)) {
            return Ok(metrics);
        }
        Ok(SshServerMetrics {
            os_name: "Linux Local".to_string(),
            cpu_percent: 0.0,
            mem_used_bytes: 0,
            mem_total_bytes: 0,
            disk_used_bytes: 0,
            disk_total_bytes: 0,
            net_rx_bytes: 0,
            net_tx_bytes: 0,
            tcp_connections: 0,
            users_count: 1,
            load_avg: vec![],
            ping_ms: Some(0),
        })
    }

    #[cfg(target_os = "macos")]
    {
        Ok(SshServerMetrics {
            os_name: "macOS Local".to_string(),
            cpu_percent: 0.0,
            mem_used_bytes: 0,
            mem_total_bytes: 0,
            disk_used_bytes: 0,
            disk_total_bytes: 0,
            net_rx_bytes: 0,
            net_tx_bytes: 0,
            tcp_connections: 0,
            users_count: 1,
            load_avg: vec![],
            ping_ms: Some(0),
        })
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Ok(SshServerMetrics {
            os_name: "Android Local".to_string(),
            cpu_percent: 0.0,
            mem_used_bytes: 0,
            mem_total_bytes: 0,
            disk_used_bytes: 0,
            disk_total_bytes: 0,
            net_rx_bytes: 0,
            net_tx_bytes: 0,
            tcp_connections: 0,
            users_count: 1,
            load_avg: vec![],
            ping_ms: Some(0),
        })
    }
}

#[cfg(windows)]
fn get_windows_memory() -> (u64, u64) {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }
    extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }
    let mut stat = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    unsafe {
        if GlobalMemoryStatusEx(&mut stat) != 0 {
            let total = stat.ull_total_phys;
            let used = total.saturating_sub(stat.ull_avail_phys);
            return (total, used);
        }
    }
    (0, 0)
}

#[cfg(windows)]
fn get_windows_disk() -> (u64, u64) {
    extern "system" {
        fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }
    let path: Vec<u16> = "C:\\\0".encode_utf16().collect();
    let mut free: u64 = 0;
    let mut total: u64 = 0;
    unsafe {
        if GetDiskFreeSpaceExW(path.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) != 0 {
            let used = total.saturating_sub(free);
            return (total, used);
        }
    }
    (0, 0)
}

#[cfg(windows)]
fn get_windows_cpu() -> f32 {
    extern "system" {
        fn GetSystemTimes(
            lp_idle_time: *mut u64,
            lp_kernel_time: *mut u64,
            lp_user_time: *mut u64,
        ) -> i32;
    }
    static LAST_SAMPLE: std::sync::Mutex<Option<(u64, u64, u64)>> = std::sync::Mutex::new(None);

    let mut idle: u64 = 0;
    let mut kernel: u64 = 0;
    let mut user: u64 = 0;

    unsafe {
        if GetSystemTimes(&mut idle, &mut kernel, &mut user) == 0 {
            return 0.0;
        }
    }

    let mut guard = match LAST_SAMPLE.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    };

    if let Some((prev_idle, prev_kernel, prev_user)) = *guard {
        let idle_diff = idle.saturating_sub(prev_idle);
        let kernel_diff = kernel.saturating_sub(prev_kernel);
        let user_diff = user.saturating_sub(prev_user);
        let total_sys = kernel_diff + user_diff;

        *guard = Some((idle, kernel, user));

        if total_sys > 0 {
            let busy = total_sys.saturating_sub(idle_diff);
            return ((busy as f32 / total_sys as f32) * 100.0).clamp(0.0, 100.0);
        }
    } else {
        *guard = Some((idle, kernel, user));
    }
    0.0
}

pub(crate) fn validate_connection(connection: &RemoteSshConnection) -> Result<(), String> {
    if let Some(proxy) = connection.proxy.as_ref().filter(|p| p.enabled) {
        crate::modules::ssh_proxy::build_proxy_command(proxy)?;
        if !connection.host.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:".contains(c)) {
            return Err("Invalid SSH proxy destination".into());
        }
    }
    if connection.host.trim().is_empty()
        || has_control_or_space(&connection.host)
        || connection.host.trim().starts_with('-')
    {
        return Err("SSH host is invalid".to_string());
    }
    if connection
        .user
        .as_deref()
        .is_some_and(|user| has_control_or_space(user) || user.starts_with('-'))
    {
        return Err("SSH user is invalid".to_string());
    }
    if let Some(extra_args) = connection.extra_args.as_deref() {
        validate_extra_args(extra_args)?;
    }
    if connection
        .extra_args
        .as_deref()
        .is_some_and(|args| args.chars().any(char::is_control))
    {
        return Err("SSH arguments contain control characters".to_string());
    }
    if connection
        .initial_directory
        .as_deref()
        .is_some_and(|path| path.chars().any(char::is_control))
    {
        return Err("SSH initial directory contains control characters".to_string());
    }
    Ok(())
}

/// ssh options that take a value, and flags that do not. Anything else, and
/// every positional word, is refused: extra arguments are placed before the
/// destination, so a stray word would become the host to connect to.
const SSH_FLAGS_WITH_VALUE: &[char] = &[
    'B', 'b', 'c', 'D', 'e', 'F', 'I', 'i', 'J', 'L', 'l', 'm', 'o', 'p', 'R', 'S',
];
const SSH_FLAGS_WITHOUT_VALUE: &[char] = &[
    '4', '6', 'A', 'a', 'C', 'g', 'K', 'k', 'q', 'v', 'X', 'x', 'Y', 'y',
];
/// `-o` keys that change what the helper connection runs or how it is framed.
const SSH_FORBIDDEN_OPTIONS: &[&str] = &[
    "remotecommand",
    "requesttty",
    "sessiontype",
    "permitlocalcommand",
    "localcommand",
    "forkafterauthentication",
    "stdinnull",
];

pub(crate) fn validate_extra_args(extra_args: &str) -> Result<(), String> {
    let tokens = parse_extra_args(extra_args);
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        index += 1;
        let Some(flags) = token.strip_prefix('-').filter(|flags| !flags.is_empty()) else {
            return Err(format!("SSH argument {token:?} is not an option"));
        };
        for (position, flag) in flags.char_indices() {
            if SSH_FLAGS_WITHOUT_VALUE.contains(&flag) {
                continue;
            }
            if !SSH_FLAGS_WITH_VALUE.contains(&flag) {
                return Err(format!("SSH option -{flag} is not allowed"));
            }
            let attached = &flags[position + flag.len_utf8()..];
            let argument = if attached.is_empty() {
                let next = tokens
                    .get(index)
                    .ok_or_else(|| format!("SSH option -{flag} needs a value"))?;
                index += 1;
                next.as_str()
            } else {
                attached
            };
            if flag == 'o' {
                let key = argument
                    .split(|c: char| c == '=' || c.is_whitespace())
                    .next()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                if SSH_FORBIDDEN_OPTIONS.contains(&key.as_str()) {
                    return Err(format!("SSH option {key} is not allowed"));
                }
            }
            break;
        }
    }
    Ok(())
}
fn has_control_or_space(value: &str) -> bool {
    value
        .chars()
        .any(|char| char.is_control() || char.is_whitespace())
}

pub fn parse_extra_args(extra_args: &str) -> Vec<String> {
    shlex::split(extra_args)
        .unwrap_or_else(|| extra_args.split_whitespace().map(str::to_string).collect())
}

pub fn has_ssh_option(args: &[String], opt_name: &str) -> bool {
    let opt_lower = opt_name.to_lowercase();
    let prefix = format!("{}=", opt_lower);
    for (i, arg) in args.iter().enumerate() {
        let lower = arg.to_lowercase();
        if lower.starts_with(&prefix) {
            return true;
        }
        if lower == "-o" {
            if let Some(next) = args.get(i + 1) {
                if next.to_lowercase().starts_with(&prefix) {
                    return true;
                }
            }
        }
    }
    false
}

pub fn expand_tilde(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
        if let Some(home) = dirs::home_dir() {
            let rest = &trimmed[2..];
            return format!("{}/{}", home.to_string_lossy().replace('\\', "/"), rest);
        }
    }
    trimmed.to_string()
}

fn ssh_destination(connection: &RemoteSshConnection) -> String {
    match connection.user.as_deref().filter(|user| !user.is_empty()) {
        Some(user) => format!("{user}@{}", connection.host.trim()),
        None => connection.host.trim().to_string(),
    }
}

fn authentication_args(connection: &RemoteSshConnection, user_extra: &[String]) -> Vec<String> {
    let mut args = Vec::new();
    if connection.auth_type.as_deref() == Some("key")
        && connection.identity_file.as_deref().is_some_and(|path| !path.trim().is_empty())
        && !has_ssh_option(user_extra, "IdentitiesOnly")
    {
        args.extend(["-o".to_string(), "IdentitiesOnly=yes".to_string()]);
    }
    if connection.auth_type.as_deref() == Some("password") {
        if !has_ssh_option(user_extra, "PreferredAuthentications") {
            args.extend([
                "-o".to_string(),
                "PreferredAuthentications=password,keyboard-interactive".to_string(),
            ]);
        }
    } else if connection.auth_type.as_deref() == Some("key")
        && !has_ssh_option(user_extra, "PreferredAuthentications")
    {
        args.extend([
            "-o".to_string(),
            "PreferredAuthentications=publickey".to_string(),
        ]);
    }

    if let Some(proxy) = &connection.proxy {
        if proxy.enabled
            && !proxy.host.trim().is_empty()
            && proxy.port > 0
            && !has_ssh_option(user_extra, "ProxyCommand")
        {
            let proxy_cmd = crate::modules::ssh_proxy::build_proxy_command(proxy)
                .unwrap_or_else(|_| "false".to_string());
            args.extend(["-o".to_string(), format!("ProxyCommand={proxy_cmd}")]);
        }
    }
    args
}

pub(crate) fn ssh_args(connection: &RemoteSshConnection) -> Vec<String> {
    let mut args = vec!["-T".to_string()];
    let user_extra = connection
        .extra_args
        .as_deref()
        .map(parse_extra_args)
        .unwrap_or_default();

    if !has_ssh_option(&user_extra, "BatchMode") {
        args.extend(["-o".to_string(), "BatchMode=no".to_string()]);
    }
    if !has_ssh_option(&user_extra, "ServerAliveInterval") {
        args.extend(["-o".to_string(), "ServerAliveInterval=15".to_string()]);
    }
    if !has_ssh_option(&user_extra, "ServerAliveCountMax") {
        args.extend(["-o".to_string(), "ServerAliveCountMax=3".to_string()]);
    }
    if !has_ssh_option(&user_extra, "TCPKeepAlive") {
        args.extend(["-o".to_string(), "TCPKeepAlive=yes".to_string()]);
    }
    if !has_ssh_option(&user_extra, "ConnectTimeout") {
        args.extend(["-o".to_string(), "ConnectTimeout=10".to_string()]);
    }
    if !has_ssh_option(&user_extra, "StrictHostKeyChecking") {
        args.extend(["-o".to_string(), "StrictHostKeyChecking=ask".to_string()]);
    }

    if let Some(port) = connection.port.filter(|port| *port != 22) {
        args.extend(["-p".to_string(), port.to_string()]);
    }
    if let Some(identity_file) = connection
        .identity_file
        .as_deref()
        .filter(|path| !path.trim().is_empty())
    {
        args.extend(["-i".to_string(), expand_tilde(identity_file)]);
    }

    args.extend(authentication_args(connection, &user_extra));
    args.extend(user_extra);
    // Everything after `--` is the destination, never an option.
    args.push("--".to_string());
    args.push(ssh_destination(connection));
    args
}

/// Mirrors the remote port locally when it is free so pages that hard-code
/// `localhost:<port>` (absolute URLs, hot reload sockets) keep working;
/// otherwise any free loopback port. Privileged ports are never requested.
fn pick_tunnel_local_port(preferred: Option<u16>) -> Result<u16, String> {
    if let Some(port) = preferred.filter(|port| *port >= 1024) {
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return Ok(port);
        }
    }
    allocate_loopback_port()
}

fn allocate_loopback_port() -> Result<u16, String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|error| format!("could not allocate a local tunnel port: {error}"))?;
    listener
        .local_addr()
        .map(|address| address.port())
        .map_err(|error| format!("could not read allocated tunnel port: {error}"))
}

fn build_tunnel_ssh_args(
    connection: &RemoteSshConnection,
    local_port: u16,
    remote_port: u16,
) -> Result<Vec<String>, String> {
    if local_port == 0 || remote_port == 0 {
        return Err("tunnel ports must be greater than zero".to_string());
    }

    let mut args = ssh_args(connection);
    let destination = args
        .pop()
        .ok_or_else(|| "SSH destination is missing".to_string())?;
    args.pop();
    args.extend([
        "-N".to_string(),
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        "-L".to_string(),
        format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}"),
        "--".to_string(),
        destination,
    ]);
    Ok(args)
}

fn read_capped(mut stream: impl Read, reject_overflow: bool) -> Result<Vec<u8>, String> {
    let mut result = Vec::new();
    let mut overflow = false;
    let mut buffer = [0u8; 4096];
    loop {
        let count = match stream.read(&mut buffer) {
            Ok(count) => count,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("could not read SSH command output".to_string()),
        };
        if count == 0 {
            break;
        }
        let remaining = 65_536usize.saturating_sub(result.len());
        overflow |= count > remaining;
        result.extend_from_slice(&buffer[..count.min(remaining)]);
    }
    if overflow && reject_overflow {
        Err("SSH command output exceeded its size limit".to_string())
    } else {
        Ok(result)
    }
}

/// The bootstrap reservation is process-wide, so tests that take it must not
/// overlap: one test leaving cleanup pending would fail the next reservation.
#[cfg(test)]
fn bootstrap_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

#[cfg(test)]
fn command_output_with_timeout(
    command: &mut Command,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    let _guard = bootstrap_test_lock();
    let permit = reserve_global_bootstrap(&tests::connection())?;
    let result = command_output_with_timeout_owned(command, timeout, &permit);
    permit.finish(result)
}

fn command_output_with_timeout_owned(
    command: &mut Command,
    timeout: Duration,
    permit: &BootstrapPermit,
) -> Result<std::process::Output, String> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    capture_command_output(command, None, timeout, permit)
}

#[cfg(all(test, unix))]
fn command_output_with_stdin_timeout(
    command: &mut Command,
    input: &[u8],
    timeout: Duration,
) -> Result<std::process::Output, String> {
    let _guard = bootstrap_test_lock();
    let permit = reserve_global_bootstrap(&tests::connection())?;
    let result = command_output_with_stdin_timeout_owned(command, input, timeout, &permit);
    permit.finish(result)
}

fn command_output_with_stdin_timeout_owned(
    command: &mut Command,
    input: &[u8],
    timeout: Duration,
    permit: &BootstrapPermit,
) -> Result<std::process::Output, String> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    capture_command_output(command, Some(input), timeout, permit)
}

fn capture_command_output(
    command: &mut Command,
    input: Option<&[u8]>,
    timeout: Duration,
    permit: &BootstrapPermit,
) -> Result<std::process::Output, String> {
    permit.spawn(command, "could not start SSH command")?;
    let started = Instant::now();
    let result = (|| {
        let (stdout, stderr, stdin) = {
            let mut child = permit
                .owner
                .child
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let child = child.as_mut().ok_or(CLEANUP_PENDING)?;
            let stdout = child.stdout.take().ok_or("SSH stdout unavailable")?;
            let stderr = child.stderr.take().ok_or("SSH stderr unavailable")?;
            let stdin = if input.is_some() {
                Some(child.stdin.take().ok_or("SSH stdin unavailable")?)
            } else {
                None
            };
            (stdout, stderr, stdin)
        };
        permit
            .owner
            .spawn_worker("voktty-ssh-stdout", 1, move || read_capped(stdout, true))?;
        permit
            .owner
            .spawn_worker("voktty-ssh-stderr", 2, move || read_capped(stderr, false))?;
        if let (Some(input), Some(mut stdin)) = (input, stdin) {
            let input = input.to_vec();
            permit.owner.spawn_worker("voktty-ssh-input", 0, move || {
                stdin
                    .write_all(&input)
                    .map_err(|error| format!("could not write SSH input: {error}"))?;
                Ok(Vec::new())
            })?;
        }
        let status = loop {
            permit.owner.ensure_active()?;
            let status = permit
                .owner
                .child
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_mut()
                .ok_or(CLEANUP_PENDING)?
                .try_wait()
                .map_err(|error| format!("could not wait for SSH command: {error}"))?;
            if let Some(status) = status {
                break status;
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                return Err(format!(
                    "SSH command timed out after {} seconds",
                    timeout.as_secs()
                ));
            }
            std::thread::sleep(remaining.min(Duration::from_millis(20)));
        };
        let outputs = permit
            .owner
            .take_outputs(Instant::now() + REMOTE_PROCESS_STOP_TIMEOUT)?;
        permit.owner.ensure_active()?;
        permit
            .owner
            .child
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        for (stream, output) in outputs {
            if stream == 1 {
                stdout = output;
            } else if stream == 2 {
                stderr = output;
            }
        }
        Ok(std::process::Output {
            status,
            stdout,
            stderr,
        })
    })();
    if let Err(error) = &result {
        let deadline = if error == CLEANUP_PENDING {
            Instant::now()
        } else {
            Instant::now() + REMOTE_PROCESS_STOP_TIMEOUT
        };
        if permit.owner.rollback_stage(deadline).is_err() {
            permit.owner.retire();
            return Err(CLEANUP_PENDING.to_string());
        }
    }
    result
}

pub fn run_ssh_capture(
    connection: &RemoteSshConnection,
    remote_command: &str,
) -> Result<String, String> {
    let permit = reserve_global_bootstrap(connection)?;
    let result = (|| {
        let mut command = Command::new("ssh");
        crate::modules::ssh_proxy::configure_proxy(&mut command, connection);
        command
            .arg("-o")
            .arg("BatchMode=yes")
            .args(ssh_args(connection))
            .arg(remote_command);
        crate::modules::proc::hide_console(&mut command);
        let output =
            command_output_with_timeout_owned(&mut command, Duration::from_secs(60), &permit)?;
        if !output.status.success() {
            return Err(command_error(&output.stderr));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    })();
    permit.finish(result)
}

fn run_ssh_capture_with_askpass(
    connection: &RemoteSshConnection,
    remote_command: &str,
    askpass: &Askpass,
    permit: &BootstrapPermit,
) -> Result<String, String> {
    run_ssh_capture_with_askpass_timeout(
        connection,
        remote_command,
        askpass,
        Duration::from_secs(180),
        permit,
    )
}

fn run_ssh_capture_with_askpass_timeout(
    connection: &RemoteSshConnection,
    remote_command: &str,
    askpass: &Askpass,
    timeout: Duration,
    permit: &BootstrapPermit,
) -> Result<String, String> {
    let mut command = Command::new("ssh");
    crate::modules::ssh_proxy::configure_proxy(&mut command, connection);
    command.args(ssh_args(connection)).arg(remote_command);
    askpass.configure(&mut command)?;
    crate::modules::proc::hide_console(&mut command);
    let output = command_output_with_timeout_owned(&mut command, timeout, permit)?;
    if !output.status.success() {
        return Err(command_error(&output.stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

struct HelperProbe {
    architecture: String,
    digest: Option<String>,
    shell_digest: Option<String>,
}

struct BundledHelper {
    bytes: Vec<u8>,
    digest: String,
}

fn probe_remote_helper(
    connection: &RemoteSshConnection,
    askpass: &Askpass,
    permit: &BootstrapPermit,
) -> Result<HelperProbe, String> {
    parse_helper_probe(&run_ssh_capture_with_askpass_timeout(
        connection,
        &probe_command(),
        askpass,
        Duration::from_secs(150),
        permit,
    )?)
}

fn parse_helper_probe(output: &str) -> Result<HelperProbe, String> {
    let line = output
        .lines()
        .rev()
        .map(str::trim)
        .find_map(|line| line.strip_prefix("VOKTTY_HELPER|"))
        .ok_or_else(|| "SSH did not return remote helper metadata".to_string())?;
    let mut fields = line.split('|');
    let architecture = fields
        .next()
        .ok_or_else(|| "remote helper metadata is malformed".to_string())?;
    let digest = fields
        .next()
        .ok_or_else(|| "remote helper metadata is malformed".to_string())?;
    let shell_digest = fields.next().unwrap_or("-");
    if !matches!(architecture, "x86_64" | "aarch64") {
        return Err(format!("unsupported Linux architecture: {architecture}"));
    }
    let digest = (digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| digest.to_ascii_lowercase());
    let shell_digest = (shell_digest.len() == 64
        && shell_digest.bytes().all(|byte| byte.is_ascii_hexdigit()))
    .then(|| shell_digest.to_ascii_lowercase());
    Ok(HelperProbe {
        architecture: architecture.to_string(),
        digest,
        shell_digest,
    })
}

fn helper_path(app: &AppHandle, architecture: &str) -> Result<PathBuf, String> {
    if let Ok(path) = std::env::var("VOKTTY_REMOTE_HELPER_PATH") {
        let pb = PathBuf::from(path);
        if pb.is_file() {
            return Ok(pb);
        }
    }

    let subpath = format!("{REMOTE_OS}-{architecture}/voktty-remote");
    let mut candidates: Vec<PathBuf> = Vec::new();

    // 1. Tauri resource directory (with and without "resources" wrapper directory)
    if let Ok(resource_dir) = app.path().resource_dir() {
        candidates.push(resource_dir.join("resources").join("remote").join(&subpath));
        candidates.push(resource_dir.join("remote").join(&subpath));
    }

    // 2. Current executable directory and ancestors (handles runner subfolders, portable, and custom installs)
    if let Ok(current_exe) = std::env::current_exe() {
        let mut curr = current_exe.parent();
        for _ in 0..5 {
            if let Some(dir) = curr {
                candidates.push(dir.join("resources").join("remote").join(&subpath));
                candidates.push(dir.join("remote").join(&subpath));
                candidates.push(
                    dir.join("src-tauri")
                        .join("resources")
                        .join("remote")
                        .join(&subpath),
                );
                curr = dir.parent();
            } else {
                break;
            }
        }
    }

    // 3. Cargo manifest dir (development / testing fallback)
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(manifest_dir.join("resources").join("remote").join(&subpath));
    candidates.push(
        manifest_dir
            .join("..")
            .join("src-tauri")
            .join("resources")
            .join("remote")
            .join(&subpath),
    );

    for path in &candidates {
        if path.is_file() {
            return Ok(path.clone());
        }
    }

    Err(format!(
        "remote helper binary 'voktty-remote' for {architecture} was not found on local system (checked resource directory and application paths)"
    ))
}

fn read_bundled_helper(helper_path: &Path, architecture: &str) -> Result<BundledHelper, String> {
    let bytes = fs::read(helper_path).map_err(|error| {
        format!(
            "remote helper is not bundled for {architecture}: {} ({error})",
            helper_path.display()
        )
    })?;
    let digest = hex::encode(Sha256::digest(&bytes));
    Ok(BundledHelper { bytes, digest })
}

fn get_bundled_helper(app: &AppHandle, architecture: &str) -> Result<BundledHelper, String> {
    if let Ok(path) = helper_path(app, architecture) {
        if let Ok(helper) = read_bundled_helper(&path, architecture) {
            return Ok(helper);
        }
    }
    if architecture == "x86_64" {
        let bytes = BUNDLED_LINUX_X86_64_HELPER.to_vec();
        let digest = hex::encode(Sha256::digest(&bytes));
        return Ok(BundledHelper { bytes, digest });
    }
    Err(format!(
        "remote helper binary 'voktty-remote' for {architecture} was not found on local system (checked resource directory, application paths, and embedded bundle)"
    ))
}

fn install_helper(
    connection: &RemoteSshConnection,
    helper: &BundledHelper,
    architecture: &str,
    askpass: &Askpass,
    permit: &BootstrapPermit,
) -> Result<(), String> {
    let encoded = base64::engine::general_purpose::STANDARD.encode(&helper.bytes);
    let command_line = install_command(architecture, &helper.digest);

    let mut command = Command::new("ssh");
    crate::modules::ssh_proxy::configure_proxy(&mut command, connection);
    command.args(ssh_args(connection)).arg(command_line);
    askpass.configure(&mut command)?;
    crate::modules::proc::hide_console(&mut command);
    let output = command_output_with_stdin_timeout_owned(
        &mut command,
        encoded.as_bytes(),
        Duration::from_secs(45),
        permit,
    )
    .map_err(|error| format!("could not upload remote helper: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(command_error(&output.stderr))
    }
}

fn normalize_script_lf(content: &str) -> String {
    content.replace("\r\n", "\n").replace('\r', "\n")
}

fn remote_shell_bundle() -> [(String, String); 6] {
    [
        ("bashrc".to_string(), normalize_script_lf(REMOTE_BASHRC)),
        (
            "zsh/.zshenv".to_string(),
            normalize_script_lf(REMOTE_ZSHENV),
        ),
        (
            "zsh/.zprofile".to_string(),
            normalize_script_lf(REMOTE_ZPROFILE),
        ),
        (
            "zsh/.zlogin".to_string(),
            normalize_script_lf(REMOTE_ZLOGIN),
        ),
        ("zsh/.zshrc".to_string(), normalize_script_lf(REMOTE_ZSHRC)),
        (
            "init.fish".to_string(),
            normalize_script_lf(REMOTE_FISH_INIT),
        ),
    ]
}

fn remote_shell_bundle_digest() -> String {
    let mut digest = Sha256::new();
    for (name, content) in remote_shell_bundle() {
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(content.as_bytes());
        digest.update([0]);
    }
    hex::encode(digest.finalize())
}

fn install_remote_shell_integration(
    connection: &RemoteSshConnection,
    digest: &str,
    askpass: &Askpass,
    permit: &BootstrapPermit,
) -> Result<(), String> {
    let payload = format!(
        "{}\n",
        remote_shell_bundle()
        .iter()
        .map(|(_, content)| base64::engine::general_purpose::STANDARD.encode(content.as_bytes()))
        .collect::<Vec<_>>()
        .join("\n")
    );
    let command_line = shell_integration_install_command(digest);
    let mut command = Command::new("ssh");
    crate::modules::ssh_proxy::configure_proxy(&mut command, connection);
    command.args(ssh_args(connection)).arg(command_line);
    askpass.configure(&mut command)?;
    crate::modules::proc::hide_console(&mut command);
    let output = command_output_with_stdin_timeout_owned(
        &mut command,
        payload.as_bytes(),
        Duration::from_secs(20),
        permit,
    )
    .map_err(|error| format!("could not upload remote shell integration: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(command_error(&output.stderr))
    }
}

fn shell_install_fallback(result: Result<(), String>, retired: bool) -> Result<bool, String> {
    match result {
        Ok(()) => Ok(false),
        Err(error) if retired || error.ends_with(CLEANUP_PENDING) => {
            Err(CLEANUP_PENDING.to_string())
        }
        Err(_) => Ok(true),
    }
}

fn open_remote_session(
    app: AppHandle,
    state: RemoteState,
    connection: RemoteSshConnection,
    workspace_root: Option<String>,
    install_shell_integration: bool,
    permit: &BootstrapPermit,
) -> Result<(Arc<RemoteSession>, RemoteSessionInfo), String> {
    permit.prepare()?;
    let auth = Arc::new(auth::BootstrapAuth::default());
    let askpass = Arc::new(connection_askpass(
        &app,
        &state,
        Some(&connection),
        auth::Interaction::Bootstrap(Arc::downgrade(&auth)),
    )?);
    *permit
        .owner
        .askpass
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(askpass.clone());
    let probe = probe_remote_helper(&connection, &askpass, permit)
        .map_err(|error| format!("SSH helper probe: {error}"))?;
    let helper = get_bundled_helper(&app, &probe.architecture)?;
    if probe.digest.as_deref() != Some(helper.digest.as_str()) {
        auth.next_process();
        install_helper(&connection, &helper, &probe.architecture, &askpass, permit)
            .map_err(|error| format!("SSH helper installation: {error}"))?;
    }
    if install_shell_integration {
        let shell_digest = remote_shell_bundle_digest();
        if probe.shell_digest.as_deref() != Some(shell_digest.as_str()) {
            auth.next_process();
            let install =
                install_remote_shell_integration(&connection, &shell_digest, &askpass, permit);
            if shell_install_fallback(install, permit.owner.retired.load(Ordering::Acquire))? {
                log::warn!("Remote shell integration unavailable; using login shell fallback");
            }
        }
    }

    auth.next_process();
    let session = start_helper(&app, &connection, &probe.architecture, askpass, permit)?;
    let workspace_root = workspace_root
        .filter(|r| !r.trim().is_empty() && r != ".")
        .or_else(|| {
            connection
                .initial_directory
                .clone()
                .filter(|d| !d.trim().is_empty())
        })
        .unwrap_or_else(|| ".".to_string());
    let handshake = RemoteRequest {
        protocol: PROTOCOL_VERSION,
        id: "handshake".to_string(),
        method: METHOD_HANDSHAKE.to_string(),
        params: serde_json::json!({ "workspaceRoot": workspace_root }),
    };
    permit.prepare()?;
    let response = session.request(&handshake)?;
    if !response.ok {
        return Err(response_error(response));
    }
    let info = parse_session_info(response, &probe.architecture, handshake.params)?;
    Ok((session, info))
}

fn start_helper(
    app: &AppHandle,
    connection: &RemoteSshConnection,
    architecture: &str,
    askpass: Arc<Askpass>,
    permit: &BootstrapPermit,
) -> Result<Arc<RemoteSession>, String> {
    let mut command = Command::new("ssh");
    crate::modules::ssh_proxy::configure_proxy(&mut command, connection);
    command
        .args(ssh_args(connection))
        .arg(start_command(architecture))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    askpass.configure(&mut command)?;
    crate::modules::proc::hide_console(&mut command);
    permit.spawn(&mut command, "could not start remote helper")?;
    let mut child = permit
        .owner
        .child
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let process = child.as_mut().ok_or(CLEANUP_PENDING)?;
    let stdin = process
        .stdin
        .take()
        .ok_or("remote helper stdin is unavailable")?;
    let stdout = process
        .stdout
        .take()
        .ok_or("remote helper stdout is unavailable")?;
    let stderr = process
        .stderr
        .take()
        .ok_or("remote helper stderr is unavailable")?;
    let retired = Arc::new(AtomicBool::new(
        permit.owner.retired.load(Ordering::Acquire),
    ));
    let routing = Arc::new(RemoteRouting::new(app.clone(), retired.clone()));
    let reader_routing = routing.clone();
    let session = Arc::new(RemoteSession {
        resources: RemoteResources {
            child: Mutex::new(child.take().ok_or(CLEANUP_PENDING)?),
            tunnels: Mutex::new(HashMap::new()),
            retired,
            close_lock: Mutex::new(()),
        },
        stdin: Mutex::new(Some(BufWriter::new(stdin))),
        routing,
        connection: connection.clone(),
        _askpass: Mutex::new(Some(askpass)),
    });
    *permit
        .owner
        .session
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(session.clone());
    drop(child);
    permit.owner.ensure_active()?;
    permit
        .owner
        .spawn_worker("voktty-remote-reader", 3, move || {
            remote_reader_loop(stdout, reader_routing);
            Ok(Vec::new())
        })?;
    permit
        .owner
        .spawn_worker("voktty-remote-stderr", 4, move || {
            read_capped(stderr, false).map(|_| Vec::new())
        })?;
    Ok(session)
}

fn remote_reader_loop(stdout: ChildStdout, routing: Arc<RemoteRouting>) {
    let mut reader = BufReader::new(stdout);
    loop {
        match read_frame(&mut reader) {
            Ok(Some(frame)) => {
                if let Err(error) = routing.route(frame) {
                    routing.mark_channel_lost(&error);
                    return;
                }
            }
            Ok(None) => {
                routing.mark_channel_lost(REMOTE_CHANNEL_LOST);
                return;
            }
            Err(error) => {
                routing
                    .mark_channel_lost(&format!("{REMOTE_CHANNEL_LOST}: protocol error: {error}"));
                return;
            }
        }
    }
}

fn install_command(architecture: &str, digest: &str) -> String {
    let directory = format!("$HOME/.voktty/servers/{REMOTE_VERSION}/linux-{architecture}");
    format!(
        "set -eu; dir=\"{directory}\"; mkdir -p \"$dir\"; tmp=\"$dir/.voktty-remote.tmp.$$\"; base64 -d > \"$tmp\"; actual=$(sha256sum \"$tmp\" | cut -d' ' -f1); [ \"$actual\" = '{digest}' ]; chmod 700 \"$tmp\"; mv \"$tmp\" \"$dir/voktty-remote\""
    )
}

fn shell_integration_install_command(digest: &str) -> String {
    let directory = format!("$HOME/.voktty/shell-integration/{REMOTE_SHELL_INTEGRATION_VERSION}");
    format!(
        "set -eu; dir=\"{directory}\"; mkdir -p \"$dir/zsh\"; tmp=\"$dir/.tmp.$$\"; trap 'rm -f \"$tmp\".*' EXIT HUP INT TERM; IFS= read -r bashrc; IFS= read -r zshenv; IFS= read -r zprofile; IFS= read -r zlogin; IFS= read -r zshrc; IFS= read -r fish; printf %s \"$bashrc\" | base64 -d > \"$tmp.bashrc\"; printf %s \"$zshenv\" | base64 -d > \"$tmp.zshenv\"; printf %s \"$zprofile\" | base64 -d > \"$tmp.zprofile\"; printf %s \"$zlogin\" | base64 -d > \"$tmp.zlogin\"; printf %s \"$zshrc\" | base64 -d > \"$tmp.zshrc\"; printf %s \"$fish\" | base64 -d > \"$tmp.fish\"; mv \"$tmp.bashrc\" \"$dir/bashrc\"; mv \"$tmp.zshenv\" \"$dir/zsh/.zshenv\"; mv \"$tmp.zprofile\" \"$dir/zsh/.zprofile\"; mv \"$tmp.zlogin\" \"$dir/zsh/.zlogin\"; mv \"$tmp.zshrc\" \"$dir/zsh/.zshrc\"; mv \"$tmp.fish\" \"$dir/init.fish\"; printf %s '{digest}' > \"$tmp.digest\"; mv \"$tmp.digest\" \"$dir/.digest\"; trap - EXIT HUP INT TERM"
    )
}

fn probe_command() -> String {
    format!(
        "set -eu; raw=$(uname -m); case \"$raw\" in x86_64) arch=x86_64 ;; aarch64|arm64) arch=aarch64 ;; *) arch=\"$raw\" ;; esac; helper=\"$HOME/.voktty/servers/{REMOTE_VERSION}/linux-$arch/voktty-remote\"; digest=-; if [ -f \"$helper\" ]; then digest=$(sha256sum \"$helper\" | cut -d' ' -f1); fi; shell_digest=-; shell_marker=\"$HOME/.voktty/shell-integration/{REMOTE_SHELL_INTEGRATION_VERSION}/.digest\"; if [ -f \"$shell_marker\" ]; then shell_digest=$(cat \"$shell_marker\"); fi; printf 'VOKTTY_HELPER|%s|%s|%s\\n' \"$arch\" \"$digest\" \"$shell_digest\""
    )
}

fn start_command(architecture: &str) -> String {
    format!(
        "export PATH=\"/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:$HOME/.local/bin:${{PATH:-}}\"; cd \"$HOME\" && exec \"$HOME/.voktty/servers/{REMOTE_VERSION}/linux-{architecture}/voktty-remote\" --stdio"
    )
}

fn command_error(stderr: &[u8]) -> String {
    let message = String::from_utf8_lossy(stderr).trim().to_string();
    if message.is_empty() {
        "SSH command failed".to_string()
    } else {
        message
    }
}

fn response_error(response: RemoteResponse) -> String {
    response
        .error
        .map(|error| format!("{}: {}", error.code, error.message))
        .unwrap_or_else(|| "remote helper rejected the request".to_string())
}

fn parse_session_info(
    response: RemoteResponse,
    architecture: &str,
    handshake_params: serde_json::Value,
) -> Result<RemoteSessionInfo, String> {
    let result = response
        .result
        .ok_or_else(|| "remote helper handshake returned no result".to_string())?;
    let helper_version = result["version"]
        .as_str()
        .ok_or_else(|| "remote helper did not return its version".to_string())?;
    let workspace_root = result["workspaceRoot"]
        .as_str()
        .or_else(|| handshake_params["workspaceRoot"].as_str())
        .unwrap_or(".")
        .to_string();
    let capabilities = result["capabilities"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Ok(RemoteSessionInfo {
        session_id: 0,
        architecture: architecture.to_string(),
        workspace_root,
        helper_version: helper_version.to_string(),
        capabilities,
    })
}

#[cfg(test)]
mod retirement_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    struct FakeProcess {
        terminal: bool,
        kill_failure: bool,
        inspect_failure: bool,
        ignore_kill: bool,
        terminal_on_failed_kill: bool,
        kills: Arc<AtomicU64>,
    }

    impl ProcessControl for FakeProcess {
        fn exited(&mut self) -> std::io::Result<bool> {
            if self.inspect_failure {
                return Err(std::io::Error::other("private detail"));
            }
            Ok(self.terminal)
        }
        fn kill_owned(&mut self) -> std::io::Result<()> {
            self.kills.fetch_add(1, Ordering::Relaxed);
            if self.kill_failure {
                self.terminal = self.terminal_on_failed_kill;
                return Err(std::io::Error::other("private detail"));
            }
            if !self.ignore_kill {
                self.terminal = true;
            }
            Ok(())
        }
    }

    fn process() -> FakeProcess {
        FakeProcess {
            terminal: false,
            kill_failure: false,
            inspect_failure: false,
            ignore_kill: false,
            terminal_on_failed_kill: false,
            kills: Arc::new(AtomicU64::new(0)),
        }
    }

    fn resources() -> RemoteResources<FakeProcess> {
        RemoteResources {
            child: Mutex::new(process()),
            tunnels: Mutex::new(HashMap::new()),
            retired: Arc::new(AtomicBool::new(false)),
            close_lock: Mutex::new(()),
        }
    }

    #[test]
    fn failed_kill_retains_exact_tunnel_and_capacity_until_retry() {
        let resources = resources();
        let mut tunnels = resources.tunnels.lock().unwrap();
        for id in 1..=8 {
            let mut child = process();
            child.kill_failure = id == 1;
            tunnels.insert(id, RemoteTunnel { child });
        }
        let kills = tunnels[&1].child.kills.clone();
        drop(tunnels);
        assert!(resources
            .close_tunnel_with_timeout(1, Duration::ZERO)
            .is_err());
        let mut tunnels = resources.tunnels.lock().unwrap();
        assert_eq!(tunnels.len(), 8);
        assert!(resources.check_tunnel_admission(&tunnels).is_err());
        tunnels.get_mut(&1).unwrap().child.kill_failure = false;
        drop(tunnels);
        resources
            .close_tunnel_with_timeout(1, Duration::ZERO)
            .unwrap();
        assert_eq!(kills.load(Ordering::Relaxed), 2);
        assert_eq!(resources.tunnels.lock().unwrap().len(), 7);
        resources
            .close_tunnel_with_timeout(1, Duration::ZERO)
            .unwrap();
        assert_eq!(kills.load(Ordering::Relaxed), 2);
        assert!(resources.tunnels.lock().unwrap().contains_key(&2));
    }

    #[test]
    fn inspect_failure_and_timeout_never_acknowledge_or_drop_a_child() {
        for inspect_failure in [true, false] {
            let resources = resources();
            let mut child = process();
            child.inspect_failure = inspect_failure;
            child.ignore_kill = true;
            let kills = child.kills.clone();
            resources
                .tunnels
                .lock()
                .unwrap()
                .insert(42, RemoteTunnel { child });
            let error = resources
                .close_tunnel_with_timeout(42, Duration::ZERO)
                .unwrap_err();
            assert!(!error.contains("private detail"));
            assert!(resources.tunnels.lock().unwrap().contains_key(&42));
            {
                let mut tunnels = resources.tunnels.lock().unwrap();
                let child = &mut tunnels.get_mut(&42).unwrap().child;
                child.inspect_failure = false;
                child.ignore_kill = false;
            }
            resources
                .close_tunnel_with_timeout(42, Duration::ZERO)
                .unwrap();
            assert_eq!(kills.load(Ordering::Relaxed), 2);
        }
    }

    #[test]
    fn uncertain_startup_cleanup_receipt_keeps_exact_tunnel_and_live_sibling() {
        for failure in 0..3 {
            let resources = resources();
            let mut child = process();
            child.kill_failure = failure == 0;
            child.ignore_kill = failure == 1;
            child.inspect_failure = failure == 2;
            let mut tunnels = resources.tunnels.lock().unwrap();
            tunnels.insert(42, RemoteTunnel { child });
            tunnels.insert(43, RemoteTunnel { child: process() });
            let error = finish_tunnel_start(
                &mut tunnels,
                7,
                42,
                Err("private startup detail".to_string()),
                Duration::ZERO,
            )
            .unwrap_err();
            assert_eq!(
                serde_json::to_value(error).unwrap(),
                serde_json::json!({
                    "code": "REMOTE_TUNNEL_CLEANUP_PENDING", "sessionId": 7, "tunnelId": 42,
                    "message": "Remote SSH tunnel cleanup is pending."
                })
            );
            assert_eq!(tunnels.len(), 2);
            assert!(!tunnels[&43].child.terminal);
            let child = &mut tunnels.get_mut(&42).unwrap().child;
            child.kill_failure = false;
            child.ignore_kill = false;
            child.inspect_failure = false;
            drop(tunnels);
            resources
                .close_tunnel_with_timeout(42, Duration::ZERO)
                .unwrap();
            assert!(resources.tunnels.lock().unwrap().contains_key(&43));
        }
    }

    #[test]
    fn confirmed_startup_cleanup_preserves_normal_string_error() {
        let mut tunnels = HashMap::from([(42, RemoteTunnel { child: process() })]);
        let error = finish_tunnel_start(
            &mut tunnels,
            7,
            42,
            Err("normal startup failure".to_string()),
            Duration::ZERO,
        )
        .unwrap_err();
        assert_eq!(
            serde_json::to_value(error).unwrap(),
            serde_json::json!("normal startup failure")
        );
        assert!(tunnels.is_empty());
        assert_eq!(
            serde_json::to_value(RemoteTunnelOpenError::from("normal error".to_string())).unwrap(),
            serde_json::json!("normal error")
        );
    }

    #[test]
    fn successful_tunnel_start_preserves_owner_and_success_shape() {
        let mut tunnels = HashMap::from([(42, RemoteTunnel { child: process() })]);
        let info = RemoteTunnelInfo {
            tunnel_id: 42,
            local_port: 1024,
            remote_port: 4096,
        };
        let info = finish_tunnel_start(&mut tunnels, 7, 42, Ok(info), Duration::ZERO).unwrap();
        assert_eq!(
            serde_json::to_value(info).unwrap(),
            serde_json::json!({
                "tunnelId": 42, "localPort": 1024, "remotePort": 4096
            })
        );
        assert!(!tunnels[&42].child.terminal);
        assert_eq!(tunnels[&42].child.kills.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn missing_closed_tunnel_parents_acknowledge_only_allocated_ids() {
        assert!(allocated_remote_session_id(7, 9));
        assert!(!allocated_remote_session_id(0, 9));
        assert!(!allocated_remote_session_id(9, 9));
        assert!(!allocated_remote_session_id(u64::MAX, 9));
    }

    #[test]
    fn failed_kill_acknowledges_only_a_confirmed_terminal_race() {
        let mut child = process();
        child.kill_failure = true;
        child.terminal_on_failed_kill = true;
        stop_owned_process(&mut child, Duration::ZERO).unwrap();
        assert!(child.terminal);
    }

    #[test]
    fn registry_retains_failure_and_late_closed_owner_does_not_touch_a_sibling() {
        let owner = Arc::new(resources());
        owner.child.lock().unwrap().kill_failure = true;
        let sibling = Arc::new(resources());
        let registry = Mutex::new(HashMap::from([(7, owner.clone()), (8, sibling.clone())]));
        assert!(
            close_registered_owner(&registry, 7, Some(owner.clone()), |resource| {
                assert!(registry.try_lock().is_ok());
                resource.close_with_timeout(Duration::ZERO)
            })
            .is_err()
        );
        assert!(Arc::ptr_eq(&registry.lock().unwrap()[&7], &owner));
        owner.child.lock().unwrap().kill_failure = false;
        close_registered_owner(&registry, 7, Some(owner.clone()), |resource| {
            resource.close_with_timeout(Duration::ZERO)
        })
        .unwrap();
        close_registered_owner(&registry, 7, None, |_| {
            panic!("closed owner must not be looked up again")
        })
        .unwrap();
        assert!(Arc::ptr_eq(&registry.lock().unwrap()[&8], &sibling));
        assert!(!sibling.child.lock().unwrap().terminal);
    }

    #[test]
    fn late_registry_ack_does_not_remove_a_replacement_object() {
        let owner = Arc::new(resources());
        let replacement = Arc::new(resources());
        let registry = Mutex::new(HashMap::from([(7, owner.clone())]));
        close_registered_owner(&registry, 7, Some(owner.clone()), |resource| {
            registry.lock().unwrap().insert(7, replacement.clone());
            resource.close_with_timeout(Duration::ZERO)
        })
        .unwrap();
        assert!(Arc::ptr_eq(&registry.lock().unwrap()[&7], &replacement));
        assert!(!replacement.child.lock().unwrap().terminal);
    }

    #[test]
    fn terminal_evidence_acknowledges_without_a_second_kill() {
        let mut child = process();
        child.terminal = true;
        stop_owned_process(&mut child, Duration::ZERO).unwrap();
        assert_eq!(child.kills.load(Ordering::Relaxed), 0);
        child.terminal = false;
        stop_owned_process(&mut child, Duration::ZERO).unwrap();
        stop_owned_process(&mut child, Duration::ZERO).unwrap();
        assert_eq!(child.kills.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn session_retirement_blocks_admission_and_stops_helper_even_if_tunnel_fails() {
        let resources = resources();
        let mut child = process();
        child.kill_failure = true;
        resources
            .tunnels
            .lock()
            .unwrap()
            .insert(42, RemoteTunnel { child });
        assert!(resources.close_with_timeout(Duration::ZERO).is_err());
        assert!(resources.ensure_active().is_err());
        assert!(resources.child.lock().unwrap().terminal);
        assert!(resources.tunnels.lock().unwrap().contains_key(&42));
        resources
            .tunnels
            .lock()
            .unwrap()
            .get_mut(&42)
            .unwrap()
            .child
            .kill_failure = false;
        resources.close_with_timeout(Duration::ZERO).unwrap();
        assert!(resources.tunnels.lock().unwrap().is_empty());
    }

    #[test]
    fn concurrent_session_close_coalesces_on_captured_process_owner() {
        let resources = Arc::new(resources());
        let kills = resources.child.lock().unwrap().kills.clone();
        let start = Arc::new(std::sync::Barrier::new(4));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let owner = resources.clone();
                let start = start.clone();
                std::thread::spawn(move || {
                    start.wait();
                    owner.close_with_timeout(REMOTE_PROCESS_STOP_TIMEOUT)
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap().unwrap();
        }
        assert_eq!(kills.load(Ordering::Relaxed), 1);
        assert!(resources.child.lock().unwrap().terminal);
        assert!(resources.ensure_active().is_err());
    }

    #[test]
    fn expired_concurrent_close_retains_owner_until_confirmed_retry() {
        let owner = Arc::new(resources());
        let sibling = Arc::new(resources());
        let registry = Mutex::new(HashMap::from([(7, owner.clone()), (8, sibling.clone())]));
        let close = owner.close_lock.lock().unwrap();
        let result = close_registered_owner(&registry, 7, Some(owner.clone()), |resource| {
            resource.close_with_timeout(Duration::ZERO)
        });
        assert_eq!(result.unwrap_err(), "remote SSH resource close is pending");
        assert!(Arc::ptr_eq(&registry.lock().unwrap()[&7], &owner));
        assert!(owner.ensure_active().is_err());
        assert!(!owner.child.lock().unwrap().terminal);
        assert_eq!(owner.child.lock().unwrap().kills.load(Ordering::Relaxed), 0);
        assert!(sibling.ensure_active().is_ok());
        drop(close);

        close_registered_owner(&registry, 7, Some(owner.clone()), |resource| {
            resource.close_with_timeout(Duration::ZERO)
        })
        .unwrap();
        assert!(!registry.lock().unwrap().contains_key(&7));
        assert!(owner.child.lock().unwrap().terminal);
        assert_eq!(owner.child.lock().unwrap().kills.load(Ordering::Relaxed), 1);
        assert!(Arc::ptr_eq(&registry.lock().unwrap()[&8], &sibling));
        assert!(!sibling.child.lock().unwrap().terminal);
    }

    #[test]
    fn real_native_owned_process_close_requires_terminal_status() {
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("ping");
            command.args(["-n", "31", "127.0.0.1"]);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = Command::new("sleep");
            command.arg("30");
            command
        };
        crate::modules::proc::hide_console(&mut command);
        let child = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let owner = Arc::new(RemoteResources {
            child: Mutex::new(child),
            tunnels: Mutex::new(HashMap::new()),
            retired: Arc::new(AtomicBool::new(false)),
            close_lock: Mutex::new(()),
        });
        let retained_clone = owner.clone();
        let registry = Mutex::new(HashMap::from([(7, owner)]));
        close_registered_owner(&registry, 7, Some(retained_clone.clone()), |resources| {
            resources.close_with_timeout(Duration::from_secs(2))
        })
        .unwrap();
        assert!(registry.lock().unwrap().is_empty());
        assert!(retained_clone
            .child
            .lock()
            .unwrap()
            .try_wait()
            .unwrap()
            .is_some());
        retained_clone.close_with_timeout(Duration::ZERO).unwrap();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_published_unretired_channels_report_loss() {
        assert!(!published_channel_lost(0, false));
        assert!(!published_channel_lost(7, true));
        assert!(published_channel_lost(7, false));
    }

    #[test]
    fn a_broken_helper_pipe_reports_a_lost_channel() {
        let broken = helper_write_error(std::io::Error::from(std::io::ErrorKind::BrokenPipe));
        assert!(broken.starts_with(REMOTE_CHANNEL_LOST));
        #[cfg(windows)]
        assert!(helper_write_error(std::io::Error::from_raw_os_error(232))
            .starts_with(REMOTE_CHANNEL_LOST));
        let other = helper_write_error(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "frame too large",
        ));
        assert_eq!(other, "frame too large");
    }

    #[test]
    fn tunnel_mirrors_a_free_preferred_port_and_otherwise_falls_back() {
        let free = allocate_loopback_port().unwrap();
        assert!(free >= 1024);
        assert_eq!(pick_tunnel_local_port(Some(free)).unwrap(), free);

        let held = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let busy = held.local_addr().unwrap().port();
        let picked = pick_tunnel_local_port(Some(busy)).unwrap();
        assert_ne!(picked, busy);

        let privileged = pick_tunnel_local_port(Some(80)).unwrap();
        assert!(privileged >= 1024);
        assert!(pick_tunnel_local_port(None).unwrap() >= 1024);
    }

    use super::*;

    #[cfg(unix)]
    #[test]
    fn captures_stdin_and_stdout_for_bounded_remote_uploads() {
        let mut command = Command::new("sh");
        command.args(["-c", "cat"]);

        let output = command_output_with_stdin_timeout(
            &mut command,
            b"remote helper payload",
            Duration::from_secs(2),
        )
        .expect("upload command must finish");

        assert!(output.status.success());
        assert_eq!(output.stdout, b"remote helper payload");
    }

    #[cfg(unix)]
    #[test]
    fn terminates_remote_upload_commands_at_the_deadline() {
        let mut command = Command::new("sh");
        command.args(["-c", "exec sleep 10"]);

        let error =
            command_output_with_stdin_timeout(&mut command, b"payload", Duration::from_millis(50))
                .expect_err("a stalled upload must be stopped");

        assert!(error.contains("timed out"));
    }

    #[test]
    fn capture_deadline_does_not_wait_for_inherited_output_pipes() {
        let (sender, receiver) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            #[cfg(windows)]
            let mut command = {
                let mut command = Command::new("cmd.exe");
                command.args(["/C", "start /B ping -n 5 127.0.0.1"]);
                command
            };
            #[cfg(not(windows))]
            let mut command = {
                let mut command = Command::new("sh");
                command.args(["-c", "sleep 4 &"]);
                command
            };
            crate::modules::proc::hide_console(&mut command);
            let mut connection = connection();
            connection.host = "held-output-fixture".to_string();
            let _guard = bootstrap_test_lock();
            let permit = reserve_global_bootstrap(&connection).unwrap();
            let owner = permit.owner.clone();
            let registry = permit.registry.clone();
            let result =
                command_output_with_timeout_owned(&mut command, Duration::from_secs(1), &permit);
            let result = permit.finish(result);
            let _ = sender.send((result, owner, registry));
        });
        let result = receiver.recv_timeout(Duration::from_millis(2600));
        worker.join().unwrap();
        assert!(
            result.is_ok(),
            "capture must return before inherited pipes reach EOF"
        );
        let (result, owner, registry) = result.unwrap();
        assert_eq!(result.unwrap_err(), CLEANUP_PENDING);
        assert!(owner.child.lock().unwrap().is_some());
        assert!(!owner.workers.lock().unwrap().is_empty());
        owner
            .cleanup(Instant::now() + Duration::from_secs(3))
            .unwrap();
        registry.remove(&owner);
        assert!(!registry.owners.lock().unwrap().contains_key(&owner.id));
    }

    #[test]
    fn stdout_limit_rejects_partial_directory_payloads() {
        let exact = vec![b'x'; 65_536];
        assert_eq!(read_capped(exact.as_slice(), true).unwrap().len(), 65_536);
        let mut oversized = b"f|".to_vec();
        oversized.resize(65_537, b'x');
        assert_eq!(
            read_capped(oversized.as_slice(), true).unwrap_err(),
            "SSH command output exceeded its size limit"
        );
        assert_eq!(
            read_capped(oversized.as_slice(), false).unwrap().len(),
            65_536
        );
    }

    #[test]
    fn stdout_read_failure_never_returns_a_private_partial_prefix() {
        struct BrokenReader(bool);
        impl Read for BrokenReader {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if !self.0 {
                    self.0 = true;
                    buffer[..3].copy_from_slice(b"f|x");
                    Ok(3)
                } else {
                    Err(std::io::Error::other("private path detail"))
                }
            }
        }
        assert_eq!(
            read_capped(BrokenReader(false), true).unwrap_err(),
            "could not read SSH command output"
        );
    }

    #[test]
    fn uncertain_shell_install_never_enters_the_helper_stage() {
        for (error, retired) in [
            ("ordinary failure".to_string(), true),
            (format!("upload failed: {CLEANUP_PENDING}"), false),
        ] {
            let mut starts = 0;
            let result = shell_install_fallback(Err(error), retired).map(|_| {
                starts += 1;
            });
            assert_eq!(result.unwrap_err(), CLEANUP_PENDING);
            assert_eq!(starts, 0);
        }
        assert_eq!(
            shell_install_fallback(Err("ordinary failure".into()), false),
            Ok(true)
        );
        assert_eq!(shell_install_fallback(Ok(()), false), Ok(false));
    }

    #[test]
    fn default_states_and_external_capture_share_global_native_reservations() {
        let first = RemoteState::default();
        let second = RemoteState::default();
        assert!(Arc::ptr_eq(&first.bootstrap, &second.bootstrap));
        assert!(Arc::ptr_eq(&first.next_id, &second.next_id));
        let _guard = bootstrap_test_lock();
        let permit = reserve_global_bootstrap(&connection()).unwrap();
        assert!(Arc::ptr_eq(&first.bootstrap, &permit.registry));
        assert!(permit.finish(Ok(())).is_ok());
    }

    #[test]
    fn cancelled_unpolled_task_keeps_reserved_owner_until_exact_cleanup() {
        let registry = Arc::new(BootstrapRegistry::default());
        let binding = AuthBinding::new(&connection()).unwrap();
        let permit = registry.reserve(1, binding.clone()).unwrap();
        let owner = permit.owner.clone();
        let task = run_bootstrap_task(permit, |_| -> Result<(), String> {
            panic!("unpolled task must not run");
        });
        assert_eq!(registry.owners.lock().unwrap().len(), 1);
        drop(task);
        assert!(owner.retired.load(Ordering::Acquire));
        assert!(!owner.running.load(Ordering::Acquire));
        registry.retry_binding(&binding, Instant::now()).unwrap();
        assert!(registry.owners.lock().unwrap().is_empty());
    }

    #[test]
    fn partial_pipe_take_failures_confirm_owned_child_cleanup() {
        for missing in 0..3 {
            let registry = Arc::new(BootstrapRegistry::default());
            let permit = registry
                .reserve(1, AuthBinding::new(&connection()).unwrap())
                .unwrap();
            #[cfg(windows)]
            let mut command = {
                let mut command = Command::new("ping");
                command.args(["-n", "31", "127.0.0.1"]);
                command
            };
            #[cfg(not(windows))]
            let mut command = {
                let mut command = Command::new("sleep");
                command.arg("30");
                command
            };
            crate::modules::proc::hide_console(&mut command);
            command.stdin(Stdio::null());
            command.stdout(if missing == 0 {
                Stdio::null()
            } else {
                Stdio::piped()
            });
            command.stderr(if missing == 1 {
                Stdio::null()
            } else {
                Stdio::piped()
            });
            let input = (missing == 2).then_some(b"payload".as_slice());
            let result =
                capture_command_output(&mut command, input, Duration::from_secs(1), &permit);
            assert!(result.is_err());
            assert!(permit.owner.child.lock().unwrap().is_none());
            assert!(permit.owner.workers.lock().unwrap().is_empty());
            assert!(permit.finish(result).is_err());
            assert!(registry.owners.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn malformed_handshake_metadata_uses_owned_rollback_and_preserves_error() {
        let registry: Arc<BootstrapRegistry> = Arc::new(BootstrapRegistry::default());
        let permit = registry
            .reserve(1, AuthBinding::new(&connection()).unwrap())
            .unwrap();
        let response: RemoteResponse = serde_json::from_value(serde_json::json!({
            "protocol": PROTOCOL_VERSION, "id": "handshake", "ok": true, "result": {}
        }))
        .unwrap();
        let result = parse_session_info(
            response,
            "x86_64",
            serde_json::json!({"workspaceRoot": "/project"}),
        );
        assert_eq!(
            permit.finish(result).unwrap_err(),
            "remote helper did not return its version"
        );
        assert!(registry.owners.lock().unwrap().is_empty());
    }

    #[test]
    fn successful_owned_capture_preserves_stdout_status_and_cleanup() {
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("cmd.exe");
            command.args(["/C", "echo payload"]);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = Command::new("printf");
            command.arg("payload");
            command
        };
        crate::modules::proc::hide_console(&mut command);
        let output = command_output_with_timeout(&mut command, Duration::from_secs(2)).unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "payload");
        assert!(output.stderr.is_empty());
    }

    pub(super) fn connection() -> RemoteSshConnection {
        RemoteSshConnection {
            host: "server.example".to_string(),
            user: Some("ubuntu".to_string()),
            port: Some(2222),
            identity_file: Some("C:/keys/id_ed25519".to_string()),
            extra_args: Some("-o ConnectTimeout=5".to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn builds_ssh_arguments_without_shell_interpolation() {
        assert_eq!(
            ssh_args(&connection()),
            vec![
                "-T",
                "-o",
                "BatchMode=no",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
                "-o",
                "TCPKeepAlive=yes",
                "-o",
                "StrictHostKeyChecking=ask",
                "-p",
                "2222",
                "-i",
                "C:/keys/id_ed25519",
                "-o",
                "ConnectTimeout=5",
                "--",
                "ubuntu@server.example"
            ]
        );
    }

    #[test]
    fn builds_loopback_only_remote_tunnel_arguments() {
        let args = build_tunnel_ssh_args(&connection(), 43123, 4096)
            .expect("valid tunnel ports must build SSH arguments");
        let forward_index = args
            .iter()
            .position(|argument| argument == "-L")
            .expect("local forwarding option must exist");
        assert_eq!(
            args.get(forward_index + 1).map(String::as_str),
            Some("127.0.0.1:43123:127.0.0.1:4096")
        );
        assert!(args[..forward_index]
            .iter()
            .any(|argument| argument == "-N"));
        assert!(args[..forward_index]
            .windows(2)
            .any(|pair| pair[0] == "-o" && pair[1] == "ExitOnForwardFailure=yes"));
        assert_eq!(
            args.last().map(String::as_str),
            Some("ubuntu@server.example")
        );
    }

    #[test]
    fn extra_arguments_may_only_be_ssh_options() {
        for allowed in [
            "",
            "-o ConnectTimeout=5",
            "-oProxyJump=bastion -o StrictHostKeyChecking=no",
            "-J jump@bastion -4 -vvv",
            "-i ~/.ssh/id -F ~/.ssh/config",
            "-o \"ServerAliveInterval 30\"",
        ] {
            assert_eq!(validate_extra_args(allowed), Ok(()), "{allowed}");
        }
        for rejected in [
            "attacker.example",
            "-- id",
            "-W host:22",
            "-t",
            "-f",
            "-o RemoteCommand=sh",
            "-oRequestTTY=force",
            "-o PermitLocalCommand=yes",
            "-o",
            "-i",
            "-Z",
            "-o ConnectTimeout=5 extra",
        ] {
            assert!(validate_extra_args(rejected).is_err(), "{rejected}");
        }
    }

    #[test]
    fn hosts_and_users_cannot_look_like_options() {
        let mut conn = connection();
        assert!(validate_connection(&conn).is_ok());
        conn.host = "-oProxyCommand=id".to_string();
        assert!(validate_connection(&conn).is_err());
        conn.host = "server.example".to_string();
        conn.user = Some("-oProxyCommand=id".to_string());
        assert!(validate_connection(&conn).is_err());
        conn.user = Some("ubuntu".to_string());
        conn.extra_args = Some("evil.example".to_string());
        assert!(validate_connection(&conn).is_err());
    }

    #[test]
    fn rejects_zero_ports_for_remote_tunnels() {
        assert!(build_tunnel_ssh_args(&connection(), 0, 4096).is_err());
        assert!(build_tunnel_ssh_args(&connection(), 43123, 0).is_err());
    }

    #[test]
    fn serializes_remote_tunnel_info_with_the_ipc_field_names() {
        let info = RemoteTunnelInfo {
            tunnel_id: 12,
            local_port: 43123,
            remote_port: 4096,
        };

        assert_eq!(
            serde_json::to_value(info).expect("tunnel info must serialize"),
            serde_json::json!({
                "tunnelId": 12,
                "localPort": 43123,
                "remotePort": 4096
            })
        );
    }

    #[test]
    fn preserves_user_strict_host_key_checking_and_options() {
        let conn = RemoteSshConnection {
            host: "192.168.1.4".to_string(),
            user: Some("abc".to_string()),
            port: Some(9194),
            identity_file: Some("~/.ssh/id_ed25519".to_string()),
            extra_args: Some("-o HostKeyAlias=forgenex-code4 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR".to_string()),
            ..Default::default()
        };
        let args = ssh_args(&conn);
        assert!(!args.iter().any(|a| a == "StrictHostKeyChecking=ask"));
        assert!(args.iter().any(|a| a == "HostKeyAlias=forgenex-code4"));
        assert!(args.iter().any(|a| a == "StrictHostKeyChecking=no"));
        assert!(args.iter().any(|a| a == "UserKnownHostsFile=/dev/null"));
        assert!(args.iter().any(|a| a == "LogLevel=ERROR"));
        assert_eq!(args.last().map(String::as_str), Some("abc@192.168.1.4"));
        assert_eq!(args[args.len() - 2], "--");
    }

    #[test]
    fn builds_ssh_arguments_with_preferred_authentications_password() {
        let conn = RemoteSshConnection {
            host: "server.example".to_string(),
            auth_type: Some("password".to_string()),
            ..Default::default()
        };
        let args = ssh_args(&conn);
        assert!(args
            .iter()
            .any(|a| a == "PreferredAuthentications=password,keyboard-interactive"));
    }

    #[test]
    fn manual_profile_preserves_key_and_proxy_protocol() {
        let conn: RemoteSshConnection = serde_json::from_value(serde_json::json!({
            "host": "server.example", "authType": "key", "identityFile": "C:/my keys/id_ed25519",
            "proxy": {"enabled": true, "proxyType": "socks5", "host": "localhost", "port": 1080}
        })).unwrap();
        validate_connection(&conn).unwrap();
        let args = ssh_args(&conn);
        assert!(args.iter().any(|a| a == "IdentitiesOnly=yes"));
        assert!(args.iter().any(|a| a == "C:/my keys/id_ed25519"));
        assert!(args.iter().any(|a| a.contains("--type socks5")));
    }

    #[test]
    fn builds_ssh_arguments_with_proxy_command() {
        let conn = RemoteSshConnection {
            host: "server.example".to_string(),
            proxy: Some(RemoteSshProxy {
                enabled: true,
                proxy_type: "socks5".to_string(),
                host: "127.0.0.1".to_string(),
                port: 1080,
                user: None,
                password: None,
            }),
            ..Default::default()
        };
        let args = ssh_args(&conn);
        let proxy_arg = args
            .iter()
            .find(|a| a.starts_with("ProxyCommand="))
            .expect("ProxyCommand option");
        assert!(proxy_arg.contains("ssh-proxy"));
        assert!(proxy_arg.contains("--type socks5"));
        assert!(proxy_arg.contains("--proxy-host 127.0.0.1"));
        assert!(proxy_arg.contains("--proxy-port 1080"));
    }

    #[test]
    fn parses_installed_helper_probe() {
        let digest = "a".repeat(64);
        let shell_digest = "b".repeat(64);
        let probe = parse_helper_probe(&format!(
            "login banner\nVOKTTY_HELPER|x86_64|{digest}|{shell_digest}\n"
        ))
        .expect("probe must parse");
        assert_eq!(probe.architecture, "x86_64");
        assert_eq!(probe.digest.as_deref(), Some(digest.as_str()));
        assert_eq!(probe.shell_digest.as_deref(), Some(shell_digest.as_str()));
    }

    #[test]
    fn treats_missing_or_invalid_remote_digest_as_not_installed() {
        let missing = parse_helper_probe("VOKTTY_HELPER|aarch64|-\n").expect("probe must parse");
        let invalid =
            parse_helper_probe("VOKTTY_HELPER|x86_64|not-a-digest\n").expect("probe must parse");
        assert_eq!(missing.digest, None);
        assert_eq!(invalid.digest, None);
        assert_eq!(missing.shell_digest, None);
        assert!(parse_helper_probe("VOKTTY_HELPER|armv7l|-\n").is_err());
    }

    #[test]
    fn upload_command_contains_only_fixed_remote_locations_and_digest() {
        let command = install_command("x86_64", &"a".repeat(64));
        assert!(command.contains(&format!(".voktty/servers/{REMOTE_VERSION}/linux-x86_64")));
        assert!(command.contains("sha256sum"));
        assert!(!command.contains("; rm -rf"));
    }

    #[test]
    fn probe_command_normalizes_architecture_and_checks_versioned_helper() {
        let command = probe_command();
        assert!(command.contains("aarch64|arm64) arch=aarch64"));
        assert!(command.contains(&format!(".voktty/servers/{REMOTE_VERSION}/linux-$arch")));
        assert!(command.contains(&format!(
            ".voktty/shell-integration/{REMOTE_SHELL_INTEGRATION_VERSION}/.digest"
        )));
        assert!(command.contains("VOKTTY_HELPER|%s|%s|%s"));
    }

    #[test]
    fn remote_shell_bundle_has_a_stable_versioned_install_contract() {
        let digest = remote_shell_bundle_digest();
        assert_eq!(digest.len(), 64);
        assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
        let command = shell_integration_install_command(&digest);
        assert!(command.contains(&format!(
            ".voktty/shell-integration/{REMOTE_SHELL_INTEGRATION_VERSION}"
        )));
        assert!(command.contains("$dir/zsh/.zshrc"));
        assert!(command.contains("$dir/init.fish"));
        assert!(command.contains(&digest));
    }

    #[test]
    fn serializes_remote_file_changes_with_the_session_boundary() {
        let payload = RemoteChangedPayload {
            paths: vec!["/srv/app/src/main.rs".to_string()],
            session_id: 42,
        };

        assert_eq!(
            serde_json::to_value(payload).expect("payload must serialize"),
            serde_json::json!({
                "paths": ["/srv/app/src/main.rs"],
                "sessionId": 42
            })
        );
    }

    #[test]
    fn parses_remote_server_metrics_line() {
        let sample = "VOKTTY_METRICS|Debian GNU/Linux 12 (bookworm)|0.46 0.51 0.52|24956928 6553600|406423552 294125568|33|1|1250000 850000|1500 50 800 8000 100 10 20";
        let parsed = parse_metrics_line(sample, Some(15)).expect("must parse");
        assert_eq!(parsed.os_name, "Debian GNU/Linux 12 (bookworm)");
        assert_eq!(parsed.load_avg, vec![0.46, 0.51, 0.52]);
        assert_eq!(parsed.tcp_connections, 33);
        assert_eq!(parsed.users_count, 1);
        assert_eq!(parsed.ping_ms, Some(15));
        assert!(parsed.mem_total_bytes > 0);
        assert!(parsed.disk_total_bytes > 0);
        assert!(parsed.cpu_percent > 0.0);
    }

    #[test]
    fn parses_remote_multiplexer_probe_output() {
        let sample = "welcome to server\nVOKTTY_MUX|tmux\nVOKTTY_SES|voktty-main|2|0|1725181200|1725181250\nVOKTTY_SES|voktty-dev|1|1|1725180000|1725181200\n";
        let parsed = parse_multiplexer_probe(sample);
        assert!(parsed.supported);
        assert_eq!(parsed.multiplexer.as_deref(), Some("tmux"));
        assert_eq!(parsed.sessions.len(), 2);
        assert_eq!(parsed.sessions[0].name, "voktty-main");
        assert_eq!(parsed.sessions[0].windows_count, 2);
        assert_eq!(parsed.sessions[0].attached_count, 0);
        assert!(!parsed.sessions[0].is_attached);
        assert_eq!(parsed.sessions[0].created_at, Some(1725181200));
        assert_eq!(parsed.sessions[0].last_activity, Some(1725181250));

        assert_eq!(parsed.sessions[1].name, "voktty-dev");
        assert_eq!(parsed.sessions[1].attached_count, 1);
        assert!(parsed.sessions[1].is_attached);

        let none_sample = "VOKTTY_MUX|none\n";
        let none_parsed = parse_multiplexer_probe(none_sample);
        assert!(!none_parsed.supported);
        assert_eq!(none_parsed.multiplexer, None);
        assert!(none_parsed.sessions.is_empty());
    }
}
