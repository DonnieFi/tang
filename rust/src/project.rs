//! Project identity compatible with the existing per-project database path.

use crate::error::{Result, TangError};
use crate::redact::{redact, ContentKind};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where a session belongs. The key preserves the join boundary. The tag is the
/// redacted directory shown on the session.
pub struct SessionPlace {
    pub project_key: String,
    pub directory_tag: String,
}

pub fn place_session(hint: &str, fallback_key: &str) -> SessionPlace {
    let trimmed = hint.trim();
    if trimmed.is_empty() {
        return SessionPlace {
            project_key: fallback_key.to_string(),
            directory_tag: String::new(),
        };
    }
    let path = Path::new(trimmed);
    if path.is_dir() {
        if let Ok(identity) = resolve_project(path) {
            let root = identity
                .database_path
                .parent()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .unwrap_or_else(|| path.to_path_buf());
            return SessionPlace {
                project_key: identity.key,
                directory_tag: redact(&root.to_string_lossy(), ContentKind::DisplayMetadata),
            };
        }
    }
    if trimmed.contains('/') || trimmed.contains('\\') {
        return SessionPlace {
            project_key: format!("directory:sha256:{:x}", Sha256::digest(trimmed.as_bytes())),
            directory_tag: redact(trimmed, ContentKind::DisplayMetadata),
        };
    }
    SessionPlace {
        project_key: fallback_key.to_string(),
        directory_tag: String::new(),
    }
}

pub struct ProjectIdentity {
    pub key: String,
    pub display_name: String,
    pub database_path: PathBuf,
}

pub fn owns_project(hint: &str, project: &ProjectIdentity) -> bool {
    let path = Path::new(hint);
    if !path.is_dir() {
        return false;
    }
    resolve_project(path)
        .map(|resolved| resolved.key == project.key)
        .unwrap_or(false)
}

pub fn global_index_path() -> PathBuf {
    if let Some(value) = std::env::var_os("TANG_INDEX") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".tang")
        .join("index.db")
}

pub fn resolve_project(directory: &Path) -> Result<ProjectIdentity> {
    let resolved = directory
        .canonicalize()
        .map_err(|_| TangError::new("invalid-project", "project path must identify a directory"))?;
    if !resolved.is_dir() {
        return Err(TangError::new(
            "invalid-project",
            "project path must identify a directory",
        ));
    }
    if let Some(common) = git_common_dir(&resolved) {
        let root = if common.file_name().and_then(|name| name.to_str()) == Some(".git") {
            common
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| common.clone())
        } else {
            common.clone()
        };
        return Ok(ProjectIdentity {
            key: project_key("git", &common)?,
            display_name: display_name(&root),
            database_path: root.join(".tang").join("tang.db"),
        });
    }
    Ok(ProjectIdentity {
        key: project_key("directory", &resolved)?,
        display_name: display_name(&resolved),
        database_path: resolved.join(".tang").join("tang.db"),
    })
}

fn project_key(kind: &str, path: &Path) -> Result<String> {
    let text = path
        .to_str()
        .ok_or_else(|| TangError::new("invalid-project", "project path is not valid UTF-8"))?;
    let digest = Sha256::digest(text.as_bytes());
    Ok(format!("{kind}:sha256:{digest:x}"))
}

fn display_name(path: &Path) -> String {
    let raw = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("unnamed-project");
    let cleaned: String = raw
        .chars()
        .map(|character| {
            if character.is_control() {
                '?'
            } else {
                character
            }
        })
        .collect();
    let trimmed = cleaned.trim();
    let name = if trimmed.is_empty() {
        "unnamed-project"
    } else {
        trimmed
    };
    name.chars().take(80).collect()
}

fn git_common_dir(directory: &Path) -> Option<PathBuf> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(directory)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (key, _) in std::env::vars() {
        if key.to_ascii_uppercase().starts_with("GIT_") {
            command.env_remove(&key);
        }
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?;
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value).canonicalize().ok()?;
    path.is_dir().then_some(path)
}

/// Canonical Wing mapping derived from a raw session `project_hint`.
/// Raw `project_key` and `source_id` stay immutable; `canonical_wing` is the
/// adaptive grouping layer recorded in `sessions.canonical_wing` and
/// `project_aliases`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WingResolution {
    pub canonical_wing: String,
    pub resolution_source: String,
}

/// Normalize a raw path/hint by trimming whitespace, collapsing repeated
/// forward slashes, and stripping trailing slashes (preserving root `/`).
pub fn normalize_hint(raw_hint: &str) -> String {
    let trimmed = raw_hint.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut collapsed = String::with_capacity(trimmed.len());
    let mut prev_slash = false;
    for ch in trimmed.chars() {
        if ch == '/' {
            if !prev_slash {
                collapsed.push('/');
            }
            prev_slash = true;
        } else {
            collapsed.push(ch);
            prev_slash = false;
        }
    }
    let stripped = collapsed.trim_end_matches(['/', '\\']);
    if stripped.is_empty() && collapsed.starts_with('/') {
        "/".to_string()
    } else {
        stripped.to_string()
    }
}

