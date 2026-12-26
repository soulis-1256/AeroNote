use aeronote_domain::{
    DomainError, DomainResult, Frontmatter, MetadataValue, NoteId, normalize_tags,
};
use chrono::{DateTime, Utc};
use serde_yaml_ng::{Mapping, Number, Value};

const KNOWN_KEYS: &[&str] = &[
    "id",
    "title",
    "done",
    "pinned",
    "tags",
    "created_at",
    "updated_at",
    "conflict_of",
];

/// Parsed result of a raw `.md` document.
#[derive(Debug, Clone)]
pub struct ParsedMarkdown {
    /// Parsed or synthesized canonical frontmatter.
    pub frontmatter: Frontmatter,
    /// Markdown body text after frontmatter.
    pub body: String,
    /// `true` if the source lacked valid frontmatter or a valid `id` field.
    pub needs_id_writeback: bool,
}

/// Parses a UTF-8 `.md` file with optional Obsidian-compatible YAML frontmatter.
///
/// Unknown YAML keys are preserved verbatim in [`Frontmatter::extra`].
/// If the file has no frontmatter (e.g. dropped externally), a `UUIDv7` `id` is
/// assigned and `title` is derived from the first `# H1` heading or filename stem.
pub fn parse_markdown(
    raw: &str,
    fallback_filename: &str,
    fallback_time: DateTime<Utc>,
) -> DomainResult<ParsedMarkdown> {
    let normalized = raw.strip_prefix('\u{feff}').unwrap_or(raw);

    if let Some((yaml_block, body)) = split_frontmatter(normalized) {
        let parsed: Value = serde_yaml_ng::from_str(yaml_block).map_err(|e| {
            DomainError::StorageFailure(format!(
                "invalid YAML frontmatter in {fallback_filename}: {e}"
            ))
        })?;
        let Value::Mapping(map) = parsed else {
            // Frontmatter wasn't a mapping; treat whole file as bare Markdown.
            return Ok(synthesize_bare_markdown(
                normalized,
                fallback_filename,
                fallback_time,
            ));
        };

        let mut needs_id_writeback = false;
        let id = if let Some(id) = get_str(&map, "id").and_then(|s| s.parse::<NoteId>().ok()) {
            id
        } else {
            needs_id_writeback = true;
            NoteId::new_v7()
        };

        let title = get_str(&map, "title")
            .map_or_else(|| derive_title(body, fallback_filename), ToOwned::to_owned);
        let done = get_bool(&map, "done").unwrap_or(false);
        let pinned = get_bool(&map, "pinned").unwrap_or(false);
        let tags = extract_tags(&map);
        let created_at = get_datetime(&map, "created_at").unwrap_or(fallback_time);
        let updated_at = get_datetime(&map, "updated_at").unwrap_or(created_at);
        let conflict_of = get_str(&map, "conflict_of").and_then(|s| s.parse::<NoteId>().ok());

        let mut extra = Vec::new();
        for (k, v) in &map {
            if let Some(key_str) = k.as_str()
                && !KNOWN_KEYS.contains(&key_str)
            {
                extra.push((key_str.to_owned(), yaml_to_meta(v)));
            }
        }

        return Ok(ParsedMarkdown {
            frontmatter: Frontmatter {
                id,
                title,
                done,
                pinned,
                tags,
                created_at,
                updated_at,
                conflict_of,
                extra,
            },
            body: body.to_owned(),
            needs_id_writeback,
        });
    }

    Ok(synthesize_bare_markdown(
        normalized,
        fallback_filename,
        fallback_time,
    ))
}

