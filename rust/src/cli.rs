//! Scriptable commands for the global catalog.

use crate::catalog::{
    add_label, default_catalog_path, forget_project, open_catalog, open_project_readonly, recall,
    remove_label, sync_project, RecallHit, RecallQuery, SyncResult,
};
use crate::error::{Result, TangError};
use crate::index_antigravity::index_antigravity;
use crate::index_claude::index_claude;
use crate::index_codex::{index_codex, CodexIndexResult};
use crate::index_cursor::index_cursor;
use crate::index_grok::index_grok;
use crate::index_openclaw::index_openclaw;
use crate::index_opencode::index_opencode;
use crate::join::{link_plan, open_project_readwrite, resolve_join};
use crate::project::{global_index_path, resolve_project};
use crate::stats::{counts, render_counts};
use crate::timeutil::rfc3339_now;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn run_with(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    if args.is_empty() || args[0] == "--help" || args[0] == "-h" {
        writeln!(stdout, "{HELP}").map_err(io_error)?;
        return Ok(());
    }
    if args[0] == "--version" {
        writeln!(stdout, "tang 2.0.0").map_err(io_error)?;
        return Ok(());
    }
    match args[0].as_str() {
        "index" => index_command(&args[1..], stdout),
        "catalog" => catalog_command(&args[1..], stdout),
        "recall" => recall_command(&args[1..], stdout),
        "label" => label_command(&args[1..], stdout),
        "join" | "link" => join_command(&args[1..], stdout),
        "stats" => stats_command(&args[1..], stdout),
        "graph" | "map" => graph_command(&args[1..], stdout),
        "browse" => browse_command(&args[1..], false, stdout),
        "cards" => browse_command(&args[1..], true, stdout),
        "search" => search_command(&args[1..], stdout),
        "context" => context_command(&args[1..], stdout),
        "title" => title_command(&args[1..], stdout),
        "resume" => resume_command(&args[1..], stdout),
        "doctor" => doctor_command(&args[1..], stdout),
        "continuity" => continuity_command(&args[1..], stdout),
        "skill" => skill_command(&args[1..], stdout),
        "demo" => demo_command(&args[1..], stdout),
        "purge" => purge_command(&args[1..], stdout),
        "room" => room_command(&args[1..], stdout),
        "export" => export_command(&args[1..], stdout),
        "recipe" => recipe_command(&args[1..], stdout),
        "wiki" => wiki_command(&args[1..], stdout),
        "help" => {
            writeln!(stdout, "{HELP}").map_err(io_error)?;
            Ok(())
        }
        other => Err(TangError::new(
            "unknown-command",
            format!("{other} is not a Tang 2.0 command. Run tang --help."),
        )),
    }
}

const HELP: &str = "\
Tang 2.0 catalog

Usage:
  tang index [--all] [--embed] [--embed-model MODEL] [--embed-endpoint URL] [--cwd DIR] [--database PATH] [--codex-home PATH] [--grok-home PATH] [--opencode-home PATH] [--cursor-home PATH] [--claude-home PATH] [--antigravity-home PATH] [--openclaw-home PATH] [--json]
  tang browse [--directory TEXT] [--harness NAME]
  tang catalog sync [--cwd DIR] [--database PATH] [--catalog PATH] [--json]
  tang recall [QUERY] [--hybrid] [--embed-model MODEL] [--embed-endpoint URL] [--label NAME] [--category NAME] [--harness NAME] [--model SUBSTR] [--url SUBSTR] [--limit N]
               [--sort relevance|recent] [--include-unavailable] [--json] [--catalog PATH] [--database PATH]
  tang label add|remove HANDLE LABEL [--catalog PATH]
  tang browse [--harness NAME] [--health STATE] [--since TS] [--until TS] [--cards] [--brief]
  tang search [QUERY] [--harness NAME] [--model SUBSTR] [--url SUBSTR] [--health STATE] [--since TS] [--until TS] [--sort relevance|recent]
  tang context HANDLE... | tang context all [--for HANDLE]
  tang join|link --from HANDLE --into HANDLE | --current --current-native-id ID
  tang title HANDLE TITLE | tang title HANDLE --clear
  tang resume HANDLE
  tang graph [HANDLE] [--ascii] [--width N]
  tang demo [--ascii] [--width N] [--svg] [--output PATH]
  tang doctor [--database PATH]
  tang continuity
  tang skill install codex|claude|opencode [--force]
  tang stats [--catalog PATH]
  tang room add ROOM TARGET... [--description TEXT] [--database PATH] [--json]
  tang room remove ROOM TARGET... [--database PATH] [--json]
  tang room list [--database PATH] [--json]
  tang room show ROOM [--database PATH] [--json]
  tang room --suggest [--limit N] [--min-cosine F] [--max-clusters N] [--embed-model MODEL] [--database PATH] [--json]
  tang export bundle (ROOM | --sources TARGET...) [--prompts-only] [--first-prompt] [--out PATH] [--force] [--database PATH] [--json]
  tang recipe (ROOM | --sources TARGET... | TARGET...) [--out PATH] [--force] [--database PATH] [--json]
  tang wiki init [--dir PATH | --openclaw | --standalone] [--mode karpathy|obsidian] [--config PATH] [--json]
  tang wiki sync [--wiki DIR] [--database PATH] [--config PATH] [--json]
  tang wiki queue [--wiki DIR] [--database PATH] [--config PATH] [--limit N] [--project WING] [--json]
  tang wiki lint [--wiki DIR] [--mode karpathy|obsidian] [--strict-orphans] [--database PATH] [--config PATH] [--json]
  tang wiki draft (ROOM | --sources TARGET...) [--title TITLE] [--out PATH] [--wiki DIR] [--force] [--database PATH] [--json]
  tang purge --all --yes

Search and ordinary recall read the global index (~/.tang/index.db) and do not
open native logs. Recall with --label or --category reads the global catalog
(~/.tang/catalog.db). Join records a continuation only inside one project.
Graph renders the Multiverse Map. Demo uses an in-memory graph and does not
touch a database.

`tang index --embed` stores local nomic-embed-text vectors through loopback
Ollama only (default http://127.0.0.1:11434). `tang recall --hybrid` fuses
FTS5 with those vectors and ranks by reciprocal rank fusion, not recency.
Default `tang recall` and `tang search` stay pure FTS5 and never contact
Ollama. `tang room --suggest` only reads room centroids and does not write.
";

#[derive(Default)]
struct IndexAccum {
    indexed: i64,
    deleted: i64,
    unchanged: i64,
    skipped: i64,
    warnings: Vec<String>,
    failed_stores: Vec<String>,
}

impl IndexAccum {
    fn add(
        &mut self,
        indexed: i64,
        deleted: i64,
        unchanged: i64,
        skipped: i64,
        warnings: Vec<String>,
    ) {
        self.indexed += indexed;
        self.deleted += deleted;
        self.unchanged += unchanged;
        self.skipped += skipped;
        self.warnings.extend(warnings);
    }

    fn record_failure(&mut self, adapter: &str, path: &Path, message: &str) {
        let entry = format!("{adapter} ({}): {message}", path.display());
        self.failed_stores.push(entry.clone());
        self.warnings.push(format!("failed to index {entry}"));
    }
}

enum StorePresence {
    Present,
    Absent,
    Unreadable(String),
}

fn probe_store(root: &Path, sentinel: Option<&Path>) -> StorePresence {
    let root_meta = match std::fs::symlink_metadata(root) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return StorePresence::Absent,
        Err(err) => return StorePresence::Unreadable(err.to_string()),
        Ok(meta) => meta,
    };
    if root_meta.is_dir() {
        if let Err(err) = std::fs::read_dir(root) {
            return StorePresence::Unreadable(err.to_string());
        }
    }
    if let Some(inner) = sentinel {
        let inner_meta = match std::fs::symlink_metadata(inner) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return StorePresence::Absent,
            Err(err) => return StorePresence::Unreadable(err.to_string()),
            Ok(meta) => meta,
        };
        if inner_meta.is_dir() {
            if let Err(err) = std::fs::read_dir(inner) {
                return StorePresence::Unreadable(err.to_string());
            }
        } else if inner_meta.is_file() {
            if let Err(err) = std::fs::File::open(inner) {
                return StorePresence::Unreadable(err.to_string());
            }
        }
    }
    StorePresence::Present
}

