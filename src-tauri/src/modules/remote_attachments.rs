use super::*;
use crate::modules::workspace::WorkspaceRegistry;
use voktty_memory_local::path_policy::readable;

const MAX_BYTES: u64 = 50 * 1024 * 1024;
const DENIED: &str = "Attachment is unavailable or protected";
const FAILED: &str = "SSH attachment transfer failed";
static TRANSFERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
static ACTIVE: Mutex<Vec<(uuid::Uuid, Arc<bootstrap::BootstrapOwner>)>> = Mutex::new(Vec::new());

struct Active(uuid::Uuid);

impl Active {
    fn register(id: &str, permit: &BootstrapPermit) -> Result<Self, String> {
        let id = uuid::Uuid::parse_str(id).map_err(|_| FAILED)?;
        let mut jobs = ACTIVE.lock().map_err(|_| FAILED)?;
        if jobs.iter().any(|(key, _)| *key == id) {
            return Err(FAILED.into());
        }
        jobs.push((id, permit.owner.clone()));
        Ok(Self(id))
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        if let Ok(mut jobs) = ACTIVE.lock() {
            jobs.retain(|(key, _)| *key != self.0);
        }
    }
}

#[tauri::command]
pub fn terminal_cancel_attachment(transfer_id: String) {
    if let (Ok(id), Ok(jobs)) = (uuid::Uuid::parse_str(&transfer_id), ACTIVE.lock()) {
        if let Some((_, owner)) = jobs.iter().find(|(key, _)| *key == id) {
            owner.retire();
        }
    }
}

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
exec 9< .
flock -w 15 9
find . -maxdepth 1 -regextype posix-extended -type f -mmin +1440 -regex './([0-9a-f]{64}\.[a-zA-Z0-9]{1,16}|\.incoming\.[a-zA-Z0-9]{8})' -delete
if test -f "$name" && test ! -L "$name" && test "$(sha256sum "$name" | cut -d' ' -f1)" = "$digest"; then
    test "$(sha256sum | cut -d' ' -f1)" = "$digest"
    touch -- "$name"
    printf '%s' "$uid"
    exit 0
fi
used=$(du -sb . | cut -f1)
test "$((used + size))" -le 524288000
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
    let script = STORE.replace('\'', "'\\''");
    crate::modules::ssh_proxy::configure_proxy(&mut cmd, conn);
    cmd.args(ssh_args(conn)).arg(format!(
        "sh -c 'name={name}; digest={digest}; size={}; {script}'",
        data.len()
    ));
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
    transfer_id: String,
) -> Result<String, String> {
    let slot = TRANSFERS
        .try_acquire()
        .map_err(|_| "Attachment queue busy")?;
    let session = remote_session(&state, session_id)?;
    let permit = state.reserve_bootstrap(&session.connection)?;
    let active = Active::register(&transfer_id, &permit)?;
    let state = state.inner().clone();
    let dropped = window.state::<Drops>().includes(window.label(), &path);
    run_bootstrap_task(permit, move |permit| {
        let _active = active;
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

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn encode_png(image: &tauri::image::Image<'_>) -> Result<Vec<u8>, String> {
    if image.rgba().len() > 64 * 1024 * 1024 {
        return Err(DENIED.into());
    }
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, image.width(), image.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|_| DENIED)?;
    writer.write_image_data(image.rgba()).map_err(|_| DENIED)?;
    writer.finish().map_err(|_| DENIED)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(DENIED.into());
    }
    Ok(bytes)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn clipboard_png(app: &AppHandle) -> Result<Option<Vec<u8>>, String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    let Ok(image) = app.clipboard().read_image() else {
        return Ok(None);
    };
    encode_png(&image).map(Some)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn clipboard_png(_app: &AppHandle) -> Result<Option<Vec<u8>>, String> {
    Ok(None)
}

fn save_capture(dir: &Path, data: &[u8]) -> Result<String, String> {
    static SAVE: Mutex<()> = Mutex::new(());
    let _guard = SAVE.lock().map_err(|_| DENIED)?;
    fs::create_dir_all(dir).map_err(|_| DENIED)?;
    if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(DENIED.into());
    }
    let mut total = data.len() as u64;
    for (index, item) in fs::read_dir(dir).map_err(|_| DENIED)?.enumerate() {
        if index >= 4096 {
            return Err(DENIED.into());
        }
        let item = item.map_err(|_| DENIED)?;
        let name = item.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("capture-") || !name.ends_with(".png") {
            continue;
        }
        let meta = item.metadata().map_err(|_| DENIED)?;
        if !meta.is_file() {
            continue;
        }
        if meta
            .modified()
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age.as_secs() > 86400)
            && fs::remove_file(item.path()).is_ok()
        {
            continue;
        }
        total = total.saturating_add(meta.len());
    }
    if total > 500 * 1024 * 1024 {
        return Err(DENIED.into());
    }
    let mut file = tempfile::Builder::new()
        .prefix("capture-")
        .suffix(".png")
        .tempfile_in(dir)
        .map_err(|_| DENIED)?;
    file.write_all(data).map_err(|_| DENIED)?;
    let path = file.path().to_str().ok_or(DENIED)?.to_owned();
    file.keep().map_err(|_| DENIED)?;
    Ok(path)
}

#[tauri::command]
pub async fn terminal_clipboard_attachment(
    window: tauri::Window,
    state: State<'_, RemoteState>,
    session_id: Option<u64>,
    transfer_id: Option<String>,
) -> Result<Option<String>, String> {
    if window.label() != "main" {
        return Err(DENIED.into());
    }
    let slot = TRANSFERS
        .try_acquire()
        .map_err(|_| "Attachment queue busy")?;
    let app = window.app_handle().clone();
    if let Some(id) = session_id {
        let session = remote_session(&state, id)?;
        let permit = state.reserve_bootstrap(&session.connection)?;
        let active = Active::register(transfer_id.as_deref().ok_or(FAILED)?, &permit)?;
        let state = state.inner().clone();
        return run_bootstrap_task(permit, move |permit| {
            let _active = active;
            let _slot = slot;
            let Some(data) = clipboard_png(&app)? else {
                return Ok(None);
            };
            upload(
                &app,
                &state,
                &session,
                permit,
                &file_name(Path::new("capture.png"), &data),
                &data,
            )
            .map(Some)
        })
        .await;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _slot = slot;
        let Some(data) = clipboard_png(&app)? else {
            return Ok(None);
        };
        let dir = app
            .path()
            .app_cache_dir()
            .map_err(|_| DENIED)?
            .join("terminal-attachments");
        save_capture(&dir, &data).map(Some)
    })
    .await
    .map_err(|_| DENIED)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_captures_are_removed_without_deleting_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let old = save_capture(dir.path(), b"old").unwrap();
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - Duration::from_secs(90000))
            .unwrap();
        let other = dir.path().join("unrelated.png");
        fs::write(&other, b"keep").unwrap();
        save_capture(dir.path(), b"new").unwrap();
        assert!(!Path::new(&old).exists());
        assert!(other.exists());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn clipboard_pixels_become_unique_png_files() {
        let image = tauri::image::Image::new(&[0, 100, 50, 255], 1, 1);
        let bytes = encode_png(&image).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let first = save_capture(dir.path(), &bytes).unwrap();
        let second = save_capture(dir.path(), &bytes).unwrap();
        assert_ne!(first, second);
        assert_eq!(fs::read(first).unwrap(), bytes);
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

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