/// Serializes canonical YAML frontmatter (including preserved unknown keys) + body
/// back to a UTF-8 `.md` document.
pub fn serialize_markdown(frontmatter: &Frontmatter, body: &str) -> DomainResult<String> {
    let mut map = Mapping::new();
    map.insert(
        Value::String("id".to_owned()),
        Value::String(frontmatter.id.to_string()),
    );
    map.insert(
        Value::String("title".to_owned()),
        Value::String(frontmatter.title.clone()),
    );
    map.insert(
        Value::String("done".to_owned()),
        Value::Bool(frontmatter.done),
    );
    map.insert(
        Value::String("pinned".to_owned()),
        Value::Bool(frontmatter.pinned),
    );
    let tags_seq: Vec<Value> = normalize_tags(&frontmatter.tags)
        .into_iter()
        .map(Value::String)
        .collect();
    map.insert(Value::String("tags".to_owned()), Value::Sequence(tags_seq));
    map.insert(
        Value::String("created_at".to_owned()),
        Value::String(
            frontmatter
                .created_at
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        ),
    );
    map.insert(
        Value::String("updated_at".to_owned()),
        Value::String(
            frontmatter
                .updated_at
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        ),
    );
    if let Some(conflict_id) = frontmatter.conflict_of {
        map.insert(
            Value::String("conflict_of".to_owned()),
            Value::String(conflict_id.to_string()),
        );
    }
    for (k, v) in &frontmatter.extra {
        if !KNOWN_KEYS.contains(&k.as_str()) {
            map.insert(Value::String(k.clone()), meta_to_yaml(v));
        }
    }

    let yaml = serde_yaml_ng::to_string(&Value::Mapping(map)).map_err(|e| {
        DomainError::StorageFailure(format!("failed to serialize frontmatter: {e}"))
    })?;
    let yaml_trimmed = yaml.trim_start_matches("---\n").trim_end_matches('\n');

    let mut out = String::with_capacity(yaml_trimmed.len() + body.len() + 16);
    out.push_str("---\n");
    out.push_str(yaml_trimmed);
    out.push_str("\n---\n");
    if !body.is_empty() {
        out.push('\n');
        out.push_str(body);
        if !body.ends_with('\n') {
            out.push('\n');
        }
    }
    Ok(out)
}

fn synthesize_bare_markdown(
    body: &str,
    fallback_filename: &str,
    fallback_time: DateTime<Utc>,
) -> ParsedMarkdown {
    let title = derive_title(body, fallback_filename);
    ParsedMarkdown {
        frontmatter: Frontmatter {
            id: NoteId::new_v7(),
            title,
            done: false,
            pinned: false,
            tags: Vec::new(),
            created_at: fallback_time,
            updated_at: fallback_time,
            conflict_of: None,
            extra: Vec::new(),
        },
        body: body.to_owned(),
        needs_id_writeback: true,
    }
}

/// Splits a YAML frontmatter block if the document begins with `---\n` (or `---\r\n`).
fn split_frontmatter(input: &str) -> Option<(&str, &str)> {
    let after_open = input
        .strip_prefix("---\n")
        .or_else(|| input.strip_prefix("---\r\n"))?;

    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let stripped = line.trim_end_matches(['\r', '\n']);
        if stripped == "---" {
            let yaml = &after_open[..offset];
            let mut rest = &after_open[offset + line.len()..];
            // Strip a single canonical blank separator line after `---\n`.
            if let Some(after_blank) = rest
                .strip_prefix('\n')
                .or_else(|| rest.strip_prefix("\r\n"))
            {
                rest = after_blank;
            }
            return Some((yaml, rest));
        }
        offset += line.len();
    }
    None
}

fn derive_title(body: &str, fallback_filename: &str) -> String {
    for line in body.lines() {
        let trimmed = line.trim();
        if let Some(h1) = trimmed.strip_prefix("# ") {
            let title = h1.trim();
            if !title.is_empty() {
                return title.to_owned();
            }
        }
    }
    let stem = fallback_filename
        .rsplit('/')
        .next()
        .unwrap_or(fallback_filename);
    let stem = stem
        .strip_suffix(".md.enc")
        .or_else(|| stem.strip_suffix(".md"))
        .unwrap_or(stem);
    if stem.is_empty() {
        "Untitled".to_owned()
    } else {
        stem.replace('-', " ")
    }
}

fn get_str<'a>(map: &'a Mapping, key: &str) -> Option<&'a str> {
    map.get(Value::String(key.to_owned()))
        .and_then(Value::as_str)
}

fn get_bool(map: &Mapping, key: &str) -> Option<bool> {
    map.get(Value::String(key.to_owned()))
        .and_then(Value::as_bool)
}