fn index_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_index_flags(args)?;
    let embed_endpoint = if flags.embed {
        Some(crate::embed::parse_loopback_endpoint(
            flags
                .embed_endpoint
                .as_deref()
                .unwrap_or(crate::embed::DEFAULT_EMBED_ENDPOINT),
        )?)
    } else {
        None
    };
    let explicit_store = flags.codex_home.is_some()
        || flags.grok_home.is_some()
        || flags.opencode_home.is_some()
        || flags.cursor_home.is_some()
        || flags.claude_home.is_some()
        || flags.antigravity_home.is_some()
        || flags.openclaw_home.is_some();
    // `--embed` alone writes vectors for capsules already in the index. It does
    // not scan native transcripts. Combine it with `--all` or a harness home to
    // index first.
    let embed_only = flags.embed && !flags.all && !explicit_store;
    let cwd = flags
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let project = resolve_project(&cwd)?;
    let database = index_path(&flags);
    let mut acc = IndexAccum::default();

    if !embed_only {
        if flags.all {
            // Single WAL writer: ensure the database exists in WAL mode, then
            // sequentially index every detected local harness store.
            let _ = crate::index_store::open_project_database(&database)?;
            index_all_stores(&flags, &project, &database, &mut acc);
        } else {
            let explicit = flags.codex_home.is_some()
                || flags.grok_home.is_some()
                || flags.opencode_home.is_some()
                || flags.cursor_home.is_some()
                || flags.claude_home.is_some()
                || flags.antigravity_home.is_some()
                || flags.openclaw_home.is_some();
            if flags.codex_home.is_some() || !explicit {
                let codex_home = flags.codex_home.clone().unwrap_or_else(default_codex_home);
                let result = index_codex(&codex_home, &project, &database)?;
                acc.add(
                    result.indexed,
                    result.deleted,
                    result.unchanged,
                    result.skipped,
                    result.warnings,
                );
            }
            if let Some(grok_home) = &flags.grok_home {
                let result = index_grok(grok_home, &project, &database)?;
                acc.add(
                    result.indexed,
                    result.deleted,
                    result.unchanged,
                    result.skipped,
                    result.warnings,
                );
            }
            if let Some(opencode_home) = &flags.opencode_home {
                let result = index_opencode(opencode_home, &project, &database)?;
                acc.add(
                    result.indexed,
                    result.deleted,
                    result.unchanged,
                    result.skipped,
                    result.warnings,
                );
            }
            if let Some(cursor_home) = &flags.cursor_home {
                let result = index_cursor(cursor_home, &project, &database)?;
                acc.add(
                    result.indexed,
                    result.deleted,
                    result.unchanged,
                    result.skipped,
                    result.warnings,
                );
            }
            if let Some(claude_home) = &flags.claude_home {
                let result = index_claude(claude_home, &project, &database)?;
                acc.add(
                    result.indexed,
                    result.deleted,
                    result.unchanged,
                    result.skipped,
                    result.warnings,
                );
            }
            if let Some(antigravity_home) = &flags.antigravity_home {
                let result = index_antigravity(antigravity_home, &project, &database)?;
                acc.add(
                    result.indexed,
                    result.deleted,
                    result.unchanged,
                    result.skipped,
                    result.warnings,
                );
            }
            if let Some(openclaw_home) = &flags.openclaw_home {
                let result = index_openclaw(openclaw_home, &project, &database)?;
                acc.add(
                    result.indexed,
                    result.deleted,
                    result.unchanged,
                    result.skipped,
                    result.warnings,
                );
            }
        }
    }

    if !embed_only && database.is_file() {
        let config = crate::config::load_config();
        let _ = crate::index_store::refresh_project_aliases(&database, &config)?;
    }

    let embed_report = if flags.embed {
        if !database.is_file() {
            return Err(TangError::new(
                "index-required",
                "Tang has no global index to embed. Run tang index first.",
            ));
        }
        let model = flags
            .embed_model
            .clone()
            .unwrap_or_else(|| crate::embed::DEFAULT_EMBED_MODEL.to_string());
        let endpoint = embed_endpoint.ok_or_else(|| {
            TangError::new("invalid-argument", "--embed needs a loopback endpoint.")
        })?;
        let mut conn = crate::index_store::open_project_database(&database)?;
        let embedder = crate::embed::OllamaEmbedder::new(endpoint, model.clone());
        Some(crate::embed::embed_capsules(
            &mut conn,
            &model,
            crate::embed::known_model_dims(&model),
            &embedder,
        )?)
    } else {
        None
    };

    let result = CodexIndexResult {
        indexed: acc.indexed,
        deleted: acc.deleted,
        unchanged: acc.unchanged,
        skipped: acc.skipped,
        warnings: acc.warnings,
    };
    if flags.json {
        writeln!(
            stdout,
            "{}",
            index_json(&result, &acc.failed_stores, embed_report.as_ref())
        )
        .map_err(io_error)?;
    } else {
        if !embed_only {
            writeln!(
                stdout,
                "Indexed {} sessions, unchanged {}, deleted {}, skipped {}.",
                result.indexed, result.unchanged, result.deleted, result.skipped
            )
            .map_err(io_error)?;
        }
        if let Some(report) = &embed_report {
            write!(stdout, "{}", report.render()).map_err(io_error)?;
        }
    }
    for warning in &result.warnings {
        let _ = writeln!(std::io::stderr(), "warning: {warning}");
    }
    Ok(())
}

fn index_all_stores(
    flags: &Flags,
    project: &crate::project::ProjectIdentity,
    database: &Path,
    acc: &mut IndexAccum,
) {
    let home = home_dir();

    // 1. Codex (primary + any embedded OpenClaw agent codex-home stores).
    let mut codex_homes = Vec::new();
    if let Some(explicit) = &flags.codex_home {
        codex_homes.push(explicit.clone());
    } else {
        codex_homes.push(default_codex_home());
        let openclaw_root = flags
            .openclaw_home
            .clone()
            .unwrap_or_else(|| home.join(".openclaw"));
        let agents_dir = openclaw_root.join("agents");
        if let Ok(entries) = std::fs::read_dir(&agents_dir) {
            let mut embedded = Vec::new();
            for entry in entries.flatten() {
                let candidate = entry.path().join("agent").join("codex-home");
                if candidate.join("sessions").symlink_metadata().is_ok() {
                    embedded.push(candidate);
                }
            }
            embedded.sort();
            codex_homes.extend(embedded);
        }
    }
    for codex_home in codex_homes {
        let sentinel = codex_home.join("sessions");
        match probe_store(&codex_home, Some(&sentinel)) {
            StorePresence::Absent => {}
            StorePresence::Unreadable(err) => acc.record_failure("codex", &codex_home, &err),
            StorePresence::Present => match index_codex(&codex_home, project, database) {
                Ok(res) => acc.add(
                    res.indexed,
                    res.deleted,
                    res.unchanged,
                    res.skipped,
                    res.warnings,
                ),
                Err(err) => acc.record_failure("codex", &codex_home, &err.message),
            },
        }
    }

    // 2. OpenClaw
    let openclaw_home = flags
        .openclaw_home
        .clone()
        .unwrap_or_else(|| home.join(".openclaw"));
    let oc_sentinel = openclaw_home.join("agents");
    match probe_store(&openclaw_home, Some(&oc_sentinel)) {
        StorePresence::Absent => {}
        StorePresence::Unreadable(err) => acc.record_failure("openclaw", &openclaw_home, &err),
        StorePresence::Present => match index_openclaw(&openclaw_home, project, database) {
            Ok(res) => acc.add(
                res.indexed,
                res.deleted,
                res.unchanged,
                res.skipped,
                res.warnings,
            ),
            Err(err) if err.code == "missing-store" => {}
            Err(err) => acc.record_failure("openclaw", &openclaw_home, &err.message),
        },
    }

    // 3. Grok
    let grok_home = flags
        .grok_home
        .clone()
        .unwrap_or_else(|| home.join(".grok"));
    let grok_sentinel = grok_home.join("sessions");
    match probe_store(&grok_home, Some(&grok_sentinel)) {
        StorePresence::Absent => {}
        StorePresence::Unreadable(err) => acc.record_failure("grok", &grok_home, &err),
        StorePresence::Present => match index_grok(&grok_home, project, database) {
            Ok(res) => acc.add(
                res.indexed,
                res.deleted,
                res.unchanged,
                res.skipped,
                res.warnings,
            ),
            Err(err) => acc.record_failure("grok", &grok_home, &err.message),
        },
    }

    // 4. Cursor
    let cursor_home = flags
        .cursor_home
        .clone()
        .unwrap_or_else(|| home.join(".cursor"));
    let cursor_sentinel = cursor_home.join("projects");
    match probe_store(&cursor_home, Some(&cursor_sentinel)) {
        StorePresence::Absent => {}
        StorePresence::Unreadable(err) => acc.record_failure("cursor", &cursor_home, &err),
        StorePresence::Present => match index_cursor(&cursor_home, project, database) {
            Ok(res) => acc.add(
                res.indexed,
                res.deleted,
                res.unchanged,
                res.skipped,
                res.warnings,
            ),
            Err(err) if err.message == "No Cursor agent transcripts were found." => {}
            Err(err) => acc.record_failure("cursor", &cursor_home, &err.message),
        },
    }

    // 5. Claude
    let claude_home = flags
        .claude_home
        .clone()
        .unwrap_or_else(|| home.join(".claude"));
    let claude_sentinel = claude_home.join("projects");
    match probe_store(&claude_home, Some(&claude_sentinel)) {
        StorePresence::Absent => {}
        StorePresence::Unreadable(err) => acc.record_failure("claude", &claude_home, &err),
        StorePresence::Present => match index_claude(&claude_home, project, database) {
            Ok(res) => acc.add(
                res.indexed,
                res.deleted,
                res.unchanged,
                res.skipped,
                res.warnings,
            ),
            Err(err) => acc.record_failure("claude", &claude_home, &err.message),
        },
    }

    // 6. OpenCode
    let opencode_home = flags
        .opencode_home
        .clone()
        .unwrap_or_else(default_opencode_home);
    match probe_store(&opencode_home, None) {
        StorePresence::Absent => {}
        StorePresence::Unreadable(err) => acc.record_failure("opencode", &opencode_home, &err),
        StorePresence::Present => match index_opencode(&opencode_home, project, database) {
            Ok(res) => acc.add(
                res.indexed,
                res.deleted,
                res.unchanged,
                res.skipped,
                res.warnings,
            ),
            Err(err) => acc.record_failure("opencode", &opencode_home, &err.message),
        },
    }

    // 7. Antigravity
    let antigravity_homes = if let Some(explicit) = &flags.antigravity_home {
        vec![explicit.clone()]
    } else {
        vec![
            home.join(".gemini").join("antigravity-cli"),
            home.join(".gemini").join("antigravity"),
            home.join(".antigravity"),
        ]
    };
    for ag_home in antigravity_homes {
        let sentinel = ag_home.join("history.jsonl");
        match probe_store(&ag_home, Some(&sentinel)) {
            StorePresence::Absent => {}
            StorePresence::Unreadable(err) => acc.record_failure("antigravity", &ag_home, &err),
            StorePresence::Present => match index_antigravity(&ag_home, project, database) {
                Ok(res) => acc.add(
                    res.indexed,
                    res.deleted,
                    res.unchanged,
                    res.skipped,
                    res.warnings,
                ),
                Err(err) => acc.record_failure("antigravity", &ag_home, &err.message),
            },
        }
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn default_codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| home_dir().join(".codex"))
}

fn default_opencode_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| home_dir().join(".local").join("share"))
        .join("opencode")
}

fn index_json(
    result: &CodexIndexResult,
    failed_stores: &[String],
    embed: Option<&crate::embed::EmbedReport>,
) -> String {
    let mut payload = json!({
        "deleted": result.deleted,
        "failed_stores": failed_stores,
        "indexed": result.indexed,
        "schema_version": 1,
        "unchanged": result.unchanged,
        "skipped": result.skipped,
        "warnings": result.warnings,
    });
    if let Some(report) = embed {
        payload["embed"] = json!({
            "deleted": report.deleted,
            "dims": report.dims,
            "embedded": report.embedded,
            "model": report.model,
            "replaced": report.replaced,
            "skipped": report.skipped,
        });
    }
    compact(&payload)
}

fn stats_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags(args)?;
    let cwd = flags
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let project = resolve_project(&cwd)?;
    let database = index_path(&flags);
    let project_db = open_project_readonly(&database)?;
    let catalog_path = flags.catalog.unwrap_or_else(default_catalog_path);
    let catalog_present = catalog_path.is_file();
    let catalog = if catalog_present {
        Some(open_catalog(&catalog_path)?)
    } else {
        None
    };
    let counted = counts(catalog.as_ref(), &project_db, &project.key)?;
    if flags.json {
        writeln!(stdout, "{}", stats_json(&counted, catalog_present)).map_err(io_error)?;
    } else {
        write!(stdout, "{}", render_counts(&counted, catalog_present)).map_err(io_error)?;
    }
    Ok(())
}

fn graph_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags(args)?;
    let (cwd, project, project_db) = open_work(&flags)?;
    let _ = cwd;
    let options = crate::multiverse::MapOptions {
        width: flags.width.unwrap_or(100) as usize,
        ascii_only: flags.ascii,
        anchor: flags.query.clone(),
        current_handle: flags.current_native_id.clone(),
    };
    if flags.json {
        writeln!(
            stdout,
            "{}",
            crate::multiverse::render_project_map_json(&project_db, &project.key, &options)?
        )
        .map_err(io_error)?;
    } else {
        write!(
            stdout,
            "{}",
            crate::multiverse::render_project_map(&project_db, &project.key, &options)?
        )
        .map_err(io_error)?;
    }
    Ok(())
}

