use super::*;
use crate::modules::workspace::WorkspaceRegistry;
use voktty_memory_local::path_policy::readable;

const MAX_BYTES: u64 = 50 * 1024 * 1024;
const DENIED: &str = "Attachment is unavailable or protected";
const FAILED: &str = "SSH attachment transfer failed";
static TRANSFERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[derive(Default)]
pub struct Drops(Mutex<Option<(String, Instant, Vec<PathBuf>)>>);

impl Drops {
    pub fn record(&self, label: &str, paths: &[PathBuf]) {
        if let Ok(mut last) = self.0.lock() {
            *last = (paths.len() <= 10).then(|| (label.into(), Instant::now(), paths.to_vec()));
        }
    }

    fn includes(&self, label: &str, path: &Path) -> bool {
        self.0.lock().is_ok_and(|last| {
            last.as_ref().is_some_and(|(owner, at, paths)| {
                owner == label
                    && at.elapsed() < Duration::from_secs(300)
                    && paths.iter().any(|p| p == path)
            })
        })
    }
}

fn read_source(
    path: &Path,
    registry: &WorkspaceRegistry,
    dropped: bool,
) -> Result<Vec<u8>, String> {
    let source = path.to_str().ok_or(DENIED)?;
    if !path.is_absolute()
        || !readable(source)
        || source.starts_with(r"\\")
        || source.starts_with("//")
    {
        return Err(DENIED.into());
    }
    let canonical = path.canonicalize().map_err(|_| DENIED)?;
    if (!dropped && !registry.is_authorized(&canonical))
        || !readable(canonical.to_str().ok_or(DENIED)?)
        || !path.symlink_metadata().is_ok_and(|m| m.is_file())
    {
        return Err(DENIED.into());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(canonical).map_err(|_| DENIED)?;
    let meta = file.metadata().map_err(|_| DENIED)?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(DENIED.into());
    }
    let mut data = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| DENIED)?;
    if data.len() as u64 != meta.len() {
        return Err(DENIED.into());
    }
    Ok(data)
}

// Only the digest and an ASCII extension ever enter the remote command.
fn file_name(path: &Path, data: &[u8]) -> String {
    let extension = path
        .extension()
        .and_then(|v| v.to_str())
        .filter(|s| !s.is_empty() && s.len() <= 16 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("bin");
    format!("{:x}.{extension}", Sha256::digest(data))
}

const STORE: &str = r#"
set -eu
umask 077
uid=$(id -u)
dir="/tmp/voktty-attachments-$uid"
mkdir -m 700 -- "$dir" 2>/dev/null || test -d "$dir"
test ! -L "$dir"
test "$(stat -c '%u:%a' -- "$dir")" = "$uid:700"
cd "$dir"
tmp=$(mktemp .incoming.XXXXXXXX)
trap 'rm -f -- "$tmp"' EXIT
cat > "$tmp"
test "$(sha256sum "$tmp" | cut -d' ' -f1)" = "$digest"
mv -fT -- "$tmp" "$name"
printf '%s' "$uid"
"#;

fn upload(
    app: &AppHandle,
    state: &RemoteState,
    session: &RemoteSession,
    permit: &BootstrapPermit,
    name: &str,
    data: &[u8],
) -> Result<String, String> {
    session.resources.ensure_active()?;
    permit.prepare()?;
    let conn = &session.connection;
    let askpass = Arc::new(start_ssh_askpass_with_conn(app, state, Some(conn))?);
    *permit
        .owner
        .askpass
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(askpass.clone());
    let mut cmd = Command::new("ssh");
    let digest = &name[..64];
    cmd.args(ssh_args(conn))
        .arg(format!("name={name}; digest={digest}; {STORE}"));
    askpass.configure(&mut cmd)?;
    crate::modules::proc::hide_console(&mut cmd);
    let output =
        command_output_with_stdin_timeout_owned(&mut cmd, data, Duration::from_secs(90), permit)?;
    let uid = std::str::from_utf8(&output.stdout)
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .ok_or(FAILED)?;
    if !output.status.success() {
        return Err(FAILED.into());
    }
    session.resources.ensure_active()?;
    Ok(format!("/tmp/voktty-attachments-{uid}/{name}"))
}

#[tauri::command]
pub async fn terminal_upload_attachment(
    window: tauri::Window,
    state: State<'_, RemoteState>,
    session_id: u64,
    path: PathBuf,
) -> Result<String, String> {
    let slot = TRANSFERS
        .try_acquire()
        .map_err(|_| "Attachment queue busy")?;
    let session = remote_session(&state, session_id)?;
    let permit = state.reserve_bootstrap(&session.connection)?;
    let state = state.inner().clone();
    let dropped = window.state::<Drops>().includes(window.label(), &path);
    run_bootstrap_task(permit, move |permit| {
        let _slot = slot;
        let data = read_source(&path, &window.state::<WorkspaceRegistry>(), dropped)?;
        upload(
            window.app_handle(),
            &state,
            &session,
            permit,
            &file_name(&path, &data),
            &data,
        )
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_drop_grant_does_not_authorize_siblings_or_secrets() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("photo.png");
        let secret = temp.path().join(".env");
        fs::write(&file, b"photo").unwrap();
        fs::write(&secret, b"secret").unwrap();
        let drops = Drops::default();
        drops.record("main", std::slice::from_ref(&file));
        assert!(drops.includes("main", &file));
        assert!(!drops.includes("other", &file));
        assert!(!drops.includes("main", &secret));
        let registry = WorkspaceRegistry::default();
        assert!(read_source(&file, &registry, false).is_err());
        assert_eq!(read_source(&file, &registry, true).unwrap(), b"photo");
        assert!(read_source(&secret, &registry, true).is_err());
        assert!(read_source(temp.path(), &registry, true).is_err());
        registry.authorize(temp.path()).unwrap();
        assert_eq!(read_source(&file, &registry, false).unwrap(), b"photo");
    }

    #[test]
    fn remote_file_names_never_contain_shell_input() {
        let safe = file_name(Path::new("$(example).png"), b"content");
        assert_eq!(safe.len(), 68);
        assert!(safe.ends_with(".png"));
        assert!(file_name(Path::new("foo.a;ls"), b"content").ends_with(".bin"));
    }
}
