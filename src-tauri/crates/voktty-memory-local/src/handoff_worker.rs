use super::*;
use crate::{MemoryWriteAccess, ProjectMemoryWorkspace};
use voktty_workspace_kit::handoff_plan::{
    plan_handoff, HandoffAction, HandoffPlan, MAX_VERDICT_BYTES,
};

pub struct HandoffReview {
    input: String,
    binding: serde_json::Value,
    digest: String,
    root: PathBuf,
    path: String,
}

impl HandoffReview {
    pub fn requirements(&self) -> crate::PublicationWriteRequirements {
        crate::PublicationWriteRequirements {
            root: self.root.clone(),
            create: vec![self.path.clone()],
            replace: vec![],
            recovery: vec![],
        }
    }
}

pub enum HandoffRequest {
    Preview(String),
    Confirm(HandoffReview, Arc<dyn MemoryWriteAccess>),
}

pub struct HandoffResult {
    pub plan: HandoffPlan,
    pub review: Option<HandoffReview>,
}

impl MemoryWorkers {
    pub fn handoff(
        &self,
        requested: PathBuf,
        expected_root: String,
        access: Arc<dyn MemoryReadAccess>,
        request: HandoffRequest,
        git: impl Fn(&Path, &[&str]) -> Option<String> + Send + 'static,
    ) -> Result<MemoryJob<HandoffResult>, MemoryWorkError> {
        validate_path(&requested)?;
        validate_path(Path::new(&expected_root))?;
        let (input, approval) = match request {
            HandoffRequest::Preview(input) => (input, None),
            HandoffRequest::Confirm(review, writes) => {
                (review.input, Some((review.binding, review.digest, writes)))
            }
        };
        if input.len() > MAX_VERDICT_BYTES {
            return Err(ReadError::Limit.into());
        }
        let control = DiscoveryControl::new(Duration::from_secs(12));
        self.spawn(Control::Scope(control.clone()), move || {
            let resolve = || {
                let observed =
                    crate::inspect_local_memory_scope(&requested, access.as_ref(), &control)?;
                let (root, _) = ready_root(observed).ok_or(ReadError::Unavailable)?;
                if voktty_paths::canonical_display_path(&root)
                    != voktty_paths::canonical_display_path(Path::new(&expected_root))
                {
                    return Err(ReadError::StaleRoot);
                }
                let binding =
                    ProjectMemoryWorkspace::open(&root, access.as_ref(), &control.read_control()?)?
                        .retain(access.clone())?
                        .review_binding()?;
                Ok((root, binding))
            };
            let (root, binding) = resolve()?;
            if approval
                .as_ref()
                .is_some_and(|(previous, _, _)| previous != &binding)
            {
                return Err(ReadError::StaleRoot);
            }
            let (docs, config) =
                crate::read_query_documents(&root, None, access.as_ref(), &control)?;
            let plan = plan_handoff(
                input.as_bytes(),
                &root,
                &config,
                &docs,
                approval.as_ref().map(|(_, digest, _)| digest.as_str()),
                |args| {
                    control.read_control().ok()?;
                    if !access.allows_workspace_root(&root) {
                        return None;
                    }
                    git(&root, args)
                },
            )
            .map_err(|error| match error {
                "handoff conflict" | "stale review" => ReadError::StaleRoot,
                _ => ReadError::InvalidInput,
            })?;
            let (current, current_binding) = resolve()?;
            if current != root || current_binding != binding {
                return Err(ReadError::StaleRoot);
            }
            let review = match plan.action {
                HandoffAction::Preview => Some(HandoffReview {
                    input,
                    binding,
                    digest: plan.review.clone(),
                    root,
                    path: plan.path.clone(),
                }),
                HandoffAction::Publish => {
                    let (_, _, writes) = approval.ok_or(ReadError::Denied)?;
                    crate::publish_memory_record(
                        &root,
                        &plan.name,
                        &plan.text,
                        access.as_ref(),
                        writes.as_ref(),
                        &control,
                    )?;
                    None
                }
                HandoffAction::AlreadyPublished => None,
            };
            Ok(HandoffResult { plan, review })
        })
    }
}
