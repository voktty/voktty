mod agent_proc;
mod canonical_path;
#[cfg(unix)]
mod exec_run;
mod file_preview;
mod filename_search;
mod git_output;
mod line_metrics;
#[cfg(unix)]
mod ocu_probe;
mod opencode_service;
mod owned_search;
mod proc_host;
mod project_memory;
mod project_memory_host;
mod pty_activity;
mod search;
mod team_fs;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{self, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use base64::Engine;
use git_output::read_capped;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use owned_search::OwnedSearchState;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use proc_host::{FrameSink, ProcHost};
use search::{run_search, PreparedSearch, RemoteSearchState};
use serde::Deserialize;
use serde_json::{json, Value};
use voktty_remote_protocol::{
    read_frame, write_frame, Frame, RemoteFsChanged, RemoteRequest, RemoteResponse,
    METHOD_AGENT_FEED_POLL, METHOD_AGENT_PROBE, METHOD_CANONICALIZE, METHOD_COPY, METHOD_OCU_PROBE,
    METHOD_COUNT_TEXT_LINES, METHOD_CREATE_DIR, METHOD_CREATE_FILE, METHOD_DELETE, METHOD_GIT_EXEC,
    METHOD_GIT_EXEC_WORKSPACE, METHOD_GIT_EXEC_WORKSPACE_INPUT, METHOD_GLOB, METHOD_GREP,
    METHOD_GREP_CANCEL, METHOD_GREP_INDEPENDENT, METHOD_HANDSHAKE, METHOD_LIST_DIR,
    METHOD_MEMORY_DETECT_INPUTS, METHOD_MEMORY_MANAGE, METHOD_OPENCODE_SERVICE, METHOD_PROC_ATTACH, METHOD_PROC_CLOSE,
    METHOD_PROC_DETACH, METHOD_PROC_KILL, METHOD_PROC_LIST, METHOD_PROC_SPAWN, METHOD_PTY_CLOSE,
    METHOD_PTY_GET_ACTIVITY, METHOD_PTY_GET_CWD, METHOD_PTY_OPEN, METHOD_PTY_RESIZE,
    METHOD_READ_BINARY_FILE, METHOD_READ_FILE, METHOD_READ_FILE_PREVIEW, METHOD_RENAME,
    METHOD_REPLACE_APPLY, METHOD_REPLACE_PREVIEW, METHOD_SEARCH_NAMES, METHOD_STAT,
    METHOD_WATCH_ADD, METHOD_WATCH_REMOVE, METHOD_WATCH_TREE_ADD, METHOD_WATCH_TREE_REMOVE,
    METHOD_WORKSPACE_EDIT_APPLY, METHOD_WORKSPACE_EDIT_PREVIEW, METHOD_WRITE_FILE,
    PROTOCOL_VERSION, REMOTE_SHELL_INTEGRATION_VERSION,
};
use voktty_workspace_edit::{
    apply_text_edits, apply_transaction, preview_text_edits, preview_transaction, DiskFile,
    ReplaceSpec, ReplaceTarget, WorkspaceEditFs, WorkspaceTextDocumentEdit,
    WorkspaceTextEditTarget,
};

const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_BINARY_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_GIT_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_GIT_INPUT_BYTES: usize = MAX_FILE_BYTES as usize;
const MAX_COPY_BYTES: u64 = 256 * 1024 * 1024;
const MAX_COPY_ENTRIES: usize = 20_000;
const MAX_DIRECTORY_ENTRIES: usize = 20_000;
const HELPER_VERSION: &str = env!("CARGO_PKG_VERSION");
const WATCH_DEBOUNCE: Duration = Duration::from_millis(150);
const WATCH_MAX_WINDOW: Duration = Duration::from_millis(1000);
const MAX_WATCH_PATHS_PER_REQUEST: usize = 256;
const MAX_WATCH_DIRECTORIES: usize = 1024;
const WATCH_SKIP_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".jj",
    "node_modules",
    "bower_components",
    ".pnpm-store",
    ".yarn",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".astro",
    ".vite",
    ".turbo",
    ".parcel-cache",
    ".angular",
    ".vercel",
    ".netlify",
    ".output",
    ".cache",
    "target",
    "__pycache__",
    ".venv",
    "venv",
    ".tox",
    ".nox",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".ipynb_checkpoints",
    ".eggs",
    ".gradle",
    "obj",
    "vendor",
    "_build",
    "deps",
    ".dart_tool",
    "dist-newstyle",
    ".stack-work",
    ".build",
    "zig-cache",
    "zig-out",
    "cmake-build-debug",
    "cmake-build-release",
    ".idea",
    "coverage",
    ".nyc_output",
    ".terraform",
];

struct RemoteServer {
    root: Option<PathBuf>,
    ptys: Arc<Mutex<HashMap<u64, Arc<RemotePty>>>>,
    watcher: Option<Arc<Mutex<RemoteWatch>>>,
    search: RemoteSearchState,
    owned_search: OwnedSearchState,
    proc_host: Option<ProcHost>,
    memory: project_memory_host::MemoryHost,
    #[cfg(unix)]
    exec: Arc<exec_run::ExecState>,
}

impl Drop for RemoteServer {
    fn drop(&mut self) {
        #[cfg(unix)]
        self.exec.shutdown();
    }
}

type SharedOutput = Arc<Mutex<BufWriter<io::Stdout>>>;

struct RemotePty {
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    writer: Mutex<Box<dyn Write + Send>>,
    master: Mutex<Box<dyn MasterPty + Send>>,
    tmux_session_name: Option<String>,
    child_pid: Option<u32>,
}

struct RemoteWatch {
    watcher: RecommendedWatcher,
    refcounts: HashMap<PathBuf, usize>,
    tree_roots: HashMap<PathBuf, RemoteTreeRoot>,
}

struct RemoteTreeRoot {
    watched_dirs: HashSet<PathBuf>,
    refcount: usize,
}

impl Drop for RemotePty {
    fn drop(&mut self) {
        if let Ok(mut killer) = self.killer.lock() {
            let _ = killer.kill();
        }
    }
}

impl RemoteServer {
    fn new() -> Self {
        Self {
            root: None,
            ptys: Arc::new(Mutex::new(HashMap::new())),
            watcher: None,
            search: RemoteSearchState::default(),
            owned_search: OwnedSearchState::default(),
            proc_host: None,
            memory: project_memory_host::MemoryHost::default(),
            #[cfg(unix)]
            exec: Arc::new(exec_run::ExecState::default()),
        }
    }

