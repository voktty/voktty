use super::*;
use crate::modules::project_memory::write_authority::NativeMemoryWriteAuthority;
use std::time::{Duration, Instant};
use voktty_memory_local::{HandoffRequest, HandoffReview};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Preview { verdict: String },
    Confirm { receipt: String },
}

pub(super) struct Review {
    receipt: String,
    started: Instant,
    live: Arc<AtomicBool>,
    prepared: Option<HandoffReview>,
}

impl Drop for Review {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Release);
    }
}

fn observe_git(root: &Path, args: &[&str]) -> Option<String> {
    let output =
        crate::modules::git::run_git(&WorkspaceEnv::Local, Some(root.to_str()?), args, 2).ok()?;
    if output.timed_out
        || output.truncated
        || output.exit_code != Some(0)
        || output.stdout.len() > 65536
    {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

async fn execute(
    app: &NativeMemoryApplication,
    registry: &WorkspaceRegistry,
    resource: &PresentationResource,
    token: &str,
    root: String,
    request: Request,
) -> Result<serde_json::Value, MemoryCommandError> {
    let selection = resource.check(app, token)?;
    let (requested, access) =
        app.handoff_source(&resource.window, &resource.receipt, &selection)?;
    let (live, action) = {
        let mut state = resource.selected.lock().map_err(|_| cancelled())?;
        let slot = &mut state
            .selected
            .as_mut()
            .filter(|s| s.token == token)
            .ok_or_else(cancelled)?
            .handoff;
        match request {
            Request::Preview { verdict } => {
                let live = Arc::new(AtomicBool::new(true));
                *slot = Some(Review {
                    receipt: uuid::Uuid::new_v4().to_string(),
                    started: Instant::now(),
                    live: live.clone(),
                    prepared: None,
                });
                (live, HandoffRequest::Preview(verdict))
            }
            Request::Confirm { receipt } => {
                let review = slot
                    .as_mut()
                    .filter(|r| {
                        r.receipt == receipt && r.started.elapsed() < Duration::from_secs(120)
                    })
                    .ok_or_else(cancelled)?;
                let prepared = review.prepared.take().ok_or_else(cancelled)?;
                let writes = NativeMemoryWriteAuthority::capture_handoff(
                    registry,
                    &prepared,
                    access.clone(),
                    &review.live,
                )?;
                (
                    review.live.clone(),
                    HandoffRequest::Confirm(prepared, Arc::new(writes)),
                )
            }
        }
    };
    let active = live.clone();
    let result = MemoryWorkers::default()
        .handoff(requested, root, access, action, move |root, args| {
            if !active.load(Ordering::Acquire) {
                return None;
            }
            observe_git(root, args)
        })?
        .finish()
        .await?;
    resource.check(app, token)?;
    let mut state = resource.selected.lock().map_err(|_| cancelled())?;
    let review = state
        .selected
        .as_mut()
        .filter(|s| s.token == token)
        .and_then(|s| s.handoff.as_mut())
        .filter(|r| Arc::ptr_eq(&r.live, &live))
        .ok_or_else(cancelled)?;
    review.prepared = result.review;
    let receipt = review.prepared.as_ref().map(|_| &review.receipt);
    Ok(serde_json::json!({
        "path": result.plan.path,
        "text": result.plan.text,
        "receipt": receipt,
        "published": receipt.is_none()
    }))
}

#[tauri::command]
pub async fn project_memory_handoff(
    window: WebviewWindow,
    app: State<'_, NativeMemoryApplication>,
    registry: State<'_, WorkspaceRegistry>,
    handle: PresentationHandle,
    selection: String,
    root: String,
    request: Request,
) -> Result<serde_json::Value, MemoryCommandError> {
    let resource = presentation(&window, &handle)?;
    execute(&app, &registry, &resource, &selection, root, request).await
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::modules::project_memory::tests::{populate, project, runtime};
    use serde_json::json;
    use std::fs;

    #[test]
    #[ignore = "requires a freshly built VOKTTY_TEST_CLI"]
    fn cross_surface_handoff() {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let cli = fs::canonicalize(std::env::var_os("VOKTTY_TEST_CLI").unwrap()).unwrap();
        for desktop_first in [true, false] {
            let (_state, app, resource) = super::super::tests::fixture();
            let dir = project();
            let registry = WorkspaceRegistry::default();
            let root = registry.authorize(dir.path()).unwrap();
            populate(&root);
            let token = resource
                .select_with_inspection(
                    &app,
                    &registry,
                    root.clone(),
                    &WorkspaceEnv::Local,
                    1,
                    true,
                )
                .unwrap();
            let verdict =
                include_str!("../../../../scripts/memory/blocked-verdict.json").to_owned();
            let entries = || {
                fs::read_dir(root.join(".voktty/continuity/handoffs"))
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .collect::<std::collections::BTreeSet<_>>()
            };
            let mut expected = entries();
            let memory = |args: &[&str]| {
                let mut child = Command::new("timeout")
                    .env_clear()
                    .env("PATH", std::env::var_os("PATH").unwrap())
                    .env("HOME", _state.path())
                    .current_dir(&root)
                    .arg("30")
                    .arg(&cli)
                    .arg("memory")
                    .args(args)
                    .arg("--json")
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .spawn()
                    .unwrap();
                if args[0] == "finish" {
                    child
                        .stdin
                        .take()
                        .unwrap()
                        .write_all(verdict.as_bytes())
                        .unwrap();
                }
                let output = child.wait_with_output().unwrap();
                assert!(output.status.success());
                serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()["result"]
                    .take()
            };
            let desktop = |request| {
                execute(
                    &app,
                    &registry,
                    &resource,
                    &token,
                    root.to_str().unwrap().into(),
                    request,
                )
            };
            let preview = || Request::Preview {
                verdict: verdict.clone(),
            };
            runtime().block_on(async {
                let before = memory(&["brief", "T-42"]);
                let plan = memory(&["finish", "--preview"]);
                let review = desktop(preview()).await.unwrap();
                assert_eq!(plan["published"], false);
                assert_eq!(review["published"], false);
                assert_eq!(review["text"], plan["text"]);
                assert_eq!(review["path"], plan["path"]);
                let path = root.join(plan["path"].as_str().unwrap());
                assert!(!path.exists());
                assert_eq!(entries(), expected);
                let save = || {
                    memory(&[
                        "finish",
                        "--accept-review",
                        plan["review"].as_str().unwrap(),
                    ])
                };
                if desktop_first {
                    let result = desktop(Request::Confirm {
                        receipt: review["receipt"].as_str().unwrap().into(),
                    })
                    .await
                    .unwrap();
                    assert_eq!(result["published"], true);
                } else {
                    assert_eq!(save()["published"], true);
                }
                assert_eq!(fs::read_to_string(&path).unwrap(), plan["text"]);
                for retry in [desktop(preview()).await.unwrap(), save()] {
                    assert_eq!(retry["published"], true);
                    assert_eq!(retry["path"], plan["path"]);
                    assert_eq!(retry["text"], plan["text"]);
                }
                let delta = memory(&[
                    "delta",
                    "T-42",
                    "--since",
                    before["digest"].as_str().unwrap(),
                ]);
                assert_eq!(delta["changed"], true);
                assert_eq!(delta["latestHandoff"]["path"], plan["path"]);
                assert_eq!(delta["latestHandoff"]["state"], "blocked");
                assert!(expected.insert(path));
                assert_eq!(entries(), expected);
                assert!(!root.join(".opencode").exists());
            });
        }
    }

    #[test]
    fn only_a_current_review_can_publish_once_at_the_observed_root() {
        let (_state, app, resource) = super::super::tests::fixture();
        let dir = project();
        let registry = WorkspaceRegistry::default();
        let root = registry.authorize(dir.path()).unwrap();
        populate(&root);
        let select = |revision| {
            resource
                .select_with_inspection(
                    &app,
                    &registry,
                    root.clone(),
                    &WorkspaceEnv::Local,
                    revision,
                    true,
                )
                .unwrap()
        };
        let token = select(1);
        let run = |path: &Path, request| {
            execute(
                &app,
                &registry,
                &resource,
                &token,
                path.to_str().unwrap().into(),
                request,
            )
        };
        let preview = || Request::Preview {
            verdict: json!({
                "task":"T-4", "milestone":"H2", "agent":"dev_api-2",
                "deliveredAt":"2026-11-01-1320", "base":"unknown", "revision":"unknown",
                "state":"partial", "tested":"unit", "skipped":"e2e", "risks":"open",
                "next":"verify", "references":".voktty/PROJECT.md"
            })
            .to_string(),
        };
        let confirm = |reply: &serde_json::Value| Request::Confirm {
            receipt: reply["receipt"].as_str().unwrap().into(),
        };
        runtime().block_on(async {
            assert_eq!(
                run(&root.join("other"), preview()).await.unwrap_err().code,
                "stale"
            );
            let first = run(&root, preview()).await.unwrap();
            let path = root.join(first["path"].as_str().unwrap());
            assert!(!path.exists());
            let second = run(&root, preview()).await.unwrap();
            assert!(run(&root, confirm(&first)).await.is_err());
            assert!(!path.exists());
            let published = run(&root, confirm(&second)).await.unwrap();
            assert_eq!(published["published"], true);
            assert_eq!(fs::read_to_string(&path).unwrap(), first["text"]);
            assert!(run(&root, confirm(&second)).await.is_err());
            assert_eq!(run(&root, preview()).await.unwrap(), published);
            fs::remove_file(&path).unwrap();
            let replaced = run(&root, preview()).await.unwrap();
            let backup = project();
            let previous = backup.path().join("previous");
            fs::rename(&root, &previous).unwrap();
            fs::create_dir(&root).unwrap();
            populate(&root);
            let result = run(&root, confirm(&replaced)).await;
            assert_eq!(result.unwrap_err().code, "stale");
            assert!(!path.exists());
            let last = run(&root, preview()).await.unwrap();
            select(2);
            assert!(run(&root, confirm(&last)).await.is_err());
            assert!(!path.exists());
        });
    }
}
