//! Local Tang configuration (~/.tang/config.toml).
//!
//! Pure-Rust parser and section-preserving writer for the narrow TOML subset
//! used by Tang 2.1 (`[project_aliases]` and `[wiki]`) so the CLI keeps
//! minimal dependencies and never clobbers user-edited sections.

use crate::error::{Result, TangError};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WikiMode {
    #[default]
    Karpathy,
    Obsidian,
}

impl WikiMode {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "karpathy" => Ok(Self::Karpathy),
            "obsidian" => Ok(Self::Obsidian),
            other => Err(TangError::new(
                "invalid-wiki-mode",
                format!("Unsupported wiki mode '{other}'. Expected 'karpathy' or 'obsidian'."),
            )),
        }
    }

    pub fn parse_opt(raw: Option<&str>) -> Result<Option<Self>> {
        raw.map(Self::parse).transpose()
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Karpathy => "karpathy",
            Self::Obsidian => "obsidian",
        }
    }
}

impl fmt::Display for WikiMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WikiConfig {
    pub dir: Option<PathBuf>,
    pub mode: WikiMode,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TangConfig {
    pub project_aliases: BTreeMap<String, String>,
    pub wiki: WikiConfig,
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn expand_tilde(path: &Path) -> PathBuf {
    expand_tilde_with_home(path, &home_dir())
}

pub fn expand_tilde_with_home(path: &Path, home: &Path) -> PathBuf {
    let Some(raw) = path.to_str() else {
        return path.to_path_buf();
    };
    if raw == "~" {
        return home.to_path_buf();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home.join(rest);
    }
    path.to_path_buf()
}

pub fn config_path() -> PathBuf {
    if let Some(value) = std::env::var_os("TANG_CONFIG") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    home_dir().join(".tang").join("config.toml")
}

pub fn load_config() -> TangConfig {
    load_config_from(&config_path())
}

pub fn load_config_from(path: &Path) -> TangConfig {
    let Ok(contents) = fs::read_to_string(path) else {
        return TangConfig::default();
    };
    parse_config(&contents)
}

pub fn parse_config(input: &str) -> TangConfig {
    let mut config = TangConfig::default();
    let mut section = String::new();
    for raw_line in input.lines() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(header) = parse_section_header(line) {
            section = header;
            continue;
        }
        let Some((key, value)) = parse_key_value(line) else {
            continue;
        };
        match section.as_str() {
            "project_aliases" => {
                if !key.is_empty() && !value.is_empty() {
                    config.project_aliases.insert(key, value);
                }
            }
            "wiki" => match key.to_ascii_lowercase().as_str() {
                "dir" => {
                    let trimmed = value.trim();
                    if !trimmed.is_empty() {
                        config.wiki.dir = Some(PathBuf::from(trimmed));
                    }
                }
                "mode" => {
                    if let Ok(mode) = WikiMode::parse(&value) {
                        config.wiki.mode = mode;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    config
}

/// Update or insert the `[wiki]` section in `path` while preserving all other
/// sections (including `[project_aliases]`), comments, and unrelated keys.
pub fn save_wiki_config(path: &Path, dir: &Path, mode: WikiMode) -> Result<()> {
    let existing = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => {
            return Err(TangError::new(
                "config-io",
                format!("Failed to read config {}: {err}", path.display()),
            ))
        }
    };

    let dir_str = dir.to_str().ok_or_else(|| {
        TangError::new(
            "invalid-argument",
            format!("Wiki directory path is not valid UTF-8: {}", dir.display()),
        )
    })?;
    let updated = upsert_wiki_section(&existing, dir_str, mode);

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                TangError::new(
                    "config-io",
                    format!(
                        "Failed to create config directory {}: {err}",
                        parent.display()
                    ),
                )
            })?;
        }
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_name = format!(
        ".{}.tmp.{}.{nanos}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("config.toml"),
        std::process::id()
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, updated).map_err(|err| {
        TangError::new(
            "config-io",
            format!("Failed to write temp config {}: {err}", tmp_path.display()),
        )
    })?;
    fs::rename(&tmp_path, path).map_err(|err| {
        let _ = fs::remove_file(&tmp_path);
        TangError::new(
            "config-io",
            format!("Failed to update config {}: {err}", path.display()),
        )
    })?;
    Ok(())
}

/// Pure function that updates or appends `[wiki]` (`dir` and `mode`) inside
/// an existing TOML document without clobbering `[project_aliases]` or comments.
pub fn upsert_wiki_section(existing: &str, dir: &str, mode: WikiMode) -> String {
    let dir_line = format!("dir = {}", format_toml_string(dir));
    let mode_line = format!("mode = {}", format_toml_string(mode.as_str()));

    let lines: Vec<&str> = existing.lines().collect();
    let mut wiki_start = None;
    let mut wiki_end = lines.len();

    for (idx, raw) in lines.iter().enumerate() {
        let trimmed = strip_comment(raw).trim();
        if let Some(header) = parse_section_header(trimmed) {
            if wiki_start.is_some() {
                wiki_end = idx;
                break;
            }
            if header == "wiki" {
                wiki_start = Some(idx);
            }
        }
    }

    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 4);
    if let Some(start) = wiki_start {
        for line in &lines[..=start] {
            out.push((*line).to_string());
        }
        let mut wrote_dir = false;
        let mut wrote_mode = false;
        let mut trailing_blanks = 0usize;
        let section_body = &lines[start + 1..wiki_end];
        let mut body_end = section_body.len();
        while body_end > 0 && section_body[body_end - 1].trim().is_empty() {
            body_end -= 1;
            trailing_blanks += 1;
        }
        for raw in &section_body[..body_end] {
            let trimmed = strip_comment(raw).trim();
            if let Some((key, _)) = parse_key_value(trimmed) {
                match key.to_ascii_lowercase().as_str() {
                    "dir" => {
                        if !wrote_dir {
                            out.push(dir_line.clone());
                            wrote_dir = true;
                        }
                        continue;
                    }
                    "mode" => {
                        if !wrote_mode {
                            out.push(mode_line.clone());
                            wrote_mode = true;
                        }
                        continue;
                    }
                    _ => {}
                }
            }
            out.push((*raw).to_string());
        }
        if !wrote_dir {
            out.push(dir_line);
        }
        if !wrote_mode {
            out.push(mode_line);
        }
        for _ in 0..trailing_blanks {
            out.push(String::new());
        }
        for line in &lines[wiki_end..] {
            out.push((*line).to_string());
        }
    } else {
        for line in &lines {
            out.push((*line).to_string());
        }
        if !out.is_empty() && !out.last().is_some_and(|l| l.trim().is_empty()) {
            out.push(String::new());
        }
        out.push("[wiki]".to_string());
        out.push(dir_line);
        out.push(mode_line);
    }

    let mut rendered = out.join("\n");
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    rendered
}

fn format_toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn parse_section_header(line: &str) -> Option<String> {
    if line.starts_with('[') && line.ends_with(']') && !line.starts_with("[[") {
        Some(line[1..line.len() - 1].trim().to_ascii_lowercase())
    } else {
        None
    }
}

fn strip_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            match ch {
                '\\' => escaped = true,
                '"' => in_double = false,
                _ => {}
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return &line[..idx],
                _ => {}
            }
        }
    }
    line
}