    fn proc_host(&mut self) -> Result<&mut ProcHost, agent_proc::ProcError> {
        if self.proc_host.is_none() {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|home| home.is_absolute())
                .ok_or_else(|| agent_proc::ProcError {
                    code: "no_home",
                    message: "HOME is not set on this host".to_string(),
                })?;
            #[cfg(unix)]
            let launcher: proc_host::Launcher = {
                let executable =
                    std::env::current_exe().map_err(|error| agent_proc::ProcError {
                        code: "io_error",
                        message: error.to_string(),
                    })?;
                Box::new(agent_proc::detached_supervisor_launcher(executable))
            };
            #[cfg(not(unix))]
            let launcher: proc_host::Launcher = Box::new(|_| {
                Err(io::Error::other(
                    "persistent agent processes need a Unix host",
                ))
            });
            let host = ProcHost::new(home, launcher);
            host.cleanup_expired();
            self.proc_host = Some(host);
        }
        Ok(self.proc_host.as_mut().expect("initialized above"))
    }

    fn proc_failure(id: String, error: agent_proc::ProcError) -> RemoteResponse {
        RemoteResponse::failure(id, error.code, error.message)
    }

    fn proc_spawn(&mut self, request: RemoteRequest, sink: FrameSink) -> RemoteResponse {
        let params = match serde_json::from_value::<ProcSpawnParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let cwd = match self.resolve_existing_directory(params.cwd.as_deref().unwrap_or(".")) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_cwd", error),
        };
        let spec = agent_proc::SpawnSpec {
            command: params.command.clone(),
            args: params.args.unwrap_or_default(),
            cwd,
            label: params.label,
            search_path: None,
        };
        match self
            .proc_host()
            .and_then(|host| host.spawn(spec, params.attach_id, sink))
        {
            Ok(result) => RemoteResponse::success(request.id, result),
            Err(error) => Self::proc_failure(request.id, error),
        }
    }

    fn proc_attach(&mut self, request: RemoteRequest, sink: FrameSink) -> RemoteResponse {
        let params = match serde_json::from_value::<ProcAttachParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        match self.proc_host().and_then(|host| {
            host.attach(
                &params.proc_id,
                params.attach_id,
                params.from_offset.unwrap_or(0),
                sink,
            )
        }) {
            Ok(result) => RemoteResponse::success(request.id, result),
            Err(error) => Self::proc_failure(request.id, error),
        }
    }

    fn proc_control(&mut self, request: RemoteRequest) -> RemoteResponse {
        let id = request.id.clone();
        let outcome = match request.method.as_str() {
            METHOD_PROC_LIST => self.proc_host().map(|host| host.list()),
            METHOD_PROC_DETACH => {
                match serde_json::from_value::<ProcDetachParams>(request.params) {
                    Ok(params) => self
                        .proc_host()
                        .map(|host| json!({ "detached": host.detach(params.attach_id) })),
                    Err(error) => {
                        return RemoteResponse::failure(id, "invalid_params", error.to_string())
                    }
                }
            }
            METHOD_PROC_KILL => match serde_json::from_value::<ProcKillParams>(request.params) {
                Ok(params) => self.proc_host().and_then(|host| {
                    host.kill(&params.proc_id, params.signal.as_deref())
                        .map(|_| json!({}))
                }),
                Err(error) => {
                    return RemoteResponse::failure(id, "invalid_params", error.to_string())
                }
            },
            _ => match serde_json::from_value::<ProcCloseParams>(request.params) {
                Ok(params) => self.proc_host().and_then(|host| {
                    host.close(&params.proc_id, params.force.unwrap_or(false))
                        .map(|_| json!({}))
                }),
                Err(error) => {
                    return RemoteResponse::failure(id, "invalid_params", error.to_string())
                }
            },
        };
        match outcome {
            Ok(result) => RemoteResponse::success(id, result),
            Err(error) => Self::proc_failure(id, error),
        }
    }

    /// Reports whether `open-computer-use` is installed on this host. Detection
    /// only: fixed arguments, bounded time and output, nothing is installed.
    #[cfg(unix)]
    fn ocu_probe(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<ocu_probe::Params>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let search_path =
            agent_proc::agent_search_path(std::env::var("PATH").ok().as_deref(), &home);
        RemoteResponse::success(
            request.id,
            json!(ocu_probe::probe(&search_path, params.doctor())),
        )
    }

    #[cfg(not(unix))]
    fn ocu_probe(&self, request: RemoteRequest) -> RemoteResponse {
        RemoteResponse::failure(
            request.id,
            "unsupported_platform",
            "computer use probing needs a Unix host",
        )
    }

    fn agent_probe(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<AgentProbeParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let search_path =
            agent_proc::agent_search_path(std::env::var("PATH").ok().as_deref(), &home);
        match agent_proc::probe_agent(&params.command, &search_path) {
            Ok(result) => RemoteResponse::success(request.id, json!(result)),
            Err(error) => Self::proc_failure(request.id, error),
        }
    }

    /// Read-only feed of the messages this host's Claude Code sessions send
    /// each other. Reads only `~/.claude/sessions/*.json` and project
    /// transcripts; never messaging keys or sockets.
    fn agent_feed_poll(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<voktty_agent_feed::FeedRequest>(request.params)
        {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        if let Err(error) = params.validate() {
            return RemoteResponse::failure(request.id, "invalid_params", error);
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        let claude_home = voktty_agent_feed::claude_home(
            std::env::var("CLAUDE_CONFIG_DIR").ok().as_deref(),
            &home,
        );
        let feed = voktty_agent_feed::poll(&claude_home, &params);
        RemoteResponse::success(request.id, json!(feed))
    }

    fn write_proc(&mut self, attach_id: u64, data: Vec<u8>) {
        if let Some(host) = self.proc_host.as_ref() {
            host.write(attach_id, data);
        }
    }

    fn handle(&mut self, request: RemoteRequest) -> RemoteResponse {
        if request.protocol != PROTOCOL_VERSION {
            return RemoteResponse::failure(
                request.id,
                "protocol_mismatch",
                format!("unsupported protocol version: {}", request.protocol),
            );
        }

        match request.method.as_str() {
            METHOD_HANDSHAKE => self.handshake(request),
            METHOD_LIST_DIR => self.list_dir(request),
            METHOD_READ_FILE => self.read_file(request),
            METHOD_READ_FILE_PREVIEW => self.read_file_preview(request),
            METHOD_COUNT_TEXT_LINES => self.count_text_lines(request),
            METHOD_READ_BINARY_FILE => self.read_binary_file(request),
            METHOD_WRITE_FILE => self.write_file(request),
            METHOD_STAT => self.stat(request),
            METHOD_CANONICALIZE => canonical_path::handle(self.root.as_deref(), request),
            team_fs::METHOD => team_fs::handle(self.root.as_deref(), request),
            METHOD_CREATE_FILE => self.create_file(request),
            METHOD_CREATE_DIR => self.create_dir(request),
            METHOD_RENAME => self.rename(request),
            METHOD_COPY => self.copy(request),
            METHOD_DELETE => self.delete(request),
            METHOD_GREP => self.grep(request),
            METHOD_GREP_INDEPENDENT | METHOD_GLOB | METHOD_SEARCH_NAMES => {
                self.owned_search(request)
            }
            METHOD_GREP_CANCEL => self.cancel_grep(request),
            METHOD_REPLACE_PREVIEW => self.replace_preview(request),
            METHOD_REPLACE_APPLY => self.replace_apply(request),
            METHOD_WORKSPACE_EDIT_PREVIEW => self.workspace_edit_preview(request),
            METHOD_WORKSPACE_EDIT_APPLY => self.workspace_edit_apply(request),
            METHOD_PTY_RESIZE => self.resize_pty(request),
            METHOD_PTY_CLOSE => self.close_pty(request),
            METHOD_PTY_GET_CWD => self.get_cwd_pty(request),
            METHOD_PTY_GET_ACTIVITY => pty_activity::handle(self, request),
            METHOD_WATCH_REMOVE => self.remove_watch(request),
            METHOD_WATCH_TREE_REMOVE => self.remove_watch_tree(request),
            METHOD_GIT_EXEC => self.git_exec(request),
            METHOD_GIT_EXEC_WORKSPACE => self.git_exec_workspace(request),
            METHOD_GIT_EXEC_WORKSPACE_INPUT => self.git_exec_workspace_input(request),
            METHOD_OPENCODE_SERVICE => self.opencode_service(request),
            METHOD_PROC_DETACH | METHOD_PROC_KILL | METHOD_PROC_CLOSE | METHOD_PROC_LIST => {
                self.proc_control(request)
            }
            METHOD_AGENT_PROBE => self.agent_probe(request),
            METHOD_OCU_PROBE => self.ocu_probe(request),
            METHOD_AGENT_FEED_POLL => self.agent_feed_poll(request),
            _ => RemoteResponse::failure(request.id, "method_not_found", "unknown remote method"),
        }
    }

    fn handshake(&mut self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<HandshakeParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let root = match canonical_directory(Path::new(&params.workspace_root)) {
            Ok(root) => root,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_root", error),
        };
        self.memory.reset();
        #[cfg(unix)]
        self.exec.cancel_all();
        self.root = Some(root.clone());
        RemoteResponse::success(
            request.id,
            json!({
                "version": HELPER_VERSION,
                "protocol": PROTOCOL_VERSION,
                "platform": "linux",
                "workspaceRoot": root,
                "capabilities": [
                    METHOD_LIST_DIR,
                    METHOD_READ_FILE,
                    METHOD_READ_FILE_PREVIEW,
                    METHOD_COUNT_TEXT_LINES,
                    METHOD_READ_BINARY_FILE,
                    METHOD_WRITE_FILE,
                    METHOD_STAT,
                    METHOD_CANONICALIZE,
                    team_fs::METHOD,
                    if cfg!(unix) { "exec.run" } else { "" },
                    if cfg!(unix) { METHOD_OCU_PROBE } else { "" },
                    if cfg!(unix) { METHOD_OCU_PROBE } else { "" },
                    METHOD_CREATE_FILE,
                    METHOD_CREATE_DIR,
                    METHOD_RENAME,
                    METHOD_COPY,
                    METHOD_DELETE,
                    METHOD_GREP,
                    METHOD_GREP_INDEPENDENT,
                    METHOD_GLOB,
                    METHOD_SEARCH_NAMES,
                    METHOD_GREP_CANCEL,
                    METHOD_REPLACE_PREVIEW,
                    METHOD_REPLACE_APPLY,
                    METHOD_WORKSPACE_EDIT_PREVIEW,
                    METHOD_WORKSPACE_EDIT_APPLY,
                    METHOD_WATCH_ADD,
                    METHOD_WATCH_REMOVE,
                    METHOD_WATCH_TREE_ADD,
                    METHOD_WATCH_TREE_REMOVE,
                    METHOD_PTY_OPEN,
                    METHOD_PTY_RESIZE,
                    METHOD_PTY_CLOSE,
                    METHOD_PTY_GET_CWD,
                    METHOD_PTY_GET_ACTIVITY,
                    METHOD_GIT_EXEC,
                    METHOD_GIT_EXEC_WORKSPACE,
                    METHOD_GIT_EXEC_WORKSPACE_INPUT,
                    METHOD_OPENCODE_SERVICE,
                    METHOD_PROC_SPAWN,
                    METHOD_PROC_ATTACH,
                    METHOD_PROC_DETACH,
                    METHOD_PROC_KILL,
                    METHOD_PROC_CLOSE,
                    METHOD_PROC_LIST,
                    METHOD_AGENT_PROBE,
                    METHOD_AGENT_FEED_POLL,
                    METHOD_MEMORY_MANAGE,
                    METHOD_MEMORY_DETECT_INPUTS
                ]
            }),
        )
    }

    fn start_memory(&mut self, request: RemoteRequest, sink: FrameSink) -> Option<RemoteResponse> {
        self.memory.submit(self.root.clone(), request, sink)
    }

    fn list_dir(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<PathParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let path = match self.resolve_existing(params.path.as_deref()) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let entries = match read_directory(&path, params.directories_only.unwrap_or(false)) {
            Ok(entries) => entries,
            Err(error) => return RemoteResponse::failure(request.id, "read_failed", error),
        };
        RemoteResponse::success(request.id, json!({ "entries": entries }))
    }

    fn read_file(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<PathParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let path = match self.resolve_existing(params.path.as_deref()) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                return RemoteResponse::failure(request.id, "stat_failed", error.to_string())
            }
        };
        if !metadata.is_file() {
            return RemoteResponse::failure(request.id, "not_a_file", "path is not a file");
        }
        if metadata.len() > MAX_FILE_BYTES {
            return RemoteResponse::failure(
                request.id,
                "file_too_large",
                "file exceeds the remote read limit",
            );
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                return RemoteResponse::failure(request.id, "read_failed", error.to_string())
            }
        };
        let content = match String::from_utf8(bytes) {
            Ok(content) => content,
            Err(_) => {
                return RemoteResponse::failure(
                    request.id,
                    "binary_file",
                    "file is not valid UTF-8",
                )
            }
        };
        RemoteResponse::success(
            request.id,
            json!({
                "content": content,
                "size": metadata.len(),
                "mtime": modified_millis(&metadata)
            }),
        )
    }

    fn read_file_preview(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<ReadFilePreviewParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        if params.path.is_empty() || params.path.len() > file_preview::MAX_PREVIEW_PATH_BYTES {
            return RemoteResponse::failure(
                request.id,
                "invalid_path",
                "preview path is empty or exceeds the path limit",
            );
        }
        if safe_relative_path(&params.path).is_err() {
            return RemoteResponse::failure(
                request.id,
                "invalid_path",
                "preview path must be project-relative",
            );
        }
        let path = match self.resolve_workspace_path(&params.path, false) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                return RemoteResponse::failure(request.id, "stat_failed", error.to_string())
            }
        };
        if !metadata.is_file() {
            return RemoteResponse::failure(request.id, "not_a_file", "path is not a file");
        }
        match file_preview::read_file_preview(
            &path,
            params.max_lines.unwrap_or(6),
            params.start_line.unwrap_or(1),
        ) {
            Ok(lines) => RemoteResponse::success(request.id, json!({ "lines": lines })),
            Err(error) if error == "Binary file" => {
                RemoteResponse::failure(request.id, "binary_file", error)
            }
            Err(error) => RemoteResponse::failure(request.id, "read_failed", error),
        }
    }

    fn count_text_lines(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<CountTextLinesParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        if self.root.is_none() {
            return RemoteResponse::failure(
                request.id,
                "handshake_required",
                "handshake is required",
            );
        }
        if params.paths.len() > line_metrics::MAX_LINE_COUNT_FILES {
            return RemoteResponse::failure(
                request.id,
                "count_limit",
                "too many paths in one line-count request",
            );
        }
        let path_bytes = params
            .paths
            .iter()
            .try_fold(0usize, |total, path| total.checked_add(path.len()));
        if path_bytes.is_none_or(|bytes| bytes > line_metrics::MAX_LINE_COUNT_PATH_BYTES) {
            return RemoteResponse::failure(
                request.id,
                "count_limit",
                "line-count paths exceed the request limit",
            );
        }
        let paths = match params
            .paths
            .iter()
            .map(|path| {
                if path.is_empty() || safe_relative_path(path).is_err() {
                    return Err("line-count paths must be project-relative files".to_string());
                }
                self.resolve_workspace_path(path, false)
            })
            .collect::<Result<Vec<_>, _>>()
        {
            Ok(paths) => paths,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let line_counts = line_metrics::count_text_lines(&paths);
        RemoteResponse::success(request.id, json!({ "lineCounts": line_counts }))
    }

    fn read_binary_file(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<PathParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let path = match self.resolve_existing(params.path.as_deref()) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                return RemoteResponse::failure(request.id, "stat_failed", error.to_string())
            }
        };
        if !metadata.is_file() {
            return RemoteResponse::failure(request.id, "not_a_file", "path is not a file");
        }
        if metadata.len() > MAX_BINARY_FILE_BYTES {
            return RemoteResponse::failure(
                request.id,
                "file_too_large",
                "binary file exceeds the remote preview limit",
            );
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) => {
                return RemoteResponse::failure(request.id, "read_failed", error.to_string())
            }
        };
        let content_base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        RemoteResponse::success(
            request.id,
            json!({
                "contentBase64": content_base64,
                "size": metadata.len(),
                "mtime": modified_millis(&metadata)
            }),
        )
    }

    fn prepare_grep(&self, request: &RemoteRequest) -> Result<PreparedSearch, String> {
        let root = self.root.as_ref().ok_or("handshake is required")?;
        self.search.prepare(root, request.params.clone())
    }

    fn grep(&self, request: RemoteRequest) -> RemoteResponse {
        let search = match self.prepare_grep(&request) {
            Ok(search) => search,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_params", error),
        };
        match run_search(search) {
            Ok(result) => RemoteResponse::success(request.id, result),
            Err(error) => RemoteResponse::failure(request.id, "search_failed", error),
        }
    }

    fn cancel_grep(&self, request: RemoteRequest) -> RemoteResponse {
        self.search.cancel();
        RemoteResponse::success(request.id, json!({ "cancelled": true }))
    }

    fn replace_preview(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<ReplacePreviewParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let root = match self.root.as_ref() {
            Some(root) => root.clone(),
            None => {
                return RemoteResponse::failure(
                    request.id,
                    "handshake_required",
                    "handshake is required",
                )
            }
        };
        let mut filesystem = RemoteWorkspaceEdit { root };
        match preview_transaction(&mut filesystem, &params.spec, &params.paths) {
            Ok(preview) => RemoteResponse::success(request.id, json!(preview)),
            Err(error) => RemoteResponse::failure(request.id, "replace_preview_failed", error),
        }
    }

    fn replace_apply(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<ReplaceApplyParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let root = match self.root.as_ref() {
            Some(root) => root.clone(),
            None => {
                return RemoteResponse::failure(
                    request.id,
                    "handshake_required",
                    "handshake is required",
                )
            }
        };
        let mut filesystem = RemoteWorkspaceEdit { root };
        RemoteResponse::success(
            request.id,
            json!(apply_transaction(
                &mut filesystem,
                &params.spec,
                &params.targets,
            )),
        )
    }

    fn workspace_edit_preview(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<WorkspaceEditPreviewParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let root = match self.root.as_ref() {
            Some(root) => root.clone(),
            None => {
                return RemoteResponse::failure(
                    request.id,
                    "handshake_required",
                    "handshake is required",
                )
            }
        };
        let mut filesystem = RemoteWorkspaceEdit { root };
        match preview_text_edits(&mut filesystem, &params.documents) {
            Ok(preview) => RemoteResponse::success(request.id, json!(preview)),
            Err(error) => {
                RemoteResponse::failure(request.id, "workspace_edit_preview_failed", error)
            }
        }
    }

    fn workspace_edit_apply(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<WorkspaceEditApplyParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let root = match self.root.as_ref() {
            Some(root) => root.clone(),
            None => {
                return RemoteResponse::failure(
                    request.id,
                    "handshake_required",
                    "handshake is required",
                )
            }
        };
        let mut filesystem = RemoteWorkspaceEdit { root };
        RemoteResponse::success(
            request.id,
            json!(apply_text_edits(&mut filesystem, &params.targets)),
        )
    }

    fn start_grep(&self, request: RemoteRequest, output: SharedOutput) -> Option<RemoteResponse> {
        let search = match self.prepare_grep(&request) {
            Ok(search) => search,
            Err(error) => {
                return Some(RemoteResponse::failure(request.id, "invalid_params", error))
            }
        };
        let request_id = request.id;
        let failure_id = request_id.clone();
        match thread::Builder::new()
            .name("voktty-remote-search".to_string())
            .spawn(move || {
                let response = match run_search(search) {
                    Ok(result) => RemoteResponse::success(request_id, result),
                    Err(error) => RemoteResponse::failure(request_id, "search_failed", error),
                };
                let _ = send_frame(&output, &Frame::Response(response));
            }) {
            Ok(_) => None,
            Err(error) => Some(RemoteResponse::failure(
                failure_id,
                "search_spawn_failed",
                error.to_string(),
            )),
        }
    }

    fn owned_search(&self, request: RemoteRequest) -> RemoteResponse {
        match self.owned_search.prepare(self.root.as_deref(), request) {
            Ok(mut job) => job.run(),
            Err(response) => response,
        }
    }

    fn start_owned_search(
        &self,
        request: RemoteRequest,
        output: FrameSink,
    ) -> Option<RemoteResponse> {
        let failure_id = request.id.clone();
        let mut job = match self.owned_search.prepare(self.root.as_deref(), request) {
            Ok(job) => job,
            Err(response) => return Some(response),
        };
        match thread::Builder::new()
            .name("voktty-remote-owned-search".to_string())
            .spawn(move || {
                let response = job.run();
                let _ = output(Frame::Response(response));
                drop(job);
            }) {
            Ok(_) => None,
            Err(error) => Some(RemoteResponse::failure(
                failure_id,
                "search_spawn_failed",
                error.to_string(),
            )),
        }
    }

    fn write_file(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<WriteFileParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        if params.content.len() as u64 > MAX_FILE_BYTES {
            return RemoteResponse::failure(
                request.id,
                "file_too_large",
                "file exceeds the remote write limit",
            );
        }
        let path = match self.resolve_for_write(&params.path) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let root = match self.root.as_ref() {
            Some(root) => root,
            None => {
                return RemoteResponse::failure(
                    request.id,
                    "handshake_required",
                    "handshake is required",
                )
            }
        };
        if params
            .expected_content
            .as_ref()
            .is_some_and(|expected| expected.len() as u64 > MAX_FILE_BYTES)
        {
            return RemoteResponse::failure(
                request.id,
                "file_too_large",
                "expected file content exceeds the remote write limit",
            );
        }
        if let Err(error) = write_atomic_checked(
            root,
            &path,
            params.content.as_bytes(),
            params.expected_content.as_deref(),
        ) {
            return RemoteResponse::failure(request.id, "write_failed", error.to_string());
        }
        RemoteResponse::success(request.id, json!({ "path": path.to_string_lossy() }))
    }

    fn stat(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<PathParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let path = match self.resolve_existing(params.path.as_deref()) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let link_meta = fs::symlink_metadata(&path).ok();
        let is_symlink = link_meta
            .as_ref()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        let metadata = match fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                if let Some(meta) = link_meta {
                    meta
                } else {
                    return RemoteResponse::failure(request.id, "stat_failed", error.to_string());
                }
            }
        };
        RemoteResponse::success(
            request.id,
            json!({
                "size": metadata.len(),
                "mtime": modified_millis(&metadata),
                "kind": if metadata.is_dir() { "dir" } else { "file" },
                "isSymlink": is_symlink
            }),
        )
    }

    fn create_file(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<PathParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let path = match self.resolve_new_path(params.path.as_deref()) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(_) => RemoteResponse::success(request.id, json!({ "path": path })),
            Err(error) => RemoteResponse::failure(request.id, "create_failed", error.to_string()),
        }
    }

    fn create_dir(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<PathParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let path = match self.resolve_new_path(params.path.as_deref()) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        match fs::create_dir(&path) {
            Ok(()) => RemoteResponse::success(request.id, json!({ "path": path })),
            Err(error) => RemoteResponse::failure(request.id, "create_failed", error.to_string()),
        }
    }

    fn rename(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<RenameParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let from = match self.resolve_entry(params.from.as_deref()) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let to = match self.resolve_new_path(params.to.as_deref()) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        if fs::symlink_metadata(&to).is_ok() {
            return RemoteResponse::failure(request.id, "already_exists", "target already exists");
        }
        match fs::rename(&from, &to) {
            Ok(()) => RemoteResponse::success(request.id, json!({ "path": to })),
            Err(error) => RemoteResponse::failure(request.id, "rename_failed", error.to_string()),
        }
    }

    fn copy(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<CopyParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let root = match self.root.as_ref() {
            Some(root) => root,
            None => {
                return RemoteResponse::failure(
                    request.id,
                    "handshake_required",
                    "handshake is required",
                )
            }
        };
        let from = match self.resolve_entry(Some(&params.from)) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let dest_parent = match self.resolve_existing_directory(&params.dest_parent) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let source_name = match from.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => {
                return RemoteResponse::failure(
                    request.id,
                    "invalid_path",
                    "source path has no file name",
                )
            }
        };
        let target_name = unique_copy_name(&dest_parent, &source_name);
        let target =
            match self.resolve_new_path(Some(&dest_parent.join(target_name).to_string_lossy())) {
                Ok(path) => path,
                Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
            };
        let source = match fs::canonicalize(&from) {
            Ok(path) if path.starts_with(root) => path,
            Ok(_) => {
                return RemoteResponse::failure(
                    request.id,
                    "invalid_path",
                    "source is outside the workspace root",
                )
            }
            Err(error) => {
                return RemoteResponse::failure(request.id, "copy_failed", error.to_string())
            }
        };
        if fs::metadata(&source).is_ok_and(|metadata| metadata.is_dir())
            && dest_parent.starts_with(&source)
        {
            return RemoteResponse::failure(
                request.id,
                "invalid_path",
                "cannot copy a folder into itself",
            );
        }
        let mut budget = CopyBudget::default();
        match copy_entry(root, &source, &target, &mut budget) {
            Ok(()) => RemoteResponse::success(request.id, json!({ "path": target })),
            Err(error) => {
                let _ = remove_copied_entry(&target);
                RemoteResponse::failure(request.id, "copy_failed", error.to_string())
            }
        }
    }

    fn delete(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<PathParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let path = match self.resolve_entry(params.path.as_deref()) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                return RemoteResponse::failure(request.id, "delete_failed", error.to_string())
            }
        };
        let result = if metadata.is_dir() && !metadata.file_type().is_symlink() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        match result {
            Ok(()) => RemoteResponse::success(request.id, json!({ "path": path })),
            Err(error) => RemoteResponse::failure(request.id, "delete_failed", error.to_string()),
        }
    }

    fn add_watch(&mut self, request: RemoteRequest, output: SharedOutput) -> RemoteResponse {
        let params = match serde_json::from_value::<WatchParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        if params.paths.len() > MAX_WATCH_PATHS_PER_REQUEST {
            return RemoteResponse::failure(
                request.id,
                "watch_limit",
                "too many watch paths in one request",
            );
        }
        let paths = match params
            .paths
            .iter()
            .map(|path| self.resolve_watch_add(path))
            .collect::<Result<HashSet<_>, _>>()
        {
            Ok(paths) => paths,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        if let Err(error) = self.ensure_watch_started(output) {
            return RemoteResponse::failure(request.id, "watch_start_failed", error);
        }
        let mut watch = match self
            .watcher
            .as_ref()
            .expect("watcher was initialized")
            .lock()
        {
            Ok(watch) => watch,
            Err(_) => {
                return RemoteResponse::failure(
                    request.id,
                    "watch_failed",
                    "remote watch state is poisoned",
                )
            }
        };
        let new_count = paths
            .iter()
            .filter(|path| !watch.refcounts.contains_key(*path))
            .count();
        if watched_directory_count(&watch) + new_count > MAX_WATCH_DIRECTORIES {
            return RemoteResponse::failure(
                request.id,
                "watch_limit",
                "remote watch directory limit reached",
            );
        }
        let mut added = 0usize;
        for path in paths {
            let current = watch.refcounts.get(&path).copied().unwrap_or(0);
            if current > 0 {
                watch.refcounts.insert(path, current.saturating_add(1));
                added += 1;
                continue;
            }
            match watch.watcher.watch(&path, RecursiveMode::NonRecursive) {
                Ok(()) => {
                    watch.refcounts.insert(path, 1);
                    added += 1;
                }
                Err(error) => eprintln!("remote watch add failed: {error}"),
            }
        }
        RemoteResponse::success(request.id, json!({ "watched": added }))
    }

    fn remove_watch(&mut self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<WatchParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        if params.paths.len() > MAX_WATCH_PATHS_PER_REQUEST {
            return RemoteResponse::failure(
                request.id,
                "watch_limit",
                "too many watch paths in one request",
            );
        }
        let paths = match params
            .paths
            .iter()
            .map(|path| self.resolve_watch_remove(path))
            .collect::<Result<HashSet<_>, _>>()
        {
            Ok(paths) => paths,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let Some(watch) = self.watcher.as_ref() else {
            return RemoteResponse::success(request.id, json!({ "removed": 0 }));
        };
        let mut watch = match watch.lock() {
            Ok(watch) => watch,
            Err(_) => {
                return RemoteResponse::failure(
                    request.id,
                    "watch_failed",
                    "remote watch state is poisoned",
                )
            }
        };
        let mut removed = 0usize;
        for path in paths {
            let current = watch.refcounts.get(&path).copied().unwrap_or(0);
            if current > 1 {
                watch.refcounts.insert(path, current - 1);
                removed += 1;
            } else if current == 1 {
                watch.refcounts.remove(&path);
                let _ = watch.watcher.unwatch(&path);
                removed += 1;
            }
        }
        RemoteResponse::success(request.id, json!({ "removed": removed }))
    }

    fn ensure_watch_started(&mut self, output: SharedOutput) -> Result<(), String> {
        if self.watcher.is_some() {
            return Ok(());
        }
        let root = self.root.clone().ok_or("handshake is required")?;
        let (sender, receiver) = mpsc::channel::<notify::Result<Event>>();
        let watcher = RecommendedWatcher::new(
            move |event| {
                let _ = sender.send(event);
            },
            Config::default(),
        )
        .map_err(|error| error.to_string())?;
        let watch = Arc::new(Mutex::new(RemoteWatch {
            watcher,
            refcounts: HashMap::new(),
            tree_roots: HashMap::new(),
        }));
        thread::Builder::new()
            .name("voktty-remote-fs-watch".to_string())
            .spawn({
                let watch = watch.clone();
                move || drain_watch_events(receiver, output, root, watch)
            })
            .map_err(|error| error.to_string())?;
        self.watcher = Some(watch);
        Ok(())
    }

    fn add_watch_tree(&mut self, request: RemoteRequest, output: SharedOutput) -> RemoteResponse {
        let params = match serde_json::from_value::<WatchTreeParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let root = match self.resolve_watch_add(&params.root) {
            Ok(root) => root,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        if let Err(error) = self.ensure_watch_started(output) {
            return RemoteResponse::failure(request.id, "watch_start_failed", error);
        }
        let mut watch = match self
            .watcher
            .as_ref()
            .expect("watcher was initialized")
            .lock()
        {
            Ok(watch) => watch,
            Err(_) => {
                return RemoteResponse::failure(
                    request.id,
                    "watch_failed",
                    "remote watch state is poisoned",
                )
            }
        };
        if let Some(existing) = watch.tree_roots.get_mut(&root) {
            existing.refcount += 1;
            return RemoteResponse::success(
                request.id,
                json!({ "watched": existing.watched_dirs.len() }),
            );
        }
        let directories = walk_watchable_dirs(&root);
        if watched_directory_count(&watch) + directories.len() > MAX_WATCH_DIRECTORIES {
            return RemoteResponse::failure(
                request.id,
                "watch_limit",
                "remote watch directory limit reached",
            );
        }
        let mut watched_dirs = HashSet::new();
        for directory in directories {
            if watch
                .watcher
                .watch(&directory, RecursiveMode::NonRecursive)
                .is_ok()
            {
                watched_dirs.insert(directory);
            }
        }
        let watched = watched_dirs.len();
        watch.tree_roots.insert(
            root,
            RemoteTreeRoot {
                watched_dirs,
                refcount: 1,
            },
        );
        RemoteResponse::success(request.id, json!({ "watched": watched }))
    }

    fn remove_watch_tree(&mut self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<WatchTreeParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let root = match self.resolve_watch_remove(&params.root) {
            Ok(root) => root,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_path", error),
        };
        let Some(watch) = self.watcher.as_ref() else {
            return RemoteResponse::success(request.id, json!({ "removed": 0 }));
        };
        let mut watch = match watch.lock() {
            Ok(watch) => watch,
            Err(_) => {
                return RemoteResponse::failure(
                    request.id,
                    "watch_failed",
                    "remote watch state is poisoned",
                )
            }
        };
        let Some(existing) = watch.tree_roots.get_mut(&root) else {
            return RemoteResponse::success(request.id, json!({ "removed": 0 }));
        };
        if existing.refcount > 1 {
            existing.refcount -= 1;
            return RemoteResponse::success(request.id, json!({ "removed": 0 }));
        }
        let entry = watch.tree_roots.remove(&root).expect("tree root exists");
        let removed = entry.watched_dirs.len();
        for directory in entry.watched_dirs {
            let _ = watch.watcher.unwatch(&directory);
        }
        RemoteResponse::success(request.id, json!({ "removed": removed }))
    }

    fn resolve_watch_add(&self, path: &str) -> Result<PathBuf, String> {
        let path = self.resolve_workspace_path(path, true)?;
        if is_watch_skipped(&path) {
            return Err("directory is excluded from watching".to_string());
        }
        if !path.is_dir() {
            return Err("watch path is not a directory".to_string());
        }
        Ok(path)
    }

    fn resolve_watch_remove(&self, path: &str) -> Result<PathBuf, String> {
        self.resolve_workspace_path(path, false)
    }

    fn resolve_workspace_path(&self, path: &str, must_exist: bool) -> Result<PathBuf, String> {
        let root = self.root.as_ref().ok_or("handshake is required")?;
        let candidate = workspace_candidate(root, path)?;
        match fs::canonicalize(&candidate) {
            Ok(canonical) if canonical.starts_with(root) => Ok(canonical),
            Ok(_) => Err("path is outside the workspace root".to_string()),
            Err(error) if must_exist => Err(format!("watch path does not exist: {error}")),
            Err(_) => canonicalize_missing_path_inside_root(root, &candidate),
        }
    }

    fn open_pty(&self, request: RemoteRequest, output: SharedOutput) -> RemoteResponse {
        let params = match serde_json::from_value::<PtyOpenParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let cwd = match self.resolve_pty_cwd(params.cwd.as_deref()) {
            Ok(path) => path,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_cwd", error),
        };
        if params.cols == 0 || params.rows == 0 {
            return RemoteResponse::failure(
                request.id,
                "invalid_size",
                "PTY dimensions must be greater than zero",
            );
        }
        if self
            .ptys
            .lock()
            .map(|ptys| ptys.contains_key(&params.pty_id))
            .unwrap_or(true)
        {
            return RemoteResponse::failure(request.id, "duplicate_pty", "PTY id already exists");
        }

        let pty_system = native_pty_system();
        let size = PtySize {
            rows: params.rows,
            cols: params.cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = match pty_system.openpty(size) {
            Ok(pair) => pair,
            Err(error) => {
                return RemoteResponse::failure(request.id, "pty_open_failed", error.to_string())
            }
        };

        let mux_mode = params.multiplexer_mode.as_deref().unwrap_or("auto");

        let effective_cwd_str = cwd.to_string_lossy().into_owned();
        let s_cwd = effective_cwd_str.replace('\'', "'\\''");
        let cwd_flag = format!("-c '{s_cwd}' ");
        let cd_prefix = format!("cd -- '{s_cwd}' && ");

        let shell_wrapper = format!(
            "export VOKTTY_TERMINAL=1; _voktty_shell=\"${{SHELL:-/bin/sh}}\"; _voktty_integration=\"$HOME/.voktty/shell-integration/{REMOTE_SHELL_INTEGRATION_VERSION}\"; case \"${{_voktty_shell##*/}}\" in bash) if [ -r \"$_voktty_integration/bashrc\" ]; then exec \"$_voktty_shell\" --rcfile \"$_voktty_integration/bashrc\" -i; fi ;; zsh) if [ -r \"$_voktty_integration/zsh/.zshrc\" ]; then export VOKTTY_USER_ZDOTDIR=\"${{ZDOTDIR:-$HOME}}\" ZDOTDIR=\"$_voktty_integration/zsh\"; exec \"$_voktty_shell\" -l; fi ;; fish) if [ -r \"$_voktty_integration/init.fish\" ]; then export fish_features=no-mark-prompt; exec \"$_voktty_shell\" -i -C 'functions -q __voktty_install_prompt; or source \"$HOME/.voktty/shell-integration/{REMOTE_SHELL_INTEGRATION_VERSION}/init.fish\"; functions -q __voktty_install_prompt; and __voktty_install_prompt'; fi ;; esac; exec \"$_voktty_shell\" -l"
        );

        let sh_cmd = format!("/bin/sh -c '{}'", shell_wrapper.replace('\'', "'\\''"));
        let sh_cmd_quoted = format!("'{}'", sh_cmd.replace('\'', "'\\''"));

        let (mut command, tmux_name) = if mux_mode == "none" {
            let script = format!("{cd_prefix}{shell_wrapper}");
            let mut cmd = CommandBuilder::new("/bin/sh");
            cmd.args(["-c", &script]);
            (cmd, None)
        } else {
            let session_name = params
                .tmux_session_name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("voktty");
            let sanitized_name: String = session_name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                .collect();
            let session_name = if sanitized_name.is_empty() {
                "voktty".to_string()
            } else {
                sanitized_name
            };

            let action = params.multiplexer_action.as_deref().unwrap_or("auto");

            let tmux_args = match action {
                "attach_force" => format!("tmux attach -d -t '{session_name}' 2>/dev/null || tmux new-session {cwd_flag}-s '{session_name}' {sh_cmd_quoted}"),
                "new" => format!("tmux new-session {cwd_flag}-s '{session_name}' {sh_cmd_quoted} 2>/dev/null || tmux new-session {cwd_flag}{sh_cmd_quoted}"),
                _ => format!("tmux new-session -A {cwd_flag}-s '{session_name}' {sh_cmd_quoted}"),
            };

            let screen_args = match action {
                "attach_force" => format!(
                    "screen -d -r '{session_name}' 2>/dev/null || screen -S '{session_name}' {sh_cmd_quoted}"
                ),
                "new" => format!("screen -S '{session_name}' {sh_cmd_quoted} 2>/dev/null || screen {sh_cmd_quoted}"),
                _ => format!("screen -xRR -S '{session_name}' {sh_cmd_quoted}"),
            };

            let cd_prefix = format!("cd -- '{s_cwd}' 2>/dev/null || true; ");
            let default_cmd =
                format!("tmux set -g default-command {sh_cmd_quoted} 2>/dev/null || true; ");

            let script = format!(
                "{cd_prefix}if command -v tmux >/dev/null 2>&1; then tmux set -g allow-passthrough on 2>/dev/null || true; {default_cmd}exec {tmux_args}; elif command -v screen >/dev/null 2>&1; then exec {screen_args}; else {shell_wrapper}; fi"
            );

            let mut cmd = CommandBuilder::new("/bin/sh");
            cmd.args(["-c", &script]);
            (cmd, Some(session_name))
        };
        command.cwd(cwd.clone());
        command.env("TERM", "xterm-256color");
        command.env("COLORTERM", "truecolor");
        command.env("VOKTTY_TERMINAL", "1");
        if params.blocks.unwrap_or(false) {
            command.env("VOKTTY_BLOCKS", "1");
        }
        let mut child = match pair.slave.spawn_command(command) {
            Ok(child) => child,
            Err(error) => {
                return RemoteResponse::failure(request.id, "pty_spawn_failed", error.to_string())
            }
        };
        let child_pid = child.process_id();
        drop(pair.slave);
        let reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(error) => {
                let _ = child.kill();
                return RemoteResponse::failure(request.id, "pty_reader_failed", error.to_string());
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(error) => {
                let _ = child.kill();
                return RemoteResponse::failure(request.id, "pty_writer_failed", error.to_string());
            }
        };
        let pty = Arc::new(RemotePty {
            killer: Mutex::new(child.clone_killer()),
            writer: Mutex::new(writer),
            master: Mutex::new(pair.master),
            tmux_session_name: tmux_name,
            child_pid,
        });
        if let Ok(mut ptys) = self.ptys.lock() {
            ptys.insert(params.pty_id, pty.clone());
        } else {
            let _ = pty.killer.lock().map(|mut killer| killer.kill());
            return RemoteResponse::failure(request.id, "internal_error", "PTY state is poisoned");
        }

        let pty_id = params.pty_id;
        let output_reader = output.clone();
        let reader_thread = match thread::Builder::new()
            .name(format!("voktty-remote-pty-reader-{pty_id}"))
            .spawn(move || stream_pty_output(pty_id, reader, output_reader))
        {
            Ok(thread) => thread,
            Err(error) => {
                self.remove_pty(pty_id);
                return RemoteResponse::failure(request.id, "pty_reader_failed", error.to_string());
            }
        };
        let ptys = self.ptys.clone();
        if let Err(error) = thread::Builder::new()
            .name(format!("voktty-remote-pty-waiter-{pty_id}"))
            .spawn(move || {
                let code = child
                    .wait()
                    .map(|status| status.exit_code() as i32)
                    .unwrap_or(-1);
                let _ = reader_thread.join();
                if let Ok(mut sessions) = ptys.lock() {
                    sessions.remove(&pty_id);
                }
                let _ = send_frame(&output, &Frame::PtyExit { pty_id, code });
            })
        {
            self.remove_pty(pty_id);
            return RemoteResponse::failure(request.id, "pty_waiter_failed", error.to_string());
        }

        RemoteResponse::success(
            request.id,
            json!({ "ptyId": pty_id, "cwd": cwd, "cols": params.cols, "rows": params.rows }),
        )
    }

    fn write_pty(&self, pty_id: u64, data: &[u8]) -> Result<(), String> {
        let pty = self.find_pty(pty_id)?;
        let result = pty
            .writer
            .lock()
            .map_err(|_| "PTY writer is poisoned".to_string())?
            .write_all(data)
            .map_err(|error| error.to_string());
        result
    }

    fn resize_pty(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<PtyResizeParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        if params.cols == 0 || params.rows == 0 {
            return RemoteResponse::failure(request.id, "invalid_size", "invalid PTY dimensions");
        }
        let pty = match self.find_pty(params.pty_id) {
            Ok(pty) => pty,
            Err(error) => return RemoteResponse::failure(request.id, "pty_not_found", error),
        };
        let result = pty
            .master
            .lock()
            .map_err(|_| "PTY master is poisoned".to_string())
            .and_then(|master| {
                master
                    .resize(PtySize {
                        rows: params.rows,
                        cols: params.cols,
                        pixel_width: 0,
                        pixel_height: 0,
                    })
                    .map_err(|error| error.to_string())
            });
        match result {
            Ok(()) => RemoteResponse::success(request.id, json!({ "ptyId": params.pty_id })),
            Err(error) => RemoteResponse::failure(request.id, "pty_resize_failed", error),
        }
    }

    fn close_pty(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<PtyIdParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        if let Some(pty) = self.remove_pty(params.pty_id) {
            let _ = pty.killer.lock().map(|mut killer| killer.kill());
        }
        RemoteResponse::success(request.id, json!({ "ptyId": params.pty_id }))
    }

    fn get_cwd_pty(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<PtyIdParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let pty = match self
            .ptys
            .lock()
            .ok()
            .and_then(|p| p.get(&params.pty_id).cloned())
        {
            Some(pty) => pty,
            None => {
                return RemoteResponse::failure(
                    request.id,
                    "pty_not_found",
                    "PTY session not found",
                )
            }
        };

        // 1. If tmux session name is present, try asking tmux for the pane current path
        if let Some(ref session_name) = pty.tmux_session_name {
            if let Ok(output) = std::process::Command::new("tmux")
                .args([
                    "display-message",
                    "-p",
                    "-t",
                    session_name,
                    "#{pane_current_path}",
                ])
                .output()
            {
                if output.status.success() {
                    let cwd = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    if !cwd.is_empty() && Path::new(&cwd).is_dir() {
                        return RemoteResponse::success(request.id, json!({ "cwd": cwd }));
                    }
                }
            }
        }

        // 2. On Linux, try reading /proc/<pid>/cwd
        if let Some(pid) = pty.child_pid {
            if let Ok(target) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
                let cwd = target.to_string_lossy().into_owned();
                if !cwd.is_empty() && Path::new(&cwd).is_dir() {
                    return RemoteResponse::success(request.id, json!({ "cwd": cwd }));
                }
            }
        }

        // 3. Fallback to workspace root
        let fallback = self
            .root
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| ".".to_string());
        RemoteResponse::success(request.id, json!({ "cwd": fallback }))
    }

    fn git_exec(&self, request: RemoteRequest) -> RemoteResponse {
        self.git_exec_with_workspace_cwd(request, false, false)
    }

    fn git_exec_workspace(&self, request: RemoteRequest) -> RemoteResponse {
        self.git_exec_with_workspace_cwd(request, true, false)
    }

    fn git_exec_workspace_input(&self, request: RemoteRequest) -> RemoteResponse {
        self.git_exec_with_workspace_cwd(request, true, true)
    }

    fn git_exec_with_workspace_cwd(
        &self,
        request: RemoteRequest,
        constrain_cwd: bool,
        allow_input: bool,
    ) -> RemoteResponse {
        let params = match serde_json::from_value::<GitExecParams>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        let stdin = match params.stdin {
            Some(input) if allow_input => {
                if input.len() > MAX_GIT_INPUT_BYTES {
                    return RemoteResponse::failure(
                        request.id,
                        "input_too_large",
                        "Git input exceeds the remote file limit",
                    );
                }
                if !valid_git_hash_object_input_args(&params.args) {
                    return RemoteResponse::failure(
                        request.id,
                        "invalid_params",
                        "Git input is supported only for a root-relative hash-object request",
                    );
                }
                Some(input.into_bytes())
            }
            Some(_) => {
                return RemoteResponse::failure(
                    request.id,
                    "invalid_params",
                    "this Git method does not accept input",
                )
            }
            None if allow_input => {
                return RemoteResponse::failure(
                    request.id,
                    "invalid_params",
                    "Git input is required",
                )
            }
            None => None,
        };

        let cwd = if constrain_cwd {
            let requested = params
                .cwd
                .as_deref()
                .filter(|path| !path.trim().is_empty())
                .unwrap_or(".");
            match self.resolve_existing_directory(requested) {
                Ok(path) => Some(path),
                Err(error) => return RemoteResponse::failure(request.id, "invalid_cwd", error),
            }
        } else {
            match &params.cwd {
                Some(s) if !s.trim().is_empty() => {
                    let path = expand_home(Path::new(s));
                    if !path.is_dir() {
                        return RemoteResponse::failure(
                            request.id,
                            "invalid_cwd",
                            "working directory is not a directory",
                        );
                    }
                    Some(path)
                }
                _ => self.root.clone(),
            }
        };

        let timeout_secs = params.timeout_secs.unwrap_or(30).clamp(1, 300);
        let dur = Duration::from_secs(timeout_secs);
        let max_output_bytes = params
            .max_output_bytes
            .unwrap_or(MAX_GIT_OUTPUT_BYTES)
            .clamp(1, MAX_GIT_OUTPUT_BYTES);

        let mut cmd = std::process::Command::new("git");
        cmd.args(&params.args);
        if let Some(dir) = &cwd {
            cmd.current_dir(dir);
        }
        let default_path = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
        let path_env = match std::env::var("PATH") {
            Ok(p) if !p.trim().is_empty() => format!("{default_path}:{p}"),
            _ => default_path.to_string(),
        };
        cmd.env("PATH", path_env)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "")
            .env("SSH_ASKPASS", "")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GCM_INTERACTIVE", "Never")
            .env("GCM_PROVIDER", "")
            .env("LC_ALL", "C")
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) => {
                return RemoteResponse::failure(request.id, "spawn_failed", error.to_string());
            }
        };

        let stdin_writer = match (stdin, child.stdin.take()) {
            (Some(input), Some(mut pipe)) => match thread::Builder::new()
                .name("voktty-remote-git-input".to_string())
                .spawn(move || pipe.write_all(&input))
            {
                Ok(writer) => Some(writer),
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return RemoteResponse::failure(
                        request.id,
                        "stdin_write_failed",
                        error.to_string(),
                    );
                }
            },
            (Some(_), None) => {
                let _ = child.kill();
                let _ = child.wait();
                return RemoteResponse::failure(
                    request.id,
                    "stdin_write_failed",
                    "Git input pipe was unavailable",
                );
            }
            (None, _) => None,
        };

        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let stdout_handle = thread::spawn(move || {
            stdout_pipe
                .and_then(|pipe| read_capped(pipe, max_output_bytes).ok())
                .unwrap_or_default()
        });
        let stderr_handle = thread::spawn(move || {
            stderr_pipe
                .and_then(|pipe| read_capped(pipe, max_output_bytes).ok())
                .unwrap_or_default()
        });

        let (tx, rx) = mpsc::channel();
        let child_killer = Arc::new(Mutex::new(child));
        let child_waiter = child_killer.clone();

        thread::spawn(move || {
            let res = child_waiter.lock().unwrap().wait();
            let _ = tx.send(res);
        });

        let (exit_code, timed_out) = match rx.recv_timeout(dur) {
            Ok(Ok(status)) => (status.code(), false),
            Ok(Err(_)) => (None, false),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Ok(mut c) = child_killer.lock() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                (None, true)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => (None, false),
        };

        let stdout_output = stdout_handle.join().unwrap_or_default();
        let stderr_output = stderr_handle.join().unwrap_or_default();

        if let Some(writer) = stdin_writer {
            match writer.join() {
                Ok(Ok(())) => {}
                Ok(Err(_)) if timed_out => {}
                Ok(Err(error)) => {
                    return RemoteResponse::failure(
                        request.id,
                        "stdin_write_failed",
                        error.to_string(),
                    )
                }
                Err(_) if timed_out => {}
                Err(_) => {
                    return RemoteResponse::failure(
                        request.id,
                        "stdin_write_failed",
                        "Git input writer stopped unexpectedly",
                    )
                }
            }
        }

        let stdout_base64 = base64::engine::general_purpose::STANDARD.encode(&stdout_output.bytes);
        let stderr_string = String::from_utf8_lossy(&stderr_output.bytes).into_owned();

        RemoteResponse::success(
            request.id,
            json!({
                "stdout": stdout_base64,
                "stderr": stderr_string,
                "stdoutTruncated": stdout_output.truncated,
                "stderrTruncated": stderr_output.truncated,
                "exitCode": exit_code,
                "timedOut": timed_out,
            }),
        )
    }

    fn opencode_service(&self, request: RemoteRequest) -> RemoteResponse {
        let params = match serde_json::from_value::<opencode_service::Params>(request.params) {
            Ok(params) => params,
            Err(error) => {
                return RemoteResponse::failure(request.id, "invalid_params", error.to_string())
            }
        };
        if params.cwd.trim().is_empty() {
            return RemoteResponse::failure(
                request.id,
                "invalid_cwd",
                "working directory is required",
            );
        }
        let cwd = match self.resolve_pty_cwd(Some(&params.cwd)) {
            Ok(cwd) => cwd,
            Err(error) => return RemoteResponse::failure(request.id, "invalid_cwd", error),
        };
        match opencode_service::run(params.action, &cwd) {
            Ok(stdout) => RemoteResponse::success(request.id, json!({ "stdout": stdout })),
            Err(error) => RemoteResponse::failure(request.id, "opencode_service_failed", error),
        }
    }

    fn find_pty(&self, pty_id: u64) -> Result<Arc<RemotePty>, String> {
        self.ptys
            .lock()
            .map_err(|_| "PTY state is poisoned".to_string())?
            .get(&pty_id)
            .cloned()
            .ok_or_else(|| "PTY not found".to_string())
    }

    fn remove_pty(&self, pty_id: u64) -> Option<Arc<RemotePty>> {
        self.ptys.lock().ok()?.remove(&pty_id)
    }

    fn resolve_pty_cwd(&self, cwd: Option<&str>) -> Result<PathBuf, String> {
        let root = self.root.as_ref().ok_or("handshake is required")?;
        let requested = cwd.filter(|value| !value.trim().is_empty());
        let Some(value) = requested else {
            return Ok(root.clone());
        };

        let candidate = if Path::new(value).is_absolute() {
            PathBuf::from(value)
        } else {
            root.join(safe_relative_path(value)?)
        };
        let canonical = fs::canonicalize(&candidate).map_err(|e| e.to_string())?;

        // Containment is checked after canonicalizing and for both forms, so
        // neither an absolute path nor a symlink inside the root can land the
        // shell outside the workspace the user authorized.
        if !canonical.starts_with(root) {
            return Err("PTY working directory is outside the workspace root".to_string());
        }
        if !canonical.is_dir() {
            return Err("PTY working directory is not a directory".to_string());
        }
        Ok(canonical)
    }

    fn resolve_existing(&self, path: Option<&str>) -> Result<PathBuf, String> {
        let root = self.root.as_ref().ok_or("handshake is required")?;
        let candidate = workspace_candidate(root, path.unwrap_or("."))?;
        if !candidate.exists() && fs::symlink_metadata(&candidate).is_err() {
            return Err("path does not exist".to_string());
        }
        Ok(candidate)
    }

    fn resolve_for_write(&self, path: &str) -> Result<PathBuf, String> {
        let root = self.root.as_ref().ok_or("handshake is required")?;
        resolve_for_write_path(root, path)
    }

    fn resolve_existing_directory(&self, path: &str) -> Result<PathBuf, String> {
        let root = self.root.as_ref().ok_or("handshake is required")?;
        let candidate = workspace_candidate(root, path)?;
        let canonical = fs::canonicalize(candidate).map_err(|error| error.to_string())?;
        if !canonical.starts_with(root) {
            return Err("path is outside the workspace root".to_string());
        }
        if !canonical.is_dir() {
            return Err("path is not a directory".to_string());
        }
        Ok(canonical)
    }

    fn resolve_entry(&self, path: Option<&str>) -> Result<PathBuf, String> {
        let root = self.root.as_ref().ok_or("handshake is required")?;
        let candidate = workspace_candidate(root, path.unwrap_or("."))?;
        if candidate == *root {
            return Err("workspace root cannot be renamed or deleted".to_string());
        }
        if !candidate.exists() && fs::symlink_metadata(&candidate).is_err() {
            return Err("path does not exist".to_string());
        }
        let parent = candidate.parent().ok_or("path has no parent")?;
        let canonical_parent = fs::canonicalize(parent).map_err(|e| e.to_string())?;
        if !canonical_parent.starts_with(root) {
            return Err("path is outside the workspace root".to_string());
        }
        Ok(candidate)
    }

    fn resolve_new_path(&self, path: Option<&str>) -> Result<PathBuf, String> {
        let root = self.root.as_ref().ok_or("handshake is required")?;
        let candidate = workspace_candidate(root, path.unwrap_or("."))?;
        if candidate == *root {
            return Err("path must not be the workspace root".to_string());
        }
        let parent = candidate.parent().ok_or("path has no parent")?;
        let canonical_parent = fs::canonicalize(parent).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                "parent directory does not exist".to_string()
            } else {
                e.to_string()
            }
        })?;
        if !canonical_parent.starts_with(root) {
            return Err("path is outside the workspace root".to_string());
        }
        if fs::symlink_metadata(&candidate).is_ok() {
            return Err("path already exists".to_string());
        }
        Ok(canonical_parent.join(candidate.file_name().ok_or("path has no name")?))
    }
}

