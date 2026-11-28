//! Portable Markdown wiki integration: target config initialization,
//! strictly read-only Markdown scanning into SQLite `wiki_refs`, staleness
//! queue generation, and pure-Rust deterministic linting (zero LLM calls).

use crate::catalog::open_project_readonly;
use crate::config::{expand_tilde_with_home, home_dir, save_wiki_config, TangConfig, WikiMode};
use crate::error::{storage, Result, TangError};
use crate::index_store::open_project_database;
use crate::project::normalize_hint;
use crate::timeutil::rfc3339_secs;
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

const DEFAULT_QUEUE_LIMIT: usize = 50;

const STANDALONE_INDEX_MD: &str = r#"# Wiki Index

Entry point for compiled knowledge pages linked back to Tang sessions.

## System Pages
- [[WIKI]] — Wiki conventions and `tang_sources` frontmatter schema
- [[log]] — Chronological wiki activity log

## Pages
<!-- Add links to compiled pages here as `[[page-name]]` or `[[folder/page-name]]` -->
"#;

const STANDALONE_LOG_MD: &str = r#"# Wiki Log

Append-only chronological record of wiki updates and compilations.
"#;

const STANDALONE_WIKI_MD: &str = r#"# Wiki Conventions

This standalone Markdown wiki is tracked by Tang (`tang wiki sync`, `tang wiki queue`, `tang wiki lint`).

## Linking Pages to Tang Sessions

Cite source sessions in YAML frontmatter using `tang_sources`:

```yaml
---
status: compiled
tang_sources:
  - source_id: "codex:default:example-session-id"
    handle: "C1"
    compiled_fingerprint: "<capsule_fingerprint>"
---
```

- `status: draft` pages are tracked in SQLite `wiki_refs` but excluded from compiled coverage.
- `tang wiki sync` and `tang wiki lint` are strictly read-only on Markdown files.
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WikiInitTarget {
    OpenClaw { openclaw_home: Option<PathBuf> },
    Existing(PathBuf),
    Standalone(Option<PathBuf>),
}

