use super::*;
use std::io::Read;
use voktty_workspace_kit::handoff_plan::{
    plan_handoff, HandoffAction as PlanAction, MAX_VERDICT_BYTES,
};

pub(super) struct Publication(pub(super) PathBuf);
impl voktty_memory_local::MemoryWriteAccess for Publication {
    fn allows_create(&self, path: &Path) -> bool {
        path.to_str().is_some_and(path_policy::writable)
            && (path == self.0 || self.allows_remove_staging(path))
    }
    fn allows_remove_staging(&self, path: &Path) -> bool {
        path.parent() == self.0.parent()
            && path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.starts_with(".voktty-stage-"))
    }
}

pub(super) fn finish(
    root: &Path,
    access: &QueryAccess,
    docs: &std::collections::BTreeMap<String, String>,
    config: &Value,
    review: Option<&str>,
    control: &DiscoveryControl,
) -> Result<Value, CliError> {
    let mut bytes = Vec::new();
    std::io::stdin()
        .take(MAX_VERDICT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| usage_error("cannot read verdict"))?;
    let plan = plan_handoff(&bytes, root, config, docs, review, |args| {
        check::git_text(root, args)
    })
    .map_err(usage_error)?;
    if plan.action == PlanAction::Publish {
        voktty_memory_local::publish_memory_record(
            root,
            &plan.name,
            &plan.text,
            access,
            &Publication(root.join(&plan.path)),
            control,
        )
        .map_err(map_error)?;
    }
    Ok(json!({
        "path": plan.path,
        "review": plan.review,
        "published": plan.action != PlanAction::Preview,
        "text": plan.text,
    }))
}
