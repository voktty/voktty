use crate::document::js_trim;
use crate::{KitResult, Issue};
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

pub const MAX_MIGRATION_SOURCE_FILES: usize = 8192;
pub const MAX_MIGRATION_CHUNK_BYTES: usize = 192 * 1024;
pub const MAX_MIGRATION_REFERENCES: usize = 512;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LegacySourceInput {
    pub path: String,
    pub bytes: usize,
    pub text: Option<String>,
    pub binary: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFileInput {
    pub path: String,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MigrationOptions {
    pub project_name: String,
    pub owner_title: String,
    pub language: String,
    pub plans_dir: String,
    pub archive_after_days: u64,
    pub today: String,
    pub from_label: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LegacyClassification {
    pub source_path: String,
    pub category: &'static str,
    pub action: &'static str,
    pub destination: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedMigrationItem {
    pub id: String,
    pub text: String,
    pub source_path: String,
    pub assigned: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LegacyReferenceHit {
    pub path: String,
    pub line: usize,
    pub matched: String,
    pub excerpt: String,
    pub suggested_target: &'static str,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedMigrationFile {
    pub path: String,
    pub text: String,
    pub bytes: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MigrationStats {
    pub total_source_files: usize,
    pub classified_files: usize,
    pub unclassified_files: usize,
    pub assigned_t_ids: usize,
    pub assigned_d_ids: usize,
    pub assigned_q_ids: usize,
    pub generated_file_count: usize,
    pub legacy_reference_count: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LegacyMigrationPlan {
    pub schema: u8,
    pub from_label: String,
    pub plans_dir: String,
    pub default_archive_month: String,
    pub entries: Vec<LegacyClassification>,
    pub tracking_items: Vec<ExtractedMigrationItem>,
    pub decisions: Vec<ExtractedMigrationItem>,
    pub owner_waiting: Vec<ExtractedMigrationItem>,
    pub legacy_references: Vec<LegacyReferenceHit>,
    pub generated_files: Vec<GeneratedMigrationFile>,
    pub stats: MigrationStats,
    pub plan_digest: String,
}

struct Patterns {
    id: Regex,
    month: Regex,
    date: Regex,
    heading: Regex,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| Patterns {
        id: Regex::new(r"\[([TDQ])-([1-9][0-9]*)( done)?\]").unwrap(),
        month: Regex::new(r"\b((?:20|19)[0-9]{2})-(0[1-9]|1[0-2])\b").unwrap(),
        date: Regex::new(r"\b((?:20|19)[0-9]{2})-(0[1-9]|1[0-2])-(0[1-9]|[12][0-9]|3[01])\b").unwrap(),
        heading: Regex::new(r"^ {0,3}#{1,6}[ \t]+(.+)$").unwrap(),
    })
}

fn issue(code: &'static str) -> Vec<Issue> {
    vec![Issue::new(code, vec![])]
}

fn valid_rel_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && !path.starts_with('/')
        && !path.contains(['\0', '\\', ':', '%', '?', '#'])
        && path
            .split('/')
            .all(|seg| !seg.is_empty() && !matches!(seg, "." | ".."))
}

fn valid_month_prefix(today: &str) -> Option<String> {
    let month = today.get(..7)?;
    let b = month.as_bytes();
    if b.len() == 7
        && b[4] == b'-'
        && b[..4].iter().all(u8::is_ascii_digit)
        && b[5..].iter().all(u8::is_ascii_digit)
        && &month[..4] >= "1970"
        && ("01"..="12").contains(&&month[5..])
    {
        Some(month.to_owned())
    } else {
        None
    }
}

fn extract_month(path: &str, text: Option<&str>, fallback: &str) -> String {
    let p = patterns();
    if let Some(cap) = p.month.captures(path) {
        return format!("{}-{}", &cap[1], &cap[2]);
    }
    if let Some(body) = text {
        for line in body.lines().take(24) {
            if let Some(cap) = p.month.captures(line) {
                return format!("{}-{}", &cap[1], &cap[2]);
            }
        }
    }
    fallback.to_owned()
}

fn days_between(older: &str, newer: &str) -> Option<u64> {
    let old_ms = crate::handoff_created_at_ms(&format!("{older}-0000-check.md"))?;
    let new_ms = crate::handoff_created_at_ms(&format!("{newer}-0000-check.md"))?;
    new_ms.checked_sub(old_ms).map(|diff| diff / 86_400_000)
}

fn sanitize_md_name(stem: &str) -> String {
    let mut out = String::new();
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    let base = if trimmed.is_empty() { "item" } else { trimmed };
    let stem = base
        .strip_suffix(".md")
        .or_else(|| base.strip_suffix(".txt"))
        .or_else(|| base.strip_suffix(".log"))
        .unwrap_or(base);
    format!("{stem}.md")
}

fn kebab_role_name(name: &str) -> String {
    let stem = name.strip_suffix(".md").unwrap_or(name);
    let mut out = String::new();
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let clean = out.trim_matches('-');
    if clean.is_empty() {
        "member.md".into()
    } else {
        format!("{clean}.md")
    }
}

fn is_cache_path(lower: &str) -> bool {
    lower.contains("/__pycache__/")
        || lower.starts_with("__pycache__/")
        || lower.ends_with(".pyc")
        || lower.ends_with(".pyo")
        || lower.ends_with("/.ds_store")
        || lower == ".ds_store"
        || lower.ends_with("/thumbs.db")
        || lower == "thumbs.db"
}

fn is_script_ext(lower: &str) -> bool {
    [".py", ".ps1", ".sh", ".bat", ".cmd", ".mjs", ".ts", ".js"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn is_text_migration_candidate(source: &LegacySourceInput) -> bool {
    if source.binary {
        return false;
    }
    let lower = source.path.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".txt") || lower.ends_with(".log")
}

/// Closes any open fence or HTML comment so `inspect_memory_text` marks chunks complete.
fn sanitize_markdown_chunk(text: &str) -> String {
    let mut out = text.replace('\0', "");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    let mut visible = crate::memory::visible_memory_lines(&out);
    for _ in visible.by_ref() {}
    let warnings = visible.warnings();
    if warnings.contains(&"unclosed-comment") {
        out.push_str("-->\n");
    }
    if warnings.contains(&"unclosed-fence") {
        out.push_str("```\n");
    }
    out
}

fn split_chunks(text: &str) -> Vec<String> {
    if text.len() <= MAX_MIGRATION_CHUNK_BYTES {
        return vec![sanitize_markdown_chunk(text)];
    }
    let mut chunks = Vec::new();
    let mut current = String::new();
    for line in text.split_inclusive('\n') {
        if line.len() > MAX_MIGRATION_CHUNK_BYTES {
            if !current.is_empty() {
                chunks.push(sanitize_markdown_chunk(&current));
                current.clear();
            }
            let mut rest = line;
            while !rest.is_empty() {
                let mut end = MAX_MIGRATION_CHUNK_BYTES.min(rest.len());
                while end > 0 && !rest.is_char_boundary(end) {
                    end -= 1;
                }
                if end == 0 {
                    break;
                }
                chunks.push(sanitize_markdown_chunk(&rest[..end]));
                rest = &rest[end..];
            }
            continue;
        }
        if current.len() + line.len() > MAX_MIGRATION_CHUNK_BYTES && !current.is_empty() {
            chunks.push(sanitize_markdown_chunk(&current));
            current.clear();
        }
        current.push_str(line);
    }
    if !current.is_empty() {
        chunks.push(sanitize_markdown_chunk(&current));
    }
    chunks
}

fn insert_unique_generated(
    map: &mut BTreeMap<String, String>,
    desired_path: &str,
    content: String,
) -> String {
    let occupied = |path: &str| map.keys().any(|key| key.eq_ignore_ascii_case(path));
    if !occupied(desired_path) {
        map.insert(desired_path.to_owned(), content);
        return desired_path.to_owned();
    }
    let stem = desired_path.strip_suffix(".md").unwrap_or(desired_path);
    for index in 2..=999 {
        let candidate = format!("{stem}-{index}.md");
        if !occupied(&candidate) {
            map.insert(candidate.clone(), content);
            return candidate;
        }
    }
    desired_path.to_owned()
}

fn push_archive_parts(
    generated: &mut BTreeMap<String, String>,
    month: &str,
    filename: &str,
    raw_text: &str,
) -> (String, &'static str) {
    let chunks = split_chunks(raw_text);
    if chunks.len() == 1 {
        let desired = format!(".voktty/archive/{month}/{}", sanitize_md_name(filename));
        let final_path = insert_unique_generated(generated, &desired, chunks[0].clone());
        return (final_path, "copy");
    }
    let stem = sanitize_md_name(filename);
    let stem = stem.strip_suffix(".md").unwrap_or(&stem);
    let mut first = String::new();
    for (idx, chunk) in chunks.into_iter().enumerate() {
        let part_path = format!(".voktty/archive/{month}/{stem}.part-{:02}.md", idx + 1);
        let assigned = insert_unique_generated(generated, &part_path, chunk);
        if idx == 0 {
            first = assigned;
        }
    }
    (first, "split-archive")
}

fn clean_bullet_body(line: &str) -> Option<&str> {
    let trimmed = js_trim(line);
    for prefix in ["- [ ] ", "- [x] ", "- [X] ", "- ", "* ", "+ "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some(js_trim(rest));
        }
    }
    None
}

pub fn scan_legacy_references(
    project_files: &[ProjectFileInput],
    from_label: &str,
) -> Vec<LegacyReferenceHit> {
    let normalized_from = from_label.trim_matches('/');
    let needles: Vec<(&str, &'static str)> = vec![
        ("iniciar.txt", ".voktty/INIT.md"),
        ("SEGUIMIENTO.md", ".voktty/plans/TRACKING.md"),
        ("INDICE.md", ".voktty/plans/INDEX.md"),
        ("SNAPSHOT_ACTUAL.md", ".voktty/CONTEXT.md"),
        ("CONTEXTO_ACTUAL.md", ".voktty/CONTEXT.md"),
        ("agentes.json", ".voktty/team/agents.json"),
    ];
    let mut hits = Vec::new();
    for file in project_files {
        if !valid_rel_path(&file.path) {
            continue;
        }
        for (idx, raw_line) in file.text.lines().enumerate() {
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            let mut matched: Option<(String, &'static str)> = None;
            if !normalized_from.is_empty() {
                let dir_marker = format!("{normalized_from}/");
                if line.contains(&dir_marker) {
                    matched = Some((dir_marker, ".voktty/"));
                }
            }
            if matched.is_none() {
                for (needle, suggested) in &needles {
                    if line.contains(needle) {
                        matched = Some(((*needle).to_owned(), *suggested));
                        break;
                    }
                }
            }
            if let Some((needle, suggested_target)) = matched {
                let excerpt: String = js_trim(line).chars().take(160).collect();
                hits.push(LegacyReferenceHit {
                    path: file.path.clone(),
                    line: idx + 1,
                    matched: needle,
                    excerpt,
                    suggested_target,
                });
                if hits.len() >= MAX_MIGRATION_REFERENCES {
                    return hits;
                }
            }
        }
    }
    hits
}

pub fn plan_legacy_migration(
    inputs: &[LegacySourceInput],
    project_files: &[ProjectFileInput],
    options: &MigrationOptions,
) -> KitResult<LegacyMigrationPlan> {
    if inputs.len() > MAX_MIGRATION_SOURCE_FILES {
        return Err(issue("KIT_MIGRATION_FILE_LIMIT"));
    }
    if !crate::validation::is_safe_plans_dir(&options.plans_dir)
        || options.plans_dir == ".voktty"
        || options.plans_dir.starts_with(".voktty/")
    {
        return Err(issue("KIT_MIGRATION_PATH_INVALID"));
    }
    let default_month =
        valid_month_prefix(&options.today).ok_or_else(|| issue("KIT_MIGRATION_DATE_INVALID"))?;

    let mut seen_paths = BTreeSet::new();
    let mut sorted_inputs: Vec<&LegacySourceInput> = Vec::with_capacity(inputs.len());
    for item in inputs {
        if !valid_rel_path(&item.path) || !seen_paths.insert(item.path.clone()) {
            return Err(issue("KIT_MIGRATION_PATH_INVALID"));
        }
        sorted_inputs.push(item);
    }
    sorted_inputs.sort_by(|a, b| a.path.cmp(&b.path));

    let p = patterns();
    let mut max_t = 0u64;
    let mut max_d = 0u64;
    let mut max_q = 0u64;
    for item in &sorted_inputs {
        if let Some(text) = &item.text {
            for cap in p.id.captures_iter(text) {
                let num: u64 = cap[2].parse().unwrap_or(0);
                match &cap[1] {
                    "T" => max_t = max_t.max(num),
                    "D" => max_d = max_d.max(num),
                    "Q" => max_q = max_q.max(num),
                    _ => {}
                }
            }
        }
    }

    let mut next_t = max_t + 1;
    let mut next_d = max_d + 1;
    let mut next_q = max_q + 1;
    let mut assigned_t = 0usize;
    let mut assigned_d = 0usize;
    let mut assigned_q = 0usize;

    let plans_dir_prefix = format!("{}/", options.plans_dir.trim_end_matches('/'));
    let plans_dir_lower = plans_dir_prefix.to_ascii_lowercase();
    let mut tracking_items: Vec<ExtractedMigrationItem> = Vec::new();
    let mut decisions: Vec<ExtractedMigrationItem> = Vec::new();
    let mut owner_waiting: Vec<ExtractedMigrationItem> = Vec::new();
    let mut seen_live_ids = BTreeSet::new();
    let mut seen_queue_ids = BTreeSet::new();
    for item in &sorted_inputs {
        let lower = item.path.to_ascii_lowercase();
        let file_name = lower.rsplit('/').next().unwrap_or(&lower);
        let is_live_plan_or_domain = (lower.starts_with("planes/")
            || lower.starts_with("plans/")
            || lower.starts_with("encargos/")
            || (options.plans_dir != "plans" && lower.starts_with(&plans_dir_lower))
            || lower.starts_with("dominios/")
            || lower.starts_with("arquitectura/")
            || lower.starts_with("rituales/"))
            && lower.ends_with(".md")
            && !matches!(
                file_name,
                "seguimiento.md" | "tracking.md" | "seguimiento-historico.md" | "indice.md" | "index.md"
            );
        if is_live_plan_or_domain {
            if let Some(body) = &item.text {
                if let Ok(defs) = crate::memory::inspect_memory_id_definitions(body) {
                    for def in defs.defined {
                        seen_live_ids.insert(def.id);
                    }
                }
            }
        }
    }

    let mut entries: Vec<LegacyClassification> = Vec::with_capacity(sorted_inputs.len());
    let mut generated: BTreeMap<String, String> = BTreeMap::new();
    let mut open_plan_links: Vec<(String, String)> = Vec::new();
    let mut context_snippets: Vec<String> = Vec::new();
    let mut project_snippets: Vec<String> = Vec::new();
    let mut changelog_snippets: Vec<String> = Vec::new();
    let mut log_entries: Vec<String> = Vec::new();

    for item in &sorted_inputs {
        let path = &item.path;
        let lower = path.to_ascii_lowercase();
        let filename = path.rsplit('/').next().unwrap_or(path);
        let lower_name = filename.to_ascii_lowercase();
        let month = extract_month(path, item.text.as_deref(), &default_month);
        let text = item.text.as_deref();

        if is_cache_path(&lower) {
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "cache",
                action: "skip",
                destination: "(excluded)".into(),
                reason: "build or runtime cache artifact excluded from memory".into(),
            });
            continue;
        }

        if is_script_ext(&lower) {
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "script",
                action: "link-in-place",
                destination: format!("(in-place) {path}"),
                reason: "executable script remains outside .voktty/ and is tracked via legacy references".into(),
            });
            continue;
        }

        if !is_text_migration_candidate(item) && !lower_name.ends_with(".json") {
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "asset",
                action: "link-in-place",
                destination: format!("(in-place) {path}"),
                reason: "non-Markdown binary asset remains outside .voktty/ to preserve text-only memory".into(),
            });
            continue;
        }

        if lower == "sesiones/agentes.json" || lower_name == "agentes.json" {
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "team",
                action: "transform",
                destination: ".voktty/team/agents.json".into(),
                reason: "legacy roster candidate mapped to .voktty/team/agents.json".into(),
            });
            continue;
        }

        if lower.starts_with("sesiones/roles/") && lower.ends_with(".md") {
            let role_file = kebab_role_name(filename);
            let dest = format!(".voktty/team/roles/{role_file}");
            if let Some(body) = text {
                insert_unique_generated(&mut generated, &dest, sanitize_markdown_chunk(body));
            }
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "team",
                action: "copy",
                destination: dest,
                reason: "legacy role instructions mapped into .voktty/team/roles/".into(),
            });
            continue;
        }

        if matches!(
            lower_name.as_str(),
            "seguimiento.md" | "tracking.md"
        ) && !lower.contains("archivo")
        {
            if let Some(body) = text {
                let mut section = String::new();
                for line in body.lines() {
                    let trimmed = js_trim(line);
                    if let Some(heading) = p.heading.captures(trimmed) {
                        section = heading[1].to_ascii_lowercase();
                        continue;
                    }
                    let Some(bullet) = clean_bullet_body(line) else {
                        continue;
                    };
                    if bullet.is_empty() {
                        continue;
                    }
                    let waiting_section = section.contains("dueño")
                        || section.contains("owner")
                        || section.contains("waiting");
                    if let Some(cap) = p.id.captures(bullet) {
                        let id = cap[1].to_owned() + "-" + &cap[2];
                        let is_done = cap.get(3).is_some()
                            || bullet.to_ascii_lowercase().contains("[done]")
                            || line.trim_start().starts_with("- [x]");
                        if seen_live_ids.insert(id.clone()) {
                            let target_vec = if &cap[1] == "Q" {
                                &mut owner_waiting
                            } else {
                                &mut tracking_items
                            };
                            let cleaned = p.id.replace(bullet, "").trim().to_owned();
                            let formatted = if is_done {
                                format!("[{id} done] {cleaned}")
                            } else {
                                format!("[{id}] {cleaned}")
                            };
                            target_vec.push(ExtractedMigrationItem {
                                id: id.clone(),
                                text: formatted,
                                source_path: path.clone(),
                                assigned: false,
                            });
                            seen_queue_ids.insert(id);
                        } else if &cap[1] == "T" && seen_queue_ids.insert(id.clone()) {
                            let cleaned = p.id.replace(bullet, "").trim().to_owned();
                            tracking_items.push(ExtractedMigrationItem {
                                text: format!("`{id}` {cleaned}"),
                                id,
                                source_path: path.clone(),
                                assigned: false,
                            });
                        }
                    } else if waiting_section {
                        let id = format!("Q-{next_q}");
                        next_q += 1;
                        assigned_q += 1;
                        seen_live_ids.insert(id.clone());
                        owner_waiting.push(ExtractedMigrationItem {
                            id: id.clone(),
                            text: format!("[{id}] {bullet}"),
                            source_path: path.clone(),
                            assigned: true,
                        });
                    } else if !line.trim_start().starts_with("- [x]")
                        && !line.trim_start().starts_with("- [X]")
                    {
                        let id = format!("T-{next_t}");
                        next_t += 1;
                        assigned_t += 1;
                        seen_live_ids.insert(id.clone());
                        tracking_items.push(ExtractedMigrationItem {
                            id: id.clone(),
                            text: format!("[{id}] {bullet}"),
                            source_path: path.clone(),
                            assigned: true,
                        });
                    }
                }
                push_archive_parts(&mut generated, &month, filename, body);
            }
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "tracking",
                action: "transform",
                destination: ".voktty/plans/TRACKING.md".into(),
                reason: "tracking items consolidated into .voktty/plans/TRACKING.md with [T-n] and [Q-n] IDs".into(),
            });
            continue;
        }

        if matches!(lower_name.as_str(), "indice.md" | "index.md") && !lower.contains("archivo") {
            if let Some(body) = text {
                push_archive_parts(&mut generated, &month, &format!("legacy-{filename}"), body);
            }
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "plan-index",
                action: "transform",
                destination: ".voktty/plans/INDEX.md".into(),
                reason: "plan index regenerated in .voktty/plans/INDEX.md from active plans".into(),
            });
            continue;
        }

        if matches!(
            lower_name.as_str(),
            "iniciar.txt" | "contexto_actual.md" | "context.md" | "snapshot_actual.md"
        ) && !lower.contains("archivo")
        {
            if let Some(body) = text {
                let mut section = String::new();
                for line in body.lines().take(250) {
                    let trimmed = js_trim(line);
                    if let Some(heading) = p.heading.captures(trimmed) {
                        section = heading[1].to_ascii_lowercase();
                        continue;
                    }
                    if let Some(cap) = p.id.captures(trimmed) {
                        let id = format!("{}-{}", &cap[1], &cap[2]);
                        if &cap[1] == "D" && seen_live_ids.insert(id.clone()) {
                            let body_text = p.id.replace(trimmed, "").trim().to_owned();
                            decisions.push(ExtractedMigrationItem {
                                id: id.clone(),
                                text: format!("[{id}] {body_text}"),
                                source_path: path.clone(),
                                assigned: false,
                            });
                        } else if &cap[1] == "Q" && seen_live_ids.insert(id.clone()) {
                            let body_text = p.id.replace(trimmed, "").trim().to_owned();
                            owner_waiting.push(ExtractedMigrationItem {
                                id: id.clone(),
                                text: format!("[{id}] {body_text}"),
                                source_path: path.clone(),
                                assigned: false,
                            });
                        }
                    } else if section.contains("decisi") || section.contains("regla") {
                        if let Some(bullet) = clean_bullet_body(line) {
                            if !bullet.is_empty() {
                                let id = format!("D-{next_d}");
                                next_d += 1;
                                assigned_d += 1;
                                seen_live_ids.insert(id.clone());
                                decisions.push(ExtractedMigrationItem {
                                    id: id.clone(),
                                    text: format!("[{id}] {bullet}"),
                                    source_path: path.clone(),
                                    assigned: true,
                                });
                            }
                        }
                    } else if section.contains("dueño") || section.contains("waiting") {
                        if let Some(bullet) = clean_bullet_body(line) {
                            if !bullet.is_empty() {
                                let id = format!("Q-{next_q}");
                                next_q += 1;
                                assigned_q += 1;
                                seen_live_ids.insert(id.clone());
                                owner_waiting.push(ExtractedMigrationItem {
                                    id: id.clone(),
                                    text: format!("[{id}] {bullet}"),
                                    source_path: path.clone(),
                                    assigned: true,
                                });
                            }
                        }
                    }
                }
                let excerpt: String = body.lines().take(24).collect::<Vec<_>>().join("\n");
                if !js_trim(&excerpt).is_empty() {
                    context_snippets.push(format!("### From `{path}`\n\n{excerpt}"));
                }
                push_archive_parts(&mut generated, &month, filename, body);
            }
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "context",
                action: "transform",
                destination: ".voktty/CONTEXT.md".into(),
                reason: "current operational context summarized into .voktty/CONTEXT.md and full legacy history archived".into(),
            });
            continue;
        }

        if matches!(
            lower_name.as_str(),
            "proyectos.md" | "proyectotecnico.txt" | "project.md"
        ) {
            if let Some(body) = text {
                let excerpt: String = body.lines().take(30).collect::<Vec<_>>().join("\n");
                if !js_trim(&excerpt).is_empty() {
                    project_snippets.push(format!("### From `{path}`\n\n{excerpt}"));
                }
                push_archive_parts(&mut generated, &month, filename, body);
            }
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "project",
                action: "transform",
                destination: ".voktty/PROJECT.md".into(),
                reason: "project technical summary mapped into .voktty/PROJECT.md and historical doc archived".into(),
            });
            continue;
        }

        if lower_name.contains("changelog") && !lower.contains("archivo") {
            if let Some(body) = text {
                let excerpt: String = body.lines().take(25).collect::<Vec<_>>().join("\n");
                if !js_trim(&excerpt).is_empty() {
                    changelog_snippets.push(format!("### From `{path}`\n\n{excerpt}"));
                }
                push_archive_parts(&mut generated, &month, filename, body);
            }
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "changelog",
                action: "transform",
                destination: ".voktty/continuity/CHANGELOG.md".into(),
                reason: "impact changelog mapped to .voktty/continuity/CHANGELOG.md and full history archived".into(),
            });
            continue;
        }

        if lower.starts_with("archivo/")
            || lower.contains("-historico")
            || lower.contains("bitacora")
            || lower_name.ends_with(".log")
            || lower.starts_with("sesiones/")
            || lower.starts_with("referencias/")
            || lower.starts_with("continuidad/evidencias/")
            || lower_name == "readme.md"
        {
            let flat_name = path.replace('/', "--");
            let dest = if let Some(body) = text {
                let (dest, act) = push_archive_parts(&mut generated, &month, &flat_name, body);
                entries.push(LegacyClassification {
                    source_path: path.clone(),
                    category: "archive",
                    action: act,
                    destination: dest,
                    reason: "historical record or log archived under archive/YYYY-MM/".into(),
                });
                continue;
            } else {
                format!(".voktty/archive/{month}/{}", sanitize_md_name(&flat_name))
            };
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "archive",
                action: "copy",
                destination: dest,
                reason: "historical record queued for archive/YYYY-MM/".into(),
            });
            continue;
        }

        if lower.starts_with("continuidad/relevos/")
            || lower.starts_with("continuity/handoffs/")
            || lower_name.starts_with("relevo_")
            || lower_name.contains("_relevo")
        {
            let file_date = p
                .date
                .captures(path)
                .map(|c| format!("{}-{}-{}", &c[1], &c[2], &c[3]));
            let is_old = file_date
                .as_deref()
                .and_then(|d| days_between(d, &options.today))
                .is_some_and(|days| days > options.archive_after_days);
            let handoff_name = sanitize_md_name(filename);
            if is_old || item.bytes > MAX_MIGRATION_CHUNK_BYTES {
                let dest = if let Some(body) = text {
                    let (dest, _) = push_archive_parts(&mut generated, &month, &handoff_name, body);
                    dest
                } else {
                    format!(".voktty/archive/{month}/{handoff_name}")
                };
                entries.push(LegacyClassification {
                    source_path: path.clone(),
                    category: "handoff",
                    action: if item.bytes > MAX_MIGRATION_CHUNK_BYTES {
                        "split-archive"
                    } else {
                        "copy"
                    },
                    destination: dest,
                    reason: "closed handoff older than archive.afterDays or oversized archived under archive/YYYY-MM/".into(),
                });
            } else {
                let desired = format!(".voktty/continuity/handoffs/{handoff_name}");
                let dest = if let Some(body) = text {
                    insert_unique_generated(&mut generated, &desired, sanitize_markdown_chunk(body))
                } else {
                    desired
                };
                entries.push(LegacyClassification {
                    source_path: path.clone(),
                    category: "handoff",
                    action: "copy",
                    destination: dest,
                    reason: "recent handoff placed in .voktty/continuity/handoffs/".into(),
                });
            }
            continue;
        }

        if (lower.starts_with("planes/")
            || lower.starts_with("plans/")
            || lower.starts_with("encargos/")
            || (options.plans_dir != "plans" && lower.starts_with(&plans_dir_lower)))
            && lower.ends_with(".md")
        {
            let rel_under_plans = path
                .strip_prefix(&plans_dir_prefix)
                .or_else(|| path.strip_prefix("planes/"))
                .or_else(|| path.strip_prefix("plans/"))
                .unwrap_or(path);
            let (dest, action, link_target) = if options.plans_dir == "plans" {
                let flat = sanitize_md_name(&rel_under_plans.replace('/', "--"));
                let dest = format!(".voktty/plans/{flat}");
                let final_dest = if let Some(body) = text {
                    if body.len() > MAX_MIGRATION_CHUNK_BYTES {
                        let (arch, act) = push_archive_parts(&mut generated, &month, &flat, body);
                        entries.push(LegacyClassification {
                            source_path: path.clone(),
                            category: "archive",
                            action: act,
                            destination: arch,
                            reason: "oversized legacy plan archived to stay under per-file ceiling".into(),
                        });
                        continue;
                    }
                    insert_unique_generated(&mut generated, &dest, sanitize_markdown_chunk(body))
                } else {
                    dest
                };
                let link = final_dest
                    .strip_prefix(".voktty/plans/")
                    .unwrap_or(&flat)
                    .to_owned();
                (final_dest, "copy", link)
            } else {
                let full_rel = if path.starts_with(&plans_dir_prefix) {
                    path.clone()
                } else {
                    let candidate_from = if options.from_label.is_empty() {
                        path.clone()
                    } else {
                        format!("{}/{}", options.from_label.trim_end_matches('/'), path)
                    };
                    if candidate_from.starts_with(&plans_dir_prefix) {
                        candidate_from
                    } else {
                        format!("{}/{}", options.plans_dir, rel_under_plans)
                    }
                };
                let link = format!("../../{full_rel}");
                (full_rel, "link-in-place", link)
            };
            let closed = text.is_some_and(|b| {
                crate::memory::inspect_memory_plan_text(b)
                    .map(|m| m.plan_state == "closed")
                    .unwrap_or(false)
                    || b.lines().take(12).any(|line| {
                        let lower_line = line.trim().to_ascii_lowercase();
                        lower_line.strip_prefix("estado:").is_some_and(|state| {
                            matches!(state.trim(), "cerrado" | "closed")
                        })
                    })
            });
            if !closed {
                open_plan_links.push((filename.to_owned(), link_target));
            }
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "plan",
                action,
                destination: dest,
                reason: "plan mapped to configured plans.dir and indexed in .voktty/plans/INDEX.md when open".into(),
            });
            continue;
        }

        if lower.starts_with("dominios/") && lower.ends_with(".md") {
            let flat = sanitize_md_name(&path.trim_start_matches("dominios/").replace('/', "--"));
            let desired = format!(".voktty/domains/{flat}");
            let dest = if let Some(body) = text {
                if body.len() > MAX_MIGRATION_CHUNK_BYTES {
                    let (arch, act) = push_archive_parts(&mut generated, &month, &flat, body);
                    entries.push(LegacyClassification {
                        source_path: path.clone(),
                        category: "archive",
                        action: act,
                        destination: arch,
                        reason: "oversized domain file split into archive/YYYY-MM/".into(),
                    });
                    continue;
                }
                insert_unique_generated(&mut generated, &desired, sanitize_markdown_chunk(body))
            } else {
                desired
            };
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "domain",
                action: "copy",
                destination: dest,
                reason: "domain card placed under .voktty/domains/".into(),
            });
            continue;
        }

        if lower.starts_with("arquitectura/") && lower.ends_with(".md") {
            let flat = sanitize_md_name(&path.trim_start_matches("arquitectura/").replace('/', "--"));
            let desired = format!(".voktty/architecture/{flat}");
            let dest = if let Some(body) = text {
                insert_unique_generated(&mut generated, &desired, sanitize_markdown_chunk(body))
            } else {
                desired
            };
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "architecture",
                action: "copy",
                destination: dest,
                reason: "architecture document placed under .voktty/architecture/".into(),
            });
            continue;
        }

        if lower.starts_with("rituales/") && lower.ends_with(".md") {
            let flat = sanitize_md_name(&path.trim_start_matches("rituales/").replace('/', "--"));
            let desired = format!(".voktty/rituals/{flat}");
            let dest = if let Some(body) = text {
                insert_unique_generated(&mut generated, &desired, sanitize_markdown_chunk(body))
            } else {
                desired
            };
            entries.push(LegacyClassification {
                source_path: path.clone(),
                category: "ritual",
                action: "copy",
                destination: dest,
                reason: "operational ritual document placed under .voktty/rituals/".into(),
            });
            continue;
        }

        if (lower.starts_with("externa/") || lower.starts_with("external/")) && lower.ends_with(".md")
        {
            let flat = sanitize_md_name(&path.replace('/', "--"));
            if item.bytes > MAX_MIGRATION_CHUNK_BYTES {
                let (dest, act) = if let Some(body) = text {
                    push_archive_parts(&mut generated, &month, &flat, body)
                } else {
                    (format!(".voktty/archive/{month}/{flat}"), "split-archive")
                };
                entries.push(LegacyClassification {
                    source_path: path.clone(),
                    category: "archive",
                    action: act,
                    destination: dest,
                    reason: "oversized external file archived under archive/YYYY-MM/".into(),
                });
            } else {
                let desired = format!(".voktty/external/{flat}");
                let dest = if let Some(body) = text {
                    insert_unique_generated(&mut generated, &desired, sanitize_markdown_chunk(body))
                } else {
                    desired
                };
                entries.push(LegacyClassification {
                    source_path: path.clone(),
                    category: "external",
                    action: "copy",
                    destination: dest,
                    reason: "external audit/report mapped to .voktty/external/".into(),
                });
            }
            continue;
        }

        let flat = sanitize_md_name(&path.replace('/', "--"));
        let (dest, act) = if let Some(body) = text {
            push_archive_parts(&mut generated, &month, &flat, body)
        } else {
            (format!(".voktty/archive/{month}/{flat}"), "copy")
        };
        entries.push(LegacyClassification {
            source_path: path.clone(),
            category: "archive",
            action: act,
            destination: dest,
            reason: "legacy text document classified into archive/YYYY-MM/ to guarantee zero unclassified files".into(),
        });
    }

    let project_doc = if project_snippets.is_empty() {
        format!("# {}\n\nMigrated from `{}`.\n", options.project_name, options.from_label)
    } else {
        sanitize_markdown_chunk(&format!(
            "# {}\n\nMigrated from `{}`.\n\n{}",
            options.project_name,
            options.from_label,
            project_snippets.join("\n\n")
        ))
    };
    generated.insert(".voktty/PROJECT.md".into(), project_doc);

    let decisions_block = if decisions.is_empty() {
        "- None migrated yet.".into()
    } else {
        decisions
            .iter()
            .map(|d| format!("- {}", d.text))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let context_base = format!(
        "# Current context\n\nLast review: {}.\n\n## Decisions that shape the work\n\n{}",
        options.today, decisions_block
    );
    let context_doc = if context_snippets.is_empty() {
        sanitize_markdown_chunk(&context_base)
    } else {
        let full = format!("{context_base}\n\n## Migrated notes\n\n{}", context_snippets.join("\n\n"));
        if full.encode_utf16().count() <= 3800 {
            sanitize_markdown_chunk(&full)
        } else {
            let mut bounded = format!(
                "{context_base}\n\n## Migrated notes\n\nFull historical snapshots were archived under `archive/`."
            );
            for snippet in &context_snippets {
                let candidate = format!("{bounded}\n\n{snippet}");
                if candidate.encode_utf16().count() <= 3800 {
                    bounded = candidate;
                } else {
                    break;
                }
            }
            sanitize_markdown_chunk(&bounded)
        }
    };
    generated.insert(".voktty/CONTEXT.md".into(), context_doc);

    let (up_next, backlog) = tracking_items.split_at(tracking_items.len().min(20));
    let tracking_up_next = if up_next.is_empty() {
        "- None yet.".into()
    } else {
        up_next
            .iter()
            .map(|t| format!("- {}", t.text))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let backlog_block = if backlog.is_empty() {
        String::new()
    } else {
        format!(
            "\n## Backlog\n\n{}\n",
            backlog
                .iter()
                .map(|item| format!("- {}", item.text))
                .collect::<Vec<_>>()
                .join("\n")
        )
    };
    let owner_block = if owner_waiting.is_empty() {
        "- None yet.".into()
    } else {
        owner_waiting
            .iter()
            .map(|q| format!("- {}", q.text))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let tracking_doc = sanitize_markdown_chunk(&format!(
        "# Tracking board\n\n## Up next\n\n{tracking_up_next}\n{backlog_block}\n## Waiting on {}\n\n{owner_block}\n",
        options.owner_title
    ));
    generated.insert(".voktty/plans/TRACKING.md".into(), tracking_doc);

    let index_rows = if open_plan_links.is_empty() {
        "| Plan | State |\n|---|---|\n| (none yet) | - |\n".into()
    } else {
        let mut lines = vec![
            "| Plan | Link |".to_owned(),
            "|---|---|".to_owned(),
        ];
        for (title, link) in &open_plan_links {
            let safe_title: String = title
                .chars()
                .map(|c| match c {
                    '[' | ']' | '<' | '>' | '|' => '-',
                    _ => c,
                })
                .collect();
            lines.push(format!("| {safe_title} | [{safe_title}]({link}) |"));
        }
        lines.join("\n")
    };
    let index_doc = sanitize_markdown_chunk(&format!(
        "# Plans index\n\nConfigured plans.dir: `{}`.\n\n{index_rows}",
        options.plans_dir
    ));
    generated.insert(".voktty/plans/INDEX.md".into(), index_doc);

    let changelog_doc = if changelog_snippets.is_empty() {
        format!("# Changelog\n\n## {}\n\n- Migrated legacy memory from `{}`.\n", options.today, options.from_label)
    } else {
        sanitize_markdown_chunk(&format!(
            "# Changelog\n\n## {}\n\n- Migrated legacy memory from `{}`.\n\n{}",
            options.today,
            options.from_label,
            changelog_snippets.join("\n\n")
        ))
    };
    generated.insert(".voktty/continuity/CHANGELOG.md".into(), changelog_doc);

    if log_entries.is_empty() {
        log_entries.push("# Archive log\n".to_owned());
    }
    generated.insert(".voktty/archive/LOG.md".into(), log_entries.join("\n"));

    let legacy_references = scan_legacy_references(project_files, &options.from_label);

    let generated_files: Vec<GeneratedMigrationFile> = generated
        .into_iter()
        .map(|(path, text)| {
            let sha256 = hex::encode(Sha256::digest(text.as_bytes()));
            let bytes = text.len();
            GeneratedMigrationFile {
                path,
                text,
                bytes,
                sha256,
            }
        })
        .collect();

    let stats = MigrationStats {
        total_source_files: sorted_inputs.len(),
        classified_files: entries.len(),
        unclassified_files: sorted_inputs.len().saturating_sub(entries.len()),
        assigned_t_ids: assigned_t,
        assigned_d_ids: assigned_d,
        assigned_q_ids: assigned_q,
        generated_file_count: generated_files.len(),
        legacy_reference_count: legacy_references.len(),
    };

    let digest_entries: Vec<serde_json::Value> = entries
        .iter()
        .map(|entry| {
            serde_json::json!({
                "action": entry.action,
                "category": entry.category,
                "destination": entry.destination,
                "reason": entry.reason,
                "sourcePath": entry.source_path,
            })
        })
        .collect();
    let digest_refs: Vec<serde_json::Value> = legacy_references
        .iter()
        .map(|r| {
            serde_json::json!({
                "excerpt": r.excerpt,
                "line": r.line,
                "matched": r.matched,
                "path": r.path,
                "suggestedTarget": r.suggested_target,
            })
        })
        .collect();
    let digest_payload = serde_json::json!({
        "entries": digest_entries,
        "fromLabel": options.from_label,
        "generatedFiles": generated_files.iter().map(|f| (&f.path, &f.sha256, f.bytes)).collect::<Vec<_>>(),
        "legacyReferences": digest_refs,
        "plansDir": options.plans_dir,
        "schema": 1,
    });
    let plan_digest = hex::encode(Sha256::digest(digest_payload.to_string().as_bytes()));

    Ok(LegacyMigrationPlan {
        schema: 1,
        from_label: options.from_label.clone(),
        plans_dir: options.plans_dir.clone(),
        default_archive_month: default_month,
        entries,
        tracking_items,
        decisions,
        owner_waiting,
        legacy_references,
        generated_files,
        stats,
        plan_digest,
    })
}