fn get_datetime(map: &Mapping, key: &str) -> Option<DateTime<Utc>> {
    let raw = get_str(map, key)?;
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

fn extract_tags(map: &Mapping) -> Vec<String> {
    match map.get(Value::String("tags".to_owned())) {
        Some(Value::Sequence(seq)) => {
            let raw: Vec<&str> = seq.iter().filter_map(Value::as_str).collect();
            normalize_tags(raw)
        }
        Some(Value::String(s)) => {
            let parts: Vec<&str> = s.split([',', ' ']).collect();
            normalize_tags(parts)
        }
        _ => Vec::new(),
    }
}

fn yaml_to_meta(val: &Value) -> MetadataValue {
    match val {
        Value::Null => MetadataValue::Null,
        Value::Bool(b) => MetadataValue::Bool(*b),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                MetadataValue::Int(i)
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u)
                    .map_or_else(|_| MetadataValue::String(u.to_string()), MetadataValue::Int)
            } else if let Some(f) = n.as_f64() {
                MetadataValue::Float(f)
            } else {
                MetadataValue::Null
            }
        }
        Value::String(s) => MetadataValue::String(s.clone()),
        Value::Sequence(seq) => MetadataValue::Sequence(seq.iter().map(yaml_to_meta).collect()),
        Value::Mapping(m) => MetadataValue::Mapping(
            m.iter()
                .filter_map(|(k, v)| Some((k.as_str()?.to_owned(), yaml_to_meta(v))))
                .collect(),
        ),
        Value::Tagged(tagged) => yaml_to_meta(&tagged.value),
    }
}

fn meta_to_yaml(val: &MetadataValue) -> Value {
    match val {
        MetadataValue::Null => Value::Null,
        MetadataValue::Bool(b) => Value::Bool(*b),
        MetadataValue::Int(i) => Value::Number(Number::from(*i)),
        MetadataValue::Float(f) => Value::Number(Number::from(*f)),
        MetadataValue::String(s) => Value::String(s.clone()),
        MetadataValue::Sequence(seq) => Value::Sequence(seq.iter().map(meta_to_yaml).collect()),
        MetadataValue::Mapping(entries) => {
            let mut m = Mapping::new();
            for (k, v) in entries {
                m.insert(Value::String(k.clone()), meta_to_yaml(v));
            }
            Value::Mapping(m)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_frontmatter_preserving_unknown_obsidian_keys() {
        let raw = "\
---
id: 019b18a4-7c20-7f00-a312-9f4e2a1b0c3d
title: Hyprland workspace rules
done: false
pinned: true
tags:
  - linux
  - Hyprland
created_at: 2026-12-13T12:00:00Z
updated_at: 2026-12-13T14:22:10Z
aliases:
  - wm-rules
  - wayland
cssclasses: wide-page
custom_meta:
  priority: 1
  draft: true
---

Bind `aeronote toggle` to `Super + N`.

- [x] Verify layer-shell overlay rules
- [ ] Add centered expanded shortcut
";
        let parsed = parse_markdown(raw, "hyprland.md", Utc::now()).expect("parse");
        assert!(!parsed.needs_id_writeback);
        assert_eq!(parsed.frontmatter.title, "Hyprland workspace rules");
        assert!(parsed.frontmatter.pinned);
        assert!(!parsed.frontmatter.done);
        assert_eq!(parsed.frontmatter.tags, vec!["linux", "hyprland"]);
        assert_eq!(parsed.frontmatter.extra.len(), 3);
        assert_eq!(parsed.frontmatter.extra[0].0, "aliases");
        assert_eq!(parsed.frontmatter.extra[1].0, "cssclasses");
        assert_eq!(parsed.frontmatter.extra[2].0, "custom_meta");

        let serialized = serialize_markdown(&parsed.frontmatter, &parsed.body).expect("serialize");
        let reparsed = parse_markdown(&serialized, "hyprland.md", Utc::now()).expect("reparse");
        assert_eq!(parsed.frontmatter, reparsed.frontmatter);
        assert_eq!(parsed.body, reparsed.body);
    }

    #[test]
    fn bare_markdown_derives_title_from_h1_or_filename() {
        let now = Utc::now();
        let with_h1 = parse_markdown("# Weekend Plans\n\nGo hiking.\n", "notes.md", now)
            .expect("parse bare with h1");
        assert!(with_h1.needs_id_writeback);
        assert_eq!(with_h1.frontmatter.title, "Weekend Plans");
        assert!(with_h1.body.contains("Go hiking."));

        let no_h1 =
            parse_markdown("Just plain text.", "my-quick-note.md", now).expect("parse bare no h1");
        assert!(no_h1.needs_id_writeback);
        assert_eq!(no_h1.frontmatter.title, "my quick note");
    }
}