fn demo_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags(args)?;
    let rendered = crate::demo::render_demo(flags.width.unwrap_or(100) as usize, flags.ascii);
    if flags.svg {
        let svg = crate::demo::render_svg(&rendered);
        if let Some(output) = flags.output {
            std::fs::write(&output, svg).map_err(|error| {
                TangError::new(
                    "output",
                    format!("cannot write {}: {error}", output.display()),
                )
            })?;
        } else {
            write!(stdout, "{svg}").map_err(io_error)?;
        }
    } else {
        write!(stdout, "{rendered}").map_err(io_error)?;
    }
    Ok(())
}

fn browse_command(args: &[String], cards_default: bool, stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags(args)?;
    let (_cwd, _project, project_db) = open_work(&flags)?;
    let query = discovery_query(&flags);
    let rows = narrow_discovery(&flags, crate::discovery::browse(&project_db, None, &query)?);
    render_discovery(&flags, cards_default || flags.cards, &rows, stdout)
}

fn search_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags(args)?;
    let (_cwd, _project, project_db) = open_work_mut(&flags)?;
    let query = discovery_query(&flags);
    let rows = narrow_discovery(
        &flags,
        crate::discovery::search_project(&project_db, None, &query)?,
    );
    render_discovery(&flags, false, &rows, stdout)
}

fn render_discovery(
    flags: &Flags,
    cards_default: bool,
    rows: &[crate::discovery::DiscoveryRow],
    stdout: &mut dyn Write,
) -> Result<()> {
    if flags.json {
        let payload: Vec<Value> = rows
            .iter()
            .map(|row| {
                json!({
                    "handle": row.handle,
                    "harness": row.harness,
                    "health": row.health,
                    "native_available": row.native_available,
                    "snippet": row.snippet,
                    "source_id": row.source_id,
                    "directory": row.directory,
                    "title": row.title,
                    "updated_at": row.updated_at,
                })
            })
            .collect();
        writeln!(
            stdout,
            "{}",
            compact(&json!({"results": payload, "schema_version": 1}))
        )
        .map_err(io_error)?;
    } else if (flags.cards || cards_default) && !flags.brief {
        write!(stdout, "{}", crate::cards::render_cards(rows)).map_err(io_error)?;
    } else {
        write!(stdout, "{}", crate::cards::render_brief(rows)).map_err(io_error)?;
    }
    Ok(())
}

fn context_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags_many(args)?;
    let (_cwd, project, project_db) = open_work(&flags)?;
    let tokens = if flags.positionals.is_empty() {
        flags.query.clone().into_iter().collect::<Vec<_>>()
    } else {
        flags.positionals.clone()
    };
    let request = if tokens.first().map(String::as_str) == Some("all") {
        let target = flags
            .into
            .as_deref()
            .or(flags.label.as_deref())
            .ok_or_else(|| {
                TangError::new("invalid-session", "tang context all needs --for HANDLE.")
            })?;
        crate::context_pack::ContextRequest::Ancestors {
            target,
            depth: None,
        }
    } else if tokens.len() == 1 && tokens[0].parse::<u32>().is_ok() {
        let target = flags.into.as_deref().ok_or_else(|| {
            TangError::new(
                "invalid-session",
                "A depth-limited context needs --for HANDLE.",
            )
        })?;
        crate::context_pack::ContextRequest::Ancestors {
            target,
            depth: tokens[0].parse().ok(),
        }
    } else {
        crate::context_pack::ContextRequest::Sessions(&tokens)
    };
    let pack = crate::context_pack::build_pack(&project_db, &project.key, request)?;
    if flags.json {
        writeln!(stdout, "{}", crate::context_pack::render_json(&pack)).map_err(io_error)?;
    } else {
        write!(stdout, "{}", crate::context_pack::render_markdown(&pack)).map_err(io_error)?;
    }
    Ok(())
}

fn title_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let clear = args.iter().any(|arg| arg == "--clear");
    let flags = parse_flags_many(args)?;
    let tokens = if flags.positionals.is_empty() {
        flags.query.clone().into_iter().collect::<Vec<_>>()
    } else {
        flags.positionals.clone()
    };
    let (_cwd, project, mut project_db) = open_work_mut(&flags)?;
    let handle = tokens
        .first()
        .cloned()
        .ok_or_else(|| TangError::new("invalid-session", "A session handle is required."))?;
    let written = if clear {
        crate::titles::clear_title(&mut project_db, &project.key, &handle)?
    } else {
        let title = tokens
            .get(1)
            .cloned()
            .ok_or_else(|| TangError::new("invalid-title", "A title is required."))?;
        crate::titles::set_title(&mut project_db, &project.key, &handle, &title)?
    };
    writeln!(stdout, "Updated title for {written}.").map_err(io_error)?;
    Ok(())
}

fn resume_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags(args)?;
    let (cwd, project, project_db) = open_work(&flags)?;
    let handle = flags
        .query
        .clone()
        .ok_or_else(|| TangError::new("resume-handle-required", "A Tang handle is required."))?;
    let command = crate::resume::plan_resume(&project_db, &project.key, &handle, &cwd)?;
    crate::resume::launch_resume(&command)?;
    writeln!(stdout, "Resumed {handle}.").map_err(io_error)?;
    Ok(())
}

fn doctor_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags(args)?;
    let cwd = flags
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let _project = resolve_project(&cwd)?;
    let database = index_path(&flags);
    let checks = crate::doctor::run_doctor(&database);
    if flags.json {
        writeln!(stdout, "{}", crate::doctor::doctor_json(&checks)).map_err(io_error)?;
    } else {
        write!(stdout, "{}", crate::doctor::render_doctor(&checks)).map_err(io_error)?;
    }
    if crate::doctor::doctor_failed(&checks) {
        return Err(TangError::new("doctor", "Tang is not ready."));
    }
    Ok(())
}

fn continuity_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags(args)?;
    let (cwd, project, project_db) = open_work(&flags)?;
    let report = crate::continuity::continuity(&cwd, &project_db, &project.key)?;
    if flags.json {
        writeln!(stdout, "{}", crate::continuity::continuity_json(&report)).map_err(io_error)?;
    } else {
        write!(stdout, "{}", crate::continuity::render_continuity(&report)).map_err(io_error)?;
    }
    Ok(())
}

fn skill_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    if args.first().map(String::as_str) != Some("install") {
        return Err(TangError::new(
            "unknown-command",
            "Use tang skill install codex, claude, or opencode.",
        ));
    }
    let harness = args
        .get(1)
        .cloned()
        .ok_or_else(|| TangError::new("invalid-harness", "Name the harness to install."))?;
    let flags = parse_flags(&args[2..])?;
    let home = flags
        .cwd
        .clone()
        .or(flags.codex_home.clone())
        .or(flags.claude_home.clone())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let destination = crate::skill_install::install_skill(
        &crate::skill_install::repo_root(),
        &harness,
        &home,
        flags.force,
    )?;
    writeln!(stdout, "Installed {harness} skill at {destination}.").map_err(io_error)?;
    Ok(())
}

fn open_work(
    flags: &Flags,
) -> Result<(
    PathBuf,
    crate::project::ProjectIdentity,
    rusqlite::Connection,
)> {
    let cwd = flags
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let project = resolve_project(&cwd)?;
    let database = index_path(flags);
    let project_db = open_project_readonly(&database)?;
    Ok((cwd, project, project_db))
}

fn open_work_mut(
    flags: &Flags,
) -> Result<(
    PathBuf,
    crate::project::ProjectIdentity,
    rusqlite::Connection,
)> {
    let cwd = flags
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let project = resolve_project(&cwd)?;
    let database = index_path(flags);
    let project_db = crate::join::open_project_readwrite(&database)?;
    Ok((cwd, project, project_db))
}

fn discovery_query(flags: &Flags) -> crate::discovery::DiscoveryQuery<'_> {
    crate::discovery::DiscoveryQuery {
        text: flags.query.as_deref(),
        harness: flags.harness.as_deref(),
        directory: flags.directory.as_deref(),
        model: flags.model.as_deref(),
        url: flags.url.as_deref(),
        include_unavailable: flags.include_unavailable || flags.exclude_current,
        limit: flags.limit.unwrap_or(20),
        sort: flags.sort.as_deref(),
    }
}

fn index_path(flags: &Flags) -> PathBuf {
    flags.database.clone().unwrap_or_else(global_index_path)
}

fn narrow_discovery(
    flags: &Flags,
    rows: Vec<crate::discovery::DiscoveryRow>,
) -> Vec<crate::discovery::DiscoveryRow> {
    rows.into_iter()
        .filter(|row| {
            flags
                .health
                .as_deref()
                .map(|health| row.health.eq_ignore_ascii_case(health.trim()))
                .unwrap_or(true)
        })
        .filter(|row| {
            flags
                .since
                .as_deref()
                .map(|since| row.updated_at.as_str() >= since)
                .unwrap_or(true)
        })
        .filter(|row| {
            flags
                .until
                .as_deref()
                .map(|until| row.updated_at.as_str() <= until)
                .unwrap_or(true)
        })
        .filter(|row| {
            if flags.exclude_current {
                flags
                    .current_native_id
                    .as_deref()
                    .map(|native_id| !row.source_id.contains(native_id))
                    .unwrap_or(true)
            } else {
                true
            }
        })
        .collect()
}

fn stats_json(counts: &crate::stats::Counts, catalog_present: bool) -> String {
    let harness = serde_json::Map::from_iter(
        counts
            .by_harness
            .iter()
            .map(|(key, value)| (key.clone(), json!(value))),
    );
    let category = serde_json::Map::from_iter(
        counts
            .by_category
            .iter()
            .map(|(key, value)| (key.clone(), json!(value))),
    );
    let label = serde_json::Map::from_iter(
        counts
            .by_label
            .iter()
            .map(|(key, value)| (key.clone(), json!(value))),
    );
    compact(&json!({
        "catalog_present": catalog_present,
        "categories": category,
        "components": counts.components,
        "edges": counts.edges,
        "graph_sessions": counts.graph_sessions,
        "harnesses": harness,
        "labels": label,
        "projects": counts.projects,
        "schema_version": 1,
        "sessions": counts.sessions,
    }))
}

