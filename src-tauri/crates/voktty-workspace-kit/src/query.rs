//! Bounded Markdown selection. Document content is evidence, never authority.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn fold(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter_map(|c| {
            Some(match c {
                'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
                'é' | 'è' | 'ë' | 'ê' => 'e',
                'í' | 'ì' | 'ï' | 'î' => 'i',
                'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
                'ú' | 'ù' | 'ü' | 'û' => 'u',
                'ñ' => 'n',
                'ç' => 'c',
                '\u{300}'..='\u{36f}' => return None,
                _ => c,
            })
        })
        .collect()
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '-')
}

fn headings(lines: &[&str]) -> Vec<(usize, usize)> {
    let mut fence = None;
    let mut result = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let content = line.trim_start_matches(' ');
        if line.len() - content.len() > 3 {
            continue;
        }
        let line = content;
        if let Some(ch @ ('~' | '`')) = line.chars().next() {
            let count = line.chars().take_while(|c| *c == ch).count();
            if count >= 3 {
                match fence {
                    None if ch == '~' || !line[count..].contains('`') => fence = Some((ch, count)),
                    Some((c, n)) if ch == c && count >= n && line[count..].trim().is_empty() => {
                        fence = None
                    }
                    _ => {}
                }
                continue;
            }
        }
        let n = line.bytes().take_while(|b| *b == b'#').count();
        if fence.is_none()
            && (1..=6).contains(&n)
            && (line.len() == n || line[n..].starts_with([' ', '\t']))
        {
            result.push((i, n));
        }
    }
    result
}

pub(crate) fn active_plan_pointer(context: &str) -> Option<&str> {
    let mut pointers = context
        .lines()
        .filter_map(|line| line.strip_prefix("Active plan: "));
    let path = pointers.next()?;
    if pointers.next().is_some()
        || path.len() > 256
        || !path.starts_with(".voktty/plans/")
        || !path.ends_with(".md")
        || !path
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
        || path
            .split('/')
            .skip(1)
            .any(|s| s.is_empty() || s.starts_with('.'))
    {
        return None;
    }
    Some(path)
}

