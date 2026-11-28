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
    #[cfg(unix)]
    let existing_mode: Option<u32> = match fs::metadata(path) {
        Ok(meta) => {
            use std::os::unix::fs::PermissionsExt;
            Some(meta.permissions().mode() & 0o7777)
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => {
            return Err(TangError::new(
                "config-io",
                format!("Failed to inspect config {}: {err}", path.display()),
            ))
        }
    };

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
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let target_mode = existing_mode.unwrap_or(0o600);
        let mut tmp_file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(target_mode)
            .open(&tmp_path)
            .map_err(|err| {
                TangError::new(
                    "config-io",
                    format!("Failed to create temp config {}: {err}", tmp_path.display()),
                )
            })?;
        if let Err(err) = tmp_file.write_all(updated.as_bytes()) {
            let _ = fs::remove_file(&tmp_path);
            return Err(TangError::new(
                "config-io",
                format!("Failed to write temp config {}: {err}", tmp_path.display()),
            ));
        }
        drop(tmp_file);
        if let Err(err) = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(target_mode)) {
            let _ = fs::remove_file(&tmp_path);
            return Err(TangError::new(
                "config-io",
                format!(
                    "Failed to set permissions on temp config {}: {err}",
                    tmp_path.display()
                ),
            ));
        }
    }
    #[cfg(not(unix))]
    {
        fs::write(&tmp_path, updated).map_err(|err| {
            TangError::new(
                "config-io",
                format!("Failed to write temp config {}: {err}", tmp_path.display()),
            )
        })?;
    }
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
                            out.push(with_preserved_comment(&dir_line, raw));
                            wrote_dir = true;
                        }
                        continue;
                    }
                    "mode" => {
                        if !wrote_mode {
                            out.push(with_preserved_comment(&mode_line, raw));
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

fn split_comment(line: &str) -> (&str, Option<&str>) {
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
                '#' => return (&line[..idx], Some(&line[idx..])),
                _ => {}
            }
        }
    }
    (line, None)
}

fn strip_comment(line: &str) -> &str {
    split_comment(line).0
}

fn with_preserved_comment(replacement: &str, original_line: &str) -> String {
    let (before_comment, comment) = split_comment(original_line);
    let Some(comment) = comment else {
        return replacement.to_string();
    };
    let trimmed_before = before_comment.trim_end();
    let sep = &before_comment[trimmed_before.len()..];
    if sep.is_empty() {
        format!("{replacement} {comment}")
    } else {
        format!("{replacement}{sep}{comment}")
    }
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

    #[test]
    fn upsert_wiki_preserves_inline_trailing_comments() {
        let initial = concat!(
            "[wiki]\n",
            "dir = \"/tmp/old#dir\"   # primary wiki folder\n",
            "mode = \"karpathy\" # enforce index links\n",
            "custom_key = \"keep\" # unrelated key\n",
        );
        let updated = upsert_wiki_section(initial, "/tmp/new-wiki", WikiMode::Obsidian);
        assert!(
            updated.contains("dir = \"/tmp/new-wiki\"   # primary wiki folder\n"),
            "updated:\n{updated}"
        );
        assert!(
            updated.contains("mode = \"obsidian\" # enforce index links\n"),
            "updated:\n{updated}"
        );
        assert!(updated.contains("custom_key = \"keep\" # unrelated key\n"));

        let parsed = parse_config(&updated);
        assert_eq!(parsed.wiki.dir, Some(PathBuf::from("/tmp/new-wiki")));
        assert_eq!(parsed.wiki.mode, WikiMode::Obsidian);

        // Quoted '#' without a trailing comment must not fabricate a comment.
        let quoted_hash = "[wiki]\ndir = \"/tmp/has#hash\"\nmode = \"karpathy\"\n";
        let updated2 = upsert_wiki_section(quoted_hash, "/tmp/clean", WikiMode::Karpathy);
        assert_eq!(
            updated2,
            "[wiki]\ndir = \"/tmp/clean\"\nmode = \"karpathy\"\n"
        );
    }

    #[cfg(unix)]
    #[test]
    fn save_wiki_config_sets_0600_for_new_file_and_preserves_existing_mode() {
        use super::save_wiki_config;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir =
            std::env::temp_dir().join(format!("tang-config-mode-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&tmp_dir).unwrap();
        let cfg_path = tmp_dir.join("config.toml");

        // 1. New config file must be created with 0o600.
        save_wiki_config(
            &cfg_path,
            PathBuf::from("/tmp/wiki-1").as_path(),
            WikiMode::Karpathy,
        )
        .unwrap();
        let created_mode = fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(created_mode, 0o600);

        // 2. Existing config file with custom permissions (0o640) must preserve 0o640.
        fs::set_permissions(&cfg_path, fs::Permissions::from_mode(0o640)).unwrap();
        save_wiki_config(
            &cfg_path,
            PathBuf::from("/tmp/wiki-2").as_path(),
            WikiMode::Obsidian,
        )
        .unwrap();
        let preserved_mode = fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(preserved_mode, 0o640);

        // 3. Existing config file with 0o600 preserves 0o600.
        fs::set_permissions(&cfg_path, fs::Permissions::from_mode(0o600)).unwrap();
        save_wiki_config(
            &cfg_path,
            PathBuf::from("/tmp/wiki-3").as_path(),
            WikiMode::Karpathy,
        )
        .unwrap();
        let kept_600 = fs::metadata(&cfg_path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(kept_600, 0o600);

        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