#[derive(Debug, Clone)]
pub struct WikiInitOptions {
    pub target: WikiInitTarget,
    pub mode: WikiMode,
    pub config_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiInitResult {
    pub config_path: PathBuf,
    pub wiki_dir: PathBuf,
    pub mode: WikiMode,
    pub target: String,
    pub created_files: Vec<String>,
    pub openclaw_detected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTangSource {
    pub source_id: String,
    pub handle: Option<String>,
    pub compiled_fingerprint: String,
    pub compiled_at: Option<String>,
    pub status: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedFrontmatter {
    pub has_frontmatter: bool,
    pub status: String,
    pub compiled_at: Option<String>,
    pub tang_sources: Vec<ParsedTangSource>,
    pub errors: Vec<String>,
    pub body_start_offset: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiSyncReport {
    pub wiki_dir: PathBuf,
    pub pages_scanned: usize,
    pub symlinks_skipped: usize,
    pub compiled_refs: usize,
    pub draft_refs: usize,
    pub stale_refs: usize,
    pub unwikified_sessions: usize,
    pub missing_sources: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiPageRef {
    pub wiki_path: String,
    pub compiled_fingerprint: String,
    pub compiled_at: String,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiQueueStaleItem {
    pub source_id: String,
    pub handle: String,
    pub harness: String,
    pub title: String,
    pub canonical_wing: String,
    pub project_hint: String,
    pub updated_at: String,
    pub capsule_fingerprint: String,
    pub stale_pages: Vec<WikiPageRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiQueueUnwikifiedItem {
    pub source_id: String,
    pub handle: String,
    pub harness: String,
    pub title: String,
    pub canonical_wing: String,
    pub project_hint: String,
    pub updated_at: String,
    pub capsule_fingerprint: String,
    pub draft_pages: Vec<WikiPageRef>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiQueueReport {
    pub wiki_dir: Option<PathBuf>,
    pub project: Option<String>,
    pub limit: usize,
    pub total_stale: usize,
    pub total_unwikified: usize,
    pub stale: Vec<WikiQueueStaleItem>,
    pub unwikified: Vec<WikiQueueUnwikifiedItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiLintOptions {
    pub wiki_dir: PathBuf,
    pub mode: WikiMode,
    pub strict_orphans: bool,
    pub database_path: PathBuf,
    pub database_explicit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiLintIssue {
    pub kind: String,
    pub severity: String,
    pub wiki_path: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiLintReport {
    pub wiki_dir: PathBuf,
    pub mode: WikiMode,
    pub strict_orphans: bool,
    pub pages_scanned: usize,
    pub symlinks_skipped: usize,
    pub duration_ms: u64,
    pub error_count: usize,
    pub warning_count: usize,
    pub info_count: usize,
    pub issues: Vec<WikiLintIssue>,
}

pub fn detect_openclaw_wiki() -> Option<PathBuf> {
    detect_openclaw_wiki_in(&home_dir())
}

pub fn detect_openclaw_wiki_in(home: &Path) -> Option<PathBuf> {
    let candidate = home.join(".openclaw").join("wiki").join("main");
    candidate.is_dir().then_some(candidate)
}

pub fn default_standalone_wiki_dir() -> PathBuf {
    home_dir().join(".tang").join("wiki")
}

pub fn resolve_wiki_dir(override_dir: Option<&Path>, config: &TangConfig) -> Result<PathBuf> {
    let raw = override_dir
        .map(Path::to_path_buf)
        .or_else(|| config.wiki.dir.clone())
        .ok_or_else(|| {
            TangError::new(
                "wiki-not-configured",
                "No wiki directory configured. Run `tang wiki init` or pass `--wiki <DIR>`.",
            )
        })?;
    Ok(expand_tilde_with_home(&raw, &home_dir()))
}

pub fn resolve_wiki_mode(override_mode: Option<WikiMode>, config: &TangConfig) -> WikiMode {
    override_mode.unwrap_or(config.wiki.mode)
}

fn absolutize_path(path: &Path) -> PathBuf {
    let expanded = expand_tilde_with_home(path, &home_dir());
    if expanded.is_absolute() {
        expanded
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(expanded)
    }
}

/// Interactive prompt for `tang wiki init` when invoked on a TTY without
/// explicit target flags.
pub fn prompt_wiki_init(
    reader: &mut dyn BufRead,
    writer: &mut dyn Write,
    home: &Path,
    preset_mode: Option<WikiMode>,
) -> Result<(WikiInitTarget, WikiMode)> {
    let detected_openclaw = detect_openclaw_wiki_in(home);
    writeln!(writer, "Configure Tang wiki target:").map_err(io_err)?;
    if let Some(path) = &detected_openclaw {
        writeln!(
            writer,
            "  1) Attach to detected OpenClaw wiki ({})",
            path.display()
        )
        .map_err(io_err)?;
        writeln!(
            writer,
            "  2) Attach to existing Markdown/Obsidian wiki folder"
        )
        .map_err(io_err)?;
        writeln!(writer, "  3) Initialize a new standalone wiki folder").map_err(io_err)?;
        write!(writer, "Select [1-3] (default: 1): ").map_err(io_err)?;
    } else {
        writeln!(
            writer,
            "  1) Attach to existing Markdown/Obsidian wiki folder"
        )
        .map_err(io_err)?;
        writeln!(writer, "  2) Initialize a new standalone wiki folder").map_err(io_err)?;
        write!(writer, "Select [1-2] (default: 2): ").map_err(io_err)?;
    }
    writer.flush().map_err(io_err)?;

    let mut choice = String::new();
    reader.read_line(&mut choice).map_err(io_err)?;
    let choice = choice.trim();

    let target = if detected_openclaw.is_some() {
        match choice {
            "" | "1" => WikiInitTarget::OpenClaw {
                openclaw_home: Some(home.join(".openclaw")),
            },
            "2" => {
                write!(writer, "Existing wiki folder path: ").map_err(io_err)?;
                writer.flush().map_err(io_err)?;
                let mut dir = String::new();
                reader.read_line(&mut dir).map_err(io_err)?;
                let dir = dir.trim();
                if dir.is_empty() {
                    return Err(TangError::new(
                        "invalid-argument",
                        "Wiki folder path must not be empty.",
                    ));
                }
                WikiInitTarget::Existing(PathBuf::from(dir))
            }
            "3" => {
                let default_dir = home.join(".tang").join("wiki");
                write!(
                    writer,
                    "Standalone wiki folder path (default: {}): ",
                    default_dir.display()
                )
                .map_err(io_err)?;
                writer.flush().map_err(io_err)?;
                let mut dir = String::new();
                reader.read_line(&mut dir).map_err(io_err)?;
                let dir = dir.trim();
                let chosen = if dir.is_empty() {
                    default_dir
                } else {
                    PathBuf::from(dir)
                };
                WikiInitTarget::Standalone(Some(chosen))
            }
            other => {
                return Err(TangError::new(
                    "invalid-argument",
                    format!("Invalid selection '{other}'. Expected 1, 2, or 3."),
                ))
            }
        }
    } else {
        match choice {
            "1" => {
                write!(writer, "Existing wiki folder path: ").map_err(io_err)?;
                writer.flush().map_err(io_err)?;
                let mut dir = String::new();
                reader.read_line(&mut dir).map_err(io_err)?;
                let dir = dir.trim();
                if dir.is_empty() {
                    return Err(TangError::new(
                        "invalid-argument",
                        "Wiki folder path must not be empty.",
                    ));
                }
                WikiInitTarget::Existing(PathBuf::from(dir))
            }
            "" | "2" => {
                let default_dir = home.join(".tang").join("wiki");
                write!(
                    writer,
                    "Standalone wiki folder path (default: {}): ",
                    default_dir.display()
                )
                .map_err(io_err)?;
                writer.flush().map_err(io_err)?;
                let mut dir = String::new();
                reader.read_line(&mut dir).map_err(io_err)?;
                let dir = dir.trim();
                let chosen = if dir.is_empty() {
                    default_dir
                } else {
                    PathBuf::from(dir)
                };
                WikiInitTarget::Standalone(Some(chosen))
            }
            other => {
                return Err(TangError::new(
                    "invalid-argument",
                    format!("Invalid selection '{other}'. Expected 1 or 2."),
                ))
            }
        }
    };

    let mode = if let Some(preset) = preset_mode {
        preset
    } else {
        write!(
            writer,
            "Wiki mode [karpathy/obsidian] (default: karpathy): "
        )
        .map_err(io_err)?;
        writer.flush().map_err(io_err)?;
        let mut raw_mode = String::new();
        reader.read_line(&mut raw_mode).map_err(io_err)?;
        let trimmed = raw_mode.trim();
        if trimmed.is_empty() {
            WikiMode::Karpathy
        } else {
            WikiMode::parse(trimmed)?
        }
    };

    Ok((target, mode))
}

pub fn init_wiki(options: &WikiInitOptions) -> Result<WikiInitResult> {
    let home = home_dir();
    let openclaw_detected = detect_openclaw_wiki_in(&home).is_some();
    let mut created_files = Vec::new();

    let (wiki_dir, target_label) = match &options.target {
        WikiInitTarget::OpenClaw { openclaw_home } => {
            let candidate = openclaw_home
                .as_ref()
                .map(|root| {
                    expand_tilde_with_home(root, &home)
                        .join("wiki")
                        .join("main")
                })
                .unwrap_or_else(|| home.join(".openclaw").join("wiki").join("main"));
            if !candidate.is_dir() {
                return Err(TangError::new(
                    "wiki-not-found",
                    format!(
                        "OpenClaw wiki directory not found at {}. Use --dir <PATH> or --standalone instead.",
                        candidate.display()
                    ),
                ));
            }
            (absolutize_path(&candidate), "openclaw".to_string())
        }
        WikiInitTarget::Existing(dir) => {
            let resolved = absolutize_path(dir);
            if !resolved.is_dir() {
                return Err(TangError::new(
                    "wiki-not-found",
                    format!(
                        "Wiki directory does not exist: {}. Pass an existing folder with --dir or create one with --standalone.",
                        resolved.display()
                    ),
                ));
            }
            (resolved, "existing".to_string())
        }
        WikiInitTarget::Standalone(opt_dir) => {
            let raw = opt_dir.clone().unwrap_or_else(default_standalone_wiki_dir);
            let resolved = absolutize_path(&raw);
            fs::create_dir_all(&resolved).map_err(|err| {
                TangError::new(
                    "wiki-io",
                    format!(
                        "Failed to create standalone wiki directory {}: {err}",
                        resolved.display()
                    ),
                )
            })?;
            for (name, template) in [
                ("index.md", STANDALONE_INDEX_MD),
                ("log.md", STANDALONE_LOG_MD),
                ("WIKI.md", STANDALONE_WIKI_MD),
            ] {
                let file_path = resolved.join(name);
                match fs::symlink_metadata(&file_path) {
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        fs::write(&file_path, template).map_err(|write_err| {
                            TangError::new(
                                "wiki-io",
                                format!("Failed to create {}: {write_err}", file_path.display()),
                            )
                        })?;
                        created_files.push(name.to_string());
                    }
                    Ok(_) => {
                        // Never overwrite existing wiki files.
                    }
                    Err(err) => {
                        return Err(TangError::new(
                            "wiki-io",
                            format!("Failed to inspect {}: {err}", file_path.display()),
                        ))
                    }
                }
            }
            (resolved, "standalone".to_string())
        }
    };

    save_wiki_config(&options.config_path, &wiki_dir, options.mode)?;

    Ok(WikiInitResult {
        config_path: options.config_path.clone(),
        wiki_dir,
        mode: options.mode,
        target: target_label,
        created_files,
        openclaw_detected: openclaw_detected
            || matches!(options.target, WikiInitTarget::OpenClaw { .. }),
    })
}

struct ScannedMarkdown {
    wiki_path: String,
    content: String,
    mtime_rfc3339: String,
}

struct WikiScan {
    md_files: Vec<ScannedMarkdown>,
    other_files: BTreeSet<String>,
    symlinks_skipped: usize,
}

/// Strictly read-only recursive scan of a wiki directory.
/// Skips symlinks and hidden dot-directories (like `.git`, `.obsidian`,
/// `.openclaw-wiki`). Aborts immediately on any I/O read error so callers
/// never reconcile partial scans into SQLite.
fn scan_wiki_dir(wiki_dir: &Path) -> Result<WikiScan> {
    let root_meta = fs::metadata(wiki_dir).map_err(|err| {
        TangError::new(
            "wiki-not-found",
            format!("Cannot access wiki directory {}: {err}", wiki_dir.display()),
        )
    })?;
    if !root_meta.is_dir() {
        return Err(TangError::new(
            "wiki-not-found",
            format!("Wiki path is not a directory: {}", wiki_dir.display()),
        ));
    }

    let mut scan = WikiScan {
        md_files: Vec::new(),
        other_files: BTreeSet::new(),
        symlinks_skipped: 0,
    };
    let mut rel_parts: Vec<String> = Vec::new();
    walk_wiki_dir(wiki_dir, &mut rel_parts, &mut scan)?;
    scan.md_files.sort_by(|a, b| a.wiki_path.cmp(&b.wiki_path));
    Ok(scan)
}

fn walk_wiki_dir(dir: &Path, rel_parts: &mut Vec<String>, scan: &mut WikiScan) -> Result<()> {
    let read_dir = fs::read_dir(dir).map_err(|err| {
        TangError::new(
            "wiki-io",
            format!("Failed to read wiki directory {}: {err}", dir.display()),
        )
    })?;

    let mut entries = Vec::new();
    for entry_res in read_dir {
        let entry = entry_res.map_err(|err| {
            TangError::new(
                "wiki-io",
                format!("Failed to list entry in {}: {err}", dir.display()),
            )
        })?;
        entries.push(entry);
    }
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let file_type = entry.file_type().map_err(|err| {
            TangError::new(
                "wiki-io",
                format!("Failed to inspect entry {}: {err}", entry.path().display()),
            )
        })?;
        if file_type.is_symlink() {
            scan.symlinks_skipped += 1;
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if file_type.is_dir() {
            if name.starts_with('.') {
                continue;
            }
            rel_parts.push(name);
            walk_wiki_dir(&entry.path(), rel_parts, scan)?;
            rel_parts.pop();
        } else if file_type.is_file() {
            rel_parts.push(name);
            let wiki_path = rel_parts.join("/");
            rel_parts.pop();

            let is_md = Path::new(&wiki_path)
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
            if is_md {
                let path = entry.path();
                let content = fs::read_to_string(&path).map_err(|err| {
                    TangError::new(
                        "wiki-io",
                        format!("Failed to read Markdown file {}: {err}", path.display()),
                    )
                })?;
                let mtime_rfc3339 = fs::symlink_metadata(&path)
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|dur| rfc3339_secs(dur.as_secs()))
                    .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string());
                scan.md_files.push(ScannedMarkdown {
                    wiki_path,
                    content,
                    mtime_rfc3339,
                });
            } else {
                scan.other_files.insert(wiki_path);
            }
        }
    }
    Ok(())
}

/// Pure-Rust YAML frontmatter parser for `status`, `compiled_at`, and
/// `tang_sources`. Never mutates input.
pub fn parse_frontmatter(content: &str) -> ParsedFrontmatter {
    let mut parsed = ParsedFrontmatter {
        has_frontmatter: false,
        status: "compiled".to_string(),
        compiled_at: None,
        tang_sources: Vec::new(),
        errors: Vec::new(),
        body_start_offset: 0,
    };

    let (bom_offset, rest) = if let Some(stripped) = content.strip_prefix('\u{feff}') {
        ('\u{feff}'.len_utf8(), stripped)
    } else {
        (0, content)
    };

    let mut lines_iter = LineSpans::new(rest);
    let Some(first) = lines_iter.next() else {
        return parsed;
    };
    if first.text.trim_end() != "---" {
        return parsed;
    }

    parsed.has_frontmatter = true;
    let mut fm_lines: Vec<&str> = Vec::new();
    let mut closed = false;
    for span in lines_iter {
        let trimmed = span.text.trim_end();
        if trimmed == "---" || trimmed == "..." {
            parsed.body_start_offset = bom_offset + span.next_offset;
            closed = true;
            break;
        }
        fm_lines.push(span.text);
    }

    if !closed {
        parsed
            .errors
            .push("Unclosed YAML frontmatter delimiter '---'".to_string());
        parsed.body_start_offset = content.len();
        return parsed;
    }

    let mut page_updated_at: Option<String> = None;
    let mut in_other_block = false;
    let mut idx = 0usize;
    while idx < fm_lines.len() {
        let raw = fm_lines[idx];
        let trimmed = strip_yaml_comment(raw).trim();
        if trimmed.is_empty() {
            idx += 1;
            continue;
        }
        let indent = leading_spaces(raw);
        if indent == 0 {
            if in_other_block && is_yaml_seq_item(trimmed) {
                idx += 1;
                continue;
            }
            in_other_block = false;
            if let Some((key, val_raw)) = split_yaml_kv(trimmed) {
                match key {
                    "status" => {
                        let val = parse_yaml_scalar(val_raw).to_ascii_lowercase();
                        if !val.is_empty() {
                            parsed.status = val;
                        }
                    }
                    "compiled_at" => {
                        let val = parse_yaml_scalar(val_raw);
                        if !val.is_empty() {
                            parsed.compiled_at = Some(val);
                        }
                    }
                    "updated_at" => {
                        let val = parse_yaml_scalar(val_raw);
                        if !val.is_empty() {
                            page_updated_at = Some(val);
                        }
                    }
                    "tang_sources" => {
                        let inline = val_raw.trim();
                        if inline.is_empty() {
                            idx += 1;
                            idx = parse_tang_sources_block(
                                &fm_lines,
                                idx,
                                &mut parsed.tang_sources,
                                &mut parsed.errors,
                            );
                            continue;
                        } else if inline == "[]" || inline == "null" || inline == "~" {
                            // Empty tang_sources list.
                        } else if inline.starts_with('[') && inline.ends_with(']') {
                            parse_tang_sources_flow_list(
                                inline,
                                &mut parsed.tang_sources,
                                &mut parsed.errors,
                            );
                        } else {
                            parsed.errors.push(
                                "tang_sources must be a YAML list of source objects".to_string(),
                            );
                        }
                    }
                    _ => {
                        let inline = strip_yaml_comment(val_raw).trim();
                        if starts_yaml_block(inline) {
                            in_other_block = true;
                        }
                    }
                }
            }
        } else if !in_other_block {
            parsed
                .errors
                .push(format!("Unexpected indented frontmatter line: '{trimmed}'"));
        }
        idx += 1;
    }

    if parsed.compiled_at.is_none() {
        parsed.compiled_at = page_updated_at;
    }

    parsed
}

struct LineSpan<'a> {
    text: &'a str,
    next_offset: usize,
}

struct LineSpans<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> LineSpans<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }
}

impl<'a> Iterator for LineSpans<'a> {
    type Item = LineSpan<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.src.len() {
            return None;
        }
        let remaining = &self.src[self.pos..];
        if let Some(nl) = remaining.find('\n') {
            let line = &remaining[..nl];
            let line = line.strip_suffix('\r').unwrap_or(line);
            self.pos += nl + 1;
            Some(LineSpan {
                text: line,
                next_offset: self.pos,
            })
        } else {
            let line = remaining.strip_suffix('\r').unwrap_or(remaining);
            self.pos = self.src.len();
            Some(LineSpan {
                text: line,
                next_offset: self.pos,
            })
        }
    }
}

#[derive(Default)]
struct SourceBuilder {
    entry_index: usize,
    source_id: Option<String>,
    handle: Option<String>,
    compiled_fingerprint: Option<String>,
    fallback_fingerprint: Option<String>,
    compiled_at: Option<String>,
    status: Option<String>,
    had_invalid_shape: bool,
}

impl SourceBuilder {
    fn apply_kv(&mut self, key: &str, raw_val: &str) {
        let val = parse_yaml_scalar(raw_val);
        match key {
            "source_id" => {
                if !val.is_empty() {
                    self.source_id = Some(val);
                }
            }
            "handle" => {
                if !val.is_empty() {
                    self.handle = Some(val);
                }
            }
            "compiled_fingerprint" => {
                self.compiled_fingerprint = Some(val);
            }
            "fingerprint" => {
                self.fallback_fingerprint = Some(val);
            }
            "compiled_at" => {
                if !val.is_empty() {
                    self.compiled_at = Some(val);
                }
            }
            "status" => {
                let lower = val.to_ascii_lowercase();
                if !lower.is_empty() {
                    self.status = Some(lower);
                }
            }
            _ => {}
        }
    }

    fn finish(self, out: &mut Vec<ParsedTangSource>, errors: &mut Vec<String>) {
        if self.had_invalid_shape {
            return;
        }
        let Some(source_id) = self.source_id.filter(|s| !s.is_empty()) else {
            errors.push(format!(
                "tang_sources entry #{} is missing source_id",
                self.entry_index
            ));
            return;
        };
        let compiled_fingerprint = self
            .compiled_fingerprint
            .or(self.fallback_fingerprint)
            .unwrap_or_default();
        out.push(ParsedTangSource {
            source_id,
            handle: self.handle,
            compiled_fingerprint,
            compiled_at: self.compiled_at,
            status: self.status,
        });
    }
}

fn parse_tang_sources_block(
    lines: &[&str],
    mut idx: usize,
    out: &mut Vec<ParsedTangSource>,
    errors: &mut Vec<String>,
) -> usize {
    let mut current: Option<SourceBuilder> = None;
    let mut entry_count = 0usize;

    while idx < lines.len() {
        let raw = lines[idx];
        let trimmed = strip_yaml_comment(raw).trim();
        if trimmed.is_empty() {
            idx += 1;
            continue;
        }
        let indent = leading_spaces(raw);
        let is_seq_item = is_yaml_seq_item(trimmed);

        if indent == 0 && !is_seq_item {
            break;
        }

        if is_seq_item {
            if let Some(builder) = current.take() {
                builder.finish(out, errors);
            }
            entry_count += 1;
            let mut builder = SourceBuilder {
                entry_index: entry_count,
                ..SourceBuilder::default()
            };
            let after_dash = trimmed[1..].trim();
            if after_dash.is_empty() {
                // Keys will follow on indented lines.
            } else if after_dash.starts_with('{') && after_dash.ends_with('}') {
                parse_flow_mapping(after_dash, &mut builder, errors);
            } else if let Some((k, v)) = split_yaml_kv(after_dash) {
                builder.apply_kv(k, v);
            } else {
                builder.had_invalid_shape = true;
                errors.push(format!(
                    "tang_sources entry #{entry_count} must be a mapping with source_id"
                ));
            }
            current = Some(builder);
        } else if let Some(builder) = current.as_mut() {
            if let Some((k, v)) = split_yaml_kv(trimmed) {
                builder.apply_kv(k, v);
            } else {
                errors.push(format!(
                    "tang_sources entry #{} contains malformed line '{trimmed}'",
                    builder.entry_index
                ));
            }
        } else {
            errors.push("tang_sources must be a YAML list of source objects".to_string());
            while idx < lines.len() {
                let next_trimmed = strip_yaml_comment(lines[idx]).trim();
                if !next_trimmed.is_empty() && leading_spaces(lines[idx]) == 0 {
                    break;
                }
                idx += 1;
            }
            break;
        }
        idx += 1;
    }

    if let Some(builder) = current {
        builder.finish(out, errors);
    }

    idx
}

fn parse_tang_sources_flow_list(
    raw: &str,
    out: &mut Vec<ParsedTangSource>,
    errors: &mut Vec<String>,
) {
    let inner = raw[1..raw.len() - 1].trim();
    if inner.is_empty() {
        return;
    }
    let items = split_top_level_commas(inner);
    for (i, item) in items.iter().enumerate() {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut builder = SourceBuilder {
            entry_index: i + 1,
            ..SourceBuilder::default()
        };
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            parse_flow_mapping(trimmed, &mut builder, errors);
        } else {
            builder.had_invalid_shape = true;
            errors.push(format!(
                "tang_sources entry #{} must be a mapping with source_id",
                i + 1
            ));
        }
        builder.finish(out, errors);
    }
}

fn parse_flow_mapping(raw: &str, builder: &mut SourceBuilder, errors: &mut Vec<String>) {
    let inner = raw[1..raw.len() - 1].trim();
    if inner.is_empty() {
        return;
    }
    for part in split_top_level_commas(inner) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((k, v)) = split_yaml_kv(trimmed) {
            builder.apply_kv(k, v);
        } else {
            errors.push(format!(
                "tang_sources entry #{} contains malformed mapping field '{trimmed}'",
                builder.entry_index
            ));
        }
    }
}

fn split_top_level_commas(input: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let mut depth = 0usize;
    let mut start = 0usize;

    for (idx, ch) in input.char_indices() {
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
                '{' | '[' => depth += 1,
                '}' | ']' => depth = depth.saturating_sub(1),
                ',' if depth == 0 => {
                    parts.push(&input[start..idx]);
                    start = idx + 1;
                }
                _ => {}
            }
        }
    }
    parts.push(&input[start..]);
    parts
}