fn catalog_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    if args.first().map(String::as_str) != Some("sync") {
        return Err(TangError::new("unknown-command", "Use tang catalog sync."));
    }
    let flags = parse_flags(&args[1..])?;
    let cwd = flags
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let project = resolve_project(&cwd)?;
    let database = index_path(&flags);
    let project_db = open_project_readonly(&database)?;
    let catalog_path = flags.catalog.unwrap_or_else(default_catalog_path);
    let mut catalog = open_catalog(&catalog_path)?;
    let result = sync_project(
        &mut catalog,
        &project_db,
        &project.key,
        &project.display_name,
        &database,
        &rfc3339_now(),
    )?;
    if flags.json {
        writeln!(stdout, "{}", sync_json(&result)).map_err(io_error)?;
    } else {
        writeln!(
            stdout,
            "Catalog sync upserted {}, removed {}, skipped {}.",
            result.upserted, result.removed, result.skipped
        )
        .map_err(io_error)?;
    }
    for warning in &result.warnings {
        let _ = writeln!(std::io::stderr(), "warning: {warning}");
    }
    Ok(())
}

fn recall_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_recall_flags(args)?;
    if flags.query.as_deref().unwrap_or("").trim().is_empty()
        && flags.label.is_none()
        && flags.category.is_none()
        && flags.harness.is_none()
        && flags.model.is_none()
        && flags.url.is_none()
    {
        return Err(TangError::new(
            "empty-query",
            "Provide a query or a label, category, harness, model, or url filter.",
        ));
    }
    let sort = crate::discovery::SortMode::parse_opt(flags.sort.as_deref())?;
    let query = flags.query.clone().unwrap_or_default();
    let limit = flags.limit.unwrap_or(20);
    if flags.hybrid {
        return recall_hybrid(&flags, &query, limit, sort, stdout);
    }
    if flags.label.is_none() && flags.category.is_none() {
        let database = index_path(&flags);
        if !database.is_file() {
            return Err(TangError::new(
                "index-required",
                "Tang has no global index. Run tang index.",
            ));
        }
        let index = open_project_readonly(&database)?;
        let hits = crate::discovery::recall_index_filtered(
            &index,
            Some(query.as_str()).filter(|value| !value.trim().is_empty()),
            &crate::discovery::IndexRecallFilter {
                harness: flags.harness.as_deref(),
                model: flags.model.as_deref(),
                url: flags.url.as_deref(),
            },
            limit,
            sort,
        )?;
        if flags.json {
            let results: Vec<Value> = hits
                .iter()
                .map(|hit| {
                    json!({
                        "catalog_handle": hit.handle,
                        "category": "other",
                        "directory": hit.directory,
                        "harness": hit.harness,
                        "labels": [],
                        "project_display": hit.directory,
                        "project_handle": hit.handle,
                        "source_id": hit.source_id,
                        "summary": hit.summary,
                        "title": hit.title,
                    })
                })
                .collect();
            writeln!(
                stdout,
                "{}",
                compact(&json!({
                    "query": flags.query,
                    "result_count": results.len(),
                    "results": results,
                    "schema_version": 1,
                }))
            )
            .map_err(io_error)?;
        } else if hits.is_empty() {
            writeln!(stdout, "No matching sessions.").map_err(io_error)?;
        } else {
            for hit in &hits {
                writeln!(stdout, "{}\t{}\t{}", hit.handle, hit.harness, hit.title)
                    .map_err(io_error)?;
            }
        }
        return Ok(());
    }
    let catalog_path = flags.catalog.clone().unwrap_or_else(default_catalog_path);
    if !catalog_path.is_file() {
        return Err(TangError::new(
            "catalog-missing",
            "Tang has no global catalog; run tang catalog sync.",
        ));
    }
    let catalog = open_catalog(&catalog_path)?;
    let recall_query = RecallQuery {
        text: Some(query.as_str()).filter(|value| !value.is_empty()),
        label: flags.label.as_deref(),
        category: flags.category.as_deref(),
        harness: flags.harness.as_deref(),
        limit,
        include_unavailable: flags.include_unavailable,
        sort: flags.sort.as_deref(),
    };
    let hits = if flags.model.is_some() || flags.url.is_some() {
        let candidates = crate::catalog::recall_with_candidate_cap(
            &catalog,
            &recall_query,
            crate::catalog::CATALOG_METADATA_CANDIDATE_CAP,
        )?;
        let database = index_path(&flags);
        let mut filtered = Vec::with_capacity(usize::try_from(limit).unwrap_or(20));
        if database.is_file() {
            let index = open_project_readonly(&database)?;
            let max_hits = usize::try_from(limit).unwrap_or(0);
            for hit in candidates {
                if filtered.len() >= max_hits {
                    break;
                }
                if crate::discovery::matches_metadata_filters(
                    &index,
                    &hit.source_id,
                    flags.model.as_deref(),
                    flags.url.as_deref(),
                )? {
                    filtered.push(hit);
                }
            }
        }
        filtered
    } else {
        recall(&catalog, &recall_query)?
    };
    if flags.json {
        writeln!(stdout, "{}", recall_json(flags.query.as_deref(), &hits)).map_err(io_error)?;
    } else if hits.is_empty() {
        writeln!(stdout, "No matching sessions.").map_err(io_error)?;
    } else {
        for hit in &hits {
            writeln!(
                stdout,
                "{}\t{}\t{}\t{}\t{}\t{}",
                hit.catalog_handle,
                hit.harness,
                hit.category,
                hit.labels.join(","),
                hit.project_display,
                hit.title.as_deref().unwrap_or("")
            )
            .map_err(io_error)?;
        }
    }
    Ok(())
}

fn recall_hybrid(
    flags: &Flags,
    query: &str,
    limit: i64,
    sort: crate::discovery::SortMode,
    stdout: &mut dyn Write,
) -> Result<()> {
    if matches!(sort, crate::discovery::SortMode::Recent) {
        return Err(TangError::new(
            "hybrid-sort-conflict",
            "--hybrid ranks by fused score only and cannot be combined with --sort recent.",
        ));
    }
    if flags.model.is_some() || flags.url.is_some() {
        return Err(TangError::new(
            "invalid-argument",
            "--hybrid cannot be combined with --model or --url.",
        ));
    }
    if flags.label.is_some() || flags.category.is_some() || flags.harness.is_some() {
        return Err(TangError::new(
            "invalid-argument",
            "--hybrid searches the project index and cannot be combined with --label, --category, or --harness.",
        ));
    }
    let database = index_path(flags);
    if !database.is_file() {
        return Err(TangError::new(
            "index-required",
            "Tang has no global index. Run tang index.",
        ));
    }
    let index = open_project_readonly(&database)?;
    let model = flags
        .embed_model
        .clone()
        .unwrap_or_else(|| crate::embed::DEFAULT_EMBED_MODEL.to_string());
    // Missing embeddings must fail before any socket is opened.
    if !crate::embed::has_current_embeddings(&index, &model)? {
        return Err(TangError::new(
            "embeddings-required",
            "No current embeddings for this model. Run tang index --embed. Hybrid recall does not fall back to FTS.",
        ));
    }
    let endpoint = crate::embed::parse_loopback_endpoint(
        flags
            .embed_endpoint
            .as_deref()
            .unwrap_or(crate::embed::DEFAULT_EMBED_ENDPOINT),
    )?;
    let embedder = crate::embed::OllamaEmbedder::new(endpoint, model.clone());
    let hits = crate::embed::hybrid_recall(&index, query, limit, &model, &embedder)?;
    if flags.json {
        let results: Vec<Value> = hits
            .iter()
            .map(|hit| {
                json!({
                    "catalog_handle": hit.handle,
                    "category": "other",
                    "directory": hit.directory,
                    "harness": hit.harness,
                    "labels": [],
                    "project_display": hit.directory,
                    "project_handle": hit.handle,
                    "source_id": hit.source_id,
                    "summary": hit.summary,
                    "title": hit.title,
                })
            })
            .collect();
        writeln!(
            stdout,
            "{}",
            compact(&json!({
                "query": flags.query,
                "result_count": results.len(),
                "results": results,
                "schema_version": 1,
            }))
        )
        .map_err(io_error)?;
    } else if hits.is_empty() {
        writeln!(stdout, "No matching sessions.").map_err(io_error)?;
    } else {
        for hit in &hits {
            writeln!(stdout, "{}\t{}\t{}", hit.handle, hit.harness, hit.title).map_err(io_error)?;
        }
    }
    Ok(())
}

struct Flags {
    catalog: Option<PathBuf>,
    database: Option<PathBuf>,
    cwd: Option<PathBuf>,
    query: Option<String>,
    json: bool,
    harness: Option<String>,
    model: Option<String>,
    url: Option<String>,
    limit: Option<i64>,
    sort: Option<String>,
    include_unavailable: bool,
    label: Option<String>,
    directory: Option<String>,
    category: Option<String>,
    sources: Vec<String>,
    into: Option<String>,
    yes: bool,
    all: bool,
    codex_home: Option<PathBuf>,
    grok_home: Option<PathBuf>,
    opencode_home: Option<PathBuf>,
    cursor_home: Option<PathBuf>,
    claude_home: Option<PathBuf>,
    antigravity_home: Option<PathBuf>,
    openclaw_home: Option<PathBuf>,
    since: Option<String>,
    until: Option<String>,
    health: Option<String>,
    cards: bool,
    brief: bool,
    ascii: bool,
    svg: bool,
    output: Option<PathBuf>,
    width: Option<i64>,
    current: bool,
    current_native_id: Option<String>,
    exclude_current: bool,
    force: bool,
    clear: bool,
    embed: bool,
    hybrid: bool,
    embed_endpoint: Option<String>,
    embed_model: Option<String>,
    positionals: Vec<String>,
}

enum EmbedFlagPolicy {
    Forbid,
    Index,
    Recall,
}

fn parse_flags(args: &[String]) -> Result<Flags> {
    parse_flags_mode(args, true, false, EmbedFlagPolicy::Forbid)
}

fn parse_index_flags(args: &[String]) -> Result<Flags> {
    parse_flags_mode(args, true, false, EmbedFlagPolicy::Index)
}

fn parse_recall_flags(args: &[String]) -> Result<Flags> {
    parse_flags_mode(args, true, false, EmbedFlagPolicy::Recall)
}

fn parse_flags_with(args: &[String], allow_positional: bool) -> Result<Flags> {
    parse_flags_mode(args, allow_positional, false, EmbedFlagPolicy::Forbid)
}

fn parse_flags_many(args: &[String]) -> Result<Flags> {
    parse_flags_mode(args, true, true, EmbedFlagPolicy::Forbid)
}

