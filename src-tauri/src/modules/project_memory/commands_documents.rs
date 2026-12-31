use super::*;
use voktty_memory_local::NativeMemoryDocuments;

async fn history(
    app: &NativeMemoryApplication,
    resource: &PresentationResource,
    token: &str,
    root: String,
    parent: PathBuf,
    cursor: Option<String>,
) -> Result<serde_json::Value, MemoryCommandError> {
    let selected = resource.check(app, token)?;
    let result = app
        .project_history(
            &resource.window,
            &resource.receipt,
            &selected,
            root,
            parent,
            cursor,
        )?
        .finish()
        .await;
    resource.check(app, token)?;
    Ok(result?)
}

#[tauri::command]
pub async fn project_memory_history(
    window: WebviewWindow,
    app: State<'_, NativeMemoryApplication>,
    handle: PresentationHandle,
    selection: String,
    root: String,
    cursor: Option<String>,
) -> Result<serde_json::Value, MemoryCommandError> {
    let resource = presentation(&window, &handle)?;
    let parent = window
        .path()
        .app_local_data_dir()
        .map_err(|_| MemoryCommandError {
            code: "unavailable",
        })?;
    history(&app, &resource, &selection, root, parent, cursor).await
}

async fn read(
    app: &NativeMemoryApplication,
    resource: &PresentationResource,
    token: &str,
    root: String,
) -> Result<NativeMemoryDocuments, MemoryCommandError> {
    let selected = resource.check(app, token)?;
    let result = app
        .documents(
            &resource.window,
            &resource.receipt,
            &selected,
            root,
            DiscoveryControl::default(),
        )?
        .finish()
        .await;
    resource.check(app, token)?;
    Ok(result?)
}

#[tauri::command]
pub async fn project_memory_documents(
    window: WebviewWindow,
    app: State<'_, NativeMemoryApplication>,
    handle: PresentationHandle,
    selection: String,
    root: String,
) -> Result<NativeMemoryDocuments, MemoryCommandError> {
    let resource = presentation(&window, &handle)?;
    read(&app, &resource, &selection, root).await
}

#[cfg(all(test, target_os = "linux"))]
#[path = "commands_documents_tests.rs"]
mod tests;