fn leading_spaces(line: &str) -> usize {
    line.bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count()
}

fn is_yaml_seq_item(trimmed: &str) -> bool {
    trimmed == "-"
        || trimmed.starts_with("- ")
        || trimmed.starts_with("-\t")
        || trimmed.starts_with("-{")
}

fn starts_yaml_block(inline: &str) -> bool {
    if inline.is_empty() {
        return true;
    }
    if (inline.starts_with('[') && !inline.ends_with(']'))
        || (inline.starts_with('{') && !inline.ends_with('}'))
    {
        return true;
    }
    let mut chars = inline.chars();
    match chars.next() {
        Some('|' | '>') => chars.all(|c| c == '-' || c == '+' || c.is_ascii_digit()),
        _ => false,
    }
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    let bytes = line.as_bytes();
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
                '#' if idx == 0 || bytes[idx - 1].is_ascii_whitespace() => {
                    return &line[..idx];
                }
                _ => {}
            }
        }
    }
    line
}

fn split_yaml_kv(line: &str) -> Option<(&str, &str)> {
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
                ':' => {
                    let next = line[idx + 1..].chars().next();
                    if next.is_none() || next.is_some_and(char::is_whitespace) {
                        let key = line[..idx].trim().trim_matches('"').trim_matches('\'');
                        if key.is_empty() {
                            return None;
                        }
                        return Some((key, line[idx + 1..].trim()));
                    }
                }
                _ => {}
            }
        }
    }
    None
}

fn parse_yaml_scalar(raw: &str) -> String {
    let trimmed = strip_yaml_comment(raw).trim();
    if trimmed.is_empty() || trimmed == "null" || trimmed == "~" {
        return String::new();
    }
    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2 {
        return trimmed[1..trimmed.len() - 1].replace("''", "'");
    }
    trimmed.to_string()
}

/// Extract `[[wikilinks]]` from Markdown body, skipping fenced code blocks
/// and inline code spans.
pub fn extract_wikilinks(body: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut in_fence: Option<(char, usize)> = None;

    for raw_line in body.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some((fence_ch, fence_len)) = in_fence {
            if is_closing_fence(line, fence_ch, fence_len) {
                in_fence = None;
            }
            continue;
        }
        if let Some(fence) = opening_fence(line) {
            in_fence = Some(fence);
            continue;
        }
        extract_wikilinks_from_line(line, &mut links);
    }
    links
}

fn opening_fence(line: &str) -> Option<(char, usize)> {
    let leading = line.bytes().take_while(|b| *b == b' ').count();
    if leading > 3 {
        return None;
    }
    let rest = &line[leading..];
    let first = rest.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = rest.chars().take_while(|c| *c == first).count();
    if count < 3 {
        return None;
    }
    // CommonMark: backtick info strings cannot contain backticks.
    if first == '`' && rest[count..].contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(line: &str, fence_ch: char, min_len: usize) -> bool {
    let leading = line.bytes().take_while(|b| *b == b' ').count();
    if leading > 3 {
        return false;
    }
    let rest = &line[leading..];
    let count = rest.chars().take_while(|c| *c == fence_ch).count();
    count >= min_len && rest[count..].trim().is_empty()
}

fn extract_wikilinks_from_line(line: &str, out: &mut Vec<String>) {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut code_ticks: Option<usize> = None;

    while i < len {
        if bytes[i] == b'`' {
            let start = i;
            while i < len && bytes[i] == b'`' {
                i += 1;
            }
            let tick_count = i - start;
            match code_ticks {
                None => code_ticks = Some(tick_count),
                Some(expected) if expected == tick_count => code_ticks = None,
                Some(_) => {}
            }
            continue;
        }
        if code_ticks.is_some() {
            i += 1;
            continue;
        }
        if bytes[i] == b'[' && i + 1 < len && bytes[i + 1] == b'[' {
            if is_escaped(bytes, i) {
                i += 1;
                continue;
            }
            let content_start = i + 2;
            let mut j = content_start;
            let mut closed = false;
            while j + 1 < len {
                if bytes[j] == b']' && bytes[j + 1] == b']' {
                    let raw_inner = &line[content_start..j];
                    if !raw_inner.contains('[') && !raw_inner.contains(']') {
                        out.push(raw_inner.to_string());
                    }
                    i = j + 2;
                    closed = true;
                    break;
                }
                if bytes[j] == b'[' {
                    break;
                }
                j += 1;
            }
            if !closed {
                i += 2;
            }
            continue;
        }
        i += 1;
    }
}

fn is_escaped(bytes: &[u8], pos: usize) -> bool {
    let mut backslashes = 0usize;
    let mut k = pos;
    while k > 0 && bytes[k - 1] == b'\\' {
        backslashes += 1;
        k -= 1;
    }
    backslashes % 2 == 1
}

/// Extract standard Markdown relative links `[text](target.md)` (used in
/// `index.md` so both `[[wikilinks]]` and Markdown links count toward index
/// reachability).
fn extract_markdown_links(body: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut in_fence: Option<(char, usize)> = None;

    for raw_line in body.lines() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if let Some((fence_ch, fence_len)) = in_fence {
            if is_closing_fence(line, fence_ch, fence_len) {
                in_fence = None;
            }
            continue;
        }
        if let Some(fence) = opening_fence(line) {
            in_fence = Some(fence);
            continue;
        }
        let bytes = line.as_bytes();
        let len = bytes.len();
        let mut i = 0usize;
        let mut code_ticks: Option<usize> = None;
        while i < len {
            if bytes[i] == b'`' {
                let start = i;
                while i < len && bytes[i] == b'`' {
                    i += 1;
                }
                let tick_count = i - start;
                match code_ticks {
                    None => code_ticks = Some(tick_count),
                    Some(expected) if expected == tick_count => code_ticks = None,
                    Some(_) => {}
                }
                continue;
            }
            if code_ticks.is_some() {
                i += 1;
                continue;
            }
            if bytes[i] == b']' && i + 1 < len && bytes[i + 1] == b'(' {
                let start = i + 2;
                let mut j = start;
                while j < len && bytes[j] != b')' {
                    j += 1;
                }
                if j < len {
                    let target = line[start..j].trim();
                    let target = target.split_whitespace().next().unwrap_or("");
                    let target = target.trim_matches('<').trim_matches('>');
                    if !target.is_empty()
                        && !target.starts_with('#')
                        && !target.contains("://")
                        && !target.starts_with("mailto:")
                    {
                        links.push(target.to_string());
                    }
                    i = j + 1;
                    continue;
                }
            }
            i += 1;
        }
    }
    links
}