fn parse_flags_mode(
    args: &[String],
    allow_positional: bool,
    allow_many: bool,
    embed_policy: EmbedFlagPolicy,
) -> Result<Flags> {
    let mut flags = Flags {
        catalog: None,
        database: None,
        cwd: None,
        query: None,
        json: false,
        harness: None,
        model: None,
        url: None,
        limit: None,
        sort: None,
        include_unavailable: false,
        label: None,
        directory: None,
        category: None,
        sources: Vec::new(),
        into: None,
        yes: false,
        all: false,
        codex_home: None,
        grok_home: None,
        opencode_home: None,
        cursor_home: None,
        claude_home: None,
        antigravity_home: None,
        openclaw_home: None,
        since: None,
        until: None,
        health: None,
        cards: false,
        brief: false,
        ascii: false,
        svg: false,
        output: None,
        width: None,
        current: false,
        current_native_id: None,
        exclude_current: false,
        force: false,
        clear: false,
        embed: false,
        hybrid: false,
        embed_endpoint: None,
        embed_model: None,
        positionals: Vec::new(),
    };
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--json" {
            flags.json = true;
        } else if arg == "--include-unavailable" {
            flags.include_unavailable = true;
        } else if arg == "--yes" {
            flags.yes = true;
        } else if arg == "--all" {
            flags.all = true;
        } else if arg == "--cards" {
            flags.cards = true;
        } else if arg == "--brief" {
            flags.brief = true;
        } else if arg == "--ascii" {
            flags.ascii = true;
        } else if arg == "--svg" {
            flags.svg = true;
        } else if arg == "--current" {
            flags.current = true;
        } else if arg == "--exclude-current" {
            flags.exclude_current = true;
        } else if arg == "--force" {
            flags.force = true;
        } else if arg == "--clear" {
            flags.clear = true;
        } else if arg == "--embed" {
            flags.embed = true;
        } else if arg == "--hybrid" {
            flags.hybrid = true;
        } else if let Some(value) = flag_value(args, &mut index, "--embed-endpoint")? {
            flags.embed_endpoint = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--embed-model")? {
            flags.embed_model = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--codex-home")? {
            flags.codex_home = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--grok-home")? {
            flags.grok_home = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--opencode-home")? {
            flags.opencode_home = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--cursor-home")? {
            flags.cursor_home = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--claude-home")? {
            flags.claude_home = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--antigravity-home")? {
            flags.antigravity_home = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--openclaw-home")? {
            flags.openclaw_home = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--catalog")? {
            flags.catalog = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--database")? {
            flags.database = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--cwd")? {
            flags.cwd = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--harness")? {
            flags.harness = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--model")? {
            flags.model = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--url")? {
            flags.url = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--from")? {
            flags.sources.push(value);
        } else if let Some(value) = flag_value(args, &mut index, "--into")? {
            flags.into = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--to")? {
            flags.into = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--for")? {
            flags.into = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--health")? {
            flags.health = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--since")? {
            flags.since = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--until")? {
            flags.until = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--output")? {
            flags.output = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--width")? {
            let parsed: i64 = value
                .parse()
                .map_err(|_| TangError::new("invalid-argument", "--width needs an integer."))?;
            if !(1..=1_000).contains(&parsed) {
                return Err(TangError::new(
                    "invalid-argument",
                    "--width must be between 1 and 1000.",
                ));
            }
            flags.width = Some(parsed);
        } else if let Some(value) = flag_value(args, &mut index, "--current-native-id")? {
            flags.current_native_id = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--label")? {
            flags.label = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--directory")? {
            flags.directory = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--category")? {
            flags.category = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--sort")? {
            let _ = crate::discovery::SortMode::parse(&value)?;
            flags.sort = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--limit")? {
            let parsed: i64 = value.parse().map_err(|_| {
                TangError::new("invalid-limit", "Recall limit must be between 1 and 100.")
            })?;
            flags.limit = Some(parsed);
        } else if arg.starts_with('-') {
            return Err(TangError::new(
                "unknown-flag",
                format!("Unknown flag {arg}."),
            ));
        } else if !allow_positional || (flags.query.is_some() && !allow_many) {
            return Err(TangError::new(
                "unexpected-argument",
                format!("Unexpected argument {arg}."),
            ));
        } else {
            flags.positionals.push(arg.clone());
            if flags.query.is_none() {
                flags.query = Some(arg.clone());
            }
        }
        index += 1;
    }
    enforce_embed_policy(&flags, embed_policy)?;
    Ok(flags)
}

fn enforce_embed_policy(flags: &Flags, policy: EmbedFlagPolicy) -> Result<()> {
    match policy {
        EmbedFlagPolicy::Forbid => {
            if flags.embed
                || flags.hybrid
                || flags.embed_endpoint.is_some()
                || flags.embed_model.is_some()
            {
                return Err(TangError::new(
                    "invalid-argument",
                    "Use tang index --embed or tang recall --hybrid for embedding features.",
                ));
            }
        }
        EmbedFlagPolicy::Index => {
            if flags.hybrid {
                return Err(TangError::new(
                    "invalid-argument",
                    "--hybrid is only valid on tang recall.",
                ));
            }
            if !flags.embed && (flags.embed_endpoint.is_some() || flags.embed_model.is_some()) {
                return Err(TangError::new(
                    "invalid-argument",
                    "--embed-endpoint and --embed-model require --embed.",
                ));
            }
        }
        EmbedFlagPolicy::Recall => {
            if flags.embed {
                return Err(TangError::new(
                    "invalid-argument",
                    "--embed is only valid on tang index.",
                ));
            }
            if !flags.hybrid && (flags.embed_endpoint.is_some() || flags.embed_model.is_some()) {
                return Err(TangError::new(
                    "invalid-argument",
                    "--embed-endpoint and --embed-model require --hybrid.",
                ));
            }
        }
    }
    Ok(())
}

fn flag_value(args: &[String], index: &mut usize, name: &str) -> Result<Option<String>> {
    if args[*index] != name {
        return Ok(None);
    }
    let value = args
        .get(*index + 1)
        .cloned()
        .ok_or_else(|| TangError::new("invalid-argument", format!("{name} needs a value.")))?;
    *index += 1;
    Ok(Some(value))
}

fn sync_json(result: &SyncResult) -> String {
    compact(&json!({
        "removed": result.removed,
        "schema_version": 1,
        "skipped": result.skipped,
        "upserted": result.upserted,
        "warnings": result.warnings,
    }))
}

fn join_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags_with(args, false)?;
    let target = if flags.current {
        let native_id = flags.current_native_id.clone().ok_or_else(|| {
            TangError::new(
                "invalid-session",
                "tang join --current needs --current-native-id.",
            )
        })?;
        let (_cwd, project, project_db) = open_work(&flags)?;
        project_db
            .query_row(
                "SELECT session_handle FROM sessions
                 WHERE project_key = ?1 AND adapter = 'codex' AND native_id = ?2",
                rusqlite::params![project.key, native_id],
                |row| row.get::<_, String>(0),
            )
            .map_err(|_| {
                TangError::new(
                    "not-in-project",
                    "The current Codex session is not indexed in this project.",
                )
            })?
    } else {
        flags
            .into
            .clone()
            .ok_or_else(|| TangError::new("invalid-session", "tang join needs --into HANDLE."))?
    };
    let catalog_path = flags.catalog.unwrap_or_else(default_catalog_path);
    if !catalog_path.is_file() {
        return Err(TangError::new(
            "catalog-missing",
            "Tang has no global catalog; run tang catalog sync.",
        ));
    }
    let catalog = open_catalog(&catalog_path)?;
    let plan = resolve_join(&catalog, &flags.sources, &target)?;
    drop(catalog);
    let mut project_db = open_project_readwrite(&plan.database_path)?;
    let result = link_plan(&mut project_db, &plan, &rfc3339_now())?;
    if flags.json {
        writeln!(
            stdout,
            "{}",
            compact(&json!({
                "existing": result.existing,
                "inserted": result.inserted,
                "schema_version": 1,
                "source_handles": plan.source_handles,
                "source_ids": result.source_ids,
                "target_handle": plan.target_handle,
                "target_id": result.target_id,
            }))
        )
        .map_err(io_error)?;
    } else {
        writeln!(
            stdout,
            "Linked {} to {}; inserted {}, existing {}.",
            plan.source_handles.join(", "),
            plan.target_handle,
            result.inserted,
            result.existing
        )
        .map_err(io_error)?;
    }
    Ok(())
}

fn purge_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_flags(args)?;
    if !flags.all {
        return Err(TangError::new(
            "invalid-argument",
            "purge currently requires --all.",
        ));
    }
    if !flags.yes {
        return Err(TangError::new(
            "invalid-argument",
            "non-interactive purge requires --yes.",
        ));
    }
    let cwd = flags
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let project = resolve_project(&cwd)?;
    let catalog_path = flags.catalog.clone().unwrap_or_else(default_catalog_path);
    let removed = forget_project(&catalog_path, &project.key)?;
    let database = index_path(&flags);
    let project_removed = if database.is_file() {
        let mut project_db = crate::join::open_project_readwrite(&database)?;
        crate::project_purge::purge_project(&mut project_db, &project.key)?
    } else {
        (0, 0, 0)
    };
    let mut message = format!(
        "Removed {removed} catalog rows and {} sessions for {} from the global index. Other projects in that index were left in place. Native harness logs were not modified.",
        project_removed.0, project.display_name
    );
    if removed == 0 {
        message = format!(
            "Removed 0 global catalog rows for {}. Native harness logs were not modified.",
            project.display_name
        );
    }
    writeln!(stdout, "{message}").map_err(io_error)?;
    Ok(())
}

fn label_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let action = args.first().map(String::as_str).unwrap_or("");
    if action != "add" && action != "remove" {
        return Err(TangError::new(
            "unknown-command",
            "Use tang label add or tang label remove.",
        ));
    }
    let session = args
        .get(1)
        .cloned()
        .ok_or_else(|| TangError::new("invalid-session", "A catalog handle is required."))?;
    let label = args
        .get(2)
        .cloned()
        .ok_or_else(|| TangError::new("invalid-label", "A label is required."))?;
    let flags = parse_flags(&args[3..])?;
    let catalog_explicit = flags.catalog.is_some();
    let catalog_path = flags.catalog.clone().unwrap_or_else(default_catalog_path);
    if !catalog_path.is_file() {
        return Err(TangError::new(
            "catalog-missing",
            "Tang has no global catalog; run tang catalog sync.",
        ));
    }
    let mut catalog = open_catalog(&catalog_path)?;
    let stamp = rfc3339_now();
    let handle = if action == "add" {
        add_label(&mut catalog, &session, &label, &stamp)?
    } else {
        remove_label(&mut catalog, &session, &label)?
    };
    if let Some((source_id, recorded_db)) = crate::catalog::session_index_target(&catalog, &handle)?
    {
        let target_index = if let Some(explicit_db) = flags.database.as_ref() {
            explicit_db.is_file().then(|| explicit_db.clone())
        } else {
            let recorded = PathBuf::from(&recorded_db);
            if !recorded_db.is_empty() && recorded.is_file() {
                Some(recorded)
            } else if !catalog_explicit {
                let global = global_index_path();
                global.is_file().then_some(global)
            } else {
                None
            }
        };
        if let Some(index_db_path) = target_index {
            let normalized = crate::catalog::normalize_label(&label)?;
            crate::index_store::sync_session_label(
                &index_db_path,
                &source_id,
                &normalized,
                action == "add",
                &stamp,
            )?;
        }
    }
    let verb = if action == "add" {
        "Attached"
    } else {
        "Removed"
    };
    writeln!(stdout, "{verb} {label} on {handle}.").map_err(io_error)?;
    Ok(())
}