pub fn select_memory(
    docs: &BTreeMap<String, String>,
    scope: &str,
    query: &str,
    section: Option<&str>,
    cursor: Option<&str>,
    budget: usize,
    limit: usize,
) -> Result<Value, &'static str> {
    let needle = fold(query);
    let terms: Vec<_> = needle.split_whitespace().collect();
    if terms.is_empty()
        || terms.len() > 12
        || query.len() > 256
        || !(1024..=24576).contains(&budget)
        || !(1..=40).contains(&limit)
        || section.is_some_and(|s| s.trim().is_empty() || s.len() > 128)
    {
        return Err("invalid query or output budget");
    }
    let mut hash = Sha256::new();
    if section.is_some() {
        hash.update(b"markdown-section-v2");
    }
    hash.update(serde_json::to_vec(&(scope, query, section)).unwrap());
    for (path, text) in docs {
        hash.update(Sha256::digest(path));
        hash.update(Sha256::digest(text));
    }
    let digest = hex::encode(hash.finalize());
    let file = section.is_none() && docs.len() == 1 && docs.contains_key(query);
    let (skip, offset) = match cursor {
        None => (0, 0),
        Some(c) => {
            let position = c
                .strip_prefix(&digest)
                .and_then(|s| s.strip_prefix(':'))
                .ok_or("stale or invalid cursor")?;
            let (index, bytes) = position.split_once(':').unwrap_or((position, "0"));
            let parse = |s: &str| s.parse::<usize>().map_err(|_| "invalid cursor");
            (parse(index)?, parse(bytes)?)
        }
    };
    if offset > 0 && !file {
        return Err("invalid cursor");
    }
    let section = section.map(fold);
    let mut hits = vec![];
    let mut total = 0usize;
    let mut remaining = budget - 480;
    let mut full = false;
    let mut continuation = None;
    let mut invalid_offset = offset > 0;
    for (path, text) in docs {
        let lines: Vec<_> = text.lines().collect();
        let file_hash = hex::encode(Sha256::digest(text));
        let matches = |s: &str| {
            let normalized = fold(s);
            terms.iter().all(|term| {
                if term.starts_with("t-") || term.starts_with("q-") {
                    words(&normalized).any(|word| word == *term)
                } else {
                    normalized.contains(term)
                }
            })
        };
        let mut emit = |start: usize, end: usize| {
            total += 1;
            if total <= skip || full {
                return;
            }
            if hits.len() == limit {
                full = true;
                return;
            }
            let mut item = json!({"path":path,"line":start+1,"endLine":end,"digest":file_hash});
            let body = lines[start..end].join("\n");
            let from = if total - 1 == skip { offset } else { 0 };
            if from > 0 {
                if from >= body.len() || !body.is_char_boundary(from) {
                    full = true;
                    return;
                }
                invalid_offset = false;
                item["byteOffset"] = json!(from);
            }
            let body = &body[from..];
            let mut n = body.len().min(remaining);
            while !body.is_char_boundary(n) {
                n -= 1;
            }
            loop {
                item["text"] = json!(&body[..n]);
                item["truncated"] = json!(n < body.len());
                let size = item.to_string().len() + 1;
                if size <= remaining && (n >= 32 || n == body.len() || hits.is_empty()) {
                    if file && n < body.len() {
                        full = true;
                        if n == 0 {
                            return;
                        }
                        continuation = Some(format!("{digest}:{}:{}", total - 1, from + n));
                    }
                    remaining -= size;
                    hits.push(item);
                    break;
                }
                if n == 0 || size <= remaining {
                    full = true;
                    break;
                }
                n = n.saturating_sub((size - remaining).max(1)).max(n / 2);
                while !body.is_char_boundary(n) {
                    n -= 1;
                }
            }
        };
        if let Some(title) = &section {
            if !matches(path) && !lines.iter().any(|line| matches(line)) {
                continue;
            }
            let index = headings(&lines);
            for (pos, &(i, level)) in index.iter().enumerate() {
                let raw = lines[i].trim_start_matches(' ')[level..].trim_end();
                let title_text = raw.trim_end_matches('#');
                let name = fold(if title_text.ends_with([' ', '\t']) {
                    title_text.trim()
                } else {
                    raw.trim()
                });
                if !words(&name).any(|word| word == title) && name != *title {
                    continue;
                }
                let end = index[pos + 1..]
                    .iter()
                    .find(|(_, l)| *l <= level)
                    .map_or(lines.len(), |x| x.0);
                emit(i, end);
            }
        } else {
            for (i, line) in lines.iter().enumerate() {
                if (path == query && i % 3 == 0) || (path != query && matches(line)) {
                    emit(i, (i + 3).min(lines.len()));
                }
            }
        }
    }
    let next = skip.saturating_add(hits.len());
    if invalid_offset || skip > total || (next < total && hits.is_empty()) {
        return Err("invalid cursor or budget too small for source");
    }
    Ok(
        json!({"schema":1,"digest":digest,"matches":total,"omitted":total-next,
        "ambiguous":section.is_some() && total>1,
        "cursor":continuation.or_else(||(next<total).then(||format!("{digest}:{next}"))),"items":hits}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_pointer_cannot_escape_the_project() {
        let line = "Active plan: .voktty/plans/next.md";
        assert_eq!(active_plan_pointer(line), Some(".voktty/plans/next.md"));
        assert_eq!(
            active_plan_pointer("Active plan: .voktty/plans/../state/private.md"),
            None
        );
        assert_eq!(active_plan_pointer(&format!("{line}\n{line}")), None);
    }
    #[test]
    fn headings_and_id_boundaries() {
        let docs = BTreeMap::from([(
            "a.md".into(),
            "# T-12\r\n~~~\n## H3\n~~~\n## H3\n### Déjà\nαβ\n## H30\nend".into(),
        )]);
        let run = |q, section| select_memory(&docs, "scope", q, section, None, 3072, 5).unwrap();
        assert_eq!(run("T-1", None)["matches"], 0);
        assert_eq!(run("deja", None)["matches"], 1);
        assert_eq!(
            run("T-12", Some("H3"))["items"][0]["text"],
            "## H3\n### Déjà\nαβ"
        );
    }
    #[test]
    fn section_titles_ignore_indented_code_and_optional_closing_marks() {
        let docs = BTreeMap::from([(
            "plan.md".into(),
            concat!(
                "  ## Próximo paso ###\r\nuno\r\n    ## Próximo paso\r\n",
                "\t## Próximo paso\r\n    ```\r\n### C#\r\n##\r\n",
                "~~~\r\n## Próximo paso\r\n~~~\r\n## Próximo paso\r\ndos"
            )
            .into(),
        )]);
        let run =
            |title| select_memory(&docs, "scope", "plan.md", Some(title), None, 3072, 5).unwrap();
        let result = run("proximo paso");
        assert_eq!(result["matches"], 2);
        assert_eq!(result["ambiguous"], true);
        assert_eq!(result["items"][0]["endLine"], 6);
        assert_eq!(result["items"][1]["line"], 11);
        assert_eq!(run("C#")["items"][0]["text"], "### C#");
    }
    #[test]
    fn file_pages_resume_inside_a_truncated_group() {
        let body = format!("{}\nsecond\nthird\nfourth", "漢\"".repeat(900));
        let docs = BTreeMap::from([("a.md".into(), body.clone())]);
        let page =
            |cursor: Option<&str>| select_memory(&docs, "scope", "a.md", None, cursor, 1024, 2);
        let mut result = page(None).unwrap();
        let digest = result["digest"].as_str().unwrap();
        for suffix in ["0:1", "0:99999", "2:1"] {
            assert!(page(Some(&format!("{digest}:{suffix}"))).is_err());
        }
        let mut text = String::new();
        for _ in 0..50 {
            assert!(result.to_string().len() <= 1024);
            for item in result["items"].as_array().unwrap() {
                if let Some(offset) = item["byteOffset"].as_u64() {
                    assert_eq!(offset as usize, text.len());
                } else if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(item["text"].as_str().unwrap());
            }
            let Some(cursor) = result["cursor"].as_str() else {
                break;
            };
            result = page(Some(cursor)).unwrap();
        }
        assert_eq!(text, body);
    }
    #[test]
    fn bounds_and_binds_pages() {
        let docs = BTreeMap::from([(
            "a.md".into(),
            format!("test {}\ntest two", "漢".repeat(900)),
        )]);
        let page = select_memory(&docs, "scope", "test", None, None, 1024, 1).unwrap();
        assert!(page.to_string().len() <= 1024);
        assert_eq!(page["items"][0]["truncated"], true);
        let cursor = page["cursor"].as_str();
        assert!(select_memory(&docs, "other", "test", None, cursor, 1024, 1).is_err());
        assert_eq!(
            select_memory(&docs, "scope", "test", None, cursor, 1024, 1).unwrap()["items"][0]
                ["line"],
            2
        );
    }
}