/// Resolve a raw `project_hint` to a canonical Wing with deterministic precedence:
/// 1. Explicit `~/.tang/config.toml` `[project_aliases]` entry
/// 2. Low-priority Cursor slug decode (`.../.cursor/projects/<slug>`)
/// 3. Existing directory -> git common root or canonical filesystem path
/// 4. Normalized missing/moved path (trailing slashes stripped)
/// 5. Fallback project key
pub fn resolve_canonical_wing(
    raw_hint: &str,
    fallback_key: &str,
    config: &crate::config::TangConfig,
) -> WingResolution {
    let norm = normalize_hint(raw_hint);
    if norm.is_empty() {
        return WingResolution {
            canonical_wing: fallback_key.to_string(),
            resolution_source: "fallback".to_string(),
        };
    }

    // 1. Direct config alias match (ignoring trailing slashes on configured keys).
    if let Some(target) = lookup_alias(&norm, config) {
        let resolved_target = resolve_alias_target(&target);
        return WingResolution {
            canonical_wing: resolved_target,
            resolution_source: "config_alias".to_string(),
        };
    }

    // 2. Cursor slug directory (.../.cursor/projects/<slug>).
    if let Some(slug) = extract_cursor_slug(&norm) {
        if let Some(target) = lookup_alias(slug, config) {
            return WingResolution {
                canonical_wing: resolve_alias_target(&target),
                resolution_source: "config_alias".to_string(),
            };
        }
        if let Some(decoded) = decode_cursor_slug(slug) {
            let root = canonical_dir_root(&decoded)
                .unwrap_or_else(|| normalize_hint(&decoded.to_string_lossy()));
            if let Some(target) = lookup_alias(&root, config) {
                return WingResolution {
                    canonical_wing: resolve_alias_target(&target),
                    resolution_source: "config_alias".to_string(),
                };
            }
            return WingResolution {
                canonical_wing: root,
                resolution_source: "cursor_slug".to_string(),
            };
        }
        return WingResolution {
            canonical_wing: norm,
            resolution_source: "cursor_slug".to_string(),
        };
    }

    // 3. Existing directory on disk (handles symlinks and git worktrees).
    let path = Path::new(&norm);
    if path.is_dir() {
        if let Some((root, source)) = canonical_dir_with_source(path) {
            if let Some(target) = lookup_alias(&root, config) {
                return WingResolution {
                    canonical_wing: resolve_alias_target(&target),
                    resolution_source: "config_alias".to_string(),
                };
            }
            return WingResolution {
                canonical_wing: root,
                resolution_source: source.to_string(),
            };
        }
    }

    // 4. Missing or moved path: deterministic normalized path.
    if norm.contains('/') || norm.contains('\\') {
        return WingResolution {
            canonical_wing: norm,
            resolution_source: "normalized_path".to_string(),
        };
    }

    // 5. Fallback.
    WingResolution {
        canonical_wing: fallback_key.to_string(),
        resolution_source: "fallback".to_string(),
    }
}

fn lookup_alias(key: &str, config: &crate::config::TangConfig) -> Option<String> {
    if let Some(val) = config.project_aliases.get(key) {
        return Some(val.clone());
    }
    let norm_key = normalize_hint(key);
    for (cfg_key, cfg_val) in &config.project_aliases {
        if normalize_hint(cfg_key) == norm_key {
            return Some(cfg_val.clone());
        }
    }
    None
}

fn resolve_alias_target(target: &str) -> String {
    let norm = normalize_hint(target);
    if norm.contains('/') || norm.contains('\\') {
        let path = Path::new(&norm);
        if path.is_dir() {
            if let Some(root) = canonical_dir_root(path) {
                return root;
            }
        }
    }
    norm
}

fn canonical_dir_root(path: &Path) -> Option<String> {
    canonical_dir_with_source(path).map(|(root, _)| root)
}

fn canonical_dir_with_source(path: &Path) -> Option<(String, &'static str)> {
    let resolved = path.canonicalize().ok()?;
    if !resolved.is_dir() {
        return None;
    }
    if let Some(common) = git_common_dir(&resolved) {
        let root = if common.file_name().and_then(|name| name.to_str()) == Some(".git") {
            common.parent().map(Path::to_path_buf).unwrap_or(common)
        } else {
            common
        };
        return Some((normalize_hint(&root.to_string_lossy()), "git_common_dir"));
    }
    Some((
        normalize_hint(&resolved.to_string_lossy()),
        "canonical_path",
    ))
}

fn extract_cursor_slug(norm_path: &str) -> Option<&str> {
    let marker = "/.cursor/projects/";
    let idx = norm_path.find(marker)?;
    let slug = &norm_path[idx + marker.len()..];
    if slug.is_empty() || slug.contains('/') || slug == "empty-window" {
        return None;
    }
    Some(slug)
}

/// Reconstruct an existing filesystem directory from a Cursor project slug
/// such as `opt-family-bot` or `home-red-openclaw-workspace`, preferring
/// longest hyphenated segments and backtracking across dotfile alternatives.
fn decode_cursor_slug(slug: &str) -> Option<PathBuf> {
    let tokens: Vec<&str> = slug.split('-').filter(|t| !t.is_empty()).collect();
    if tokens.is_empty() || tokens.len() > 24 {
        return None;
    }
    decode_cursor_tokens(Path::new("/"), &tokens, 0)
}

fn decode_cursor_tokens(current: &Path, tokens: &[&str], idx: usize) -> Option<PathBuf> {
    if idx == tokens.len() {
        return current.is_dir().then(|| current.to_path_buf());
    }
    for end in (idx + 1..=tokens.len()).rev() {
        let segment = tokens[idx..end].join("-");
        let direct = current.join(&segment);
        if direct.is_dir() {
            if let Some(found) = decode_cursor_tokens(&direct, tokens, end) {
                return Some(found);
            }
        }
        let dot = current.join(format!(".{segment}"));
        if dot.is_dir() {
            if let Some(found) = decode_cursor_tokens(&dot, tokens, end) {
                return Some(found);
            }
        }
    }
    None
}