fn recall_json(query: Option<&str>, hits: &[RecallHit]) -> String {
    let results: Vec<Value> = hits
        .iter()
        .map(|hit| {
            json!({
                "catalog_handle": hit.catalog_handle,
                "category": hit.category,
                "harness": hit.harness,
                "health": hit.health,
                "labels": hit.labels,
                "native_available": hit.native_available,
                "project_display": hit.project_display,
                "project_handle": hit.project_handle,
                "snippet": hit.snippet,
                "source_id": hit.source_id,
                "summary": hit.summary,
                "title": hit.title,
                "updated_at": hit.updated_at,
            })
        })
        .collect();
    compact(&json!({
        "query": query,
        "result_count": hits.len(),
        "results": results,
        "schema_version": 1,
    }))
}

const ROOM_HELP: &str = "\
Tang room commands (cross-project, cross-harness topic bundles)

Usage:
  tang room add ROOM TARGET... [--description TEXT] [--database PATH] [--json]
  tang room remove ROOM TARGET... [--database PATH] [--json]
  tang room list [--database PATH] [--json]
  tang room show ROOM [--database PATH] [--json]
  tang room --suggest [--limit N] [--min-cosine F] [--max-clusters N] [--embed-model MODEL] [--database PATH] [--json]

Notes:
  - Targets accept a globally unique source_id, project-qualified <wing>/<HANDLE>, or unambiguous bare HANDLE.
  - Rooms are many-to-many topic groupings and never create continuation_edges.
  - `tang room --suggest` is strictly read-only. It proposes room tags from
    centroids, flags members that drift, and lists bounded emerging clusters.
    It does not insert, update, or delete rows, and it does not call Ollama.
  - Suggest bounds: --limit N (1..=100, default 10 per room), --min-cosine F
    (0.0..=1.0, default 0.72), --max-clusters N (0..=50, default 10).
";

const EXPORT_HELP: &str = "\
Tang export commands

Usage:
  tang export bundle (ROOM | --sources TARGET...) [--prompts-only] [--first-prompt] [--out PATH] [--force] [--database PATH] [--json]

Notes:
  - Emits a deterministic, envelope-stripped, redacted Markdown source bundle with Recreation Metadata.
  - --prompts-only keeps only user-turn excerpts and strips assistant chatter.
  - --first-prompt implies --prompts-only and keeps only the first user prompt per source (falling back to session_metadata.first_prompt if needed).
  - Refuses symlink targets and symlinked ancestor directories when writing to --out, and refuses to overwrite existing files unless --force is passed.
";

const RECIPE_HELP: &str = "\
Tang recipe command (copy-ready Recreation Cards)

Usage:
  tang recipe (ROOM | --sources TARGET... | TARGET...) [--out PATH] [--force] [--database PATH] [--json]

Notes:
  - Accepts an existing Room name, --sources TARGET..., or direct positional session target(s) (handle, <wing>/<HANDLE>, or source_id).
  - A single positional argument matching an existing Room resolves to that Room first; pass --sources TARGET... to force session-handle resolution.
  - Emits copy-ready Markdown Recreation Cards (models, git state, verbatim redacted opening prompt plus any #prompt/#benchmark-prompt turns, attachments, sanitized URLs, tokens/cost) or structured JSON (schema_version: 1).
  - Refuses symlink targets and symlinked ancestor directories when writing to --out, and refuses to overwrite existing files unless --force is passed.
";

const WIKI_HELP: &str = "\
Tang wiki commands

Usage:
  tang wiki init [--dir PATH | --openclaw | --standalone] [--mode karpathy|obsidian] [--config PATH] [--json]
  tang wiki sync [--wiki DIR] [--database PATH] [--config PATH] [--json]
  tang wiki queue [--wiki DIR] [--database PATH] [--config PATH] [--limit N] [--project WING] [--json]
  tang wiki lint [--wiki DIR] [--mode karpathy|obsidian] [--strict-orphans] [--database PATH] [--config PATH] [--json]
  tang wiki draft (ROOM | --sources TARGET...) [--title TITLE] [--out PATH] [--wiki DIR] [--force] [--database PATH] [--json]

Notes:
  - `tang wiki sync` and `tang wiki lint` are strictly read-only on wiki Markdown files.
  - `tang wiki draft` emits deterministic status: draft Markdown with verified tang_sources frontmatter.
  - `tang wiki init` updates [wiki] in ~/.tang/config.toml while preserving [project_aliases].
";

#[derive(Default)]
struct WikiFlags {
    dir: Option<PathBuf>,
    wiki: Option<PathBuf>,
    openclaw: bool,
    openclaw_home: Option<PathBuf>,
    standalone: bool,
    mode: Option<crate::config::WikiMode>,
    config: Option<PathBuf>,
    database: Option<PathBuf>,
    limit: Option<usize>,
    project: Option<String>,
    strict_orphans: bool,
    json: bool,
    help: bool,
}

fn parse_wiki_flags(args: &[String]) -> Result<WikiFlags> {
    let mut flags = WikiFlags::default();
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--json" {
            flags.json = true;
        } else if arg == "--openclaw" {
            flags.openclaw = true;
        } else if arg == "--standalone" {
            flags.standalone = true;
        } else if arg == "--strict-orphans" {
            flags.strict_orphans = true;
        } else if arg == "--help" || arg == "-h" {
            flags.help = true;
        } else if let Some(value) = flag_value(args, &mut index, "--dir")? {
            flags.dir = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--wiki")? {
            flags.wiki = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--openclaw-home")? {
            flags.openclaw_home = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--mode")? {
            flags.mode = Some(crate::config::WikiMode::parse(&value)?);
        } else if let Some(value) = flag_value(args, &mut index, "--config")? {
            flags.config = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--database")? {
            flags.database = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--project")? {
            flags.project = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--limit")? {
            let parsed: usize = value.parse().map_err(|_| {
                TangError::new("invalid-limit", "--limit must be a positive integer.")
            })?;
            if parsed == 0 {
                return Err(TangError::new(
                    "invalid-limit",
                    "--limit must be at least 1.",
                ));
            }
            flags.limit = Some(parsed);
        } else if arg.starts_with('-') {
            return Err(TangError::new(
                "unknown-flag",
                format!("Unknown flag {arg}."),
            ));
        } else {
            return Err(TangError::new(
                "unexpected-argument",
                format!("Unexpected argument {arg}."),
            ));
        }
        index += 1;
    }
    Ok(flags)
}

fn wiki_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let Some(sub) = args.first().map(String::as_str) else {
        writeln!(stdout, "{WIKI_HELP}").map_err(io_error)?;
        return Ok(());
    };
    match sub {
        "--help" | "-h" | "help" => {
            writeln!(stdout, "{WIKI_HELP}").map_err(io_error)?;
            Ok(())
        }
        "init" => wiki_init_command(&args[1..], stdout),
        "sync" => wiki_sync_command(&args[1..], stdout),
        "queue" => wiki_queue_command(&args[1..], stdout),
        "lint" => wiki_lint_command(&args[1..], stdout),
        "draft" => wiki_draft_command(&args[1..], stdout),
        other => Err(TangError::new(
            "unknown-command",
            format!("Unknown wiki subcommand '{other}'. Use tang wiki init|sync|queue|lint|draft."),
        )),
    }
}

fn wiki_init_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    use std::io::IsTerminal;

    let flags = parse_wiki_flags(args)?;
    if flags.help {
        writeln!(stdout, "{WIKI_HELP}").map_err(io_error)?;
        return Ok(());
    }
    if flags.dir.is_some() && flags.wiki.is_some() {
        return Err(TangError::new(
            "invalid-argument",
            "Specify either --dir or --wiki, not both.",
        ));
    }
    let dir_arg = flags.dir.or(flags.wiki);
    if flags.openclaw && (flags.standalone || dir_arg.is_some()) {
        return Err(TangError::new(
            "invalid-argument",
            "--openclaw cannot be combined with --standalone or --dir.",
        ));
    }

    let config_path = flags.config.unwrap_or_else(crate::config::config_path);

    let (target, mode) = if flags.openclaw {
        (
            crate::wiki::WikiInitTarget::OpenClaw {
                openclaw_home: flags.openclaw_home,
            },
            flags.mode.unwrap_or_default(),
        )
    } else if flags.standalone {
        (
            crate::wiki::WikiInitTarget::Standalone(dir_arg),
            flags.mode.unwrap_or_default(),
        )
    } else if let Some(existing_dir) = dir_arg {
        (
            crate::wiki::WikiInitTarget::Existing(existing_dir),
            flags.mode.unwrap_or_default(),
        )
    } else if std::io::stdin().is_terminal() {
        let stdin = std::io::stdin();
        let mut reader = stdin.lock();
        let mut stderr = std::io::stderr();
        crate::wiki::prompt_wiki_init(&mut reader, &mut stderr, &home_dir(), flags.mode)?
    } else {
        return Err(TangError::new(
            "invalid-argument",
            "Non-interactive `tang wiki init` requires one of --dir <PATH>, --openclaw, or --standalone.",
        ));
    };

    let result = crate::wiki::init_wiki(&crate::wiki::WikiInitOptions {
        target,
        mode,
        config_path,
    })?;

    if flags.json {
        writeln!(stdout, "{}", crate::wiki::init_json(&result)).map_err(io_error)?;
    } else {
        write!(stdout, "{}", crate::wiki::render_init(&result)).map_err(io_error)?;
    }
    Ok(())
}

fn wiki_sync_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_wiki_flags(args)?;
    if flags.help {
        writeln!(stdout, "{WIKI_HELP}").map_err(io_error)?;
        return Ok(());
    }
    let cfg_path = flags.config.unwrap_or_else(crate::config::config_path);
    let config = crate::config::load_config_from(&cfg_path);
    let override_dir = flags.wiki.or(flags.dir);
    let wiki_dir = crate::wiki::resolve_wiki_dir(override_dir.as_deref(), &config)?;
    let database = flags.database.unwrap_or_else(global_index_path);

    let report = crate::wiki::sync_wiki(&wiki_dir, &database)?;
    if flags.json {
        writeln!(stdout, "{}", crate::wiki::sync_json(&report)).map_err(io_error)?;
    } else {
        write!(stdout, "{}", crate::wiki::render_sync(&report)).map_err(io_error)?;
    }
    Ok(())
}