fn parse_key_value(line: &str) -> Option<(String, String)> {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut eq_idx = None;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double {
            match ch {
                '\\' => escaped = true,
                '"' => in_double = false,
                _ => {}
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '=' => {
                    eq_idx = Some(idx);
                    break;
                }
                _ => {}
            }
        }
    }
    let eq = eq_idx?;
    let raw_key = line[..eq].trim();
    let raw_val = line[eq + 1..].trim();
    Some((parse_toml_string(raw_key)?, parse_toml_string(raw_val)?))
}

fn parse_toml_string(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        let inner = &raw[1..raw.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next()? {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else {
                out.push(ch);
            }
        }
        return Some(out);
    }
    if raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2 {
        return Some(raw[1..raw.len() - 1].to_string());
    }
    Some(raw.to_string())
}

#[cfg(test)]
mod tests {
    use super::{parse_config, upsert_wiki_section, WikiMode};
    use std::path::PathBuf;

    #[test]
    fn parses_project_aliases_with_comments_and_quotes() {
        let raw = r#"
# Tang 2.1 config
[project_aliases]
"/opt/tang" = "/mnt/adata/opt/tang" # symlink alias
'/home/red/.openclaw/workspace/' = "openclaw-workspace"
legacy-repo = "/mnt/adata/opt/legacy"

[other_section]
"/ignored" = "/nope"
"#;
        let parsed = parse_config(raw);
        assert_eq!(
            parsed.project_aliases.get("/opt/tang").map(String::as_str),
            Some("/mnt/adata/opt/tang")
        );
        assert_eq!(
            parsed
                .project_aliases
                .get("/home/red/.openclaw/workspace/")
                .map(String::as_str),
            Some("openclaw-workspace")
        );
        assert_eq!(
            parsed
                .project_aliases
                .get("legacy-repo")
                .map(String::as_str),
            Some("/mnt/adata/opt/legacy")
        );
        assert!(!parsed.project_aliases.contains_key("/ignored"));
        assert_eq!(parsed.wiki.dir, None);
        assert_eq!(parsed.wiki.mode, WikiMode::Karpathy);
    }