/// Normalize a wikilink inner string by stripping `|alias` and `#heading`
/// anchors, normalizing `\\` to `/`, and removing leading `./` or `/`.
/// Returns `None` for same-page anchor links like `[[#Heading]]`.
pub fn normalize_wikilink_target(raw_inner: &str) -> Option<String> {
    let without_alias = raw_inner.split('|').next().unwrap_or("");
    let without_anchor = without_alias.split('#').next().unwrap_or("");
    let trimmed = without_anchor.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    let stripped = normalized.trim_start_matches("./").trim_start_matches('/');
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

struct WikiTargetIndex {
    md_by_rel_lower: HashMap<String, String>,
    md_by_stem_lower: HashMap<String, Vec<String>>,
    other_by_rel_lower: HashSet<String>,
    other_by_name_lower: HashSet<String>,
}

impl WikiTargetIndex {
    fn build(scan: &WikiScan) -> Self {
        let mut md_by_rel_lower = HashMap::with_capacity(scan.md_files.len() * 2);
        let mut md_by_stem_lower: HashMap<String, Vec<String>> = HashMap::new();
        let mut other_by_rel_lower = HashSet::with_capacity(scan.other_files.len());
        let mut other_by_name_lower = HashSet::with_capacity(scan.other_files.len());

        for file in &scan.md_files {
            let rel_lower = file.wiki_path.to_ascii_lowercase();
            md_by_rel_lower.insert(rel_lower.clone(), file.wiki_path.clone());
            if let Some(no_ext) = rel_lower.strip_suffix(".md") {
                md_by_rel_lower.insert(no_ext.to_string(), file.wiki_path.clone());
            }
            if let Some(stem) = Path::new(&file.wiki_path)
                .file_stem()
                .and_then(|s| s.to_str())
            {
                md_by_stem_lower
                    .entry(stem.to_ascii_lowercase())
                    .or_default()
                    .push(file.wiki_path.clone());
            }
        }

        for other in &scan.other_files {
            let lower = other.to_ascii_lowercase();
            other_by_rel_lower.insert(lower);
            if let Some(name) = Path::new(other).file_name().and_then(|n| n.to_str()) {
                other_by_name_lower.insert(name.to_ascii_lowercase());
            }
        }

        Self {
            md_by_rel_lower,
            md_by_stem_lower,
            other_by_rel_lower,
            other_by_name_lower,
        }
    }

    /// Resolve a normalized link target to matching canonical Markdown
    /// `wiki_path`s, or `Ok(Vec::new())` if it matches a valid non-Markdown
    /// attachment in the wiki. Returns `Err(())` if the target does not exist.
    fn resolve(&self, normalized_target: &str) -> std::result::Result<Vec<String>, ()> {
        let lower = normalized_target.to_ascii_lowercase();
        if let Some(exact) = self.md_by_rel_lower.get(&lower) {
            return Ok(vec![exact.clone()]);
        }
        if !lower.ends_with(".md") {
            let with_md = format!("{lower}.md");
            if let Some(exact) = self.md_by_rel_lower.get(&with_md) {
                return Ok(vec![exact.clone()]);
            }
        }
        if !lower.contains('/') {
            let stem = lower.strip_suffix(".md").unwrap_or(&lower);
            if let Some(matches) = self.md_by_stem_lower.get(stem) {
                return Ok(matches.clone());
            }
        }
        if self.other_by_rel_lower.contains(&lower) || self.other_by_name_lower.contains(&lower) {
            return Ok(Vec::new());
        }
        Err(())
    }
}

/// Strictly read-only scan of `wiki_dir` followed by an atomic SQLite
/// `wiki_refs` reconciliation in `database_path`.
pub fn sync_wiki(wiki_dir: &Path, database_path: &Path) -> Result<WikiSyncReport> {
    // 1. Complete full read-only scan BEFORE opening or touching SQLite.
    let scan = scan_wiki_dir(wiki_dir)?;

    struct RefRow {
        compiled_fingerprint: String,
        compiled_at: String,
        status: String,
    }

    let mut desired: BTreeMap<(String, String), RefRow> = BTreeMap::new();
    let mut frozen_paths: HashSet<String> = HashSet::new();
    for file in &scan.md_files {
        let fm = parse_frontmatter(&file.content);
        if !fm.errors.is_empty() {
            frozen_paths.insert(file.wiki_path.clone());
            continue;
        }
        if !fm.has_frontmatter || fm.tang_sources.is_empty() {
            continue;
        }
        let (resolved_sources, _) = resolve_page_sources(&fm);
        for item in resolved_sources {
            let src = item.source;
            let compiled_at = src
                .compiled_at
                .clone()
                .or_else(|| fm.compiled_at.clone())
                .unwrap_or_else(|| file.mtime_rfc3339.clone());
            desired.insert(
                (src.source_id.clone(), file.wiki_path.clone()),
                RefRow {
                    compiled_fingerprint: src.compiled_fingerprint.clone(),
                    compiled_at,
                    status: item.effective_status.to_string(),
                },
            );
        }
    }

    // 2. Open SQLite (ensuring schema + wiki_refs table exist) and reconcile
    //    in a single IMMEDIATE transaction.
    let mut conn = open_project_database(database_path)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;

    let existing_keys: Vec<(String, String)> = {
        let mut stmt = tx
            .prepare("SELECT source_id, wiki_path FROM wiki_refs")
            .map_err(storage)?;
        #[allow(clippy::let_and_return)]
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(storage)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(storage)?;
        rows
    };

    for (source_id, wiki_path) in existing_keys {
        if frozen_paths.contains(&wiki_path) {
            continue;
        }
        if !desired.contains_key(&(source_id.clone(), wiki_path.clone())) {
            tx.execute(
                "DELETE FROM wiki_refs WHERE source_id = ?1 AND wiki_path = ?2",
                rusqlite::params![source_id, wiki_path],
            )
            .map_err(storage)?;
        }
    }

    {
        let mut upsert = tx
            .prepare(
                "INSERT INTO wiki_refs(source_id, wiki_path, compiled_fingerprint, compiled_at, status)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(source_id, wiki_path) DO UPDATE SET
                    compiled_fingerprint = excluded.compiled_fingerprint,
                    compiled_at = excluded.compiled_at,
                    status = excluded.status",
            )
            .map_err(storage)?;
        for ((source_id, wiki_path), row) in &desired {
            upsert
                .execute(rusqlite::params![
                    source_id,
                    wiki_path,
                    row.compiled_fingerprint,
                    row.compiled_at,
                    row.status,
                ])
                .map_err(storage)?;
        }
    }

    tx.commit().map_err(storage)?;

    // 3. Compute accurate post-reconciliation counts.
    let compiled_refs = query_count(
        &conn,
        "SELECT COUNT(*) FROM wiki_refs WHERE LOWER(status) != 'draft'",
    )?;
    let draft_refs = query_count(
        &conn,
        "SELECT COUNT(*) FROM wiki_refs WHERE LOWER(status) = 'draft'",
    )?;
    let stale_refs = query_count(
        &conn,
        "SELECT COUNT(*)
         FROM wiki_refs AS w
         JOIN sessions AS s ON s.source_id = w.source_id
         JOIN capsules AS c ON c.source_id = w.source_id
         WHERE LOWER(w.status) != 'draft'
           AND s.native_available = 1
           AND w.compiled_fingerprint != c.capsule_fingerprint",
    )?;
    let unwikified_sessions = query_count(
        &conn,
        "SELECT COUNT(*)
         FROM sessions AS s
         WHERE s.native_available = 1
           AND NOT EXISTS (
               SELECT 1 FROM wiki_refs AS w
               WHERE w.source_id = s.source_id
                 AND LOWER(w.status) != 'draft'
           )",
    )?;
    let missing_sources = query_count(
        &conn,
        "SELECT COUNT(*)
         FROM wiki_refs AS w
         LEFT JOIN sessions AS s ON s.source_id = w.source_id
         WHERE s.source_id IS NULL OR s.native_available = 0",
    )?;

    Ok(WikiSyncReport {
        wiki_dir: wiki_dir.to_path_buf(),
        pages_scanned: scan.md_files.len(),
        symlinks_skipped: scan.symlinks_skipped,
        compiled_refs,
        draft_refs,
        stale_refs,
        unwikified_sessions,
        missing_sources,
    })
}

/// Build the wikification work queue from SQLite (read-only):
/// (a) stale wikified sessions (any non-draft citation whose
///     `compiled_fingerprint != capsules.capsule_fingerprint`)
/// (b) unwikified sessions (no non-draft `wiki_refs` row; `status = 'draft'`
///     does NOT count as wikified).
pub fn wiki_queue(
    database_path: &Path,
    wiki_dir: Option<PathBuf>,
    limit: Option<usize>,
    project_filter: Option<&str>,
) -> Result<WikiQueueReport> {
    let limit = limit.unwrap_or(DEFAULT_QUEUE_LIMIT);
    if limit == 0 {
        return Err(TangError::new(
            "invalid-limit",
            "--limit must be at least 1.",
        ));
    }

    let conn = open_project_readonly(database_path)?;
    let has_wiki_refs = table_exists(&conn, "wiki_refs")?;
    let session_cols = table_columns(&conn, "sessions")?;
    let capsule_cols = table_columns(&conn, "capsules")?;
    let has_wing = session_cols.iter().any(|c| c == "canonical_wing");
    let has_overrides = table_exists(&conn, "session_overrides")?;
    let has_fp = capsule_cols.iter().any(|c| c == "capsule_fingerprint");

    let wing_expr = if has_wing {
        "COALESCE(s.canonical_wing, '')"
    } else {
        "''"
    };
    let title_expr = if has_overrides {
        "COALESCE(NULLIF(o.custom_title, ''), NULLIF(s.title, ''), '')"
    } else {
        "COALESCE(NULLIF(s.title, ''), '')"
    };
    let override_join = if has_overrides {
        "LEFT JOIN session_overrides AS o ON o.source_id = s.source_id AND o.project_key = s.project_key"
    } else {
        ""
    };
    let fp_expr = if has_fp {
        "COALESCE(c.capsule_fingerprint, '')"
    } else {
        "''"
    };

    // Load wiki_refs grouped by source_id.
    let mut refs_by_source: HashMap<String, Vec<WikiPageRef>> = HashMap::new();
    if has_wiki_refs {
        let mut stmt = conn
            .prepare(
                "SELECT source_id, wiki_path, compiled_fingerprint, compiled_at, status
                 FROM wiki_refs
                 ORDER BY wiki_path ASC",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    WikiPageRef {
                        wiki_path: row.get(1)?,
                        compiled_fingerprint: row.get(2)?,
                        compiled_at: row.get(3)?,
                        status: row.get(4)?,
                    },
                ))
            })
            .map_err(storage)?;
        for row in rows {
            let (source_id, page_ref) = row.map_err(storage)?;
            refs_by_source.entry(source_id).or_default().push(page_ref);
        }
    }

    let sql = format!(
        "SELECT s.source_id,
                COALESCE(s.session_handle, ''),
                s.adapter,
                {title_expr},
                {wing_expr},
                COALESCE(s.project_hint, ''),
                COALESCE(s.updated_at, ''),
                {fp_expr},
                c.source_id IS NOT NULL
         FROM sessions AS s
         LEFT JOIN capsules AS c ON c.source_id = s.source_id
         {override_join}
         WHERE s.native_available = 1
         ORDER BY s.updated_at DESC, s.source_id ASC"
    );

    let mut stmt = conn.prepare(&sql).map_err(storage)?;
    let mut stale_all = Vec::new();
    let mut unwikified_all = Vec::new();

    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, bool>(8)?,
            ))
        })
        .map_err(storage)?;

    let filter_norm = project_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| normalize_hint(s).to_ascii_lowercase());

    for row in rows {
        let (
            source_id,
            handle,
            harness,
            title,
            canonical_wing,
            project_hint,
            updated_at,
            capsule_fingerprint,
            has_capsule,
        ) = row.map_err(storage)?;

        if let Some(ref target) = filter_norm {
            if !matches_project_filter(target, &canonical_wing, &project_hint) {
                continue;
            }
        }

        let refs = refs_by_source.get(&source_id);
        let mut compiled_refs: Vec<&WikiPageRef> = Vec::new();
        let mut draft_refs: Vec<WikiPageRef> = Vec::new();
        if let Some(list) = refs {
            for r in list {
                if r.status.eq_ignore_ascii_case("draft") {
                    draft_refs.push(r.clone());
                } else {
                    compiled_refs.push(r);
                }
            }
        }

        if compiled_refs.is_empty() {
            unwikified_all.push(WikiQueueUnwikifiedItem {
                source_id,
                handle,
                harness,
                title,
                canonical_wing,
                project_hint,
                updated_at,
                capsule_fingerprint,
                draft_pages: draft_refs,
            });
        } else if has_capsule {
            let stale_pages: Vec<WikiPageRef> = compiled_refs
                .into_iter()
                .filter(|r| r.compiled_fingerprint != capsule_fingerprint)
                .cloned()
                .collect();
            if !stale_pages.is_empty() {
                stale_all.push(WikiQueueStaleItem {
                    source_id,
                    handle,
                    harness,
                    title,
                    canonical_wing,
                    project_hint,
                    updated_at,
                    capsule_fingerprint,
                    stale_pages,
                });
            }
        }
    }

    let total_stale = stale_all.len();
    let total_unwikified = unwikified_all.len();

    stale_all.truncate(limit);
    let remaining = limit.saturating_sub(stale_all.len());
    unwikified_all.truncate(remaining);

    Ok(WikiQueueReport {
        wiki_dir,
        project: project_filter
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        limit,
        total_stale,
        total_unwikified,
        stale: stale_all,
        unwikified: unwikified_all,
    })
}

fn matches_project_filter(norm_filter: &str, canonical_wing: &str, project_hint: &str) -> bool {
    for candidate in [canonical_wing, project_hint] {
        let norm = normalize_hint(candidate).to_ascii_lowercase();
        if norm.is_empty() {
            continue;
        }
        if norm == norm_filter {
            return true;
        }
        if let Some(base) = norm.rsplit('/').next() {
            if !base.is_empty() && base == norm_filter {
                return true;
            }
        }
    }
    false
}