fn workspace_candidate(root: &Path, path: &str) -> Result<PathBuf, String> {
    let raw = Path::new(path);
    let relative = if raw.is_absolute() {
        raw.strip_prefix(root)
            .map_err(|_| "path is outside the workspace root".to_string())?
    } else {
        raw
    };
    let relative = relative
        .to_str()
        .ok_or_else(|| "path is not valid UTF-8".to_string())?;
    if relative.is_empty() {
        return Ok(root.to_path_buf());
    }
    Ok(root.join(safe_relative_path(relative)?))
}

fn canonicalize_missing_path_inside_root(root: &Path, candidate: &Path) -> Result<PathBuf, String> {
    let mut current = candidate.to_path_buf();
    let mut missing = Vec::<std::ffi::OsString>::new();
    loop {
        match fs::canonicalize(&current) {
            Ok(canonical) => {
                if !canonical.starts_with(root) {
                    return Err("path is outside the workspace root".to_string());
                }
                let mut resolved = canonical;
                for component in missing.iter().rev() {
                    resolved.push(component);
                }
                return Ok(resolved);
            }
            Err(error)
                if error.kind() == io::ErrorKind::NotFound
                    && fs::symlink_metadata(&current).is_err() =>
            {
                missing.push(
                    current
                        .file_name()
                        .ok_or("path has no name")?
                        .to_os_string(),
                );
                current = current
                    .parent()
                    .ok_or("path has no existing parent")?
                    .to_path_buf();
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn resolve_for_write_path(root: &Path, path: &str) -> Result<PathBuf, String> {
    let candidate = workspace_candidate(root, path)?;
    if candidate == root {
        return Err("workspace root cannot be replaced".to_string());
    }
    let parent = candidate.parent().ok_or("path has no parent")?;
    let canonical_parent = fs::canonicalize(parent).map_err(|error| {
        if error.kind() == io::ErrorKind::NotFound {
            "parent directory does not exist".to_string()
        } else {
            error.to_string()
        }
    })?;
    if !canonical_parent.starts_with(root) {
        return Err("path is outside the workspace root".to_string());
    }
    let target = canonical_parent.join(candidate.file_name().ok_or("path has no name")?);
    match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.file_type().is_symlink() => match fs::canonicalize(&target) {
            Ok(canonical) if canonical.starts_with(root) && canonical.is_file() => Ok(canonical),
            Ok(canonical) if !canonical.starts_with(root) => {
                Err("path is outside the workspace root".to_string())
            }
            Ok(_) => Err("path is not a file".to_string()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(target),
            Err(error) => Err(error.to_string()),
        },
        Ok(metadata) => {
            let canonical = fs::canonicalize(&target).map_err(|error| error.to_string())?;
            if !canonical.starts_with(root) {
                return Err("path is outside the workspace root".to_string());
            }
            if !metadata.is_file() {
                return Err("path is not a file".to_string());
            }
            Ok(canonical)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(target),
        Err(error) => Err(error.to_string()),
    }
}

fn ensure_expected_content(path: &Path, expected: Option<&str>) -> Result<(), String> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let mut current = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_end(&mut current))
        .map_err(|_| "File changed on disk; save cancelled.".to_string())?;
    if current.len() as u64 > MAX_FILE_BYTES || current != expected.as_bytes() {
        return Err("File changed on disk; save cancelled.".to_string());
    }
    Ok(())
}

fn write_atomic_checked(
    root: &Path,
    path: &Path,
    content: &[u8],
    expected: Option<&str>,
) -> Result<(), String> {
    let requested = path.to_string_lossy();
    let validated = resolve_for_write_path(root, &requested)?;
    ensure_expected_content(&validated, expected)?;
    let requested = requested.into_owned();
    write_atomic_with_pre_replace(&validated, content, || {
        let current = resolve_for_write_path(root, &requested).map_err(io::Error::other)?;
        if current != validated {
            return Err(io::Error::other("workspace path changed while saving"));
        }
        ensure_expected_content(&current, expected).map_err(io::Error::other)
    })
    .map_err(|error| error.to_string())
}

fn write_atomic_with_pre_replace(
    path: &Path,
    content: &[u8],
    before_replace: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    let suffix = format!(
        ".voktty-write.tmp.{}.{}",
        std::process::id(),
        unique_suffix()
    );
    let temporary = parent.join(suffix);
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(content)?;
        file.sync_all()?;
        if let Ok(metadata) = fs::metadata(path) {
            file.set_permissions(metadata.permissions())?;
        }
        drop(file);
        before_replace()?;
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[derive(Default)]
struct CopyBudget {
    entries: usize,
    bytes: u64,
}

fn unique_copy_name(directory: &Path, name: &str) -> String {
    let (stem, extension) = match name.rfind('.') {
        Some(index) if index > 0 => (&name[..index], &name[index..]),
        _ => (name, ""),
    };
    for index in 0..=1000 {
        let candidate = match index {
            0 => name.to_string(),
            1 => format!("{stem} copy{extension}"),
            number => format!("{stem} copy {number}{extension}"),
        };
        if fs::symlink_metadata(directory.join(&candidate)).is_err() {
            return candidate;
        }
    }
    format!("{stem} copy {}{extension}", unique_suffix())
}

fn copy_entry(
    root: &Path,
    source: &Path,
    destination: &Path,
    budget: &mut CopyBudget,
) -> io::Result<()> {
    let link_metadata = fs::symlink_metadata(source)?;
    if link_metadata.file_type().is_symlink() {
        let canonical = fs::canonicalize(source)?;
        if !canonical.starts_with(root) {
            return Err(io::Error::other(
                "copy source is outside the workspace root",
            ));
        }
        return copy_entry(root, &canonical, destination, budget);
    }
    budget.entries = budget
        .entries
        .checked_add(1)
        .filter(|entries| *entries <= MAX_COPY_ENTRIES)
        .ok_or_else(|| io::Error::other("copy exceeds the remote entry limit"))?;
    let canonical = fs::canonicalize(source)?;
    if !canonical.starts_with(root) {
        return Err(io::Error::other(
            "copy source is outside the workspace root",
        ));
    }
    let metadata = fs::metadata(&canonical)?;
    if metadata.is_dir() {
        fs::create_dir(destination)?;
        for entry in fs::read_dir(&canonical)? {
            let entry = entry?;
            copy_entry(
                root,
                &entry.path(),
                &destination.join(entry.file_name()),
                budget,
            )?;
        }
        return Ok(());
    }
    if !metadata.is_file() {
        return Err(io::Error::other("copy source is not a regular file"));
    }
    budget.bytes = budget
        .bytes
        .checked_add(metadata.len())
        .filter(|bytes| *bytes <= MAX_COPY_BYTES)
        .ok_or_else(|| io::Error::other("copy exceeds the remote byte limit"))?;
    let copied = fs::copy(canonical, destination)?;
    if copied != metadata.len() {
        return Err(io::Error::other("copy source changed while being read"));
    }
    Ok(())
}

fn remove_copied_entry(path: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

struct RemoteWorkspaceEdit {
    root: PathBuf,
}

impl RemoteWorkspaceEdit {
    fn resolve_file(&self, relative: &str) -> Result<PathBuf, String> {
        let candidate = workspace_candidate(&self.root, relative)?;
        if !candidate.exists() && fs::symlink_metadata(&candidate).is_err() {
            return Err("replacement target does not exist".to_string());
        }
        let canonical = fs::canonicalize(&candidate).map_err(|error| error.to_string())?;
        if !canonical.starts_with(&self.root) {
            return Err("replacement target is outside the workspace root".to_string());
        }
        let metadata = fs::metadata(&canonical).map_err(|error| error.to_string())?;
        if !metadata.is_file() {
            return Err("replacement target must be a regular file".to_string());
        }
        Ok(canonical)
    }
}

impl WorkspaceEditFs for RemoteWorkspaceEdit {
    fn read(&mut self, path: &str) -> Result<DiskFile, String> {
        let path = self.resolve_file(path)?;
        let before = fs::metadata(&path).map_err(|error| error.to_string())?;
        let bytes = fs::read(&path).map_err(|error| error.to_string())?;
        let after = fs::metadata(&path).map_err(|error| error.to_string())?;
        if before.len() != after.len() || modified_millis(&before) != modified_millis(&after) {
            return Err("replacement target changed while it was read".to_string());
        }
        let content = String::from_utf8(bytes)
            .map_err(|_| "replacement target is not valid UTF-8".to_string())?;
        Ok(DiskFile {
            content,
            mtime: modified_millis(&after),
        })
    }

    fn write_atomic(&mut self, path: &str, content: &str) -> Result<(), String> {
        let path = self.resolve_file(path)?;
        write_atomic_checked(&self.root, &path, content.as_bytes(), None)
    }
}

fn unique_suffix() -> u128 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default()
}

#[derive(Deserialize)]
struct HandshakeParams {
    #[serde(rename = "workspaceRoot")]
    workspace_root: String,
}

#[derive(Deserialize)]
struct PathParams {
    path: Option<String>,
    #[serde(rename = "directoriesOnly")]
    directories_only: Option<bool>,
}

#[derive(Deserialize)]
struct CountTextLinesParams {
    paths: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadFilePreviewParams {
    path: String,
    max_lines: Option<usize>,
    start_line: Option<usize>,
}

#[derive(Deserialize)]
struct RenameParams {
    from: Option<String>,
    to: Option<String>,
}

#[derive(Deserialize)]
struct WriteFileParams {
    path: String,
    content: String,
    #[serde(rename = "expectedContent")]
    expected_content: Option<String>,
}

#[derive(Deserialize)]
struct CopyParams {
    from: String,
    #[serde(rename = "destParent")]
    dest_parent: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplacePreviewParams {
    spec: ReplaceSpec,
    paths: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplaceApplyParams {
    spec: ReplaceSpec,
    targets: Vec<ReplaceTarget>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceEditPreviewParams {
    documents: Vec<WorkspaceTextDocumentEdit>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkspaceEditApplyParams {
    targets: Vec<WorkspaceTextEditTarget>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentProbeParams {
    command: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProcSpawnParams {
    command: String,
    attach_id: u64,
    args: Option<Vec<String>>,
    cwd: Option<String>,
    label: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProcAttachParams {
    proc_id: String,
    attach_id: u64,
    from_offset: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProcDetachParams {
    attach_id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProcKillParams {
    proc_id: String,
    signal: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProcCloseParams {
    proc_id: String,
    force: Option<bool>,
}
#[derive(Deserialize)]
struct PtyOpenParams {
    #[serde(rename = "ptyId")]
    pty_id: u64,
    cols: u16,
    rows: u16,
    cwd: Option<String>,
    blocks: Option<bool>,
    #[serde(rename = "multiplexerMode")]
    multiplexer_mode: Option<String>,
    #[serde(rename = "tmuxSessionName")]
    tmux_session_name: Option<String>,
    #[serde(rename = "multiplexerAction")]
    multiplexer_action: Option<String>,
}

#[derive(Deserialize)]
struct PtyResizeParams {
    #[serde(rename = "ptyId")]
    pty_id: u64,
    cols: u16,
    rows: u16,
}

#[derive(Deserialize)]
struct PtyIdParams {
    #[serde(rename = "ptyId")]
    pty_id: u64,
}

#[derive(Deserialize)]
struct WatchParams {
    paths: Vec<String>,
}

#[derive(Deserialize)]
struct WatchTreeParams {
    root: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GitExecParams {
    cwd: Option<String>,
    args: Vec<String>,
    timeout_secs: Option<u64>,
    max_output_bytes: Option<usize>,
    stdin: Option<String>,
}

fn valid_git_hash_object_input_args(args: &[String]) -> bool {
    if args.len() != 5
        || args[0] != "hash-object"
        || args[1] != "-w"
        || args[2] != "--path"
        || args[4] != "--stdin"
    {
        return false;
    }
    let path = &args[3];
    !path.is_empty()
        && !Path::new(path).is_absolute()
        && !path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        && safe_relative_path(path).is_ok()
}

fn canonical_directory(path: &Path) -> Result<PathBuf, String> {
    let expanded = expand_home(path);
    let canonical = fs::canonicalize(&expanded)
        .map_err(|_| "workspace root must be an existing accessible directory".to_string())?;
    if !canonical.is_dir() {
        return Err("workspace root must be an existing accessible directory".to_string());
    }
    Ok(canonical)
}

fn expand_home(path: &Path) -> PathBuf {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return path.to_path_buf();
    };
    if path == Path::new("~") {
        return home;
    }
    if let Ok(relative) = path.strip_prefix("~") {
        if relative
            .components()
            .next()
            .is_some_and(|component| matches!(component, Component::Normal(_)))
        {
            return home.join(relative);
        }
    }
    path.to_path_buf()
}

fn safe_relative_path(path: &str) -> Result<PathBuf, String> {
    let path = Path::new(path);
    if path.is_absolute() {
        return Err("path must be relative to the workspace root".to_string());
    }
    if path.components().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err("path traversal is not allowed".to_string());
    }
    Ok(path.to_path_buf())
}

fn read_directory(path: &Path, directories_only: bool) -> Result<Vec<Value>, String> {
    let mut entries = Vec::new();
    let mut scanned = 0;
    for entry in fs::read_dir(path).map_err(|error| error.to_string())? {
        let Ok(entry) = entry else { continue };
        scanned += 1;
        if scanned > MAX_DIRECTORY_ENTRIES {
            return Err("directory exceeds the remote entry limit".to_string());
        }
        if directories_only {
            if let Some(name) = directory_name(&entry)? {
                entries.push(json!({
                    "name": name,
                    "kind": "directory"
                }));
            }
            continue;
        }
        entries.push(directory_entry(&entry)?);
    }
    entries.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));
    Ok(entries)
}

fn directory_name(entry: &fs::DirEntry) -> Result<Option<String>, String> {
    let file_type = entry.file_type().map_err(|error| error.to_string())?;
    let is_directory = if file_type.is_symlink() {
        fs::metadata(entry.path())
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false)
    } else {
        file_type.is_dir()
    };
    Ok(is_directory.then(|| entry.file_name().to_string_lossy().into_owned()))
}

fn directory_entry(entry: &fs::DirEntry) -> Result<Value, String> {
    let link_metadata = fs::symlink_metadata(entry.path()).map_err(|error| error.to_string())?;
    let is_symlink = link_metadata.file_type().is_symlink();
    let (metadata, is_dir) = if is_symlink {
        match fs::metadata(entry.path()) {
            Ok(target_meta) => {
                let is_dir = target_meta.is_dir();
                (target_meta, is_dir)
            }
            Err(_) => (link_metadata.clone(), false),
        }
    } else {
        (link_metadata.clone(), link_metadata.is_dir())
    };
    let kind = if is_dir {
        "directory"
    } else if is_symlink {
        "symlink"
    } else {
        "file"
    };
    let name = entry.file_name().to_string_lossy().into_owned();
    Ok(json!({
        "name": name,
        "kind": kind,
        "isSymlink": is_symlink,
        "size": metadata.len(),
        "mtime": modified_millis(&metadata)
    }))
}

fn modified_millis(metadata: &fs::Metadata) -> u64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn is_watch_skipped(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| WATCH_SKIP_DIRS.contains(&name))
}

fn drain_watch_events(
    receiver: mpsc::Receiver<notify::Result<Event>>,
    output: SharedOutput,
    root: PathBuf,
    watch: Arc<Mutex<RemoteWatch>>,
) {
    loop {
        let first = match receiver.recv() {
            Ok(event) => event,
            Err(_) => return,
        };
        let mut paths = HashSet::new();
        maintain_tree_watches(&watch, &first);
        collect_watch_paths(&mut paths, first, &root);
        let deadline = Instant::now() + WATCH_MAX_WINDOW;
        loop {
            let timeout = WATCH_DEBOUNCE.min(deadline.saturating_duration_since(Instant::now()));
            match receiver.recv_timeout(timeout) {
                Ok(event) => {
                    maintain_tree_watches(&watch, &event);
                    collect_watch_paths(&mut paths, event, &root);
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        if paths.is_empty() {
            continue;
        }
        let mut paths: Vec<String> = paths.into_iter().collect();
        paths.sort();
        if send_frame(&output, &Frame::FsChanged(RemoteFsChanged { paths })).is_err() {
            return;
        }
    }
}

fn watched_directory_count(watch: &RemoteWatch) -> usize {
    watch.refcounts.len()
        + watch
            .tree_roots
            .values()
            .map(|tree| tree.watched_dirs.len())
            .sum::<usize>()
}

fn walk_watchable_dirs(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            found.push(directory);
            continue;
        };
        found.push(directory);
        for entry in entries.flatten() {
            let path = entry.path();
            if is_watch_skipped(&path) {
                continue;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                stack.push(path);
            }
        }
    }
    found
}

fn maintain_tree_watches(watch: &Arc<Mutex<RemoteWatch>>, event: &notify::Result<Event>) {
    let Ok(event) = event else { return };
    let is_create = matches!(event.kind, EventKind::Create(_));
    let is_remove = matches!(event.kind, EventKind::Remove(_));
    if !is_create && !is_remove {
        return;
    }
    let Ok(mut watch) = watch.lock() else { return };
    for path in &event.paths {
        let Some(parent) = path.parent() else {
            continue;
        };
        let root = watch
            .tree_roots
            .iter()
            .find(|(_, tree)| tree.watched_dirs.contains(parent))
            .map(|(root, _)| root.clone());
        let Some(root) = root else { continue };
        if is_create {
            if !path.is_dir() || is_watch_skipped(path) {
                continue;
            }
            for directory in walk_watchable_dirs(path) {
                if watched_directory_count(&watch) >= MAX_WATCH_DIRECTORIES {
                    return;
                }
                if watch
                    .watcher
                    .watch(&directory, RecursiveMode::NonRecursive)
                    .is_ok()
                {
                    if let Some(tree) = watch.tree_roots.get_mut(&root) {
                        tree.watched_dirs.insert(directory);
                    }
                }
            }
        } else {
            let removed: Vec<PathBuf> = watch
                .tree_roots
                .get(&root)
                .into_iter()
                .flat_map(|tree| tree.watched_dirs.iter())
                .filter(|directory| directory.starts_with(path))
                .cloned()
                .collect();
            for directory in removed {
                let _ = watch.watcher.unwatch(&directory);
                if let Some(tree) = watch.tree_roots.get_mut(&root) {
                    tree.watched_dirs.remove(&directory);
                }
            }
        }
    }
}

fn collect_watch_paths(paths: &mut HashSet<String>, event: notify::Result<Event>, root: &Path) {
    let Ok(event) = event else { return };
    if matches!(event.kind, EventKind::Access(_)) {
        return;
    }
    for path in event.paths {
        let candidate = if path.is_absolute() {
            path
        } else {
            root.join(path)
        };
        let candidate = fs::canonicalize(&candidate).unwrap_or(candidate);
        if candidate.starts_with(root) {
            paths.insert(candidate.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn stream_pty_output(pty_id: u64, mut reader: Box<dyn Read + Send>, output: SharedOutput) {
    let mut buffer = [0u8; 16 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                if send_frame(
                    &output,
                    &Frame::PtyOutput {
                        pty_id,
                        data: buffer[..read].to_vec(),
                    },
                )
                .is_err()
                {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

fn send_frame(output: &SharedOutput, frame: &Frame) -> io::Result<()> {
    let mut writer = output
        .lock()
        .map_err(|_| io::Error::other("remote output is poisoned"))?;
    write_frame(&mut *writer, frame)?;
    writer.flush()
}

fn run_stdio() -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    let stdout = Arc::new(Mutex::new(BufWriter::new(io::stdout())));
    let sink: FrameSink = {
        let output = stdout.clone();
        Arc::new(move |frame| send_frame(&output, &frame))
    };
    let mut server = RemoteServer::new();
    while let Some(frame) = read_frame(&mut stdin)? {
        match frame {
            Frame::Request(request) => {
                let response = if request.protocol != PROTOCOL_VERSION {
                    RemoteResponse::failure(
                        request.id,
                        "protocol_mismatch",
                        format!("unsupported protocol version: {}", request.protocol),
                    )
                } else {
                    match request.method.as_str() {
                        #[cfg(unix)]
                        "exec.run" => {
                            let (params, cancelled) = match server.exec.prepare(&request) {
                                Ok(value) => value,
                                Err(response) => { send_frame(&stdout, &Frame::Response(response))?; continue; }
                            };
                            let cwd = match server.resolve_existing_directory(&params.cwd) {
                                Ok(cwd) => cwd,
                                Err(error) => { server.exec.finish(&request.id); send_frame(&stdout, &Frame::Response(RemoteResponse::failure(request.id, "invalid_cwd", error)))?; continue; }
                            };
                            let id = request.id;
                            let state = server.exec.clone();
                            let sink = sink.clone();
                            thread::spawn(move || {
                                let response = exec_run::run(id.clone(), params, cwd, cancelled);
                                state.finish(&id);
                                let _ = sink(Frame::Response(response));
                            });
                            continue;
                        }
                        #[cfg(unix)]
                        "exec.cancel" => {
                            let id = request.params.get("id").and_then(Value::as_str).unwrap_or("");
                            RemoteResponse::success(request.id, json!({"cancelled":server.exec.cancel(id)}))
                        }
                        METHOD_PTY_OPEN => server.open_pty(request, stdout.clone()),
                        METHOD_PROC_SPAWN => server.proc_spawn(request, sink.clone()),
                        METHOD_PROC_ATTACH => server.proc_attach(request, sink.clone()),
                        METHOD_WATCH_ADD => server.add_watch(request, stdout.clone()),
                        METHOD_WATCH_TREE_ADD => server.add_watch_tree(request, stdout.clone()),
                        METHOD_MEMORY_MANAGE => {
                            if let Some(response) = server.start_memory(request, sink.clone()) {
                                send_frame(&stdout, &Frame::Response(response))?;
                            }
                            continue;
                        }
                        METHOD_GREP => {
                            if let Some(response) = server.start_grep(request, stdout.clone()) {
                                send_frame(&stdout, &Frame::Response(response))?;
                            }
                            continue;
                        }
                        METHOD_GREP_INDEPENDENT | METHOD_GLOB | METHOD_SEARCH_NAMES => {
                            if let Some(response) = server.start_owned_search(request, sink.clone())
                            {
                                send_frame(&stdout, &Frame::Response(response))?;
                            }
                            continue;
                        }
                        _ => server.handle(request),
                    }
                };
                send_frame(&stdout, &Frame::Response(response))?;
            }
            Frame::PtyInput { pty_id, data } => {
                let _ = server.write_pty(pty_id, &data);
            }
            Frame::ProcInput { attach_id, data } => server.write_proc(attach_id, data),
            Frame::Response(_)
            | Frame::PtyOutput { .. }
            | Frame::PtyExit { .. }
            | Frame::ProcOutput { .. }
            | Frame::ProcExit { .. }
            | Frame::FsChanged(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "client sent a server-only frame",
                ));
            }
        }
    }
    Ok(())
}

fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--stdio") => {}
        #[cfg(unix)]
        Some("--proc-supervisor") => {
            let Some(dir) = args.next() else {
                eprintln!("--proc-supervisor requires a process directory");
                std::process::exit(2);
            };
            std::process::exit(agent_proc::run_supervisor(Path::new(&dir)));
        }
        _ => {
            eprintln!("voktty-remote requires --stdio");
            std::process::exit(2);
        }
    }
    if let Err(error) = run_stdio() {
        eprintln!("voktty-remote stopped: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use tempfile::tempdir;

    #[test]
    fn tree_watch_walk_prunes_skipped_directories_at_any_depth() {
        let directory = tempdir().expect("temp dir");
        let root = directory.path();
        fs::create_dir_all(root.join("src/components")).expect("watchable directory");
        fs::create_dir_all(root.join("src/node_modules/package")).expect("skipped directory");
        fs::create_dir_all(root.join("nested/target/debug")).expect("nested skipped directory");

        let found: HashSet<PathBuf> = walk_watchable_dirs(root).into_iter().collect();

        assert!(found.contains(root));
        assert!(found.contains(&root.join("src/components")));
        assert!(!found.contains(&root.join("src/node_modules")));
        assert!(!found.contains(&root.join("nested/target")));
    }

    #[test]
    fn rejects_parent_traversal() {
        assert!(safe_relative_path("../outside").is_err());
        assert!(safe_relative_path("folder/../../outside").is_err());
    }

    #[test]
    fn reads_and_writes_only_inside_root() {
        let dir = tempdir().expect("temp dir");
        File::create(dir.path().join("main.rs")).expect("file");
        let mut server = RemoteServer::new();
        let handshake = RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "1".to_string(),
            method: METHOD_HANDSHAKE.to_string(),
            params: json!({ "workspaceRoot": dir.path() }),
        };
        assert!(server.handle(handshake).ok);

        let listing = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "2".to_string(),
            method: METHOD_LIST_DIR.to_string(),
            params: json!({}),
        });
        assert!(listing.ok);
        assert_eq!(
            listing.result.expect("listing")["entries"][0]["name"],
            "main.rs"
        );

        let write = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "3".to_string(),
            method: METHOD_WRITE_FILE.to_string(),
            params: json!({ "path": "notes.txt", "content": "hello" }),
        });
        assert!(write.ok);
        assert_eq!(
            fs::read_to_string(dir.path().join("notes.txt")).unwrap(),
            "hello"
        );

        let escape = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "4".to_string(),
            method: METHOD_READ_FILE.to_string(),
            params: json!({ "path": "../outside" }),
        });
        assert!(!escape.ok);
    }

    #[test]
    fn directory_listing_can_skip_file_metadata_and_keep_symlink_directories() {
        let workspace = tempdir().expect("workspace");
        let nested = workspace.path().join("nested");
        fs::create_dir(&nested).expect("nested directory");
        fs::write(workspace.path().join("large-file.txt"), "content").expect("file");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&nested, workspace.path().join("linked-folder"))
            .expect("directory symlink");

        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "handshake".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );

        let listing = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "directories".to_string(),
            method: METHOD_LIST_DIR.to_string(),
            params: json!({ "directoriesOnly": true }),
        });

        assert!(listing.ok);
        let result = listing.result.expect("listing");
        let entries = result["entries"].as_array().expect("entries");
        let names: Vec<_> = entries
            .iter()
            .map(|entry| entry["name"].as_str().expect("entry name"))
            .collect();
        #[cfg(unix)]
        assert_eq!(names, ["linked-folder", "nested"]);
        #[cfg(not(unix))]
        assert_eq!(names, ["nested"]);
        assert!(entries.iter().all(|entry| entry["kind"] == "directory"));
        assert!(entries.iter().all(|entry| entry.get("size").is_none()));
    }

    #[cfg(unix)]
    #[test]
    fn rejects_workspace_escape_for_absolute_paths_and_mutations_through_symlinks() {
        let workspace = tempdir().expect("workspace");
        let outside = tempdir().expect("outside");
        let secret = outside.path().join("secret.txt");
        fs::write(&secret, "outside data").expect("outside file");
        std::os::unix::fs::symlink(outside.path(), workspace.path().join("linked"))
            .expect("outside link");
        std::os::unix::fs::symlink(&secret, workspace.path().join("linked-file"))
            .expect("outside file link");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "handshake".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );

        let absolute_read = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "absolute-read".to_string(),
            method: METHOD_READ_FILE.to_string(),
            params: json!({ "path": secret }),
        });
        let write_through_link = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "linked-write".to_string(),
            method: METHOD_WRITE_FILE.to_string(),
            params: json!({ "path": "linked/secret.txt", "content": "overwritten" }),
        });
        let write_through_file_link = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "linked-file-write".to_string(),
            method: METHOD_WRITE_FILE.to_string(),
            params: json!({ "path": "linked-file", "content": "overwritten" }),
        });
        let create_through_link = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "linked-create".to_string(),
            method: METHOD_CREATE_FILE.to_string(),
            params: json!({ "path": "linked/new.txt" }),
        });
        let delete_through_link = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "linked-delete".to_string(),
            method: METHOD_DELETE.to_string(),
            params: json!({ "path": "linked/secret.txt" }),
        });
        let copy_through_link = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "linked-copy".to_string(),
            method: METHOD_COPY.to_string(),
            params: json!({ "from": "linked/secret.txt", "destParent": "." }),
        });

        assert!(!absolute_read.ok);
        assert!(!write_through_link.ok);
        assert!(!write_through_file_link.ok);
        assert!(!create_through_link.ok);
        assert!(!delete_through_link.ok);
        assert!(!copy_through_link.ok);
        assert_eq!(fs::read_to_string(secret).unwrap(), "outside data");
        assert!(!outside.path().join("new.txt").exists());
    }

    #[test]
    fn remote_write_checks_expected_content_before_replacing_a_file() {
        let workspace = tempdir().expect("workspace");
        let path = workspace.path().join("note.txt");
        fs::write(&path, "original").expect("test file");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "handshake".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );

        let successful = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "write-match".to_string(),
            method: METHOD_WRITE_FILE.to_string(),
            params: json!({
                "path": "note.txt",
                "content": "edited",
                "expectedContent": "original"
            }),
        });
        assert!(successful.ok);
        assert_eq!(fs::read_to_string(&path).unwrap(), "edited");

        fs::write(&path, "external change").expect("external update");
        let conflict = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "write-conflict".to_string(),
            method: METHOD_WRITE_FILE.to_string(),
            params: json!({
                "path": "note.txt",
                "content": "lost update",
                "expectedContent": "edited"
            }),
        });
        assert!(!conflict.ok);
        assert!(conflict
            .error
            .expect("write conflict error")
            .message
            .contains("File changed on disk"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "external change");
    }

    #[test]
    fn remote_copy_is_bounded_and_returns_the_created_path() {
        let workspace = tempdir().expect("workspace");
        fs::create_dir_all(workspace.path().join("src/nested")).expect("source dirs");
        fs::write(workspace.path().join("src/nested/note.txt"), "copied").expect("source file");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "handshake".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );

        let copied = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "copy".to_string(),
            method: METHOD_COPY.to_string(),
            params: json!({ "from": "src", "destParent": "." }),
        });
        assert!(copied.ok);
        let copied_path = copied.result.expect("copy result")["path"]
            .as_str()
            .expect("copy path")
            .to_string();
        assert_eq!(
            Path::new(&copied_path)
                .file_name()
                .and_then(|name| name.to_str()),
            Some("src copy")
        );
        assert_eq!(
            fs::read_to_string(workspace.path().join("src copy/nested/note.txt")).unwrap(),
            "copied"
        );

        let copy_into_self = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "copy-self".to_string(),
            method: METHOD_COPY.to_string(),
            params: json!({ "from": "src", "destParent": "src/nested" }),
        });
        assert!(!copy_into_self.ok);
    }

    #[test]
    fn remote_copy_stops_when_its_entry_or_byte_budget_is_exhausted() {
        let workspace = tempdir().expect("workspace");
        let source = workspace.path().join("source.txt");
        fs::write(&source, "small").expect("source file");
        let entry_target = workspace.path().join("entry-copy.txt");
        let mut entry_budget = CopyBudget {
            entries: MAX_COPY_ENTRIES,
            bytes: 0,
        };
        assert!(copy_entry(workspace.path(), &source, &entry_target, &mut entry_budget).is_err());
        assert!(!entry_target.exists());

        let byte_target = workspace.path().join("byte-copy.txt");
        let mut byte_budget = CopyBudget {
            entries: 0,
            bytes: MAX_COPY_BYTES,
        };
        assert!(copy_entry(workspace.path(), &source, &byte_target, &mut byte_budget).is_err());
        assert!(!byte_target.exists());
    }

    #[test]
    fn reads_binary_files_without_utf8_conversion() {
        let dir = tempdir().expect("temp dir");
        fs::write(dir.path().join("image.bin"), [0, 255, 128]).expect("binary fixture");
        let mut server = RemoteServer::new();
        let handshake = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "1".to_string(),
            method: METHOD_HANDSHAKE.to_string(),
            params: json!({ "workspaceRoot": dir.path() }),
        });
        assert!(handshake.ok);
        assert!(handshake.result.expect("handshake")["capabilities"]
            .as_array()
            .expect("capabilities")
            .iter()
            .any(|value| value == METHOD_READ_BINARY_FILE));

        let response = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "2".to_string(),
            method: METHOD_READ_BINARY_FILE.to_string(),
            params: json!({ "path": "image.bin" }),
        });

        assert!(response.ok);
        let result = response.result.expect("binary result");
        assert_eq!(result["contentBase64"], "AP+A");
        assert_eq!(result["size"], 3);
    }

    #[cfg(unix)]
    #[test]
    fn remote_atomic_write_preserves_existing_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempdir().expect("temp dir");
        let target = dir.path().join("script.sh");
        fs::write(&target, "old").expect("test file");
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755)).expect("permissions");

        write_atomic_with_pre_replace(&target, b"new", || Ok(())).expect("atomic write");

        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o755
        );
    }

    #[test]
    fn supports_workspace_file_operations() {
        let dir = tempdir().expect("temp dir");
        let mut server = RemoteServer::new();
        let handshake = RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "1".to_string(),
            method: METHOD_HANDSHAKE.to_string(),
            params: json!({ "workspaceRoot": dir.path() }),
        };
        assert!(server.handle(handshake).ok);

        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "2".to_string(),
                    method: METHOD_CREATE_DIR.to_string(),
                    params: json!({ "path": "src" }),
                })
                .ok
        );
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "3".to_string(),
                    method: METHOD_CREATE_FILE.to_string(),
                    params: json!({ "path": "src/main.rs" }),
                })
                .ok
        );
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "4".to_string(),
                    method: METHOD_RENAME.to_string(),
                    params: json!({ "from": "src/main.rs", "to": "src/lib.rs" }),
                })
                .ok
        );
        assert!(dir.path().join("src/lib.rs").is_file());
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "5".to_string(),
                    method: METHOD_DELETE.to_string(),
                    params: json!({ "path": "src/lib.rs" }),
                })
                .ok
        );
        assert!(!dir.path().join("src/lib.rs").exists());
    }

    #[test]
    fn previews_and_applies_workspace_replacements() {
        let dir = tempdir().expect("temp dir");
        fs::write(dir.path().join("note.txt"), "foo foo").expect("test file");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "1".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": dir.path() }),
                })
                .ok
        );
        let spec = json!({
            "pattern": "foo",
            "replacement": "bar",
            "regex": false,
            "caseSensitive": true,
            "wholeWord": false
        });
        let preview = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "2".to_string(),
            method: METHOD_REPLACE_PREVIEW.to_string(),
            params: json!({ "spec": spec, "paths": ["note.txt"] }),
        });
        assert!(preview.ok);
        let file = preview.result.expect("preview")["files"][0].clone();
        let apply = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "3".to_string(),
            method: METHOD_REPLACE_APPLY.to_string(),
            params: json!({
                "spec": spec,
                "targets": [{
                    "path": file["path"],
                    "expectedMtime": file["mtime"],
                    "expectedHash": file["hash"],
                    "expectedReplacements": file["replacements"]
                }]
            }),
        });

        assert!(apply.ok);
        assert_eq!(apply.result.expect("outcome")["status"], "applied");
        assert_eq!(
            fs::read_to_string(dir.path().join("note.txt")).unwrap(),
            "bar bar"
        );
    }

    #[test]
    fn previews_and_applies_structural_workspace_edits() {
        let dir = tempdir().expect("temp dir");
        fs::write(dir.path().join("note.txt"), "😀 old").expect("test file");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "1".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": dir.path() }),
                })
                .ok
        );
        let edits = json!([{
            "range": {
                "start": { "line": 0, "character": 3 },
                "end": { "line": 0, "character": 6 }
            },
            "newText": "next"
        }]);
        let preview = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "2".to_string(),
            method: METHOD_WORKSPACE_EDIT_PREVIEW.to_string(),
            params: json!({
                "documents": [{ "path": "note.txt", "edits": edits }]
            }),
        });
        assert!(preview.ok);
        let file = preview.result.expect("preview")["files"][0].clone();
        let apply = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "3".to_string(),
            method: METHOD_WORKSPACE_EDIT_APPLY.to_string(),
            params: json!({
                "targets": [{
                    "path": file["path"],
                    "edits": edits,
                    "expectedMtime": file["mtime"],
                    "expectedHash": file["hash"],
                    "expectedResultHash": file["resultHash"],
                    "expectedEdits": file["edits"]
                }]
            }),
        });

        assert!(apply.ok);
        assert_eq!(apply.result.expect("outcome")["status"], "applied");
        assert_eq!(
            fs::read_to_string(dir.path().join("note.txt")).unwrap(),
            "😀 next"
        );
    }

    #[test]
    fn expands_home_directory_for_workspace_roots() {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return;
        };
        assert_eq!(expand_home(Path::new("~")), home);
        assert_eq!(expand_home(Path::new("~/project")), home.join("project"));
    }

    #[test]
    fn rejects_missing_or_non_directory_workspace_roots() {
        let workspace = tempdir().expect("workspace");
        let missing = workspace.path().join("missing");
        let file = workspace.path().join("file.txt");
        fs::write(&file, "content").expect("file");

        assert!(canonical_directory(&missing).is_err());
        assert!(canonical_directory(&file).is_err());
    }

    #[test]
    fn pty_working_directory_must_stay_inside_workspace_root() {
        let workspace = tempdir().expect("workspace");
        let outside = tempdir().expect("outside");
        fs::create_dir(workspace.path().join("nested")).expect("nested directory");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "1".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );

        assert_eq!(
            server.resolve_pty_cwd(Some("nested")).expect("nested cwd"),
            fs::canonicalize(workspace.path().join("nested")).expect("canonical nested")
        );
        assert!(server.resolve_pty_cwd(outside.path().to_str()).is_err());
        assert!(server.resolve_pty_cwd(Some("../outside")).is_err());
    }

    #[test]
    fn watch_paths_must_be_directories_inside_workspace_root() {
        let workspace = tempdir().expect("workspace");
        let outside = tempdir().expect("outside");
        let root = fs::canonicalize(workspace.path()).expect("canonical workspace root");
        fs::create_dir(workspace.path().join("src")).expect("source directory");
        fs::create_dir(workspace.path().join("node_modules")).expect("excluded directory");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "1".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": root }),
                })
                .ok
        );

        assert!(server.resolve_watch_add("src").is_ok());
        assert!(server.resolve_watch_add("node_modules").is_err());
        assert_eq!(
            server
                .resolve_watch_remove("removed/nested")
                .expect("remove path after nested deletion"),
            root.join("removed/nested")
        );
        assert!(server
            .resolve_watch_add(outside.path().to_str().expect("outside path"))
            .is_err());
    }

    #[test]
    fn watch_refcounts_release_only_after_the_last_consumer() {
        let workspace = tempdir().expect("workspace");
        let root = fs::canonicalize(workspace.path()).expect("canonical workspace root");
        let watched = root.join("src");
        fs::create_dir(&watched).expect("source directory");
        let watched_key = watched.clone();
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "handshake".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": root }),
                })
                .ok
        );
        let output = Arc::new(Mutex::new(BufWriter::new(io::stdout())));

        for id in ["add-1", "add-2"] {
            assert!(
                server
                    .add_watch(
                        RemoteRequest {
                            protocol: PROTOCOL_VERSION,
                            id: id.to_string(),
                            method: METHOD_WATCH_ADD.to_string(),
                            params: json!({ "paths": [watched] }),
                        },
                        output.clone(),
                    )
                    .ok
            );
        }
        assert_eq!(
            server
                .watcher
                .as_ref()
                .and_then(|watch| watch.lock().ok())
                .and_then(|watch| watch.refcounts.get(&watched_key).copied()),
            Some(2)
        );

        for (id, expected) in [("remove-1", Some(1)), ("remove-2", None)] {
            assert!(
                server
                    .remove_watch(RemoteRequest {
                        protocol: PROTOCOL_VERSION,
                        id: id.to_string(),
                        method: METHOD_WATCH_REMOVE.to_string(),
                        params: json!({ "paths": [watched] }),
                    })
                    .ok
            );
            assert_eq!(
                server
                    .watcher
                    .as_ref()
                    .and_then(|watch| watch.lock().ok())
                    .and_then(|watch| watch.refcounts.get(&watched_key).copied()),
                expected
            );
        }
    }

    #[test]
    fn watch_events_ignore_access_and_paths_outside_root() {
        let workspace = tempdir().expect("workspace");
        let outside = tempdir().expect("outside");
        let changed = workspace.path().join("changed.txt");
        let mut paths = HashSet::new();

        collect_watch_paths(
            &mut paths,
            Ok(Event {
                kind: EventKind::Access(notify::event::AccessKind::Read),
                paths: vec![changed.clone()],
                attrs: Default::default(),
            }),
            workspace.path(),
        );
        collect_watch_paths(
            &mut paths,
            Ok(Event {
                kind: EventKind::Modify(notify::event::ModifyKind::Any),
                paths: vec![changed, outside.path().join("ignored.txt")],
                attrs: Default::default(),
            }),
            workspace.path(),
        );

        assert_eq!(paths.len(), 1);
        assert!(paths
            .iter()
            .next()
            .expect("changed path")
            .ends_with("changed.txt"));
    }

    #[test]
    fn handles_directory_and_file_symlinks() {
        let workspace = tempdir().expect("workspace");
        let external_target = tempdir().expect("external target");
        let ext_file = external_target.path().join("external_file.txt");
        fs::write(&ext_file, "external content").expect("external file write");

        let symlink_dir_path = workspace.path().join("linked_folder");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(external_target.path(), &symlink_dir_path)
                .expect("symlink dir");
        }
        #[cfg(windows)]
        {
            let _ = std::os::windows::fs::symlink_dir(external_target.path(), &symlink_dir_path);
        }

        // Only run assertions if symlink creation succeeded (some Windows test environments lack SeCreateSymbolicLinkPrivilege)
        if fs::symlink_metadata(&symlink_dir_path).is_ok() {
            let mut server = RemoteServer::new();
            assert!(
                server
                    .handle(RemoteRequest {
                        protocol: PROTOCOL_VERSION,
                        id: "1".to_string(),
                        method: METHOD_HANDSHAKE.to_string(),
                        params: json!({ "workspaceRoot": workspace.path() }),
                    })
                    .ok
            );

            // 1. List directory should identify the symlink folder as "directory"
            let list_root = server.handle(RemoteRequest {
                protocol: PROTOCOL_VERSION,
                id: "2".to_string(),
                method: METHOD_LIST_DIR.to_string(),
                params: json!({}),
            });
            assert!(list_root.ok);
            let entries = list_root.result.expect("entries")["entries"]
                .as_array()
                .cloned()
                .unwrap();
            let link_entry = entries
                .iter()
                .find(|e| e["name"] == "linked_folder")
                .expect("entry found");
            assert_eq!(link_entry["kind"], "directory");
            assert_eq!(link_entry["isSymlink"], true);

            // 2. Listing inside the symlinked folder should return its contents
            let list_sub = server.handle(RemoteRequest {
                protocol: PROTOCOL_VERSION,
                id: "3".to_string(),
                method: METHOD_LIST_DIR.to_string(),
                params: json!({ "path": "linked_folder" }),
            });
            assert!(list_sub.ok);
            let sub_entries = list_sub.result.expect("sub_entries")["entries"]
                .as_array()
                .cloned()
                .unwrap();
            assert!(sub_entries.iter().any(|e| e["name"] == "external_file.txt"));

            // 3. Reading a file through the symlinked folder should work
            let read_sub = server.handle(RemoteRequest {
                protocol: PROTOCOL_VERSION,
                id: "4".to_string(),
                method: METHOD_READ_FILE.to_string(),
                params: json!({ "path": "linked_folder/external_file.txt" }),
            });
            assert!(read_sub.ok);
            assert_eq!(
                read_sub.result.expect("content")["content"],
                "external content"
            );

            // 4. Stat should report directory for linked folder
            let stat_dir = server.handle(RemoteRequest {
                protocol: PROTOCOL_VERSION,
                id: "5".to_string(),
                method: METHOD_STAT.to_string(),
                params: json!({ "path": "linked_folder" }),
            });
            assert!(stat_dir.ok);
            let stat_res = stat_dir.result.expect("stat");
            assert_eq!(stat_res["kind"], "dir");
            assert_eq!(stat_res["isSymlink"], true);
        }
    }

    #[test]
    fn git_exec_runs_command_and_returns_output() {
        let workspace = tempdir().expect("workspace");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "1".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );

        let res = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "2".to_string(),
            method: METHOD_GIT_EXEC.to_string(),
            params: json!({
                "args": ["--version"]
            }),
        });
        assert!(res.ok);
        let result = res.result.expect("result");
        let b64 = result["stdout"].as_str().expect("stdout");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .expect("valid base64");
        let stdout = String::from_utf8_lossy(&decoded);
        assert!(stdout.contains("git version"));
        assert_eq!(result["exitCode"], 0);
        assert_eq!(result["timedOut"], false);
        assert_eq!(result["stdoutTruncated"], false);
        assert_eq!(result["stderrTruncated"], false);
    }

    #[test]
    fn git_workspace_input_stages_editor_contents_without_writing_the_worktree() {
        let workspace = tempdir().expect("workspace");
        let git_init = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(workspace.path())
            .status()
            .expect("git init");
        assert!(git_init.success());
        let worktree_path = workspace.path().join("note.txt");
        fs::write(&worktree_path, "working tree contents\n").expect("worktree file");

        let mut server = RemoteServer::new();
        let handshake = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "handshake".to_string(),
            method: METHOD_HANDSHAKE.to_string(),
            params: json!({ "workspaceRoot": workspace.path() }),
        });
        assert!(handshake.ok);
        let handshake_result = handshake.result.expect("handshake");
        let capabilities = handshake_result["capabilities"]
            .as_array()
            .expect("capabilities");
        assert!(capabilities
            .iter()
            .any(|capability| capability == METHOD_GIT_EXEC_WORKSPACE_INPUT));

        let staged_contents = "editor buffer 😀\n";
        let hashed = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "hash".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE_INPUT.to_string(),
            params: json!({
                "cwd": ".",
                "args": ["hash-object", "-w", "--path", "note.txt", "--stdin"],
                "stdin": staged_contents,
            }),
        });
        assert!(hashed.ok, "{:?}", hashed.error);
        let hash_output = hashed.result.expect("hash output");
        let hash = String::from_utf8(
            base64::engine::general_purpose::STANDARD
                .decode(hash_output["stdout"].as_str().expect("base64 stdout"))
                .expect("valid hash output"),
        )
        .expect("hash is UTF-8")
        .trim()
        .to_string();
        assert!(hash.len() == 40 || hash.len() == 64);

        let indexed = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "index".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE.to_string(),
            params: json!({
                "cwd": ".",
                "args": ["update-index", "--add", "--cacheinfo", "100644", hash, "note.txt"],
            }),
        });
        assert!(indexed.ok, "{:?}", indexed.error);

        let staged = std::process::Command::new("git")
            .args(["show", ":note.txt"])
            .current_dir(workspace.path())
            .output()
            .expect("read staged content");
        assert!(staged.status.success());
        assert_eq!(staged.stdout, staged_contents.as_bytes());
        assert_eq!(
            fs::read_to_string(worktree_path).unwrap(),
            "working tree contents\n"
        );
    }

    #[test]
    fn git_workspace_creates_a_commit_with_a_quoted_message() {
        let workspace = tempdir().expect("workspace");
        let initialized = std::process::Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(workspace.path())
            .status()
            .expect("git init");
        assert!(initialized.success());
        fs::write(workspace.path().join("note.txt"), "commit this\n").expect("worktree file");

        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "handshake".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );

        for (id, args) in [
            ("name", vec!["config", "user.name", "Voktty Test"]),
            (
                "email",
                vec!["config", "user.email", "voktty@example.invalid"],
            ),
            ("stage", vec!["add", "--", "note.txt"]),
            (
                "commit",
                vec!["commit", "--cleanup=strip", "-m", "fix: quote 'path'"],
            ),
        ] {
            let response = server.handle(RemoteRequest {
                protocol: PROTOCOL_VERSION,
                id: id.to_string(),
                method: METHOD_GIT_EXEC_WORKSPACE.to_string(),
                params: json!({ "cwd": ".", "args": args }),
            });
            assert!(response.ok, "{id}: {:?}", response.error);
            let result = response.result.expect("Git result");
            assert_eq!(result["exitCode"], 0, "{id}: {result}");
        }

        let log = std::process::Command::new("git")
            .args(["log", "-1", "--format=%s"])
            .current_dir(workspace.path())
            .output()
            .expect("read commit");
        assert!(log.status.success());
        assert_eq!(
            String::from_utf8_lossy(&log.stdout).trim(),
            "fix: quote 'path'"
        );
    }

    #[test]
    fn git_workspace_push_sets_the_upstream_on_the_first_push() {
        let temp = tempdir().expect("temporary Git root");
        let workspace = temp.path().join("project");
        let origin = temp.path().join("origin.git");
        fs::create_dir(&workspace).expect("workspace directory");
        let origin_init = std::process::Command::new("git")
            .args(["init", "--bare", "--quiet"])
            .arg(&origin)
            .status()
            .expect("initialize bare remote");
        assert!(origin_init.success());
        let project_init = std::process::Command::new("git")
            .args(["init", "--quiet", "-b", "main"])
            .current_dir(&workspace)
            .status()
            .expect("initialize project");
        assert!(project_init.success());
        fs::write(workspace.join("note.txt"), "push this\n").expect("worktree file");

        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "handshake".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace }),
                })
                .ok
        );

        let commands = [
            vec!["config", "user.name", "Voktty Test"],
            vec!["config", "user.email", "voktty@example.invalid"],
            vec!["add", "--", "note.txt"],
            vec!["commit", "-m", "first"],
        ];
        for (index, args) in commands.into_iter().enumerate() {
            let response = server.handle(RemoteRequest {
                protocol: PROTOCOL_VERSION,
                id: format!("setup-{index}"),
                method: METHOD_GIT_EXEC_WORKSPACE.to_string(),
                params: json!({ "cwd": ".", "args": args }),
            });
            assert!(response.ok, "setup {index}: {:?}", response.error);
            let result = response.result.expect("Git result");
            assert_eq!(result["exitCode"], 0, "setup {index}: {result}");
        }

        let remote_added = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "setup-remote".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE.to_string(),
            params: json!({ "cwd": ".", "args": ["remote", "add", "origin", origin] }),
        });
        assert!(remote_added.ok, "{:?}", remote_added.error);

        let pushed = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "push".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE.to_string(),
            params: json!({
                "cwd": ".",
                "args": ["push", "-u", "--", "origin", "HEAD"],
            }),
        });
        assert!(pushed.ok, "{:?}", pushed.error);
        let push_result = pushed.result.expect("push result");
        assert_eq!(push_result["exitCode"], 0);

        let upstream = std::process::Command::new("git")
            .args(["rev-parse", "--abbrev-ref", "@{upstream}"])
            .current_dir(&workspace)
            .output()
            .expect("read upstream");
        assert!(upstream.status.success());
        assert_eq!(
            String::from_utf8_lossy(&upstream.stdout).trim(),
            "origin/main"
        );
    }

    #[test]
    fn git_workspace_input_rejects_unbounded_or_unexpected_input() {
        let workspace = tempdir().expect("workspace");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "handshake".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );

        let oversized = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "oversized".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE_INPUT.to_string(),
            params: json!({
                "args": ["hash-object", "-w", "--path", "note.txt", "--stdin"],
                "stdin": "x".repeat(MAX_GIT_INPUT_BYTES + 1),
            }),
        });
        assert!(!oversized.ok);
        assert_eq!(oversized.error.expect("size error").code, "input_too_large");

        let unexpected_command = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "unexpected".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE_INPUT.to_string(),
            params: json!({ "args": ["--version"], "stdin": "buffer" }),
        });
        assert!(!unexpected_command.ok);
        assert_eq!(
            unexpected_command.error.expect("argument error").code,
            "invalid_params"
        );

        let path_traversal = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "path-traversal".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE_INPUT.to_string(),
            params: json!({
                "args": ["hash-object", "-w", "--path", "../outside.txt", "--stdin"],
                "stdin": "buffer",
            }),
        });
        assert!(!path_traversal.ok);
        assert_eq!(
            path_traversal.error.expect("path error").code,
            "invalid_params"
        );

        let unsupported_input = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "unsupported".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE.to_string(),
            params: json!({ "args": ["--version"], "stdin": "buffer" }),
        });
        assert!(!unsupported_input.ok);
        assert_eq!(
            unsupported_input
                .error
                .expect("unsupported input error")
                .code,
            "invalid_params"
        );
    }

    #[test]
    fn git_exec_workspace_rejects_directories_outside_the_authenticated_root() {
        let directory = tempdir().expect("temp dir");
        let workspace = directory.path().join("workspace");
        let nested = workspace.join("nested");
        let outside = directory.path().join("outside");
        fs::create_dir_all(&nested).expect("nested workspace directory");
        fs::create_dir(&outside).expect("outside directory");

        let mut server = RemoteServer::new();
        let handshake = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "handshake".to_string(),
            method: METHOD_HANDSHAKE.to_string(),
            params: json!({ "workspaceRoot": workspace }),
        });
        assert!(handshake.ok);
        assert!(handshake.result.expect("handshake")["capabilities"]
            .as_array()
            .expect("capabilities")
            .iter()
            .any(|capability| capability == METHOD_GIT_EXEC_WORKSPACE));

        let inside = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "inside".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE.to_string(),
            params: json!({ "cwd": "nested", "args": ["--version"] }),
        });
        assert!(inside.ok);

        let outside_result = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "outside".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE.to_string(),
            params: json!({ "cwd": outside, "args": ["--version"] }),
        });
        assert!(!outside_result.ok);
        assert_eq!(
            outside_result.error.expect("invalid cwd").code,
            "invalid_cwd"
        );

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, workspace.join("linked"))
                .expect("outside directory symlink");
            let linked = server.handle(RemoteRequest {
                protocol: PROTOCOL_VERSION,
                id: "linked".to_string(),
                method: METHOD_GIT_EXEC_WORKSPACE.to_string(),
                params: json!({ "cwd": "linked", "args": ["--version"] }),
            });
            assert!(!linked.ok);
            assert_eq!(
                linked.error.expect("invalid symlink cwd").code,
                "invalid_cwd"
            );
        }
    }

    #[test]
    fn opencode_service_actions_are_advertised_and_reject_unknown_actions() {
        let workspace = tempdir().expect("workspace");
        let mut server = RemoteServer::new();
        let handshake = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "1".to_string(),
            method: METHOD_HANDSHAKE.to_string(),
            params: json!({ "workspaceRoot": workspace.path() }),
        });
        assert!(handshake.ok);
        assert!(handshake.result.expect("handshake")["capabilities"]
            .as_array()
            .expect("capabilities")
            .iter()
            .any(|value| value == METHOD_OPENCODE_SERVICE));

        let response = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "2".to_string(),
            method: METHOD_OPENCODE_SERVICE.to_string(),
            params: json!({ "action": "stop", "cwd": workspace.path() }),
        });
        assert!(!response.ok);
        assert_eq!(response.error.expect("error").code, "invalid_params");
    }

    #[test]
    fn opencode_service_cwd_cannot_escape_authenticated_workspace() {
        let workspace = tempdir().expect("workspace");
        let outside = tempdir().expect("outside workspace");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "1".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );

        let response = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "2".to_string(),
            method: METHOD_OPENCODE_SERVICE.to_string(),
            params: json!({ "action": "status", "cwd": outside.path() }),
        });
        assert!(!response.ok);
        assert_eq!(response.error.expect("error").code, "invalid_cwd");
    }

    #[test]
    fn counts_bounded_text_lines_without_returning_file_contents() {
        let workspace = tempdir().expect("workspace");
        fs::write(workspace.path().join("plain.txt"), "one\ntwo").expect("text file");
        fs::write(workspace.path().join("trailing.txt"), "one\ntwo\n").expect("text file");
        fs::write(workspace.path().join("empty.txt"), "").expect("empty file");
        fs::write(workspace.path().join("binary.txt"), b"one\0two\n").expect("binary file");
        let mut server = RemoteServer::new();
        let handshake = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "handshake".to_string(),
            method: METHOD_HANDSHAKE.to_string(),
            params: json!({ "workspaceRoot": workspace.path() }),
        });
        assert!(handshake.ok);
        assert!(handshake.result.expect("handshake")["capabilities"]
            .as_array()
            .expect("capabilities")
            .iter()
            .any(|capability| capability == METHOD_COUNT_TEXT_LINES));

        let response = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "counts".to_string(),
            method: METHOD_COUNT_TEXT_LINES.to_string(),
            params: json!({
                "paths": [
                    "plain.txt",
                    "trailing.txt",
                    "empty.txt",
                    "binary.txt",
                    "missing.txt"
                ]
            }),
        });

        assert!(response.ok, "{:?}", response.error);
        let result = response.result.expect("line-count result");
        assert_eq!(result["lineCounts"], json!([2, 2, 0, 0, 0]));
        assert!(result.get("content").is_none());
    }

    #[test]
    fn previews_requested_lines_from_large_files_through_the_authenticated_root() {
        use std::io::Write;

        let workspace = tempdir().expect("workspace");
        let mut file = fs::File::create(workspace.path().join("large.txt")).expect("file");
        file.write_all(b"skip\r\nfirst\nsecond\n")
            .expect("preview lines");
        file.set_len(MAX_FILE_BYTES + 1).expect("large file");
        let mut server = RemoteServer::new();
        let handshake = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "handshake".to_string(),
            method: METHOD_HANDSHAKE.to_string(),
            params: json!({ "workspaceRoot": workspace.path() }),
        });
        assert!(handshake.ok);
        assert!(handshake.result.expect("handshake")["capabilities"]
            .as_array()
            .expect("capabilities")
            .iter()
            .any(|capability| capability == METHOD_READ_FILE_PREVIEW));

        let preview = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "preview".to_string(),
            method: METHOD_READ_FILE_PREVIEW.to_string(),
            params: json!({ "path": "large.txt", "maxLines": 2, "startLine": 2 }),
        });
        assert!(preview.ok, "{:?}", preview.error);
        assert_eq!(
            preview.result.expect("preview")["lines"],
            json!(["first", "second"])
        );

        let outside = tempdir().expect("outside workspace");
        fs::write(outside.path().join("secret.txt"), "outside").expect("outside file");
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            outside.path().join("secret.txt"),
            workspace.path().join("linked.txt"),
        )
        .expect("outside symlink");

        #[cfg(unix)]
        {
            let symlink = server.handle(RemoteRequest {
                protocol: PROTOCOL_VERSION,
                id: "symlink".to_string(),
                method: METHOD_READ_FILE_PREVIEW.to_string(),
                params: json!({ "path": "linked.txt" }),
            });
            assert!(!symlink.ok);
            assert_eq!(symlink.error.expect("path error").code, "invalid_path");
        }

        let traversal = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "traversal".to_string(),
            method: METHOD_READ_FILE_PREVIEW.to_string(),
            params: json!({ "path": "../outside.txt" }),
        });
        assert!(!traversal.ok);
        assert_eq!(traversal.error.expect("path error").code, "invalid_path");

        let oversized_path = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "oversized-path".to_string(),
            method: METHOD_READ_FILE_PREVIEW.to_string(),
            params: json!({
                "path": "x".repeat(file_preview::MAX_PREVIEW_PATH_BYTES + 1)
            }),
        });
        assert!(!oversized_path.ok);
        assert_eq!(
            oversized_path.error.expect("path error").code,
            "invalid_path"
        );
    }

    #[test]
    fn line_count_requests_reject_paths_outside_the_project_and_oversized_batches() {
        let workspace = tempdir().expect("workspace");
        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "handshake".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );

        let traversal = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "traversal".to_string(),
            method: METHOD_COUNT_TEXT_LINES.to_string(),
            params: json!({ "paths": ["../outside.txt"] }),
        });
        assert!(!traversal.ok);
        assert_eq!(traversal.error.expect("path error").code, "invalid_path");

        let too_many = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "too-many".to_string(),
            method: METHOD_COUNT_TEXT_LINES.to_string(),
            params: json!({
                "paths": vec!["missing.txt"; line_metrics::MAX_LINE_COUNT_FILES + 1]
            }),
        });
        assert!(!too_many.ok);
        assert_eq!(too_many.error.expect("count error").code, "count_limit");

        let oversized = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "oversized-paths".to_string(),
            method: METHOD_COUNT_TEXT_LINES.to_string(),
            params: json!({
                "paths": ["x".repeat(line_metrics::MAX_LINE_COUNT_PATH_BYTES + 1)]
            }),
        });
        assert!(!oversized.ok);
        assert_eq!(oversized.error.expect("request error").code, "count_limit");
    }

    #[cfg(unix)]
    #[test]
    fn line_count_rejects_symlinks_outside_the_workspace() {
        use std::os::unix::fs::symlink;

        let workspace = tempdir().expect("workspace");
        let outside = tempdir().expect("outside workspace");
        fs::write(outside.path().join("secret.txt"), "private lines\n").expect("text file");
        symlink(
            outside.path().join("secret.txt"),
            workspace.path().join("linked.txt"),
        )
        .expect("symlink");

        let mut server = RemoteServer::new();
        assert!(
            server
                .handle(RemoteRequest {
                    protocol: PROTOCOL_VERSION,
                    id: "handshake".to_string(),
                    method: METHOD_HANDSHAKE.to_string(),
                    params: json!({ "workspaceRoot": workspace.path() }),
                })
                .ok
        );
        let response = server.handle(RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "outside-symlink".to_string(),
            method: METHOD_COUNT_TEXT_LINES.to_string(),
            params: json!({ "paths": ["linked.txt"] }),
        });

        assert!(!response.ok);
        assert_eq!(response.error.expect("path error").code, "invalid_path");
    }
}