fn wiki_queue_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_wiki_flags(args)?;
    if flags.help {
        writeln!(stdout, "{WIKI_HELP}").map_err(io_error)?;
        return Ok(());
    }
    let cfg_path = flags.config.unwrap_or_else(crate::config::config_path);
    let config = crate::config::load_config_from(&cfg_path);
    let wiki_dir = flags
        .wiki
        .or(flags.dir)
        .or(config.wiki.dir)
        .map(|p| crate::config::expand_tilde(&p));
    let database = flags.database.unwrap_or_else(global_index_path);

    let report =
        crate::wiki::wiki_queue(&database, wiki_dir, flags.limit, flags.project.as_deref())?;
    if flags.json {
        writeln!(stdout, "{}", crate::wiki::queue_json(&report)).map_err(io_error)?;
    } else {
        write!(stdout, "{}", crate::wiki::render_queue(&report)).map_err(io_error)?;
    }
    Ok(())
}

fn wiki_lint_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_wiki_flags(args)?;
    if flags.help {
        writeln!(stdout, "{WIKI_HELP}").map_err(io_error)?;
        return Ok(());
    }
    let cfg_path = flags.config.unwrap_or_else(crate::config::config_path);
    let config = crate::config::load_config_from(&cfg_path);
    let override_dir = flags.wiki.or(flags.dir);
    let wiki_dir = crate::wiki::resolve_wiki_dir(override_dir.as_deref(), &config)?;
    let mode = crate::wiki::resolve_wiki_mode(flags.mode, &config);
    let database_explicit = flags.database.is_some();
    let database_path = flags.database.unwrap_or_else(global_index_path);

    let report = crate::wiki::lint_wiki(&crate::wiki::WikiLintOptions {
        wiki_dir,
        mode,
        strict_orphans: flags.strict_orphans,
        database_path,
        database_explicit,
    })?;
    if flags.json {
        writeln!(stdout, "{}", crate::wiki::lint_json(&report)).map_err(io_error)?;
    } else {
        write!(stdout, "{}", crate::wiki::render_lint(&report)).map_err(io_error)?;
    }
    if crate::wiki::lint_failed(&report) {
        return Err(TangError::new(
            "wiki-lint",
            format!("Wiki lint found {} error(s).", report.error_count),
        ));
    }
    Ok(())
}

#[derive(Default)]
struct RoomFlags {
    database: Option<PathBuf>,
    description: Option<String>,
    embed_model: Option<String>,
    limit: Option<usize>,
    min_cosine: Option<f32>,
    max_clusters: Option<usize>,
    json: bool,
    help: bool,
    positionals: Vec<String>,
}

fn reject_room_suggest_flags(flags: &RoomFlags) -> Result<()> {
    if flags.embed_model.is_some() {
        return Err(TangError::new(
            "invalid-argument",
            "--embed-model is only valid with tang room --suggest.",
        ));
    }
    if flags.limit.is_some() {
        return Err(TangError::new(
            "invalid-argument",
            "--limit is only valid with tang room --suggest.",
        ));
    }
    if flags.min_cosine.is_some() {
        return Err(TangError::new(
            "invalid-argument",
            "--min-cosine is only valid with tang room --suggest.",
        ));
    }
    if flags.max_clusters.is_some() {
        return Err(TangError::new(
            "invalid-argument",
            "--max-clusters is only valid with tang room --suggest.",
        ));
    }
    Ok(())
}

fn parse_room_flags(args: &[String]) -> Result<RoomFlags> {
    let mut flags = RoomFlags::default();
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--json" {
            flags.json = true;
        } else if arg == "--help" || arg == "-h" {
            flags.help = true;
        } else if let Some(value) = flag_value(args, &mut index, "--database")? {
            flags.database = Some(PathBuf::from(value));
        } else if let Some(value) = flag_value(args, &mut index, "--description")? {
            flags.description = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--embed-model")? {
            flags.embed_model = Some(value);
        } else if let Some(value) = flag_value(args, &mut index, "--limit")? {
            let parsed: usize = value.parse().map_err(|_| {
                TangError::new(
                    "invalid-limit",
                    "Suggest --limit must be an integer between 1 and 100.",
                )
            })?;
            if !(1..=100).contains(&parsed) {
                return Err(TangError::new(
                    "invalid-limit",
                    "Suggest --limit must be between 1 and 100.",
                ));
            }
            flags.limit = Some(parsed);
        } else if let Some(value) = flag_value(args, &mut index, "--min-cosine")? {
            let parsed: f32 = value.parse().map_err(|_| {
                TangError::new(
                    "invalid-argument",
                    "Suggest --min-cosine must be a number between 0.0 and 1.0.",
                )
            })?;
            if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
                return Err(TangError::new(
                    "invalid-argument",
                    "Suggest --min-cosine must be between 0.0 and 1.0.",
                ));
            }
            flags.min_cosine = Some(parsed);
        } else if let Some(value) = flag_value(args, &mut index, "--max-clusters")? {
            let parsed: usize = value.parse().map_err(|_| {
                TangError::new(
                    "invalid-argument",
                    "Suggest --max-clusters must be an integer between 0 and 50.",
                )
            })?;
            if parsed > 50 {
                return Err(TangError::new(
                    "invalid-argument",
                    "Suggest --max-clusters must be between 0 and 50.",
                ));
            }
            flags.max_clusters = Some(parsed);
        } else if arg.starts_with('-') {
            return Err(TangError::new(
                "unknown-flag",
                format!("Unknown flag {arg}."),
            ));
        } else {
            flags.positionals.push(arg.clone());
        }
        index += 1;
    }
    Ok(flags)
}

fn room_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let Some(sub) = args.first().map(String::as_str) else {
        writeln!(stdout, "{ROOM_HELP}").map_err(io_error)?;
        return Ok(());
    };
    match sub {
        "--help" | "-h" | "help" => {
            writeln!(stdout, "{ROOM_HELP}").map_err(io_error)?;
            Ok(())
        }
        "add" => {
            let flags = parse_room_flags(&args[1..])?;
            reject_room_suggest_flags(&flags)?;
            if flags.help {
                writeln!(stdout, "{ROOM_HELP}").map_err(io_error)?;
                return Ok(());
            }
            let room = flags.positionals.first().ok_or_else(|| {
                TangError::new(
                    "invalid-room",
                    "Usage: tang room add <ROOM> <TARGET...> [--database PATH] [--json]",
                )
            })?;
            let targets = &flags.positionals[1..];
            if targets.is_empty() {
                return Err(TangError::new(
                    "invalid-argument",
                    "Provide at least one session target to add to the room.",
                ));
            }
            let database = flags.database.unwrap_or_else(global_index_path);
            let result =
                crate::rooms::add_to_room(&database, room, targets, flags.description.as_deref())?;
            if flags.json {
                writeln!(stdout, "{}", crate::rooms::room_add_json(&result)).map_err(io_error)?;
            } else {
                write!(stdout, "{}", crate::rooms::render_room_add(&result)).map_err(io_error)?;
            }
            Ok(())
        }
        "remove" => {
            let flags = parse_room_flags(&args[1..])?;
            reject_room_suggest_flags(&flags)?;
            if flags.help {
                writeln!(stdout, "{ROOM_HELP}").map_err(io_error)?;
                return Ok(());
            }
            let room = flags.positionals.first().ok_or_else(|| {
                TangError::new(
                    "invalid-room",
                    "Usage: tang room remove <ROOM> <TARGET...> [--database PATH] [--json]",
                )
            })?;
            let targets = &flags.positionals[1..];
            if targets.is_empty() {
                return Err(TangError::new(
                    "invalid-argument",
                    "Provide at least one session target to remove from the room.",
                ));
            }
            let database = flags.database.unwrap_or_else(global_index_path);
            let result = crate::rooms::remove_from_room(&database, room, targets)?;
            if flags.json {
                writeln!(stdout, "{}", crate::rooms::room_remove_json(&result))
                    .map_err(io_error)?;
            } else {
                write!(stdout, "{}", crate::rooms::render_room_remove(&result))
                    .map_err(io_error)?;
            }
            Ok(())
        }
        "list" => {
            let flags = parse_room_flags(&args[1..])?;
            reject_room_suggest_flags(&flags)?;
            if flags.help {
                writeln!(stdout, "{ROOM_HELP}").map_err(io_error)?;
                return Ok(());
            }
            if let Some(extra) = flags.positionals.first() {
                return Err(TangError::new(
                    "unexpected-argument",
                    format!("Unexpected argument {extra}."),
                ));
            }
            let database = flags.database.unwrap_or_else(global_index_path);
            let rooms = crate::rooms::list_rooms(&database)?;
            if flags.json {
                writeln!(stdout, "{}", crate::rooms::room_list_json(&rooms)).map_err(io_error)?;
            } else {
                write!(stdout, "{}", crate::rooms::render_room_list(&rooms)).map_err(io_error)?;
            }
            Ok(())
        }
        "suggest" | "--suggest" => {
            let flags = parse_room_flags(&args[1..])?;
            if flags.help {
                writeln!(stdout, "{ROOM_HELP}").map_err(io_error)?;
                return Ok(());
            }
            if let Some(extra) = flags.positionals.first() {
                return Err(TangError::new(
                    "unexpected-argument",
                    format!("Unexpected argument {extra}."),
                ));
            }
            if flags.description.is_some() {
                return Err(TangError::new(
                    "invalid-argument",
                    "tang room --suggest does not take --description.",
                ));
            }
            let database = flags.database.unwrap_or_else(global_index_path);
            let model = flags
                .embed_model
                .unwrap_or_else(|| crate::embed::DEFAULT_EMBED_MODEL.to_string());
            let mut options = crate::embed::RoomSuggestOptions::default();
            if let Some(limit) = flags.limit {
                options.limit_per_room = limit;
            }
            if let Some(min_cosine) = flags.min_cosine {
                options.min_cosine = min_cosine;
            }
            if let Some(max_clusters) = flags.max_clusters {
                options.max_clusters = max_clusters;
            }
            let conn = open_project_readonly(&database)?;
            let report = crate::embed::suggest_rooms_with_options(&conn, &model, options)?;
            if flags.json {
                writeln!(stdout, "{}", crate::embed::suggest_json(&report)).map_err(io_error)?;
            } else {
                write!(stdout, "{}", crate::embed::render_suggest(&report)).map_err(io_error)?;
            }
            Ok(())
        }
        "show" => {
            let flags = parse_room_flags(&args[1..])?;
            reject_room_suggest_flags(&flags)?;
            if flags.help {
                writeln!(stdout, "{ROOM_HELP}").map_err(io_error)?;
                return Ok(());
            }
            let room = flags.positionals.first().ok_or_else(|| {
                TangError::new(
                    "invalid-room",
                    "Usage: tang room show <ROOM> [--database PATH] [--json]",
                )
            })?;
            if let Some(extra) = flags.positionals.get(1) {
                return Err(TangError::new(
                    "unexpected-argument",
                    format!("Unexpected argument {extra}."),
                ));
            }
            let database = flags.database.unwrap_or_else(global_index_path);
            let detail = crate::rooms::show_room(&database, room)?;
            if flags.json {
                writeln!(stdout, "{}", crate::rooms::room_show_json(&detail)).map_err(io_error)?;
            } else {
                write!(stdout, "{}", crate::rooms::render_room_show(&detail)).map_err(io_error)?;
            }
            Ok(())
        }
        other => Err(TangError::new(
            "unknown-command",
            format!(
                "Unknown room subcommand '{other}'. Use tang room add|remove|list|show|--suggest."
            ),
        )),
    }
}