/// 100% pure-Rust, zero-LLM deterministic linter for a Tang-linked Markdown
/// wiki. Strictly read-only on both Markdown files and SQLite.
pub fn lint_wiki(options: &WikiLintOptions) -> Result<WikiLintReport> {
    let started = Instant::now();
    let scan = scan_wiki_dir(&options.wiki_dir)?;
    let target_index = WikiTargetIndex::build(&scan);

    let mut parsed_pages: Vec<(&ScannedMarkdown, ParsedFrontmatter)> =
        Vec::with_capacity(scan.md_files.len());
    let mut any_tang_sources = false;
    for file in &scan.md_files {
        let fm = parse_frontmatter(&file.content);
        if !fm.tang_sources.is_empty() {
            any_tang_sources = true;
        }
        parsed_pages.push((file, fm));
    }

    // Load SQLite session/capsule lookup table in a single read-only query.
    let session_lookup: Option<HashMap<String, (bool, Option<String>)>> =
        if options.database_path.is_file() {
            let conn = open_project_readonly(&options.database_path)?;
            Some(load_session_fingerprints(&conn)?)
        } else if options.database_explicit || any_tang_sources {
            return Err(TangError::new(
                "index-required",
                format!(
                    "Tang index database not found at {}. Run `tang index` first.",
                    options.database_path.display()
                ),
            ));
        } else {
            None
        };

    let mut issues: Vec<WikiLintIssue> = Vec::new();
    let mut indexed_targets: HashSet<String> = HashSet::new();

    for (file, fm) in &parsed_pages {
        // 1. Invalid / malformed frontmatter.
        for err in &fm.errors {
            issues.push(WikiLintIssue {
                kind: "invalid_frontmatter".to_string(),
                severity: "error".to_string(),
                wiki_path: file.wiki_path.clone(),
                detail: err.clone(),
            });
        }

        // 2. Broken [[wikilinks]].
        let body = &file.content[fm.body_start_offset..];
        let wikilinks = extract_wikilinks(body);
        let is_root_index = file.wiki_path.eq_ignore_ascii_case("index.md");

        for raw_link in &wikilinks {
            let Some(normalized) = normalize_wikilink_target(raw_link) else {
                continue;
            };
            match target_index.resolve(&normalized) {
                Ok(matched_pages) => {
                    if is_root_index {
                        for page in matched_pages {
                            indexed_targets.insert(page);
                        }
                    }
                }
                Err(()) => {
                    issues.push(WikiLintIssue {
                        kind: "broken_wikilink".to_string(),
                        severity: "error".to_string(),
                        wiki_path: file.wiki_path.clone(),
                        detail: format!("Broken wikilink [[{raw_link}]]"),
                    });
                }
            }
        }

        if is_root_index {
            for md_link in extract_markdown_links(body) {
                let decoded = md_link.replace("%20", " ");
                if let Some(normalized) = normalize_wikilink_target(&decoded) {
                    if let Ok(matched_pages) = target_index.resolve(&normalized) {
                        for page in matched_pages {
                            indexed_targets.insert(page);
                        }
                    }
                }
            }
        }

        // 3. Duplicate source_ids, dead tang_sources & 4. Stale compiled_fingerprint.
        let (resolved_sources, duplicate_sources) = resolve_page_sources(fm);
        for dup_id in duplicate_sources {
            issues.push(WikiLintIssue {
                kind: "duplicate_source".to_string(),
                severity: "error".to_string(),
                wiki_path: file.wiki_path.clone(),
                detail: format!("Duplicate tang_sources entry for source_id '{dup_id}'"),
            });
        }
        if let Some(lookup) = session_lookup.as_ref() {
            for item in resolved_sources {
                let src = item.source;
                let is_draft = item.effective_status.eq_ignore_ascii_case("draft");

                match lookup.get(&src.source_id) {
                    None => {
                        issues.push(WikiLintIssue {
                            kind: "dead_source".to_string(),
                            severity: "error".to_string(),
                            wiki_path: file.wiki_path.clone(),
                            detail: format!(
                                "Cited source_id '{}' not found in Tang index",
                                src.source_id
                            ),
                        });
                    }
                    Some((false, _)) => {
                        issues.push(WikiLintIssue {
                            kind: "dead_source".to_string(),
                            severity: "error".to_string(),
                            wiki_path: file.wiki_path.clone(),
                            detail: format!(
                                "Cited source_id '{}' is marked unavailable (native_available = 0)",
                                src.source_id
                            ),
                        });
                    }
                    Some((true, Some(current_fp))) => {
                        if src.compiled_fingerprint != *current_fp {
                            let short_compiled = short_fp(&src.compiled_fingerprint);
                            let short_current = short_fp(current_fp);
                            if is_draft {
                                issues.push(WikiLintIssue {
                                    kind: "stale_draft_fingerprint".to_string(),
                                    severity: "info".to_string(),
                                    wiki_path: file.wiki_path.clone(),
                                    detail: format!(
                                        "Draft page cites source '{}' with outdated fingerprint (compiled: {short_compiled}, current: {short_current})",
                                        src.source_id
                                    ),
                                });
                            } else {
                                issues.push(WikiLintIssue {
                                    kind: "stale_fingerprint".to_string(),
                                    severity: "warning".to_string(),
                                    wiki_path: file.wiki_path.clone(),
                                    detail: format!(
                                        "Source '{}' capsule_fingerprint changed (compiled: {short_compiled}, current: {short_current})",
                                        src.source_id
                                    ),
                                });
                            }
                        }
                    }
                    Some((true, None)) => {
                        // Session exists and is available, but has no capsule row yet.
                    }
                }
            }
        }
    }

    // 5. Configurable orphan page check (Karpathy mode, or Obsidian + --strict-orphans).
    let check_orphans = options.mode == WikiMode::Karpathy || options.strict_orphans;
    if check_orphans {
        for (file, _) in &parsed_pages {
            if is_exempt_from_orphan_check(&file.wiki_path) {
                continue;
            }
            if !indexed_targets.contains(&file.wiki_path) {
                issues.push(WikiLintIssue {
                    kind: "orphan_page".to_string(),
                    severity: "warning".to_string(),
                    wiki_path: file.wiki_path.clone(),
                    detail: "Page is not linked from index.md".to_string(),
                });
            }
        }
    }

    issues.sort_by(|a, b| {
        a.wiki_path
            .cmp(&b.wiki_path)
            .then_with(|| severity_rank(&a.severity).cmp(&severity_rank(&b.severity)))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.detail.cmp(&b.detail))
    });

    let error_count = issues.iter().filter(|i| i.severity == "error").count();
    let warning_count = issues.iter().filter(|i| i.severity == "warning").count();
    let info_count = issues.iter().filter(|i| i.severity == "info").count();

    Ok(WikiLintReport {
        wiki_dir: options.wiki_dir.clone(),
        mode: options.mode,
        strict_orphans: options.strict_orphans,
        pages_scanned: scan.md_files.len(),
        symlinks_skipped: scan.symlinks_skipped,
        duration_ms: started.elapsed().as_millis() as u64,
        error_count,
        warning_count,
        info_count,
        issues,
    })
}

pub fn lint_failed(report: &WikiLintReport) -> bool {
    report.error_count > 0
}

fn is_exempt_from_orphan_check(wiki_path: &str) -> bool {
    !wiki_path.contains('/')
        && (wiki_path.eq_ignore_ascii_case("index.md")
            || wiki_path.eq_ignore_ascii_case("log.md")
            || wiki_path.eq_ignore_ascii_case("wiki.md"))
}

fn severity_rank(severity: &str) -> u8 {
    match severity {
        "error" => 0,
        "warning" => 1,
        "info" => 2,
        _ => 3,
    }
}

fn effective_source_status<'a>(page_status: &'a str, source_status: Option<&'a str>) -> &'a str {
    if page_status.eq_ignore_ascii_case("draft") {
        "draft"
    } else {
        source_status.unwrap_or(page_status)
    }
}

struct ResolvedPageSource<'a> {
    source: &'a ParsedTangSource,
    effective_status: &'a str,
}

fn resolve_page_sources<'a>(
    fm: &'a ParsedFrontmatter,
) -> (Vec<ResolvedPageSource<'a>>, Vec<&'a str>) {
    let mut order: Vec<&'a str> = Vec::new();
    let mut by_id: HashMap<&'a str, ResolvedPageSource<'a>> = HashMap::new();
    let mut duplicate_ids: Vec<&'a str> = Vec::new();
    let mut reported_dups: HashSet<&'a str> = HashSet::new();

    for src in &fm.tang_sources {
        let sid = src.source_id.as_str();
        let effective_status = effective_source_status(&fm.status, src.status.as_deref());
        let candidate = ResolvedPageSource {
            source: src,
            effective_status,
        };
        match by_id.entry(sid) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                order.push(sid);
                slot.insert(candidate);
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                if reported_dups.insert(sid) {
                    duplicate_ids.push(sid);
                }
                let existing_is_draft = slot.get().effective_status.eq_ignore_ascii_case("draft");
                let candidate_is_draft = candidate.effective_status.eq_ignore_ascii_case("draft");
                if existing_is_draft && !candidate_is_draft {
                    slot.insert(candidate);
                }
            }
        }
    }

    let resolved = order
        .into_iter()
        .filter_map(|sid| by_id.remove(sid))
        .collect();
    (resolved, duplicate_ids)
}

fn short_fp(fp: &str) -> String {
    if fp.is_empty() {
        "<missing>".to_string()
    } else {
        fp.chars().take(12).collect::<String>()
    }
}

fn load_session_fingerprints(conn: &Connection) -> Result<HashMap<String, (bool, Option<String>)>> {
    let capsule_cols = table_columns(conn, "capsules")?;
    let has_fp = capsule_cols.iter().any(|c| c == "capsule_fingerprint");
    let fp_expr = if has_fp {
        "c.capsule_fingerprint"
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT s.source_id, s.native_available, {fp_expr}
         FROM sessions AS s
         LEFT JOIN capsules AS c ON c.source_id = s.source_id"
    );
    let mut stmt = conn.prepare(&sql).map_err(storage)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)? != 0,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(storage)?;
    let mut map = HashMap::new();
    for row in rows {
        let (source_id, available, fp) = row.map_err(storage)?;
        map.insert(source_id, (available, fp));
    }
    Ok(map)
}

fn query_count(conn: &Connection, sql: &str) -> Result<usize> {
    let count: i64 = conn.query_row(sql, [], |row| row.get(0)).map_err(storage)?;
    Ok(count.max(0) as usize)
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .ok();
    Ok(found.is_some())
}

fn table_columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    if !table_exists(conn, table)? {
        return Ok(Vec::new());
    }
    let sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn.prepare(&sql).map_err(storage)?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(cols)
}

fn io_err(err: std::io::Error) -> TangError {
    TangError::new("output", err.to_string())
}

// --- Rendering & JSON serializers ---

pub fn render_init(result: &WikiInitResult) -> String {
    let mut out = format!(
        "Configured Tang wiki ({}) at {} [mode: {}].\nConfig saved to {}.\n",
        result.target,
        result.wiki_dir.display(),
        result.mode.as_str(),
        result.config_path.display()
    );
    if !result.created_files.is_empty() {
        out.push_str(&format!(
            "Created starter files: {}.\n",
            result.created_files.join(", ")
        ));
    }
    out
}

pub fn init_json(result: &WikiInitResult) -> String {
    compact(&json!({
        "action": "init",
        "config_path": result.config_path.display().to_string(),
        "created_files": result.created_files,
        "mode": result.mode.as_str(),
        "openclaw_detected": result.openclaw_detected,
        "schema_version": 1,
        "target": result.target,
        "wiki_dir": result.wiki_dir.display().to_string(),
    }))
}

pub fn render_sync(report: &WikiSyncReport) -> String {
    format!(
        "Synced wiki {} ({} pages scanned): {} compiled refs, {} draft refs, {} stale refs, {} unwikified sessions, {} missing sources.\n",
        report.wiki_dir.display(),
        report.pages_scanned,
        report.compiled_refs,
        report.draft_refs,
        report.stale_refs,
        report.unwikified_sessions,
        report.missing_sources
    )
}

pub fn sync_json(report: &WikiSyncReport) -> String {
    compact(&json!({
        "compiled_refs": report.compiled_refs,
        "draft_refs": report.draft_refs,
        "missing_sources": report.missing_sources,
        "pages_scanned": report.pages_scanned,
        "schema_version": 1,
        "stale_refs": report.stale_refs,
        "symlinks_skipped": report.symlinks_skipped,
        "unwikified_sessions": report.unwikified_sessions,
        "wiki_dir": report.wiki_dir.display().to_string(),
    }))
}

