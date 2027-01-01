pub mod assignment;
mod context;
mod coordination;
mod deployment;
mod detect;
mod document;
mod git_exclude;
mod handoff;
pub mod handoff_plan;
mod identity;
mod lock;
mod memory;
mod migrate;
mod policy;
mod preservation;
mod protected;
pub mod query;
mod rules;
mod scope;
mod template;
mod validation;

use serde::Serialize;
use serde_json::Value;

include!(concat!(env!("OUT_DIR"), "/resources.rs"));

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub code: &'static str,
    pub path: Vec<Value>,
}

impl Issue {
    fn new(code: &'static str, path: Vec<Value>) -> Self {
        Self { code, path }
    }
}

pub type KitResult<T> = Result<T, Vec<Issue>>;

pub fn resource(source: &str) -> Option<&'static str> {
    RESOURCES
        .iter()
        .find(|(path, _)| *path == source)
        .map(|(_, text)| *text)
}

pub use context::{
    build_memory_context, build_project_memory_packet, instruction_fingerprint,
    InstructionFingerprint, InstructionRecord, MemoryContextPacket, MemoryContextResult,
};
pub use coordination::{
    acquire_resource_slots, check_reservation_conflict, normalize_reservation_path,
    parse_mailbox_note, parse_slotted_reservation, parse_work_reservation, paths_overlap,
    validate_note, validate_reservation, ClaimsGuard, DetailedReservationConflict, MailboxNote,
    NoteKind, ReservationConflict, ResourceSlotAssignment, SlottedWorkReservation, WorkReservation,
};
pub use deployment::{
    plan_deployment, DeploymentAction, DeploymentEntry, DeploymentPlan, DeploymentReason, PathFact,
    RootLinks,
};
pub use detect::{
    annotate_tracking_for_existing_agents, detect_project_defaults, DetectedProjectDefaults,
    ProjectFactInputs,
};
pub use git_exclude::{plan_git_memory_exclusion, GitMemoryExcludePlan};
pub use handoff::handoff_created_at_ms;
pub use identity::memory_project_key;
pub use lock::{parse_kit_lock, prepare_deployment, BaseIntegrity, KitLock, PreparedDeployment};
pub use memory::{
    duplicate_memory_ids, inspect_memory_id_definitions, inspect_memory_text, measure_memory,
    HandoffFile, HandoffInventory, ItemOccurrence, MemoryIdDefinitions, MemoryMeasurement,
    MemoryMeasurements, MemoryText, MilestoneOccurrence,
};
pub use migrate::{
    plan_legacy_migration, scan_legacy_references, ExtractedMigrationItem, GeneratedMigrationFile,
    LegacyClassification, LegacyMigrationPlan, LegacyReferenceHit, LegacySourceInput,
    MigrationOptions, MigrationStats, ProjectFileInput, MAX_MIGRATION_CHUNK_BYTES,
    MAX_MIGRATION_REFERENCES, MAX_MIGRATION_SOURCE_FILES,
};
pub use policy::{evaluate_memory_use, MemoryUseDecision};
pub use preservation::{
    check_memory_archive_fragments, check_memory_archive_links, check_memory_archive_log,
    check_memory_archive_log_with_sources, check_memory_archive_time,
    check_memory_archive_time_with_sources, check_memory_plan_index,
    check_memory_plan_index_with_options, check_memory_preservation,
    check_memory_preservation_with_options, compare_memory_archive_files,
    compare_memory_preservation, snapshot_memory_preservation,
    snapshot_memory_preservation_with_options, unlinked_query_plans, MemoryArchiveFileReport,
    MemoryArchiveFragment, MemoryArchiveFragmentLogReport, MemoryArchiveFragmentReport,
    MemoryArchiveLinkReport, MemoryArchiveLogReport, MemoryArchiveMove, MemoryArchiveTimeReport,
    MemoryCheckIssue, MemoryCheckReport, MemoryPlanIndexReport, MemoryPreservationComparison,
    MemoryPreservationFile, MemoryPreservationSnapshot, PreservationOptions,
    MAX_PRESERVATION_BYTES, MAX_PRESERVATION_FILES,
};
pub use protected::{
    compare_memory_protected, is_memory_protected_path, memory_protected_paths,
    snapshot_memory_protected, MemoryProtectedComparison, MemoryProtectedFile,
    MemoryProtectedSnapshot,
};
pub use rules::{
    activate_kit_config, derive_policy_rules, detect_rule_overlaps, render_project_owned_rules,
    render_template_with_options, ActivationMode, KitRenderOptions, PushPolicy, ResourcePolicy,
    RuleOverlap, RulesMode,
};
pub use scope::{resolve_memory_scope, MemoryScope};
pub use template::{render_template, FileKind, RenderedFile};
pub use validation::{migrate_kit_config_v1_to_v2, parse_agent_roster, parse_kit_config, PathCase};