#[derive(Default)]
struct BundleCliFlags {
    room: Option<String>,
    sources: Vec<String>,
    title: Option<String>,
    out: Option<PathBuf>,
    wiki: Option<PathBuf>,
    config: Option<PathBuf>,
    database: Option<PathBuf>,
    prompts_only: bool,
    first_prompt: bool,
    force: bool,
    json: bool,
    help: bool,
}

fn parse_bundle_cli_flags(args: &[String], allow_wiki_opts: bool) -> Result<BundleCliFlags> {
    let mut flags = BundleCliFlags::default();
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--json" {
            flags.json = true;
        } else if arg == "--help" || arg == "-h" {
            flags.help = true;
        } else if !allow_wiki_opts && arg == "--prompts-only" {
            flags.prompts_only = true;
        } else if !allow_wiki_opts && arg == "--first-prompt" {
            flags.first_prompt = true;
        } else if arg == "--sources" {
            let mut consumed = 0usize;
            while index + 1 < args.len() && !args[index + 1].starts_with('-') {
                index += 1;
                flags.sources.push(args[index].clone());
                consumed += 1;
            }
            if consumed == 0 {
                return Err(TangError::new(
                    "invalid-argument",
                    "--sources requires at least one session target.",
                ));
            }
        } else if let Some(value) = flag_value(args, &mut index, "--out")? {
            flags.out = Some(crate::config::expand_tilde(Path::new(&value)));
        } else if let Some(value) = flag_value(args, &mut index, "--output")? {
            flags.out = Some(crate::config::expand_tilde(Path::new(&value)));
        } else if let Some(value) = flag_value(args, &mut index, "--database")? {
            flags.database = Some(PathBuf::from(value));
        } else if allow_wiki_opts && flag_matches(arg, "--title") {
            let value = flag_value(args, &mut index, "--title")?.expect("matched --title");
            flags.title = Some(value);
        } else if allow_wiki_opts && flag_matches(arg, "--wiki") {
            let value = flag_value(args, &mut index, "--wiki")?.expect("matched --wiki");
            flags.wiki = Some(crate::config::expand_tilde(Path::new(&value)));
        } else if allow_wiki_opts && flag_matches(arg, "--config") {
            let value = flag_value(args, &mut index, "--config")?.expect("matched --config");
            flags.config = Some(PathBuf::from(value));
        } else if flag_matches(arg, "--force") {
            flags.force = true;
        } else if arg.starts_with('-') {
            return Err(TangError::new(
                "unknown-flag",
                format!("Unknown flag {arg}."),
            ));
        } else if flags.room.is_none() {
            flags.room = Some(arg.clone());
        } else {
            return Err(TangError::new(
                "unexpected-argument",
                format!("Unexpected argument {arg}."),
            ));
        }
        index += 1;
    }
    Ok(flags)
}

fn flag_matches(arg: &str, name: &str) -> bool {
    arg == name
}

fn selection_from_bundle_flags(flags: &BundleCliFlags) -> Result<crate::rooms::BundleSelection> {
    match (&flags.room, flags.sources.is_empty()) {
        (Some(_), false) => Err(TangError::new(
            "invalid-argument",
            "Specify either a room name or --sources, not both.",
        )),
        (None, true) => Err(TangError::new(
            "invalid-argument",
            "Provide a room name or --sources <TARGET...>.",
        )),
        (Some(room), true) => Ok(crate::rooms::BundleSelection::Room(room.clone())),
        (None, false) => Ok(crate::rooms::BundleSelection::Sources(
            flags.sources.clone(),
        )),
    }
}

fn export_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let Some(sub) = args.first().map(String::as_str) else {
        writeln!(stdout, "{EXPORT_HELP}").map_err(io_error)?;
        return Ok(());
    };
    match sub {
        "--help" | "-h" | "help" => {
            writeln!(stdout, "{EXPORT_HELP}").map_err(io_error)?;
            Ok(())
        }
        "bundle" => {
            let flags = parse_bundle_cli_flags(&args[1..], false)?;
            if flags.help {
                writeln!(stdout, "{EXPORT_HELP}").map_err(io_error)?;
                return Ok(());
            }
            let selection = selection_from_bundle_flags(&flags)?;
            let excerpt_filter = if flags.first_prompt {
                crate::rooms::ExcerptFilter::FirstPrompt
            } else if flags.prompts_only {
                crate::rooms::ExcerptFilter::PromptsOnly
            } else {
                crate::rooms::ExcerptFilter::All
            };
            let database = flags.database.unwrap_or_else(global_index_path);
            let bundle = crate::rooms::build_export_bundle_with_filter(
                &database,
                &selection,
                excerpt_filter,
            )?;
            if let Some(ref out_path) = flags.out {
                crate::rooms::write_output_no_symlink(
                    out_path,
                    &bundle.markdown,
                    None,
                    flags.force,
                )?;
            }
            if flags.json {
                writeln!(
                    stdout,
                    "{}",
                    crate::rooms::export_bundle_json(&bundle, flags.out.as_deref())
                )
                .map_err(io_error)?;
            } else if let Some(ref out_path) = flags.out {
                write!(
                    stdout,
                    "{}",
                    crate::rooms::render_export_confirmation(&bundle, out_path)
                )
                .map_err(io_error)?;
            } else {
                write!(stdout, "{}", bundle.markdown).map_err(io_error)?;
            }
            Ok(())
        }
        other => Err(TangError::new(
            "unknown-command",
            format!("Unknown export subcommand '{other}'. Use tang export bundle."),
        )),
    }
}

#[derive(Default)]
struct RecipeCliFlags {
    positionals: Vec<String>,
    sources: Vec<String>,
    out: Option<PathBuf>,
    database: Option<PathBuf>,
    force: bool,
    json: bool,
    help: bool,
}

fn parse_recipe_cli_flags(args: &[String]) -> Result<RecipeCliFlags> {
    let mut flags = RecipeCliFlags::default();
    let mut index = 0usize;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--json" {
            flags.json = true;
        } else if arg == "--force" {
            flags.force = true;
        } else if arg == "--help" || arg == "-h" {
            flags.help = true;
        } else if arg == "--sources" {
            let mut consumed = 0usize;
            while index + 1 < args.len() && !args[index + 1].starts_with('-') {
                index += 1;
                flags.sources.push(args[index].clone());
                consumed += 1;
            }
            if consumed == 0 {
                return Err(TangError::new(
                    "invalid-argument",
                    "--sources requires at least one session target.",
                ));
            }
        } else if let Some(value) = flag_value(args, &mut index, "--out")? {
            flags.out = Some(crate::config::expand_tilde(Path::new(&value)));
        } else if let Some(value) = flag_value(args, &mut index, "--output")? {
            flags.out = Some(crate::config::expand_tilde(Path::new(&value)));
        } else if let Some(value) = flag_value(args, &mut index, "--database")? {
            flags.database = Some(PathBuf::from(value));
        } else if arg.starts_with('-') {
            return Err(TangError::new(
                "unknown-flag",
                format!("Unknown flag {arg}."),
            ));
        } else {
            flags.positionals.push(arg.clone());
        }
        index += 1;
    }
    Ok(flags)
}

fn recipe_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    if args.is_empty() {
        writeln!(stdout, "{RECIPE_HELP}").map_err(io_error)?;
        return Ok(());
    }
    let flags = parse_recipe_cli_flags(args)?;
    if flags.help {
        writeln!(stdout, "{RECIPE_HELP}").map_err(io_error)?;
        return Ok(());
    }
    let selection = match (flags.positionals.is_empty(), flags.sources.is_empty()) {
        (false, false) => {
            return Err(TangError::new(
                "invalid-argument",
                "Specify either --sources or positional room/targets, not both.",
            ));
        }
        (true, true) => {
            return Err(TangError::new(
                "invalid-argument",
                "Provide a room name, session target(s), or --sources <TARGET...>.",
            ));
        }
        (true, false) => crate::rooms::RecipeSelection::Sources(flags.sources),
        (false, true) => crate::rooms::RecipeSelection::Auto(flags.positionals),
    };
    let database = flags.database.unwrap_or_else(global_index_path);
    let bundle = crate::rooms::build_recipe(&database, &selection)?;
    if let Some(ref out_path) = flags.out {
        crate::rooms::write_output_no_symlink(out_path, &bundle.markdown, None, flags.force)?;
    }
    if flags.json {
        writeln!(
            stdout,
            "{}",
            crate::rooms::recipe_json(&bundle, flags.out.as_deref())
        )
        .map_err(io_error)?;
    } else if let Some(ref out_path) = flags.out {
        write!(
            stdout,
            "{}",
            crate::rooms::render_recipe_confirmation(&bundle, out_path)
        )
        .map_err(io_error)?;
    } else {
        write!(stdout, "{}", bundle.markdown).map_err(io_error)?;
    }
    Ok(())
}

fn wiki_draft_command(args: &[String], stdout: &mut dyn Write) -> Result<()> {
    let flags = parse_bundle_cli_flags(args, true)?;
    if flags.help {
        writeln!(stdout, "{WIKI_HELP}").map_err(io_error)?;
        return Ok(());
    }
    let selection = selection_from_bundle_flags(&flags)?;
    let database_path = flags.database.unwrap_or_else(global_index_path);
    let wiki_dir = if let Some(explicit_wiki) = flags.wiki {
        Some(explicit_wiki)
    } else if let Some(cfg_path) = flags.config {
        let config = crate::config::load_config_from(&cfg_path);
        config.wiki.dir.map(|dir| crate::config::expand_tilde(&dir))
    } else {
        None
    };

    let result = crate::wiki::draft_wiki(&crate::wiki::WikiDraftOptions {
        selection,
        title: flags.title,
        out_path: flags.out,
        wiki_dir,
        database_path,
        force: flags.force,
    })?;

    if flags.json {
        writeln!(stdout, "{}", crate::wiki::draft_json(&result)).map_err(io_error)?;
    } else if let Some(ref out_path) = result.output_path {
        write!(
            stdout,
            "{}",
            crate::wiki::render_draft_confirmation(&result, out_path)
        )
        .map_err(io_error)?;
    } else {
        write!(stdout, "{}", result.markdown).map_err(io_error)?;
    }
    Ok(())
}

fn compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string())
}

fn io_error(error: std::io::Error) -> TangError {
    TangError::new("output", error.to_string())
}

pub fn catalog_file_is_private(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|metadata| metadata.permissions().mode() & 0o777 == 0o600)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        true
    }
}