pub fn render_queue(report: &WikiQueueReport) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "Wiki queue: {} stale (showing {}), {} unwikified (showing {}).",
        report.total_stale,
        report.stale.len(),
        report.total_unwikified,
        report.unwikified.len()
    ));
    if !report.stale.is_empty() {
        lines.push(String::new());
        lines.push("Stale sessions:".to_string());
        for item in &report.stale {
            let pages = item
                .stale_pages
                .iter()
                .map(|p| p.wiki_path.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!(
                "  {}\t{}\t{}\t[stale pages: {}]",
                if item.handle.is_empty() {
                    item.source_id.as_str()
                } else {
                    item.handle.as_str()
                },
                item.harness,
                item.title,
                pages
            ));
        }
    }
    if !report.unwikified.is_empty() {
        lines.push(String::new());
        lines.push("Unwikified sessions:".to_string());
        for item in &report.unwikified {
            let suffix = if item.draft_pages.is_empty() {
                String::new()
            } else {
                let drafts = item
                    .draft_pages
                    .iter()
                    .map(|p| p.wiki_path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("\t[draft: {drafts}]")
            };
            lines.push(format!(
                "  {}\t{}\t{}{}",
                if item.handle.is_empty() {
                    item.source_id.as_str()
                } else {
                    item.handle.as_str()
                },
                item.harness,
                item.title,
                suffix
            ));
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

pub fn queue_json(report: &WikiQueueReport) -> String {
    let stale: Vec<Value> = report
        .stale
        .iter()
        .map(|item| {
            json!({
                "canonical_wing": item.canonical_wing,
                "capsule_fingerprint": item.capsule_fingerprint,
                "handle": item.handle,
                "harness": item.harness,
                "project_hint": item.project_hint,
                "source_id": item.source_id,
                "stale_pages": item.stale_pages.iter().map(|p| json!({
                    "compiled_at": p.compiled_at,
                    "compiled_fingerprint": p.compiled_fingerprint,
                    "status": p.status,
                    "wiki_path": p.wiki_path,
                })).collect::<Vec<_>>(),
                "title": item.title,
                "updated_at": item.updated_at,
            })
        })
        .collect();

    let unwikified: Vec<Value> = report
        .unwikified
        .iter()
        .map(|item| {
            json!({
                "canonical_wing": item.canonical_wing,
                "capsule_fingerprint": item.capsule_fingerprint,
                "draft_pages": item.draft_pages.iter().map(|p| json!({
                    "compiled_at": p.compiled_at,
                    "compiled_fingerprint": p.compiled_fingerprint,
                    "status": p.status,
                    "wiki_path": p.wiki_path,
                })).collect::<Vec<_>>(),
                "handle": item.handle,
                "harness": item.harness,
                "project_hint": item.project_hint,
                "source_id": item.source_id,
                "title": item.title,
                "updated_at": item.updated_at,
            })
        })
        .collect();

    compact(&json!({
        "limit": report.limit,
        "project": report.project,
        "schema_version": 1,
        "stale": stale,
        "total_stale": report.total_stale,
        "total_unwikified": report.total_unwikified,
        "unwikified": unwikified,
        "wiki_dir": report.wiki_dir.as_ref().map(|p| p.display().to_string()),
    }))
}

pub fn render_lint(report: &WikiLintReport) -> String {
    let mut lines = Vec::new();
    if report.issues.is_empty() {
        lines.push(format!(
            "Wiki lint clean ({} pages scanned in {}ms, mode: {}).",
            report.pages_scanned,
            report.duration_ms,
            report.mode.as_str()
        ));
    } else {
        lines.push(format!(
            "Wiki lint found {} issues ({} errors, {} warnings, {} info) across {} pages in {}ms [mode: {}]:",
            report.issues.len(),
            report.error_count,
            report.warning_count,
            report.info_count,
            report.pages_scanned,
            report.duration_ms,
            report.mode.as_str()
        ));
        for issue in &report.issues {
            lines.push(format!(
                "  [{}] {}: {} — {}",
                issue.severity, issue.kind, issue.wiki_path, issue.detail
            ));
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

pub fn lint_json(report: &WikiLintReport) -> String {
    let status = if report.error_count > 0 {
        "error"
    } else if report.warning_count > 0 || report.info_count > 0 {
        "warn"
    } else {
        "ok"
    };
    let issues: Vec<Value> = report
        .issues
        .iter()
        .map(|issue| {
            json!({
                "detail": issue.detail,
                "kind": issue.kind,
                "severity": issue.severity,
                "wiki_path": issue.wiki_path,
            })
        })
        .collect();
    compact(&json!({
        "duration_ms": report.duration_ms,
        "error_count": report.error_count,
        "info_count": report.info_count,
        "issues": issues,
        "mode": report.mode.as_str(),
        "pages_scanned": report.pages_scanned,
        "schema_version": 1,
        "status": status,
        "strict_orphans": report.strict_orphans,
        "symlinks_skipped": report.symlinks_skipped,
        "warning_count": report.warning_count,
        "wiki_dir": report.wiki_dir.display().to_string(),
    }))
}

#[derive(Debug, Clone)]
pub struct WikiDraftOptions {
    pub selection: crate::rooms::BundleSelection,
    pub title: Option<String>,
    pub out_path: Option<PathBuf>,
    pub wiki_dir: Option<PathBuf>,
    pub database_path: PathBuf,
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WikiDraftResult {
    pub title: String,
    pub status: String,
    pub room: Option<String>,
    pub output_path: Option<PathBuf>,
    pub sources: Vec<crate::rooms::ExportedSource>,
    pub markdown: String,
}

/// 100% deterministic, zero-LLM Karpathy/Obsidian wiki draft scaffold generator.
/// Emits `status: draft` Markdown with verified `tang_sources` frontmatter,
/// structured empty claim-citation slots, and envelope-stripped redacted excerpts.
pub fn draft_wiki(options: &WikiDraftOptions) -> Result<WikiDraftResult> {
    let (room, sources) =
        crate::rooms::load_bundle_sources(&options.database_path, &options.selection)?;

    for src in &sources {
        if !src.member.native_available {
            return Err(TangError::new(
                "unavailable-source",
                format!(
                    "Session '{}' is marked unavailable (native_available = 0) and cannot be drafted into verified tang_sources.",
                    src.member.source_id
                ),
            ));
        }
        if src.member.capsule_fingerprint.trim().is_empty() {
            return Err(TangError::new(
                "missing-fingerprint",
                format!(
                    "Session '{}' has an empty capsule_fingerprint and cannot be drafted into verified tang_sources. Run `tang index` to reindex first.",
                    src.member.source_id
                ),
            ));
        }
    }

    let title = if let Some(raw_title) = options.title.as_deref() {
        let cleaned = draft_single_line(&crate::redact::redact(
            raw_title,
            crate::redact::ContentKind::Title,
        ));
        if cleaned.is_empty() {
            return Err(TangError::new(
                "invalid-argument",
                "--title must not be empty.",
            ));
        }
        cleaned
    } else if let Some(room_name) = room.as_deref() {
        format!("Room: {room_name}")
    } else if sources.len() == 1 {
        sources[0].member.title.clone()
    } else {
        "Tang Source Draft".to_string()
    };

    let markdown = render_wiki_draft_markdown(&title, room.as_deref(), &sources);

    let (output_path, root_guard): (Option<PathBuf>, Option<PathBuf>) =
        match (options.out_path.as_ref(), options.wiki_dir.as_ref()) {
            (Some(out), Some(wiki_dir)) => {
                let (target, canonical_root) = resolve_contained_wiki_output(wiki_dir, out)?;
                (Some(target), Some(canonical_root))
            }
            (Some(out), None) => (Some(out.clone()), None),
            (None, Some(wiki_dir)) => {
                let canonical_root = canonicalize_wiki_root(wiki_dir)?;
                let slug = draft_filename_slug(room.as_deref(), options.title.is_some(), &title);
                let rel = PathBuf::from(format!("{slug}.md"));
                let (target, canonical_root) =
                    resolve_contained_wiki_output_with_root(&canonical_root, wiki_dir, &rel)?;
                (Some(target), Some(canonical_root))
            }
            (None, None) => (None, None),
        };

    if let Some(ref target) = output_path {
        crate::rooms::write_output_no_symlink(
            target,
            &markdown,
            root_guard.as_deref(),
            options.force,
        )?;
    }

    Ok(WikiDraftResult {
        title,
        status: "draft".to_string(),
        room,
        output_path,
        sources,
        markdown,
    })
}

fn render_wiki_draft_markdown(
    title: &str,
    room: Option<&str>,
    sources: &[crate::rooms::ExportedSource],
) -> String {
    let mut lines = Vec::new();
    lines.push("---".to_string());
    lines.push(format!("title: {}", yaml_double_quoted(title)));
    lines.push("status: draft".to_string());
    if let Some(room_name) = room {
        lines.push(format!("room: {}", yaml_double_quoted(room_name)));
    }
    let all_models: Vec<String> = {
        let mut set = BTreeSet::new();
        for src in sources {
            for model in &src.metadata.models {
                set.insert(model.clone());
            }
        }
        set.into_iter().collect()
    };
    if !all_models.is_empty() {
        lines.push(format!("models: {}", yaml_flow_string_list(&all_models)));
    }
    lines.push("tang_sources:".to_string());
    for src in sources {
        let m = &src.member;
        lines.push(format!(
            "  - source_id: {}",
            yaml_double_quoted(&m.source_id)
        ));
        lines.push(format!(
            "    handle: {}",
            yaml_double_quoted(&m.project_qualified_handle)
        ));
        lines.push(format!(
            "    compiled_fingerprint: {}",
            yaml_double_quoted(&m.capsule_fingerprint)
        ));
        if !src.metadata.models.is_empty() {
            lines.push(format!(
                "    models: {}",
                yaml_flow_string_list(&src.metadata.models)
            ));
        }
        if let Some(commit) = src.metadata.git_commit.as_deref() {
            lines.push(format!("    git_commit: {}", yaml_double_quoted(commit)));
        }
    }
    lines.push("---".to_string());
    lines.push(String::new());

    lines.push(format!("# {}", escape_inline_wikilinks(title)));
    lines.push(String::new());
    lines.push(
        "> **Draft Scaffold** — Generated deterministically by Tang (`status: draft`). Replace the claim-citation slots below with verified synthesis, link this page from `index.md`, and change `status: draft` to `status: compiled` when ready."
            .to_string(),
    );
    lines.push(String::new());

    lines.push("## Recreation Summary".to_string());
    lines.push(String::new());
    lines.push("| Handle | Models | Git Commit | Attachments | URLs |".to_string());
    lines.push("| --- | --- | --- | --- | --- |".to_string());
    for src in sources {
        let m = &src.member;
        let meta = &src.metadata;
        let models_cell = format_wiki_table_code_list(&meta.models);
        let git_cell = match (meta.git_branch.as_deref(), meta.git_commit.as_deref()) {
            (Some(branch), Some(commit)) => format!(
                "`{}` (`{}`)",
                escape_wiki_table_cell(commit),
                escape_wiki_table_cell(branch)
            ),
            (None, Some(commit)) => format!("`{}`", escape_wiki_table_cell(commit)),
            (Some(branch), None) => format!("`{}`", escape_wiki_table_cell(branch)),
            (None, None) => "-".to_string(),
        };
        let attachments_cell = format_wiki_table_code_list(&meta.attachments);
        let urls_cell = format_wiki_table_code_list(&meta.urls);
        lines.push(format!(
            "| `{}` | {} | {} | {} | {} |",
            escape_wiki_table_cell(&m.project_qualified_handle),
            models_cell,
            git_cell,
            attachments_cell,
            urls_cell
        ));
    }
    lines.push(String::new());

    lines.push("## Key Decisions".to_string());
    lines.push(String::new());
    for src in sources {
        let m = &src.member;
        lines.push(format!(
            "- _[Decision / verified claim]_ — (cite: `{}` / `{}`)",
            escape_inline_code(&m.project_qualified_handle),
            escape_inline_code(&m.source_id)
        ));
    }
    lines.push(String::new());

    lines.push("## Open Questions / Disagreements".to_string());
    lines.push(String::new());
    let cite_handles = sources
        .iter()
        .map(|s| {
            format!(
                "`{}`",
                escape_inline_code(&s.member.project_qualified_handle)
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    lines.push(format!(
        "- _[Open question or conflicting detail]_ — (cite: {cite_handles})"
    ));
    lines.push(String::new());

    lines.push("## Source Excerpts".to_string());
    for src in sources {
        let m = &src.member;
        lines.push(String::new());
        lines.push(format!(
            "### {} — {}",
            escape_inline_wikilinks(&m.project_qualified_handle),
            escape_inline_wikilinks(&m.title)
        ));
        lines.push(String::new());
        lines.push(format!(
            "- **Source ID:** `{}`",
            escape_inline_code(&m.source_id)
        ));
        lines.push(format!(
            "- **Handle:** `{}`",
            escape_inline_code(&m.project_qualified_handle)
        ));
        lines.push(format!(
            "- **Harness:** `{}`",
            escape_inline_code(&m.harness)
        ));
        lines.push(format!("- **Wing:** `{}`", escape_inline_code(&m.wing)));
        lines.push(format!(
            "- **Updated:** `{}`",
            escape_inline_code(&m.updated_at)
        ));
        lines.push(format!(
            "- **Capsule Fingerprint:** `{}`",
            escape_inline_code(&m.capsule_fingerprint)
        ));
        append_draft_recreation_lines(&mut lines, &src.metadata);

        if src.excerpts.is_empty() {
            lines.push(String::new());
            lines.push("_No visible excerpts available._".to_string());
        } else {
            for excerpt in &src.excerpts {
                lines.push(String::new());
                lines.push(format!(
                    "#### Excerpt {} (`{}`)",
                    excerpt.ordinal,
                    escape_inline_code(&excerpt.role)
                ));
                lines.push(String::new());
                let fence = crate::rooms::safe_markdown_fence(&excerpt.text);
                lines.push(format!("{fence}text"));
                lines.push(excerpt.text.clone());
                lines.push(fence);
            }
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

fn append_draft_recreation_lines(lines: &mut Vec<String>, meta: &crate::metadata::SessionMetadata) {
    if !meta.models.is_empty() {
        let joined = meta
            .models
            .iter()
            .map(|m| format!("`{}`", escape_inline_code(m)))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("- **Models:** {joined}"));
    }
    if let Some(effort) = meta.reasoning_effort.as_deref() {
        lines.push(format!("- **Effort:** `{}`", escape_inline_code(effort)));
    }
    if let Some(version) = meta.harness_version.as_deref() {
        lines.push(format!(
            "- **Harness Version:** `{}`",
            escape_inline_code(version)
        ));
    }
    match (meta.git_branch.as_deref(), meta.git_commit.as_deref()) {
        (Some(branch), Some(commit)) => {
            lines.push(format!(
                "- **Git:** `{}` @ `{}`",
                escape_inline_code(branch),
                escape_inline_code(commit)
            ));
        }
        (Some(branch), None) => {
            lines.push(format!("- **Git:** `{}`", escape_inline_code(branch)));
        }
        (None, Some(commit)) => {
            lines.push(format!("- **Git:** `{}`", escape_inline_code(commit)));
        }
        (None, None) => {}
    }
    if !meta.attachments.is_empty() {
        let joined = meta
            .attachments
            .iter()
            .map(|a| format!("`{}`", escape_inline_code(a)))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("- **Attachments:** {joined}"));
    }
    if !meta.urls.is_empty() {
        let joined = meta
            .urls
            .iter()
            .map(|u| format!("`{}`", escape_inline_code(u)))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("- **URLs:** {joined}"));
    }
    match (meta.tokens.as_ref(), meta.cost_usd) {
        (Some(usage), Some(cost)) => lines.push(format!(
            "- **Tokens/Cost:** {} ({})",
            crate::metadata::format_token_usage(usage),
            crate::metadata::format_cost_usd(cost)
        )),
        (Some(usage), None) => lines.push(format!(
            "- **Tokens/Cost:** {}",
            crate::metadata::format_token_usage(usage)
        )),
        (None, Some(cost)) => lines.push(format!(
            "- **Tokens/Cost:** {}",
            crate::metadata::format_cost_usd(cost)
        )),
        (None, None) => {}
    }
}

fn yaml_flow_string_list(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|item| yaml_double_quoted(item)).collect();
    format!("[{}]", quoted.join(", "))
}

fn escape_wiki_table_cell(text: &str) -> String {
    text.replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
        .replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('`', "'")
        .replace("[[", "[\\[")
}

fn format_wiki_table_code_list(items: &[String]) -> String {
    if items.is_empty() {
        return "-".to_string();
    }
    items
        .iter()
        .map(|item| format!("`{}`", escape_wiki_table_cell(item)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn yaml_double_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn escape_inline_wikilinks(text: &str) -> String {
    text.replace("[[", "[\\[")
}

fn escape_inline_code(text: &str) -> String {
    text.replace('`', "'").replace("[[", "[\\[")
}

fn draft_single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn canonicalize_wiki_root(wiki_dir: &Path) -> Result<PathBuf> {
    if !wiki_dir.is_dir() {
        return Err(TangError::new(
            "wiki-not-found",
            format!("Wiki directory does not exist: {}", wiki_dir.display()),
        ));
    }
    fs::canonicalize(wiki_dir).map_err(|err| {
        TangError::new(
            "wiki-not-found",
            format!(
                "Cannot resolve wiki directory {}: {err}",
                wiki_dir.display()
            ),
        )
    })
}

fn resolve_contained_wiki_output(wiki_dir: &Path, out: &Path) -> Result<(PathBuf, PathBuf)> {
    let canonical_root = canonicalize_wiki_root(wiki_dir)?;
    resolve_contained_wiki_output_with_root(&canonical_root, wiki_dir, out)
}

fn resolve_contained_wiki_output_with_root(
    canonical_root: &Path,
    raw_wiki_dir: &Path,
    out: &Path,
) -> Result<(PathBuf, PathBuf)> {
    if out.is_relative() {
        let target = resolve_relative_inside_root(canonical_root, out, out)?;
        return Ok((target, canonical_root.to_path_buf()));
    }

    // 1. Check raw absolute path directly against canonical_root or raw wiki dir
    //    before collapsing '..' so symlinked components cannot hide behind '..'.
    if let Ok(raw_tail) = out.strip_prefix(canonical_root) {
        let target = resolve_relative_inside_root(canonical_root, raw_tail, out)?;
        return Ok((target, canonical_root.to_path_buf()));
    }
    let raw_wiki_abs = if raw_wiki_dir.is_absolute() {
        lexical_normalize_path(raw_wiki_dir)
    } else if let Ok(cwd) = std::env::current_dir() {
        lexical_normalize_path(&cwd.join(raw_wiki_dir))
    } else {
        lexical_normalize_path(raw_wiki_dir)
    };
    if let Ok(raw_tail) = out.strip_prefix(&raw_wiki_abs) {
        let target = resolve_relative_inside_root(canonical_root, raw_tail, out)?;
        return Ok((target, canonical_root.to_path_buf()));
    }

    // 2. Lexically normalize absolute paths (handling symlinked ancestor dirs
    //    above the wiki root, such as /var -> /private/var on macOS).
    let norm_out = lexical_normalize_path(out);
    if let Ok(tail) = norm_out.strip_prefix(canonical_root) {
        let target = resolve_relative_inside_root(canonical_root, tail, out)?;
        return Ok((target, canonical_root.to_path_buf()));
    }
    if let Ok(tail) = norm_out.strip_prefix(&raw_wiki_abs) {
        let target = resolve_relative_inside_root(canonical_root, tail, out)?;
        return Ok((target, canonical_root.to_path_buf()));
    }

    let mut prefix = PathBuf::new();
    for comp in norm_out.components() {
        prefix.push(comp.as_os_str());
        if prefix.is_dir() && fs::canonicalize(&prefix).ok().as_deref() == Some(canonical_root) {
            if let Ok(tail) = norm_out.strip_prefix(&prefix) {
                let target = resolve_relative_inside_root(canonical_root, tail, out)?;
                return Ok((target, canonical_root.to_path_buf()));
            }
        }
    }

    Err(TangError::new(
        "invalid-argument",
        format!(
            "Output path escapes wiki directory {}: {}",
            canonical_root.display(),
            out.display()
        ),
    ))
}

fn resolve_relative_inside_root(
    canonical_root: &Path,
    rel: &Path,
    original_out: &Path,
) -> Result<PathBuf> {
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => {
                parts.push(part.to_os_string());
                let mut cursor = canonical_root.to_path_buf();
                for seg in &parts {
                    cursor.push(seg);
                }
                check_path_not_symlink(&cursor)?;
            }
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return Err(TangError::new(
                        "invalid-argument",
                        format!(
                            "Output path escapes wiki directory {}: {}",
                            canonical_root.display(),
                            original_out.display()
                        ),
                    ));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(TangError::new(
                    "invalid-argument",
                    format!(
                        "Output path escapes wiki directory {}: {}",
                        canonical_root.display(),
                        original_out.display()
                    ),
                ));
            }
        }
    }
    if parts.is_empty() {
        return Err(TangError::new(
            "output",
            format!(
                "Output path must reference a file inside wiki directory {}: {}",
                canonical_root.display(),
                original_out.display()
            ),
        ));
    }
    let mut target = canonical_root.to_path_buf();
    for seg in &parts {
        target.push(seg);
    }
    Ok(target)
}

fn check_path_not_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(TangError::new(
            "symlink-refused",
            format!("Refusing to traverse or write symlink: {}", path.display()),
        )),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(TangError::new(
            "output",
            format!("Cannot inspect {}: {err}", path.display()),
        )),
    }
}

fn lexical_normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut normal_depth = 0usize;
    let is_abs = path.is_absolute();
    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::Normal(part) => {
                out.push(part);
                normal_depth += 1;
            }
            Component::ParentDir => {
                if normal_depth > 0 {
                    out.pop();
                    normal_depth -= 1;
                } else if !is_abs {
                    out.push("..");
                }
            }
        }
    }
    out
}

fn draft_filename_slug(
    room: Option<&str>,
    has_explicit_title: bool,
    redacted_title: &str,
) -> String {
    if has_explicit_title {
        let slug = slugify_ascii(redacted_title);
        if !slug.is_empty() {
            return if slug.ends_with("-draft") {
                slug
            } else {
                format!("{slug}-draft")
            };
        }
    }
    if let Some(room_name) = room {
        return format!("{room_name}-draft");
    }
    let slug = slugify_ascii(redacted_title);
    if slug.is_empty() {
        "tang-draft".to_string()
    } else if slug.ends_with("-draft") {
        slug
    } else {
        format!("{slug}-draft")
    }
}

fn slugify_ascii(input: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in input.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
            prev_dash = false;
        } else if !out.is_empty() && !prev_dash {
            out.push('-');
            prev_dash = true;
        }
        if out.len() >= 56 {
            break;
        }
    }
    out.trim_end_matches('-').to_string()
}

pub fn render_draft_confirmation(result: &WikiDraftResult, path: &Path) -> String {
    format!(
        "Wrote wiki draft '{}' ({} source(s), status: {}) to {}.\n",
        result.title,
        result.sources.len(),
        result.status,
        path.display()
    )
}

pub fn draft_json(result: &WikiDraftResult) -> String {
    let sources: Vec<Value> = result
        .sources
        .iter()
        .map(|src| {
            json!({
                "capsule_fingerprint": src.member.capsule_fingerprint,
                "excerpt_count": src.excerpts.len(),
                "handle": src.member.project_qualified_handle,
                "harness": src.member.harness,
                "metadata": src.metadata.to_json(),
                "raw_handle": src.member.handle,
                "source_id": src.member.source_id,
                "status": "draft",
                "title": src.member.title,
                "updated_at": src.member.updated_at,
                "wing": src.member.wing,
            })
        })
        .collect();
    compact(&json!({
        "markdown": result.markdown,
        "output_path": result.output_path.as_ref().map(|p| p.display().to_string()),
        "room": result.room,
        "schema_version": 1,
        "source_count": result.sources.len(),
        "sources": sources,
        "status": result.status,
        "title": result.title,
    }))
}

fn compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        extract_wikilinks, lint_wiki, normalize_wikilink_target, parse_frontmatter,
        prompt_wiki_init, short_fp, sync_wiki, WikiInitTarget, WikiLintOptions,
    };
    use crate::config::WikiMode;
    use crate::index_store::open_project_database;
    use rusqlite::Connection;
    use std::fs;
    use std::io::Cursor;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn make_temp_dir(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "tang-wiki-unit-{label}-{}-{stamp}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seed_session(conn: &Connection, source_id: &str, capsule_fp: &str) {
        conn.execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, 'pk-1', 'codex', 'default', ?1, '/tmp/log.jsonl', 'sha256', 'nfp',
                       '/tmp/proj', '2026-11-27T10:00:00Z', '2026-11-27T10:00:00Z', 'complete',
                       '2026-11-27T10:00:00Z', 1, ?1, 'Title', '/tmp/proj')",
            [source_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, 'pk-1', 1, '{}', 'Title', ?2, 2, '2026-11-27T10:00:00Z')",
            [source_id, capsule_fp],
        )
        .unwrap();
    }

    #[test]
    fn parses_block_and_flow_tang_sources_frontmatter() {
        let md = r#"---
status: compiled
compiled_at: 2026-11-27T10:00:00Z
tang_sources:
  - source_id: codex:default:1111
    handle: C1
    compiled_fingerprint: "aaa111"
  - { source_id: "claude:default:2222", fingerprint: "bbb222", status: draft }
---
# Page Body
See [[Other Page|alias]] and [[Folder/Note#Section]].
"#;
        let fm = parse_frontmatter(md);
        assert!(fm.has_frontmatter);
        assert!(fm.errors.is_empty(), "errors: {:?}", fm.errors);
        assert_eq!(fm.status, "compiled");
        assert_eq!(fm.compiled_at.as_deref(), Some("2026-11-27T10:00:00Z"));
        assert_eq!(fm.tang_sources.len(), 2);
        assert_eq!(fm.tang_sources[0].source_id, "codex:default:1111");
        assert_eq!(fm.tang_sources[0].handle.as_deref(), Some("C1"));
        assert_eq!(fm.tang_sources[0].compiled_fingerprint, "aaa111");
        assert_eq!(fm.tang_sources[1].source_id, "claude:default:2222");
        assert_eq!(fm.tang_sources[1].compiled_fingerprint, "bbb222");
        assert_eq!(fm.tang_sources[1].status.as_deref(), Some("draft"));

        let body = &md[fm.body_start_offset..];
        let links = extract_wikilinks(body);
        assert_eq!(links, vec!["Other Page|alias", "Folder/Note#Section"]);
        assert_eq!(
            normalize_wikilink_target(&links[0]).as_deref(),
            Some("Other Page")
        );
        assert_eq!(
            normalize_wikilink_target(&links[1]).as_deref(),
            Some("Folder/Note")
        );
    }

    #[test]
    fn flags_unclosed_frontmatter_and_missing_source_id() {
        let unclosed = "---\nstatus: compiled\n# Forgot closing delimiter\n";
        let fm = parse_frontmatter(unclosed);
        assert!(fm.has_frontmatter);
        assert!(fm.errors.iter().any(|e| e.contains("Unclosed")));

        let missing_id = r#"---
status: compiled
tang_sources:
  - handle: C1
    compiled_fingerprint: abc
---
body
"#;
        let fm2 = parse_frontmatter(missing_id);
        assert!(fm2.errors.iter().any(|e| e.contains("missing source_id")));
    }

    #[test]
    fn wikilink_extractor_ignores_code_fences_and_inline_code() {
        let body = concat!(
            "Real [[Alpha]] and [[Beta#Head|B]] and [[#SamePage]].\n",
            "Inline code `[[NotALink]]` skipped.\n",
            "```markdown\n",
            "[[AlsoNotALink]]\n",
            "```\n",
            "After fence [[Gamma]].\n"
        );
        let links = extract_wikilinks(body);
        assert_eq!(links, vec!["Alpha", "Beta#Head|B", "#SamePage", "Gamma"]);
        assert_eq!(normalize_wikilink_target("#SamePage"), None);
    }

    #[test]
    fn interactive_prompt_selects_standalone_when_openclaw_absent() {
        let tmp = std::env::temp_dir().join(format!("tang-wiki-prompt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let mut reader = Cursor::new("2\n/tmp/my-standalone\nobsidian\n");
        let mut writer = Vec::new();
        let (target, mode) = prompt_wiki_init(&mut reader, &mut writer, &tmp, None).unwrap();
        assert_eq!(
            target,
            WikiInitTarget::Standalone(Some(std::path::PathBuf::from("/tmp/my-standalone")))
        );
        assert_eq!(mode, WikiMode::Obsidian);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parse_frontmatter_flags_unexpected_indented_key_and_allows_nested_blocks() {
        let valid_nested = r#"---
title: Architecture
tags:
  - rust
  - wiki
metadata:
  author: red
summary: |
  Multi-line summary
  stays inside block
status: compiled
tang_sources:
  - source_id: codex:default:s1
    compiled_fingerprint: fp1
---
# Body
"#;
        let fm_ok = parse_frontmatter(valid_nested);
        assert!(
            fm_ok.errors.is_empty(),
            "unexpected errors: {:?}",
            fm_ok.errors
        );
        assert_eq!(fm_ok.status, "compiled");
        assert_eq!(fm_ok.tang_sources.len(), 1);

        let bad_after_scalar = r#"---
status: compiled
  tang_sources:
    - source_id: codex:default:s1
---
# Body
"#;
        let fm_bad1 = parse_frontmatter(bad_after_scalar);
        assert!(
            fm_bad1
                .errors
                .iter()
                .any(|e| e.contains("Unexpected indented frontmatter line")),
            "expected unexpected indented error, got: {:?}",
            fm_bad1.errors
        );

        let bad_leading = "---\n  status: draft\n---\n# Body\n";
        let fm_bad2 = parse_frontmatter(bad_leading);
        assert!(
            fm_bad2
                .errors
                .iter()
                .any(|e| e.contains("Unexpected indented frontmatter line")),
            "expected unexpected indented error, got: {:?}",
            fm_bad2.errors
        );
    }

    #[test]
    fn sync_wiki_freezes_wiki_path_when_frontmatter_has_errors() {
        let tmp = make_temp_dir("freeze");
        let wiki_dir = tmp.join("wiki");
        let db_path = tmp.join("index.db");
        fs::create_dir_all(&wiki_dir).unwrap();

        let conn = open_project_database(&db_path).unwrap();
        seed_session(&conn, "codex:default:s1", "fp-s1");
        seed_session(&conn, "codex:default:s2", "fp-s2");
        seed_session(&conn, "codex:default:s3", "fp-s3");
        seed_session(&conn, "codex:default:s4", "fp-s4");
        drop(conn);

        fs::write(
            wiki_dir.join("good.md"),
            "---\nstatus: compiled\ntang_sources:\n  - source_id: codex:default:s1\n    compiled_fingerprint: fp-s1\n---\n# Good\n",
        )
        .unwrap();
        fs::write(
            wiki_dir.join("target.md"),
            "---\nstatus: compiled\ntang_sources:\n  - source_id: codex:default:s2\n    compiled_fingerprint: fp-s2\n---\n# Target\n",
        )
        .unwrap();

        let first = sync_wiki(&wiki_dir, &db_path).unwrap();
        assert_eq!(first.compiled_refs, 2);

        // Corrupt target.md with both a valid entry (s3) and a broken entry, while updating good.md.
        fs::write(
            wiki_dir.join("good.md"),
            "---\nstatus: compiled\ntang_sources:\n  - source_id: codex:default:s4\n    compiled_fingerprint: fp-s4\n---\n# Good\n",
        )
        .unwrap();
        fs::write(
            wiki_dir.join("target.md"),
            "---\nstatus: compiled\n  unexpected_indent: true\ntang_sources:\n  - source_id: codex:default:s3\n    compiled_fingerprint: fp-s3\n---\n# Broken Target\n",
        )
        .unwrap();

        let second = sync_wiki(&wiki_dir, &db_path).unwrap();
        assert_eq!(second.compiled_refs, 2);

        let conn = Connection::open(&db_path).unwrap();
        let rows: Vec<(String, String, String)> = {
            let mut stmt = conn
                .prepare("SELECT source_id, wiki_path, compiled_fingerprint FROM wiki_refs ORDER BY wiki_path, source_id")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap()
        };
        assert_eq!(
            rows,
            vec![
                (
                    "codex:default:s4".to_string(),
                    "good.md".to_string(),
                    "fp-s4".to_string()
                ),
                (
                    "codex:default:s2".to_string(),
                    "target.md".to_string(),
                    "fp-s2".to_string()
                ),
            ]
        );

        let lint = lint_wiki(&WikiLintOptions {
            wiki_dir: wiki_dir.clone(),
            mode: WikiMode::Obsidian,
            strict_orphans: false,
            database_path: db_path,
            database_explicit: true,
        })
        .unwrap();
        assert!(
            lint.issues.iter().any(|i| i.kind == "invalid_frontmatter"
                && i.severity == "error"
                && i.wiki_path == "target.md"),
            "expected invalid_frontmatter error on target.md, got: {:?}",
            lint.issues
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn page_draft_precedence_and_duplicate_source_id_handling() {
        let tmp = make_temp_dir("draft-dup");
        let wiki_dir = tmp.join("wiki");
        let db_path = tmp.join("index.db");
        fs::create_dir_all(&wiki_dir).unwrap();

        let conn = open_project_database(&db_path).unwrap();
        seed_session(&conn, "codex:default:s1", "fp-current-1");
        seed_session(&conn, "codex:default:s2", "fp-current-2");
        seed_session(&conn, "codex:default:s3", "fp-current-3");
        seed_session(&conn, "codex:default:s4", "fp-current-4");
        drop(conn);

        // 1. Page-level draft overrides per-source status: compiled.
        fs::write(
            wiki_dir.join("draft-wins.md"),
            r#"---
status: draft
tang_sources:
  - source_id: codex:default:s1
    status: compiled
    compiled_fingerprint: fp-old-1
---
# Draft Wins
"#,
        )
        .unwrap();

        // 2. Compiled page with duplicate s2: draft first, compiled second -> sync keeps compiled.
        fs::write(
            wiki_dir.join("dup-compiled-wins.md"),
            r#"---
status: compiled
tang_sources:
  - source_id: codex:default:s2
    status: draft
    compiled_fingerprint: fp-draft-2
  - source_id: codex:default:s2
    status: compiled
    compiled_fingerprint: fp-current-2
---
# Dup Compiled Wins
"#,
        )
        .unwrap();

        // 3. Compiled page with duplicate s3: both compiled -> sync keeps deterministic first.
        fs::write(
            wiki_dir.join("dup-first-wins.md"),
            r#"---
status: compiled
tang_sources:
  - source_id: codex:default:s3
    compiled_fingerprint: fp-first-3
  - source_id: codex:default:s3
    compiled_fingerprint: fp-second-3
---
# Dup First Wins
"#,
        )
        .unwrap();

        // 4. Draft page with duplicate s4 (second claims compiled) -> page draft forces both to draft, first kept.
        fs::write(
            wiki_dir.join("dup-draft-page.md"),
            r#"---
status: draft
tang_sources:
  - source_id: codex:default:s4
    status: draft
    compiled_fingerprint: fp-first-4
  - source_id: codex:default:s4
    status: compiled
    compiled_fingerprint: fp-second-4
---
# Dup Draft Page
"#,
        )
        .unwrap();

        let sync = sync_wiki(&wiki_dir, &db_path).unwrap();
        assert_eq!(sync.compiled_refs, 2);
        assert_eq!(sync.draft_refs, 2);

        let conn = Connection::open(&db_path).unwrap();
        let rows: Vec<(String, String, String, String)> = {
            let mut stmt = conn
                .prepare("SELECT wiki_path, source_id, status, compiled_fingerprint FROM wiki_refs ORDER BY wiki_path")
                .unwrap();
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .unwrap()
                .collect::<std::result::Result<Vec<_>, _>>()
                .unwrap()
        };
        assert_eq!(
            rows,
            vec![
                (
                    "draft-wins.md".to_string(),
                    "codex:default:s1".to_string(),
                    "draft".to_string(),
                    "fp-old-1".to_string()
                ),
                (
                    "dup-compiled-wins.md".to_string(),
                    "codex:default:s2".to_string(),
                    "compiled".to_string(),
                    "fp-current-2".to_string()
                ),
                (
                    "dup-draft-page.md".to_string(),
                    "codex:default:s4".to_string(),
                    "draft".to_string(),
                    "fp-first-4".to_string()
                ),
                (
                    "dup-first-wins.md".to_string(),
                    "codex:default:s3".to_string(),
                    "compiled".to_string(),
                    "fp-first-3".to_string()
                ),
            ]
        );

        let lint = lint_wiki(&WikiLintOptions {
            wiki_dir: wiki_dir.clone(),
            mode: WikiMode::Obsidian,
            strict_orphans: false,
            database_path: db_path,
            database_explicit: true,
        })
        .unwrap();

        // Page-level draft causes stale_draft_fingerprint (info), NOT stale_fingerprint (warning).
        assert!(lint.issues.iter().any(|i| {
            i.wiki_path == "draft-wins.md"
                && i.kind == "stale_draft_fingerprint"
                && i.severity == "info"
        }));
        assert!(!lint
            .issues
            .iter()
            .any(|i| { i.wiki_path == "draft-wins.md" && i.kind == "stale_fingerprint" }));

        // All three duplicate pages produce duplicate_source errors.
        for path in [
            "dup-compiled-wins.md",
            "dup-first-wins.md",
            "dup-draft-page.md",
        ] {
            assert!(
                lint.issues.iter().any(|i| {
                    i.wiki_path == path && i.kind == "duplicate_source" && i.severity == "error"
                }),
                "expected duplicate_source error on {path}, got: {:?}",
                lint.issues
            );
        }

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn wikilink_extractor_skips_odd_backslash_escaped_links() {
        let body = r#"Escaped single: \[[not-a-link-1]]
Escaped both: \[\[not-a-link-2]] and \\[\[not-a-link-3]]
Escaped triple: \\\[[not-a-link-4]]
Even backslashes (real link): \\[[real-link]]
Escaped outer bracket: \[[[nested-real]]
"#;
        let links = extract_wikilinks(body);
        assert_eq!(links, vec!["real-link", "nested-real"]);

        // Also verify lint_wiki emits no broken_wikilink for escaped wikilinks.
        let tmp = make_temp_dir("escaped-links");
        let wiki_dir = tmp.join("wiki");
        let db_path = tmp.join("index.db");
        fs::create_dir_all(&wiki_dir).unwrap();
        fs::write(
            wiki_dir.join("page.md"),
            r#"# Escaped
Do not link \[\[not-a-link]] or \[[also-not-a-link]].
"#,
        )
        .unwrap();

        let lint = lint_wiki(&WikiLintOptions {
            wiki_dir,
            mode: WikiMode::Obsidian,
            strict_orphans: false,
            database_path: db_path,
            database_explicit: false,
        })
        .unwrap();
        assert!(
            lint.issues.is_empty(),
            "expected no lint issues for escaped wikilinks, got: {:?}",
            lint.issues
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn short_fp_handles_empty_ascii_and_multibyte_utf8_safely() {
        assert_eq!(short_fp(""), "<missing>");
        assert_eq!(short_fp("abc123"), "abc123");
        assert_eq!(short_fp("0123456789abcdef"), "0123456789ab");
        // Byte index 12 falls mid-codepoint in both multi-byte strings below.
        assert_eq!(short_fp("aééééééé"), "aééééééé");
        assert_eq!(short_fp("🔥αβγδεζηθικλμνξ"), "🔥αβγδεζηθικλ");
    }
}
