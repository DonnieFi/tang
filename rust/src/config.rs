//! Local Tang configuration (~/.tang/config.toml).
//!
//! Pure-Rust parser for the narrow TOML subset used by Tang 2.1 (starting with
//! `[project_aliases]`) so the CLI keeps minimal dependencies and zero
//! runtime surprises.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TangConfig {
    pub project_aliases: BTreeMap<String, String>,
}

pub fn config_path() -> PathBuf {
    if let Some(value) = std::env::var_os("TANG_CONFIG") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".tang")
        .join("config.toml")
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
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_ascii_lowercase();
            continue;
        }
        if section != "project_aliases" {
            continue;
        }
        if let Some((key, value)) = parse_key_value(line) {
            if !key.is_empty() && !value.is_empty() {
                config.project_aliases.insert(key, value);
            }
        }
    }
    config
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
    use super::parse_config;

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
    }
}