    #[test]
    fn parses_wiki_section_and_defaults_mode_to_karpathy() {
        let raw = r#"
[wiki]
dir = "/tmp/my-wiki"
mode = "obsidian"
"#;
        let parsed = parse_config(raw);
        assert_eq!(parsed.wiki.dir, Some(PathBuf::from("/tmp/my-wiki")));
        assert_eq!(parsed.wiki.mode, WikiMode::Obsidian);

        let default_mode = parse_config("[wiki]\ndir = \"/tmp/karpathy\"\n");
        assert_eq!(default_mode.wiki.dir, Some(PathBuf::from("/tmp/karpathy")));
        assert_eq!(default_mode.wiki.mode, WikiMode::Karpathy);
    }

    #[test]
    fn upsert_wiki_preserves_project_aliases_and_updates_in_place() {
        let initial = r#"# User config
[project_aliases]
"/opt/tang" = "/mnt/adata/opt/tang"
legacy = "/mnt/adata/opt/legacy"
"#;
        let with_wiki = upsert_wiki_section(initial, "/tmp/wiki-a", WikiMode::Karpathy);
        let parsed = parse_config(&with_wiki);
        assert_eq!(
            parsed.project_aliases.get("/opt/tang").map(String::as_str),
            Some("/mnt/adata/opt/tang")
        );
        assert_eq!(
            parsed.project_aliases.get("legacy").map(String::as_str),
            Some("/mnt/adata/opt/legacy")
        );
        assert_eq!(parsed.wiki.dir, Some(PathBuf::from("/tmp/wiki-a")));
        assert_eq!(parsed.wiki.mode, WikiMode::Karpathy);

        let updated = upsert_wiki_section(&with_wiki, "/tmp/wiki-b", WikiMode::Obsidian);
        assert_eq!(updated.matches("[wiki]").count(), 1);
        let parsed2 = parse_config(&updated);
        assert_eq!(
            parsed2.project_aliases.get("/opt/tang").map(String::as_str),
            Some("/mnt/adata/opt/tang")
        );
        assert_eq!(parsed2.wiki.dir, Some(PathBuf::from("/tmp/wiki-b")));
        assert_eq!(parsed2.wiki.mode, WikiMode::Obsidian);
    }
}
