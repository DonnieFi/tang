//! Cross-project, cross-harness Rooms (many-to-many topic bundles) and
//! deterministic, redacted Markdown source bundle export.
//!
//! Room membership is stored in `~/.tang/index.db` (`rooms` and `room_members`
//! tables, keyed by globally unique `source_id`) and indexed into
//! `capsules_fts.labels` via `sync_session_fts`. Rooms NEVER create
//! `continuation_edges`, keeping `tang join`'s strict same-project DAG intact.

use crate::catalog::open_project_readonly;
use crate::context_pack::UNTRUSTED_NOTICE;
use crate::envelope::{is_host_envelope, strip_leading_host_envelopes};
use crate::error::{storage, Result, TangError};
use crate::index_store::{open_project_database, sync_session_fts};
use crate::metadata::{
    extract_auto_prompt_rooms, format_cost_usd, format_token_usage, scrub_urls_in_text,
    SessionMetadata, TokenUsage,
};
use crate::project::normalize_hint;
use crate::redact::{redact, ContentKind};
use crate::timeutil::rfc3339_now;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

const MAX_ROOM_NAME_LEN: usize = 64;
const MAX_EXCERPTS_PER_SESSION: usize = 100;
const MAX_EXCERPT_CHARS: usize = 8_000;
const MAX_TITLE_CHARS: usize = 192;
const TRUNCATION_MARKER: &str = "…[Truncated]";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomMember {
    pub source_id: String,
    pub handle: String,
    pub project_qualified_handle: String,
    pub harness: String,
    pub wing: String,
    pub wing_slug: String,
    pub project_key: String,
    pub title: String,
    pub updated_at: String,
    pub added_at: String,
    pub capsule_fingerprint: String,
    pub native_available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomSummary {
    pub name: String,
    pub description: String,
    pub member_count: usize,
    pub wings: Vec<String>,
    pub harnesses: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomDetail {
    pub name: String,
    pub description: String,
    pub created_at: String,
    pub updated_at: String,
    pub wings: Vec<String>,
    pub harnesses: Vec<String>,
    pub members: Vec<RoomMember>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomAddResult {
    pub room: String,
    pub added: usize,
    pub existing: usize,
    pub members: Vec<RoomMember>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomRemoveResult {
    pub room: String,
    pub removed: usize,
    pub removed_source_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedExcerpt {
    pub ordinal: u32,
    pub role: String,
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ExcerptFilter {
    #[default]
    All,
    PromptsOnly,
    FirstPrompt,
}

impl ExcerptFilter {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::All => "all",
            Self::PromptsOnly => "prompts-only",
            Self::FirstPrompt => "first-prompt",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportedSource {
    pub member: RoomMember,
    pub excerpts: Vec<ExportedExcerpt>,
    pub metadata: SessionMetadata,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BundleSelection {
    Room(String),
    Sources(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExportBundle {
    pub room: Option<String>,
    pub wings: Vec<String>,
    pub harnesses: Vec<String>,
    pub excerpt_filter: ExcerptFilter,
    pub sources: Vec<ExportedSource>,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecipeSelection {
    /// Explicit `--sources TARGET...` (never interpreted as a Room name).
    Sources(Vec<String>),
    /// Positional argument(s): a single positional matching an existing Room
    /// resolves as that Room; otherwise all positionals resolve as session targets.
    Auto(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeCard {
    pub member: RoomMember,
    pub metadata: SessionMetadata,
    pub original_prompt: Option<String>,
    pub additional_prompts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecipeBundle {
    pub room: Option<String>,
    pub wings: Vec<String>,
    pub harnesses: Vec<String>,
    pub recipes: Vec<RecipeCard>,
    pub markdown: String,
}

#[derive(Debug, Clone)]
struct RawSessionRow {
    source_id: String,
    project_key: String,
    adapter: String,
    handle: String,
    title: String,
    canonical_wing: String,
    project_hint: String,
    updated_at: String,
    added_at: String,
    locator: String,
    capsule_fingerprint: String,
    content_json: Option<String>,
    native_available: bool,
}

/// Normalize and validate a Room name: trimmed, lowercase, ASCII slug-safe
/// (`[a-z0-9][a-z0-9_-]{0,63}`). Rejects invalid characters with `invalid-room`.
pub fn normalize_room_name(raw: &str) -> Result<String> {
    let room = raw.trim().to_ascii_lowercase();
    let mut chars = room.chars();
    let Some(first) = chars.next() else {
        return Err(TangError::new(
            "invalid-room",
            "Room name must be non-empty and use lowercase letters, digits, '-' or '_'.",
        ));
    };
    if room.len() > MAX_ROOM_NAME_LEN
        || !(first.is_ascii_lowercase() || first.is_ascii_digit())
        || !chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-' || ch == '_')
    {
        return Err(TangError::new(
            "invalid-room",
            format!(
                "Invalid room name '{raw}'. Room names must start with a letter or digit, contain only lowercase letters, digits, '-' or '_', and be at most {MAX_ROOM_NAME_LEN} characters."
            ),
        ));
    }
    Ok(room)
}

/// Add one or more sessions to a Room inside a single transaction and refresh
/// `capsules_fts` via `sync_session_fts` so Room names boost FTS5 recall.
/// Never modifies `continuation_edges`.
pub fn add_to_room(
    database_path: &Path,
    room_name: &str,
    targets: &[String],
    description: Option<&str>,
) -> Result<RoomAddResult> {
    let room = normalize_room_name(room_name)?;
    if targets.is_empty() {
        return Err(TangError::new(
            "invalid-argument",
            "Provide at least one session target to add to the room.",
        ));
    }
    require_index_database(database_path)?;

    let mut conn = open_project_database(database_path)?;
    let now = rfc3339_now();
    let clean_description = description
        .map(|d| single_line(&redact(d, ContentKind::DisplayMetadata)))
        .filter(|d| !d.is_empty());

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;

    let mut resolved = Vec::new();
    let mut seen_ids = HashSet::new();
    for target in targets {
        let mut row = resolve_session_target(&tx, target)?;
        if seen_ids.insert(row.source_id.clone()) {
            row.added_at = now.clone();
            resolved.push(row);
        }
    }

    if let Some(desc) = clean_description {
        tx.execute(
            "INSERT INTO rooms(name, description, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT(name) DO UPDATE SET
                description = excluded.description,
                updated_at = excluded.updated_at",
            rusqlite::params![room, desc, now],
        )
        .map_err(storage)?;
    } else {
        tx.execute(
            "INSERT INTO rooms(name, description, created_at, updated_at)
             VALUES (?1, '', ?2, ?2)
             ON CONFLICT(name) DO UPDATE SET
                updated_at = excluded.updated_at",
            rusqlite::params![room, now],
        )
        .map_err(storage)?;
    }

    let mut added = 0usize;
    let mut existing = 0usize;
    for row in &resolved {
        let changed = tx
            .execute(
                "INSERT INTO room_members(room_name, source_id, added_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(room_name, source_id) DO NOTHING",
                rusqlite::params![room, row.source_id, now],
            )
            .map_err(storage)?;
        if changed > 0 {
            added += 1;
        } else {
            existing += 1;
        }
        sync_session_fts(&tx, &row.source_id)?;
    }

    tx.commit().map_err(storage)?;

    let members = build_room_members(&conn, &resolved)?;
    Ok(RoomAddResult {
        room,
        added,
        existing,
        members,
    })
}

/// Remove one or more sessions from a Room and refresh `capsules_fts` via
/// `sync_session_fts`.
pub fn remove_from_room(
    database_path: &Path,
    room_name: &str,
    targets: &[String],
) -> Result<RoomRemoveResult> {
    let room = normalize_room_name(room_name)?;
    if targets.is_empty() {
        return Err(TangError::new(
            "invalid-argument",
            "Provide at least one session target to remove from the room.",
        ));
    }
    require_index_database(database_path)?;

    let mut conn = open_project_database(database_path)?;
    let now = rfc3339_now();
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;

    let room_exists: Option<i64> = tx
        .query_row("SELECT 1 FROM rooms WHERE name = ?1", [&room], |row| {
            row.get(0)
        })
        .optional()
        .map_err(storage)?;
    if room_exists.is_none() {
        return Err(TangError::new(
            "room-not-found",
            format!("Room '{room}' does not exist."),
        ));
    }

    let mut source_ids = Vec::new();
    let mut seen_ids = HashSet::new();
    for target in targets {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return Err(TangError::new(
                "invalid-session",
                "Session target must not be empty.",
            ));
        }
        // Allow removing an exact source_id that exists in room_members even
        // if its session row was later purged.
        let direct_member: Option<String> = tx
            .query_row(
                "SELECT source_id FROM room_members WHERE room_name = ?1 AND source_id = ?2",
                rusqlite::params![room, trimmed],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        let source_id = match direct_member {
            Some(id) => id,
            None => resolve_session_target(&tx, trimmed)?.source_id,
        };
        if seen_ids.insert(source_id.clone()) {
            source_ids.push(source_id);
        }
    }

    let mut removed_source_ids = Vec::new();
    for source_id in source_ids {
        let changed = tx
            .execute(
                "DELETE FROM room_members WHERE room_name = ?1 AND source_id = ?2",
                rusqlite::params![room, source_id],
            )
            .map_err(storage)?;
        if changed > 0 {
            removed_source_ids.push(source_id.clone());
            sync_session_fts(&tx, &source_id)?;
        }
    }

    tx.execute(
        "UPDATE rooms SET updated_at = ?1 WHERE name = ?2",
        rusqlite::params![now, room],
    )
    .map_err(storage)?;

    tx.commit().map_err(storage)?;

    Ok(RoomRemoveResult {
        room,
        removed: removed_source_ids.len(),
        removed_source_ids,
    })
}

/// List all rooms with member counts and distinct Wings/harnesses.
pub fn list_rooms(database_path: &Path) -> Result<Vec<RoomSummary>> {
    require_index_database(database_path)?;
    let conn = open_project_readonly(database_path)?;
    if !table_exists(&conn, "rooms")? {
        return Ok(Vec::new());
    }

    let mut room_stmt = conn
        .prepare(
            "SELECT name, COALESCE(description, ''), created_at, updated_at
             FROM rooms
             ORDER BY name ASC",
        )
        .map_err(storage)?;
    let room_rows = room_stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(room_stmt);

    let has_members = table_exists(&conn, "room_members")?;
    let mut members_by_room: HashMap<String, Vec<RawSessionRow>> = HashMap::new();
    if has_members {
        let sql = session_select_sql(
            &conn,
            "JOIN room_members AS rm ON rm.source_id = s.source_id",
            "rm.added_at",
            "ORDER BY rm.room_name ASC, s.updated_at DESC, s.source_id ASC",
            true,
        )?;
        let mut stmt = conn.prepare(&sql).map_err(storage)?;
        let rows = stmt
            .query_map([], |row| {
                let room_name: String = row.get(0)?;
                let raw = map_raw_session(row, 1)?;
                Ok((room_name, raw))
            })
            .map_err(storage)?;
        for item in rows {
            let (room_name, raw) = item.map_err(storage)?;
            members_by_room.entry(room_name).or_default().push(raw);
        }
    }

    let all_handles: BTreeSet<String> = members_by_room
        .values()
        .flat_map(|rows| rows.iter())
        .map(|row| single_line(&row.handle).to_ascii_uppercase())
        .filter(|h| !h.is_empty())
        .collect();
    let peers_by_handle = load_handle_peers(&conn, &all_handles)?;

    let mut summaries = Vec::with_capacity(room_rows.len());
    for (name, description, created_at, updated_at) in room_rows {
        let raw_members = members_by_room.remove(&name).unwrap_or_default();
        let members = build_room_members_with_peers(&raw_members, &peers_by_handle);
        let (wings, harnesses) = summarize_wings_and_harnesses(&members);
        summaries.push(RoomSummary {
            name,
            description: redact(&description, ContentKind::DisplayMetadata),
            member_count: members.len(),
            wings,
            harnesses,
            created_at,
            updated_at,
        });
    }
    Ok(summaries)
}

/// Show a single Room and all of its members with project-qualified handles,
/// harnesses, titles, timestamps, and `capsule_fingerprint`.
pub fn show_room(database_path: &Path, room_name: &str) -> Result<RoomDetail> {
    let room = normalize_room_name(room_name)?;
    require_index_database(database_path)?;
    let conn = open_project_readonly(database_path)?;
    if !table_exists(&conn, "rooms")? {
        return Err(TangError::new(
            "room-not-found",
            format!("Room '{room}' does not exist."),
        ));
    }
    let meta: Option<(String, String, String)> = conn
        .query_row(
            "SELECT COALESCE(description, ''), created_at, updated_at
             FROM rooms WHERE name = ?1",
            [&room],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((description, created_at, updated_at)) = meta else {
        return Err(TangError::new(
            "room-not-found",
            format!("Room '{room}' does not exist."),
        ));
    };

    let raw_members = load_room_raw_members(&conn, &room, false)?;
    let members = build_room_members(&conn, &raw_members)?;
    let (wings, harnesses) = summarize_wings_and_harnesses(&members);

    Ok(RoomDetail {
        name: room,
        description: redact(&description, ContentKind::DisplayMetadata),
        created_at,
        updated_at,
        wings,
        harnesses,
        members,
    })
}

/// Load selected sessions (either from a Room or explicit `--sources`) along
/// with their hydrated recreation metadata and envelope-stripped, redacted
/// visible excerpts. Shared by `tang export bundle` and `tang wiki draft`.
pub fn load_bundle_sources(
    database_path: &Path,
    selection: &BundleSelection,
) -> Result<(Option<String>, Vec<ExportedSource>)> {
    load_bundle_sources_with_filter(database_path, selection, ExcerptFilter::All)
}

/// Load selected sessions with an explicit [`ExcerptFilter`] applied to each
/// source's visible excerpts.
pub fn load_bundle_sources_with_filter(
    database_path: &Path,
    selection: &BundleSelection,
    filter: ExcerptFilter,
) -> Result<(Option<String>, Vec<ExportedSource>)> {
    require_index_database(database_path)?;
    let conn = open_project_readonly(database_path)?;

    let (room_name, raw_rows) = match selection {
        BundleSelection::Room(raw_room) => {
            let room = normalize_room_name(raw_room)?;
            let rows = load_existing_room_rows(&conn, &room)?;
            (Some(room), rows)
        }
        BundleSelection::Sources(targets) => {
            let rows = resolve_target_rows(&conn, targets)?;
            (None, rows)
        }
    };

    let members = build_room_members(&conn, &raw_rows)?;
    let source_ids: Vec<String> = members.iter().map(|m| m.source_id.clone()).collect();
    let mut metadata_by_id = load_session_metadata_map(&conn, &source_ids)?;
    let mut exported = Vec::with_capacity(members.len());
    for (raw, member) in raw_rows.into_iter().zip(members) {
        let metadata = metadata_by_id.remove(&member.source_id).unwrap_or_default();
        let excerpts = extract_filtered_excerpts(&raw, &metadata, filter);
        exported.push(ExportedSource {
            member,
            excerpts,
            metadata,
        });
    }
    Ok((room_name, exported))
}

/// Build a deterministic, redacted Markdown source bundle from a Room or
/// explicit session targets.
pub fn build_export_bundle(
    database_path: &Path,
    selection: &BundleSelection,
) -> Result<ExportBundle> {
    build_export_bundle_with_filter(database_path, selection, ExcerptFilter::All)
}

/// Build a deterministic, redacted Markdown source bundle with an explicit
/// [`ExcerptFilter`] (`All`, `PromptsOnly`, or `FirstPrompt`).
pub fn build_export_bundle_with_filter(
    database_path: &Path,
    selection: &BundleSelection,
    excerpt_filter: ExcerptFilter,
) -> Result<ExportBundle> {
    let (room, sources) =
        load_bundle_sources_with_filter(database_path, selection, excerpt_filter)?;
    let members: Vec<RoomMember> = sources.iter().map(|s| s.member.clone()).collect();
    let (wings, harnesses) = summarize_wings_and_harnesses(&members);
    let markdown = render_bundle_markdown(
        room.as_deref(),
        &wings,
        &harnesses,
        excerpt_filter,
        &sources,
    );
    Ok(ExportBundle {
        room,
        wings,
        harnesses,
        excerpt_filter,
        sources,
        markdown,
    })
}

/// Build copy-ready Recreation Card(s) for a Room or one or more session targets.
pub fn build_recipe(database_path: &Path, selection: &RecipeSelection) -> Result<RecipeBundle> {
    require_index_database(database_path)?;
    let conn = open_project_readonly(database_path)?;

    let (room, raw_rows) = match selection {
        RecipeSelection::Sources(targets) => (None, resolve_target_rows(&conn, targets)?),
        RecipeSelection::Auto(args) => {
            if args.is_empty() {
                return Err(TangError::new(
                    "invalid-argument",
                    "Provide a room name, session target(s), or --sources <TARGET...>.",
                ));
            }
            if args.len() == 1 {
                if let Ok(room_slug) = normalize_room_name(&args[0]) {
                    if room_exists(&conn, &room_slug)? {
                        let rows = load_existing_room_rows(&conn, &room_slug)?;
                        (Some(room_slug), rows)
                    } else {
                        (None, resolve_target_rows(&conn, args)?)
                    }
                } else {
                    (None, resolve_target_rows(&conn, args)?)
                }
            } else {
                (None, resolve_target_rows(&conn, args)?)
            }
        }
    };

    let members = build_room_members(&conn, &raw_rows)?;
    let source_ids: Vec<String> = members.iter().map(|m| m.source_id.clone()).collect();
    let mut metadata_by_id = load_session_metadata_map(&conn, &source_ids)?;
    let (wings, harnesses) = summarize_wings_and_harnesses(&members);

    let mut recipes = Vec::with_capacity(members.len());
    for (raw, member) in raw_rows.into_iter().zip(members) {
        let metadata = metadata_by_id.remove(&member.source_id).unwrap_or_default();
        let (original_prompt, additional_prompts) = extract_recipe_prompts(&raw, &metadata);
        recipes.push(RecipeCard {
            member,
            metadata,
            original_prompt,
            additional_prompts,
        });
    }
    let markdown = render_recipe_markdown(room.as_deref(), &wings, &harnesses, &recipes);
    Ok(RecipeBundle {
        room,
        wings,
        harnesses,
        recipes,
        markdown,
    })
}

fn room_exists(conn: &Connection, room: &str) -> Result<bool> {
    if !table_exists(conn, "rooms")? {
        return Ok(false);
    }
    let exists: Option<i64> = conn
        .query_row("SELECT 1 FROM rooms WHERE name = ?1", [room], |row| {
            row.get(0)
        })
        .optional()
        .map_err(storage)?;
    Ok(exists.is_some())
}

fn load_existing_room_rows(conn: &Connection, room: &str) -> Result<Vec<RawSessionRow>> {
    if !room_exists(conn, room)? {
        return Err(TangError::new(
            "room-not-found",
            format!("Room '{room}' does not exist."),
        ));
    }
    let rows = load_room_raw_members(conn, room, true)?;
    if rows.is_empty() {
        return Err(TangError::new(
            "empty-room",
            format!("Room '{room}' has no member sessions."),
        ));
    }
    Ok(rows)
}

fn resolve_target_rows(conn: &Connection, targets: &[String]) -> Result<Vec<RawSessionRow>> {
    if targets.is_empty() {
        return Err(TangError::new(
            "invalid-argument",
            "Provide a room name or at least one target with --sources.",
        ));
    }
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for target in targets {
        let row = resolve_session_target(conn, target)?;
        if seen.insert(row.source_id.clone()) {
            rows.push(row);
        }
    }
    Ok(rows)
}

/// Write `content` to `path`, strictly refusing symlink targets and any
/// symlinked ancestor components (either inside `root_guard` if provided, or
/// across all path ancestors otherwise).
///
/// When `overwrite` is `false`, opens the destination exclusively
/// (`create_new(true)`) and returns `file-exists` if a regular file is already
/// present. On Unix, sets `O_NOFOLLOW` so symlink races cannot hijack writes.
pub fn write_output_no_symlink(
    path: &Path,
    content: &str,
    root_guard: Option<&Path>,
    overwrite: bool,
) -> Result<()> {
    if let Some(root) = root_guard {
        reject_symlink_components_under(root, path)?;
    } else {
        reject_symlink_ancestors(path)?;
    }
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(TangError::new(
                    "symlink-refused",
                    format!("Refusing to write to symlink target: {}", path.display()),
                ));
            }
            if meta.is_dir() {
                return Err(TangError::new(
                    "output",
                    format!("Output path is a directory: {}", path.display()),
                ));
            }
            if !overwrite {
                return Err(TangError::new(
                    "file-exists",
                    format!(
                        "Refusing to overwrite existing output file: {}. Pass --force to overwrite.",
                        path.display()
                    ),
                ));
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(TangError::new(
                "output",
                format!("Cannot inspect output path {}: {err}", path.display()),
            ))
        }
    }

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Some(root) = root_guard {
                create_parent_dirs_under_guard(root, parent, path)?;
                reject_symlink_components_under(root, path)?;
            } else {
                create_parent_dirs_no_symlink(parent)?;
                reject_symlink_ancestors(path)?;
            }
        }
    }

    // Re-check target immediately before opening.
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(TangError::new(
                "symlink-refused",
                format!("Refusing to write to symlink target: {}", path.display()),
            ));
        }
    }

    let mut opts = fs::OpenOptions::new();
    opts.write(true);
    if overwrite {
        opts.create(true).truncate(true);
    } else {
        opts.create_new(true);
    }
    #[cfg(unix)]
    if let Some(flags) = unix_o_nofollow() {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(flags);
    }

    let mut file = opts.open(path).map_err(|err| {
        if is_symlink_open_error(path, &err) {
            TangError::new(
                "symlink-refused",
                format!("Refusing to write to symlink target: {}", path.display()),
            )
        } else if !overwrite && err.kind() == std::io::ErrorKind::AlreadyExists {
            TangError::new(
                "file-exists",
                format!(
                    "Refusing to overwrite existing output file: {}. Pass --force to overwrite.",
                    path.display()
                ),
            )
        } else {
            TangError::new(
                "output",
                format!("Failed to write {}: {err}", path.display()),
            )
        }
    })?;

    file.write_all(content.as_bytes()).map_err(|err| {
        TangError::new(
            "output",
            format!("Failed to write {}: {err}", path.display()),
        )
    })
}

#[cfg(unix)]
fn unix_o_nofollow() -> Option<i32> {
    #[cfg(all(
        target_os = "linux",
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "sparc",
            target_arch = "sparc64"
        )
    ))]
    {
        Some(0o100000)
    }
    #[cfg(all(
        target_os = "linux",
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64",
            target_arch = "sparc",
            target_arch = "sparc64"
        ))
    ))]
    {
        Some(0x20000)
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        Some(0x0100)
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )))]
    {
        None
    }
}

fn is_symlink_open_error(path: &Path, err: &std::io::Error) -> bool {
    #[cfg(target_os = "linux")]
    if err.raw_os_error() == Some(40) {
        return true;
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    if err.raw_os_error() == Some(62) {
        return true;
    }
    #[cfg(target_os = "freebsd")]
    if matches!(err.raw_os_error(), Some(31 | 62)) {
        return true;
    }
    let _ = err;
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

fn create_parent_dirs_under_guard(root: &Path, parent: &Path, target: &Path) -> Result<()> {
    if parent == root {
        return Ok(());
    }
    let Ok(rel_parent) = parent.strip_prefix(root) else {
        return Err(TangError::new(
            "invalid-argument",
            format!(
                "Output path must not escape {}: {}",
                root.display(),
                target.display()
            ),
        ));
    };
    let mut cursor = root.to_path_buf();
    for component in rel_parent.components() {
        match component {
            Component::Normal(part) => {
                cursor.push(part);
                match fs::symlink_metadata(&cursor) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(TangError::new(
                            "symlink-refused",
                            format!(
                                "Refusing to traverse or write symlink: {}",
                                cursor.display()
                            ),
                        ));
                    }
                    Ok(meta) if meta.is_dir() => {}
                    Ok(_) => {
                        return Err(TangError::new(
                            "output",
                            format!(
                                "Output parent path is not a directory: {}",
                                cursor.display()
                            ),
                        ));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        fs::create_dir(&cursor).map_err(|err| {
                            TangError::new(
                                "output",
                                format!(
                                    "Failed to create output directory {}: {err}",
                                    cursor.display()
                                ),
                            )
                        })?;
                    }
                    Err(err) => {
                        return Err(TangError::new(
                            "output",
                            format!("Cannot inspect {}: {err}", cursor.display()),
                        ));
                    }
                }
            }
            Component::CurDir => {}
            _ => {
                return Err(TangError::new(
                    "invalid-argument",
                    format!(
                        "Output path must not escape {}: {}",
                        root.display(),
                        target.display()
                    ),
                ));
            }
        }
    }
    Ok(())
}

fn reject_symlink_components_under(root: &Path, target: &Path) -> Result<()> {
    let Ok(relative) = target.strip_prefix(root) else {
        return Err(TangError::new(
            "invalid-argument",
            format!(
                "Output path must not escape {}: {}",
                root.display(),
                target.display()
            ),
        ));
    };
    let mut cursor = root.to_path_buf();
    let mut saw_normal = false;
    for component in relative.components() {
        match component {
            Component::Normal(part) => {
                saw_normal = true;
                cursor.push(part);
                match fs::symlink_metadata(&cursor) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(TangError::new(
                            "symlink-refused",
                            format!(
                                "Refusing to traverse or write symlink: {}",
                                cursor.display()
                            ),
                        ));
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        return Err(TangError::new(
                            "output",
                            format!("Cannot inspect {}: {err}", cursor.display()),
                        ));
                    }
                }
            }
            Component::CurDir => {}
            _ => {
                return Err(TangError::new(
                    "invalid-argument",
                    format!(
                        "Output path must not escape {}: {}",
                        root.display(),
                        target.display()
                    ),
                ));
            }
        }
    }
    if !saw_normal {
        return Err(TangError::new(
            "output",
            format!("Output path is a directory: {}", target.display()),
        ));
    }
    Ok(())
}

fn is_exempt_os_root_symlink(path: &Path) -> bool {
    path == Path::new("/tmp") || path == Path::new("/var")
}

fn reject_symlink_ancestors(path: &Path) -> Result<()> {
    let mut cursor = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => cursor.push(prefix.as_os_str()),
            Component::RootDir => cursor.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => cursor.push(".."),
            Component::Normal(part) => {
                cursor.push(part);
                if is_exempt_os_root_symlink(&cursor) {
                    continue;
                }
                match fs::symlink_metadata(&cursor) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(TangError::new(
                            "symlink-refused",
                            format!(
                                "Refusing to traverse or write symlink: {}",
                                cursor.display()
                            ),
                        ));
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                    Err(err) => {
                        return Err(TangError::new(
                            "output",
                            format!("Cannot inspect {}: {err}", cursor.display()),
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

fn create_parent_dirs_no_symlink(parent: &Path) -> Result<()> {
    let mut cursor = PathBuf::new();
    for component in parent.components() {
        match component {
            Component::Prefix(prefix) => cursor.push(prefix.as_os_str()),
            Component::RootDir => cursor.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => cursor.push(".."),
            Component::Normal(part) => {
                cursor.push(part);
                if is_exempt_os_root_symlink(&cursor) {
                    continue;
                }
                match fs::symlink_metadata(&cursor) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(TangError::new(
                            "symlink-refused",
                            format!(
                                "Refusing to traverse or write symlink: {}",
                                cursor.display()
                            ),
                        ));
                    }
                    Ok(meta) if meta.is_dir() => {}
                    Ok(_) => {
                        return Err(TangError::new(
                            "output",
                            format!(
                                "Output parent path is not a directory: {}",
                                cursor.display()
                            ),
                        ));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        fs::create_dir(&cursor).map_err(|err| {
                            TangError::new(
                                "output",
                                format!(
                                    "Failed to create output directory {}: {err}",
                                    cursor.display()
                                ),
                            )
                        })?;
                    }
                    Err(err) => {
                        return Err(TangError::new(
                            "output",
                            format!("Cannot inspect {}: {err}", cursor.display()),
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Choose a backtick fence strictly longer than any backtick sequence in `text`
/// (minimum 3 backticks) so untrusted excerpts can never break out of Markdown
/// code blocks or inject raw `[[wikilinks]]`.
pub(crate) fn safe_markdown_fence(text: &str) -> String {
    let mut longest = 0usize;
    let mut current = 0usize;
    for ch in text.chars() {
        if ch == '`' {
            current += 1;
            if current > longest {
                longest = current;
            }
        } else {
            current = 0;
        }
    }
    "`".repeat(longest.saturating_add(1).max(3))
}

struct LoadedTurns {
    turns: Vec<(String, String)>,
    from_native: bool,
}

fn load_raw_turns(raw: &RawSessionRow) -> LoadedTurns {
    match crate::context_pack::reread_native_turns(&raw.adapter, &raw.source_id, &raw.locator) {
        Some(turns) => LoadedTurns {
            turns,
            from_native: true,
        },
        None => LoadedTurns {
            turns: stored_capsule_turns(raw.content_json.as_deref()),
            from_native: false,
        },
    }
}

fn looks_truncated_excerpt(text: &str) -> bool {
    let trimmed = text.trim_end();
    trimmed.ends_with(TRUNCATION_MARKER)
        || trimmed.ends_with("[Truncated]")
        || trimmed.ends_with("...")
        || trimmed.ends_with('…')
}

fn prefer_metadata_first_prompt(capsule_prompt: &str, metadata_prompt: &str) -> bool {
    if metadata_prompt.is_empty() {
        return false;
    }
    let capsule_truncated = looks_truncated_excerpt(capsule_prompt);
    let meta_truncated = looks_truncated_excerpt(metadata_prompt);
    if capsule_truncated && !meta_truncated {
        return true;
    }
    metadata_prompt.len() > capsule_prompt.len()
}

fn extract_filtered_excerpts(
    raw: &RawSessionRow,
    metadata: &SessionMetadata,
    filter: ExcerptFilter,
) -> Vec<ExportedExcerpt> {
    let loaded = load_raw_turns(raw);
    let mut excerpts = Vec::new();
    for (role, text) in loaded.turns {
        if excerpts.len() >= MAX_EXCERPTS_PER_SESSION {
            break;
        }
        if matches!(
            filter,
            ExcerptFilter::PromptsOnly | ExcerptFilter::FirstPrompt
        ) && !role.trim().eq_ignore_ascii_case("user")
        {
            continue;
        }
        let Some((clean_role, clean_text)) = clean_exported_excerpt(&raw.adapter, &role, &text)
        else {
            continue;
        };
        if matches!(
            filter,
            ExcerptFilter::PromptsOnly | ExcerptFilter::FirstPrompt
        ) && !clean_role.eq_ignore_ascii_case("user")
        {
            continue;
        }
        let ordinal = u32::try_from(excerpts.len().saturating_add(1)).unwrap_or(u32::MAX);
        excerpts.push(ExportedExcerpt {
            ordinal,
            role: clean_role,
            text: clean_text,
        });
        if filter == ExcerptFilter::FirstPrompt {
            break;
        }
    }
    if filter == ExcerptFilter::FirstPrompt {
        if let Some(fp) = metadata.first_prompt.as_deref() {
            if let Some((clean_role, meta_text)) = clean_exported_excerpt(&raw.adapter, "user", fp)
            {
                if excerpts.is_empty() {
                    excerpts.push(ExportedExcerpt {
                        ordinal: 1,
                        role: clean_role,
                        text: meta_text,
                    });
                } else if !loaded.from_native
                    && prefer_metadata_first_prompt(&excerpts[0].text, &meta_text)
                {
                    excerpts[0].text = meta_text;
                }
            }
        }
    }
    excerpts
}

fn extract_recipe_prompts(
    raw: &RawSessionRow,
    metadata: &SessionMetadata,
) -> (Option<String>, Vec<String>) {
    let loaded = load_raw_turns(raw);
    let mut original_prompt: Option<String> = None;
    let mut additional_prompts: Vec<String> = Vec::new();
    for (role, text) in loaded.turns {
        if !role.trim().eq_ignore_ascii_case("user") {
            continue;
        }
        let Some((clean_role, full_clean_text)) =
            clean_exported_excerpt_unbounded(&raw.adapter, &role, &text)
        else {
            continue;
        };
        if !clean_role.eq_ignore_ascii_case("user") {
            continue;
        }
        if original_prompt.is_none() {
            original_prompt = Some(bound_chars(&full_clean_text, MAX_EXCERPT_CHARS));
        } else if additional_prompts.len() < MAX_EXCERPTS_PER_SESSION
            && !extract_auto_prompt_rooms(&[("user".to_string(), full_clean_text.clone())])
                .is_empty()
        {
            additional_prompts.push(bound_chars(&full_clean_text, MAX_EXCERPT_CHARS));
        }
    }
    if let Some(fp) = metadata.first_prompt.as_deref() {
        if let Some((_, meta_text)) = clean_exported_excerpt(&raw.adapter, "user", fp) {
            match original_prompt.as_deref() {
                None => {
                    original_prompt = Some(meta_text);
                }
                Some(existing)
                    if !loaded.from_native
                        && prefer_metadata_first_prompt(existing, &meta_text) =>
                {
                    original_prompt = Some(meta_text);
                }
                Some(_) => {}
            }
        }
    }
    (original_prompt, additional_prompts)
}

fn load_session_metadata_map(
    conn: &Connection,
    source_ids: &[String],
) -> Result<HashMap<String, SessionMetadata>> {
    let mut out = HashMap::new();
    if source_ids.is_empty() || !table_exists(conn, "session_metadata")? {
        return Ok(out);
    }
    for chunk in source_ids.chunks(400) {
        let placeholders = (1..=chunk.len())
            .map(|idx| format!("?{idx}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT source_id,
                    COALESCE(models_json, '[]'),
                    COALESCE(providers_json, '[]'),
                    COALESCE(reasoning_effort, ''),
                    COALESCE(harness_version, ''),
                    COALESCE(git_branch, ''),
                    COALESCE(git_commit, ''),
                    COALESCE(first_prompt, ''),
                    COALESCE(urls_json, '[]'),
                    COALESCE(attachments_json, '[]'),
                    COALESCE(tokens_json, '{{}}'),
                    cost_usd
             FROM session_metadata
             WHERE source_id IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql).map_err(storage)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, Option<f64>>(11)?,
                ))
            })
            .map_err(storage)?;
        for item in rows {
            let (
                source_id,
                models_json,
                providers_json,
                reasoning_effort,
                harness_version,
                git_branch,
                git_commit,
                first_prompt,
                urls_json,
                attachments_json,
                tokens_json,
                cost_usd,
            ) = item.map_err(storage)?;
            let mut meta = SessionMetadata {
                models: parse_string_vec_json(&models_json),
                providers: parse_string_vec_json(&providers_json),
                reasoning_effort: non_empty_opt(&reasoning_effort),
                harness_version: non_empty_opt(&harness_version),
                git_branch: non_empty_opt(&git_branch),
                git_commit: non_empty_opt(&git_commit),
                first_prompt: non_empty_opt(&first_prompt)
                    .map(|p| redact(&scrub_urls_in_text(&p), ContentKind::VisibleText)),
                urls: parse_string_vec_json(&urls_json),
                attachments: parse_string_vec_json(&attachments_json),
                tokens: serde_json::from_str::<Value>(&tokens_json)
                    .ok()
                    .and_then(|v| TokenUsage::from_json(&v)),
                cost_usd: cost_usd.filter(|v| v.is_finite()),
                auto_rooms: Vec::new(),
            };
            meta.normalize();
            out.insert(source_id, meta);
        }
    }
    Ok(out)
}

fn parse_string_vec_json(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

fn non_empty_opt(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn stored_capsule_turns(content_json: Option<&str>) -> Vec<(String, String)> {
    let Some(raw) = content_json else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(items) = value.get("excerpts").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut turns = Vec::with_capacity(items.len());
    for item in items {
        let Some(role) = item.get("role").and_then(Value::as_str) else {
            continue;
        };
        let Some(text) = item.get("text").and_then(Value::as_str) else {
            continue;
        };
        turns.push((role.to_string(), text.to_string()));
    }
    turns
}

fn clean_exported_excerpt_unbounded(
    adapter: &str,
    role: &str,
    text: &str,
) -> Option<(String, String)> {
    let clean_role = single_line(&redact(role, ContentKind::DisplayMetadata));
    if clean_role.is_empty() || looks_like_path(&clean_role) {
        return None;
    }
    let stripped = strip_leading_host_envelopes(adapter, text);
    if stripped.trim().is_empty() || is_host_envelope(&stripped) {
        return None;
    }
    let scrubbed = scrub_urls_in_text(&stripped);
    let redacted = redact(&scrubbed, ContentKind::VisibleText)
        .trim()
        .to_string();
    if redacted.is_empty() {
        return None;
    }
    Some((clean_role, redacted))
}

/// Clean a single exported excerpt through the shared leading host-envelope
/// stripper, unified URL scrubber, and Tang's named redaction rules.
pub fn clean_exported_excerpt(adapter: &str, role: &str, text: &str) -> Option<(String, String)> {
    let (clean_role, redacted) = clean_exported_excerpt_unbounded(adapter, role, text)?;
    Some((clean_role, bound_chars(&redacted, MAX_EXCERPT_CHARS)))
}

fn require_index_database(database_path: &Path) -> Result<()> {
    if !database_path.is_file() {
        return Err(TangError::new(
            "index-required",
            format!(
                "Tang index database not found at {}. Run `tang index` first.",
                database_path.display()
            ),
        ));
    }
    Ok(())
}

fn resolve_session_target(conn: &Connection, raw_token: &str) -> Result<RawSessionRow> {
    let token = raw_token.trim();
    if token.is_empty() {
        return Err(TangError::new(
            "invalid-session",
            "Session target must not be empty.",
        ));
    }

    // 1. Exact globally unique source_id lookup first.
    if let Some(found) = load_session_by_source_id(conn, token)? {
        return Ok(found);
    }

    // 2. Project-qualified handle: <wing>/<HANDLE> or <project>/<HANDLE>.
    if let Some((raw_wing, raw_handle)) = token.rsplit_once('/') {
        let wing_token = raw_wing.trim();
        let handle_token = raw_handle.trim();
        if wing_token.is_empty() || handle_token.is_empty() {
            return Err(TangError::new(
                "invalid-session",
                format!(
                    "Invalid project-qualified session target '{token}'. Expected <wing>/<HANDLE>."
                ),
            ));
        }
        let handle_upper = handle_token.to_ascii_uppercase();
        let candidates = load_sessions_by_handle(conn, &handle_upper)?;
        if candidates.is_empty() {
            return Err(TangError::new(
                "unknown-session",
                format!("No session with handle '{handle_upper}' found for '{token}'."),
            ));
        }

        let peers: Vec<HandlePeer> = candidates.iter().map(HandlePeer::from_raw).collect();
        let matched_indices = resolve_qualifier_indices(&peers, wing_token);
        match matched_indices.len() {
            0 => {
                return Err(TangError::new(
                    "unknown-session",
                    format!("No session matched '{token}'."),
                ));
            }
            1 => {
                return Ok(candidates[matched_indices[0]].clone());
            }
            _ => {
                let matched: Vec<RawSessionRow> = matched_indices
                    .into_iter()
                    .map(|idx| candidates[idx].clone())
                    .collect();
                return Err(ambiguous_error(conn, token, &matched)?);
            }
        }
    }

    // 3. Looks like a source_id that was not found.
    if token.contains(':') {
        return Err(TangError::new(
            "unknown-session",
            format!("Session '{token}' was not found in the Tang index."),
        ));
    }

    // 4. Bare handle (must resolve unambiguously across projects).
    let handle_upper = token.to_ascii_uppercase();
    let candidates = load_sessions_by_handle(conn, &handle_upper)?;
    match candidates.len() {
        0 => Err(TangError::new(
            "unknown-session",
            format!("Session '{token}' was not found in the Tang index."),
        )),
        1 => Ok(candidates.into_iter().next().expect("single candidate")),
        _ => Err(ambiguous_error(conn, token, &candidates)?),
    }
}

#[derive(Debug, Clone)]
struct HandlePeer {
    source_id: String,
    project_key: String,
    handle: String,
    canonical_wing: String,
    project_hint: String,
}

impl HandlePeer {
    fn from_raw(row: &RawSessionRow) -> Self {
        Self {
            source_id: row.source_id.clone(),
            project_key: row.project_key.clone(),
            handle: row.handle.clone(),
            canonical_wing: row.canonical_wing.clone(),
            project_hint: row.project_hint.clone(),
        }
    }
}

fn resolve_qualifier_indices(peers: &[HandlePeer], wing_token: &str) -> Vec<usize> {
    let norm_wing = normalize_hint(wing_token).to_ascii_lowercase();
    if norm_wing.is_empty() {
        return Vec::new();
    }
    let redacted_wing_query =
        normalize_hint(&redact(wing_token, ContentKind::DisplayMetadata)).to_ascii_lowercase();

    // 1. Rank raw exact qualifier matches strictly before redacted matches so
    //    distinct full paths (e.g. /home/alice/app vs /home/bob/app) never collapse.
    let raw_exact: Vec<usize> = peers
        .iter()
        .enumerate()
        .filter(|(_, peer)| matches_wing_raw_exact(peer, &norm_wing))
        .map(|(idx, _)| idx)
        .collect();
    if !raw_exact.is_empty() {
        return raw_exact;
    }

    // 2. Redacted exact qualifier matches (e.g. ~/work/app copied from output).
    let redacted_exact: Vec<usize> = peers
        .iter()
        .enumerate()
        .filter(|(_, peer)| matches_wing_redacted_exact(peer, &norm_wing, &redacted_wing_query))
        .map(|(idx, _)| idx)
        .collect();
    if !redacted_exact.is_empty() {
        return redacted_exact;
    }

    // 3. Basename qualifier matches.
    peers
        .iter()
        .enumerate()
        .filter(|(_, peer)| matches_wing_basename(peer, &norm_wing))
        .map(|(idx, _)| idx)
        .collect()
}

fn matches_wing_raw_exact(peer: &HandlePeer, norm_query: &str) -> bool {
    let candidates = [
        normalize_hint(&peer.canonical_wing).to_ascii_lowercase(),
        normalize_hint(&peer.project_hint).to_ascii_lowercase(),
        peer.project_key.trim().to_ascii_lowercase(),
    ];
    candidates
        .iter()
        .any(|candidate| !candidate.is_empty() && candidate == norm_query)
}

fn matches_wing_redacted_exact(peer: &HandlePeer, norm_query: &str, redacted_query: &str) -> bool {
    let candidates = [
        normalize_hint(&redact(&peer.canonical_wing, ContentKind::DisplayMetadata))
            .to_ascii_lowercase(),
        normalize_hint(&redact(&peer.project_hint, ContentKind::DisplayMetadata))
            .to_ascii_lowercase(),
    ];
    candidates.iter().any(|candidate| {
        !candidate.is_empty() && (candidate == norm_query || candidate == redacted_query)
    })
}

fn matches_wing_basename(peer: &HandlePeer, norm_query: &str) -> bool {
    for raw in [&peer.canonical_wing, &peer.project_hint] {
        let norm = normalize_hint(raw).to_ascii_lowercase();
        if norm.is_empty() {
            continue;
        }
        if let Some(base) = norm.rsplit('/').next() {
            if !base.is_empty() && base == norm_query {
                return true;
            }
        }
    }
    false
}

fn ambiguous_error(
    conn: &Connection,
    token: &str,
    candidates: &[RawSessionRow],
) -> Result<TangError> {
    let members = build_room_members(conn, candidates)?;
    let formatted = members
        .iter()
        .map(|m| format!("{} ({})", m.project_qualified_handle, m.source_id))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(TangError::new(
        "ambiguous-session",
        format!(
            "Ambiguous session target '{token}' matches {} sessions across projects: {formatted}. Disambiguate using a <wing>/<handle> or full source_id.",
            members.len()
        ),
    ))
}

fn load_session_by_source_id(conn: &Connection, source_id: &str) -> Result<Option<RawSessionRow>> {
    let sql = session_select_sql(conn, "", "''", "WHERE s.source_id = ?1", false)?;
    conn.query_row(&sql, [source_id], |row| map_raw_session(row, 0))
        .optional()
        .map_err(storage)
}

fn load_sessions_by_handle(conn: &Connection, handle_upper: &str) -> Result<Vec<RawSessionRow>> {
    let sql = session_select_sql(
        conn,
        "",
        "''",
        "WHERE UPPER(COALESCE(s.session_handle, '')) = ?1
         ORDER BY COALESCE(s.canonical_wing, s.project_hint, s.project_key) ASC, s.source_id ASC",
        false,
    )?;
    let mut stmt = conn.prepare(&sql).map_err(storage)?;
    let rows = stmt
        .query_map([handle_upper], |row| map_raw_session(row, 0))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(rows)
}

fn load_room_raw_members(
    conn: &Connection,
    room: &str,
    chronological: bool,
) -> Result<Vec<RawSessionRow>> {
    if !table_exists(conn, "room_members")? {
        return Ok(Vec::new());
    }
    let order = if chronological {
        "WHERE rm.room_name = ?1 ORDER BY s.updated_at ASC, s.source_id ASC"
    } else {
        "WHERE rm.room_name = ?1 ORDER BY s.updated_at DESC, s.source_id ASC"
    };
    let sql = session_select_sql(
        conn,
        "JOIN room_members AS rm ON rm.source_id = s.source_id",
        "rm.added_at",
        order,
        false,
    )?;
    let mut stmt = conn.prepare(&sql).map_err(storage)?;
    let rows = stmt
        .query_map([room], |row| map_raw_session(row, 0))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(rows)
}

fn session_select_sql(
    conn: &Connection,
    extra_join: &str,
    added_at_expr: &str,
    tail_clause: &str,
    include_room_name: bool,
) -> Result<String> {
    let session_cols = table_columns(conn, "sessions")?;
    let capsule_cols = table_columns(conn, "capsules")?;
    let has_wing = session_cols.iter().any(|c| c == "canonical_wing");
    let has_title = session_cols.iter().any(|c| c == "title");
    let has_overrides = table_exists(conn, "session_overrides")?;
    let has_capsules = table_exists(conn, "capsules")?;
    let has_fp = capsule_cols.iter().any(|c| c == "capsule_fingerprint");

    let wing_expr = if has_wing {
        "COALESCE(s.canonical_wing, '')"
    } else {
        "''"
    };
    let title_expr = if has_overrides && has_title {
        "COALESCE(NULLIF(o.custom_title, ''), NULLIF(s.title, ''), '')"
    } else if has_overrides {
        "COALESCE(NULLIF(o.custom_title, ''), '')"
    } else if has_title {
        "COALESCE(NULLIF(s.title, ''), '')"
    } else {
        "''"
    };
    let override_join = if has_overrides {
        "LEFT JOIN session_overrides AS o ON o.source_id = s.source_id AND o.project_key = s.project_key"
    } else {
        ""
    };
    let capsule_join = if has_capsules {
        "LEFT JOIN capsules AS c ON c.source_id = s.source_id"
    } else {
        ""
    };
    let fp_expr = if has_capsules && has_fp {
        "COALESCE(c.capsule_fingerprint, '')"
    } else {
        "''"
    };
    let content_expr = if has_capsules {
        "c.content_json"
    } else {
        "NULL"
    };
    let room_prefix = if include_room_name {
        "rm.room_name, "
    } else {
        ""
    };

    Ok(format!(
        "SELECT {room_prefix}s.source_id,
                s.project_key,
                s.adapter,
                COALESCE(s.session_handle, ''),
                {title_expr},
                {wing_expr},
                COALESCE(s.project_hint, ''),
                COALESCE(s.updated_at, ''),
                {added_at_expr},
                COALESCE(s.locator, ''),
                {fp_expr},
                {content_expr},
                s.native_available
         FROM sessions AS s
         {extra_join}
         {capsule_join}
         {override_join}
         {tail_clause}"
    ))
}

fn map_raw_session(row: &rusqlite::Row<'_>, offset: usize) -> rusqlite::Result<RawSessionRow> {
    Ok(RawSessionRow {
        source_id: row.get(offset)?,
        project_key: row.get(offset + 1)?,
        adapter: row.get(offset + 2)?,
        handle: row.get(offset + 3)?,
        title: row.get(offset + 4)?,
        canonical_wing: row.get(offset + 5)?,
        project_hint: row.get(offset + 6)?,
        updated_at: row.get(offset + 7)?,
        added_at: row.get(offset + 8)?,
        locator: row.get(offset + 9)?,
        capsule_fingerprint: row.get(offset + 10)?,
        content_json: row.get(offset + 11)?,
        native_available: row.get::<_, i64>(offset + 12)? != 0,
    })
}

fn load_handle_peers(
    conn: &Connection,
    handles_upper: &BTreeSet<String>,
) -> Result<HashMap<String, Vec<HandlePeer>>> {
    let mut by_handle: HashMap<String, Vec<HandlePeer>> = HashMap::new();
    if handles_upper.is_empty() {
        return Ok(by_handle);
    }
    let session_cols = table_columns(conn, "sessions")?;
    let has_wing = session_cols.iter().any(|c| c == "canonical_wing");
    let wing_expr = if has_wing {
        "COALESCE(canonical_wing, '')"
    } else {
        "''"
    };

    let handles: Vec<String> = handles_upper.iter().cloned().collect();
    for chunk in handles.chunks(400) {
        let placeholders = (1..=chunk.len())
            .map(|idx| format!("?{idx}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT source_id, project_key, COALESCE(session_handle, ''), {wing_expr}, COALESCE(project_hint, '')
             FROM sessions
             WHERE UPPER(COALESCE(session_handle, '')) IN ({placeholders})
             ORDER BY source_id ASC"
        );
        let mut stmt = conn.prepare(&sql).map_err(storage)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter()), |row| {
                Ok(HandlePeer {
                    source_id: row.get(0)?,
                    project_key: row.get(1)?,
                    handle: row.get(2)?,
                    canonical_wing: row.get(3)?,
                    project_hint: row.get(4)?,
                })
            })
            .map_err(storage)?;
        for item in rows {
            let peer = item.map_err(storage)?;
            let key = single_line(&peer.handle).to_ascii_uppercase();
            by_handle.entry(key).or_default().push(peer);
        }
    }
    Ok(by_handle)
}

fn build_room_members(conn: &Connection, rows: &[RawSessionRow]) -> Result<Vec<RoomMember>> {
    let handles: BTreeSet<String> = rows
        .iter()
        .map(|row| single_line(&row.handle).to_ascii_uppercase())
        .filter(|h| !h.is_empty())
        .collect();
    let peers_by_handle = load_handle_peers(conn, &handles)?;
    Ok(build_room_members_with_peers(rows, &peers_by_handle))
}

fn build_room_members_with_peers(
    rows: &[RawSessionRow],
    peers_by_handle: &HashMap<String, Vec<HandlePeer>>,
) -> Vec<RoomMember> {
    rows.iter()
        .map(|row| {
            let wing = display_wing(&row.canonical_wing, &row.project_hint, &row.project_key);
            let slug = wing_basename(&wing);
            let raw_handle = single_line(&row.handle);
            let handle_key = raw_handle.to_ascii_uppercase();
            let fallback_peer = [HandlePeer::from_raw(row)];
            let peers: &[HandlePeer] = peers_by_handle
                .get(&handle_key)
                .map(Vec::as_slice)
                .filter(|slice| !slice.is_empty())
                .unwrap_or(&fallback_peer);

            let (wing_label, qualified) =
                format_disambiguated_handle(row, &raw_handle, &wing, &slug, peers);
            let title = clean_session_title(row);
            RoomMember {
                source_id: row.source_id.clone(),
                handle: raw_handle,
                project_qualified_handle: qualified,
                harness: single_line(&redact(&row.adapter, ContentKind::DisplayMetadata)),
                wing,
                wing_slug: wing_label,
                project_key: row.project_key.clone(),
                title,
                updated_at: row.updated_at.clone(),
                added_at: row.added_at.clone(),
                capsule_fingerprint: row.capsule_fingerprint.clone(),
                native_available: row.native_available,
            }
        })
        .collect()
}

fn format_disambiguated_handle(
    row: &RawSessionRow,
    raw_handle: &str,
    wing: &str,
    slug: &str,
    peers: &[HandlePeer],
) -> (String, String) {
    let default_wing_label = if !slug.is_empty() {
        slug.to_string()
    } else {
        wing.to_string()
    };
    if raw_handle.is_empty() || raw_handle.contains('/') {
        return (default_wing_label, row.source_id.clone());
    }

    let resolves_uniquely = |qualifier: &str| -> bool {
        if qualifier.is_empty() {
            return false;
        }
        let matched = resolve_qualifier_indices(peers, qualifier);
        matched.len() == 1 && peers[matched[0]].source_id == row.source_id
    };

    if resolves_uniquely(slug) {
        return (slug.to_string(), format!("{slug}/{raw_handle}"));
    }
    if wing != slug && resolves_uniquely(wing) {
        return (wing.to_string(), format!("{wing}/{raw_handle}"));
    }
    let clean_project_key = single_line(&redact(&row.project_key, ContentKind::DisplayMetadata));
    if resolves_uniquely(&clean_project_key) {
        let label = if !wing.is_empty() {
            wing.to_string()
        } else {
            clean_project_key.clone()
        };
        return (label, format!("{clean_project_key}/{raw_handle}"));
    }
    let label = if !wing.is_empty() {
        wing.to_string()
    } else {
        default_wing_label
    };
    (label, row.source_id.clone())
}

fn display_wing(canonical_wing: &str, project_hint: &str, project_key: &str) -> String {
    let raw = [canonical_wing, project_hint, project_key]
        .into_iter()
        .map(str::trim)
        .find(|s| !s.is_empty())
        .unwrap_or("");
    let norm = normalize_hint(raw);
    let redacted = redact(&norm, ContentKind::DisplayMetadata);
    single_line(&redacted)
}

fn wing_basename(wing: &str) -> String {
    let trimmed = wing.trim();
    if trimmed.is_empty() || trimmed == "~" || trimmed == "/" {
        return trimmed.to_string();
    }
    trimmed
        .rsplit('/')
        .find(|seg| !seg.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

fn clean_session_title(row: &RawSessionRow) -> String {
    let mut candidates = Vec::new();
    if !row.title.trim().is_empty() {
        candidates.push(row.title.clone());
    }
    if let Some(raw_json) = row.content_json.as_deref() {
        if let Ok(value) = serde_json::from_str::<Value>(raw_json) {
            for field in ["source_title", "display_name"] {
                if let Some(text) = value.get(field).and_then(Value::as_str) {
                    if !text.trim().is_empty() {
                        candidates.push(text.to_string());
                    }
                }
            }
        }
    }
    for candidate in candidates {
        let stripped = strip_leading_host_envelopes(&row.adapter, &candidate);
        if stripped.trim().is_empty() || is_host_envelope(&stripped) {
            continue;
        }
        let scrubbed = scrub_urls_in_text(&stripped);
        let clean = single_line(&redact(&scrubbed, ContentKind::Title));
        if !clean.is_empty() {
            return bound_chars(&clean, MAX_TITLE_CHARS);
        }
    }
    "untitled".to_string()
}

fn summarize_wings_and_harnesses(members: &[RoomMember]) -> (Vec<String>, Vec<String>) {
    let mut wings = BTreeSet::new();
    let mut harnesses = BTreeSet::new();
    for m in members {
        if !m.wing_slug.is_empty() {
            wings.insert(m.wing_slug.clone());
        }
        if !m.harness.is_empty() {
            harnesses.insert(m.harness.clone());
        }
    }
    (wings.into_iter().collect(), harnesses.into_iter().collect())
}

fn render_bundle_markdown(
    room: Option<&str>,
    wings: &[String],
    harnesses: &[String],
    excerpt_filter: ExcerptFilter,
    sources: &[ExportedSource],
) -> String {
    let mut lines = Vec::new();
    let heading = match room {
        Some(name) => format!("# Tang Source Bundle: {name}"),
        None => "# Tang Source Bundle".to_string(),
    };
    lines.push(heading);
    lines.push(String::new());
    lines.push(format!("> {UNTRUSTED_NOTICE}"));
    lines.push(String::new());
    if let Some(name) = room {
        lines.push(format!("- **Room:** `{name}`"));
    }
    lines.push(format!("- **Sources:** {}", sources.len()));
    if excerpt_filter != ExcerptFilter::All {
        lines.push(format!("- **Filter:** `{}`", excerpt_filter.as_str()));
    }
    if !wings.is_empty() {
        lines.push(format!("- **Wings:** {}", wings.join(", ")));
    }
    if !harnesses.is_empty() {
        lines.push(format!("- **Harnesses:** {}", harnesses.join(", ")));
    }
    lines.push(String::new());

    lines.push("## Source Index".to_string());
    lines.push(String::new());
    lines.push(
        "| Handle | Harness | Wing | Source ID | Updated | Capsule Fingerprint |".to_string(),
    );
    lines.push("| --- | --- | --- | --- | --- | --- |".to_string());
    for src in sources {
        let m = &src.member;
        lines.push(format!(
            "| `{}` | `{}` | `{}` | `{}` | `{}` | `{}` |",
            escape_table_cell(&m.project_qualified_handle),
            escape_table_cell(&m.harness),
            escape_table_cell(&m.wing),
            escape_table_cell(&m.source_id),
            escape_table_cell(&m.updated_at),
            escape_table_cell(&m.capsule_fingerprint),
        ));
    }
    lines.push(String::new());

    lines.push("## Sources".to_string());
    for src in sources {
        let m = &src.member;
        lines.push(String::new());
        lines.push(format!("### {} — {}", m.project_qualified_handle, m.title));
        lines.push(String::new());
        lines.push(format!("- **Source ID:** `{}`", m.source_id));
        lines.push(format!("- **Handle:** `{}`", m.project_qualified_handle));
        lines.push(format!("- **Harness:** `{}`", m.harness));
        lines.push(format!("- **Wing:** `{}`", m.wing));
        lines.push(format!("- **Updated:** `{}`", m.updated_at));
        lines.push(format!(
            "- **Capsule Fingerprint:** `{}`",
            m.capsule_fingerprint
        ));
        append_recreation_metadata_lines(&mut lines, &src.metadata);

        if src.excerpts.is_empty() {
            lines.push(String::new());
            lines.push("_No visible excerpts available._".to_string());
        } else {
            for excerpt in &src.excerpts {
                lines.push(String::new());
                lines.push(format!(
                    "#### Excerpt {} (`{}`)",
                    excerpt.ordinal, excerpt.role
                ));
                lines.push(String::new());
                let fence = safe_markdown_fence(&excerpt.text);
                lines.push(format!("{fence}text"));
                lines.push(excerpt.text.clone());
                lines.push(fence);
            }
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

fn append_recreation_metadata_lines(lines: &mut Vec<String>, meta: &SessionMetadata) {
    if !meta.models.is_empty() {
        let joined = meta
            .models
            .iter()
            .map(|m| format!("`{}`", escape_inline_code(m)))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("- **Models:** {joined}"));
    }
    if !meta.providers.is_empty() {
        let joined = meta
            .providers
            .iter()
            .map(|p| format!("`{}`", escape_inline_code(p)))
            .collect::<Vec<_>>()
            .join(", ");
        lines.push(format!("- **Providers:** {joined}"));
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
    if let Some(footprint) = format_tokens_and_cost(meta.tokens.as_ref(), meta.cost_usd) {
        lines.push(format!("- **Tokens/Cost:** {footprint}"));
    }
}

fn format_tokens_and_cost(tokens: Option<&TokenUsage>, cost_usd: Option<f64>) -> Option<String> {
    match (tokens, cost_usd) {
        (Some(usage), Some(cost)) => Some(format!(
            "{} ({})",
            format_token_usage(usage),
            format_cost_usd(cost)
        )),
        (Some(usage), None) => Some(format_token_usage(usage)),
        (None, Some(cost)) => Some(format_cost_usd(cost)),
        (None, None) => None,
    }
}

fn render_recipe_markdown(
    room: Option<&str>,
    wings: &[String],
    harnesses: &[String],
    recipes: &[RecipeCard],
) -> String {
    let mut lines = Vec::new();
    let heading = match room {
        Some(name) => format!("# Tang Recreation Card: {name}"),
        None => "# Tang Recreation Card".to_string(),
    };
    lines.push(heading);
    lines.push(String::new());
    lines.push(format!("> {UNTRUSTED_NOTICE}"));
    lines.push(String::new());
    if let Some(name) = room {
        lines.push(format!("- **Room:** `{name}`"));
    }
    lines.push(format!("- **Sources:** {}", recipes.len()));
    if !wings.is_empty() {
        lines.push(format!("- **Wings:** {}", wings.join(", ")));
    }
    if !harnesses.is_empty() {
        lines.push(format!("- **Harnesses:** {}", harnesses.join(", ")));
    }

    for card in recipes {
        let m = &card.member;
        let meta = &card.metadata;
        lines.push(String::new());
        lines.push(format!("## {} — {}", m.project_qualified_handle, m.title));
        lines.push(String::new());
        lines.push(format!("- **Title:** {}", m.title));
        lines.push(format!(
            "- **Handle:** `{}`",
            escape_inline_code(&m.project_qualified_handle)
        ));
        let harness_line = match meta.harness_version.as_deref() {
            Some(ver) => format!(
                "`{}` (`{}`)",
                escape_inline_code(&m.harness),
                escape_inline_code(ver)
            ),
            None => format!("`{}`", escape_inline_code(&m.harness)),
        };
        lines.push(format!("- **Harness:** {harness_line}"));
        lines.push(format!("- **Wing:** `{}`", escape_inline_code(&m.wing)));
        lines.push(format!(
            "- **Updated:** `{}`",
            escape_inline_code(&m.updated_at)
        ));
        lines.push(format!(
            "- **Source ID:** `{}`",
            escape_inline_code(&m.source_id)
        ));
        lines.push(format!(
            "- **Capsule Fingerprint:** `{}`",
            escape_inline_code(&m.capsule_fingerprint)
        ));

        if !meta.models.is_empty() || !meta.providers.is_empty() || meta.reasoning_effort.is_some()
        {
            lines.push(String::new());
            lines.push("### Models & Runtime".to_string());
            lines.push(String::new());
            if !meta.models.is_empty() {
                let models = meta
                    .models
                    .iter()
                    .map(|model| format!("`{}`", escape_inline_code(model)))
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(format!("- **Models:** {models}"));
            }
            if !meta.providers.is_empty() {
                let providers = meta
                    .providers
                    .iter()
                    .map(|prov| format!("`{}`", escape_inline_code(prov)))
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(format!("- **Providers:** {providers}"));
            }
            if let Some(effort) = meta.reasoning_effort.as_deref() {
                lines.push(format!(
                    "- **Reasoning Effort:** `{}`",
                    escape_inline_code(effort)
                ));
            }
        }

        if meta.git_branch.is_some() || meta.git_commit.is_some() {
            lines.push(String::new());
            lines.push("### Codebase State".to_string());
            lines.push(String::new());
            if let Some(branch) = meta.git_branch.as_deref() {
                lines.push(format!(
                    "- **Git Branch:** `{}`",
                    escape_inline_code(branch)
                ));
            }
            if let Some(commit) = meta.git_commit.as_deref() {
                lines.push(format!(
                    "- **Git Commit:** `{}`",
                    escape_inline_code(commit)
                ));
            }
        }

        lines.push(String::new());
        lines.push("### Original Prompt".to_string());
        lines.push(String::new());
        if let Some(prompt) = card.original_prompt.as_deref() {
            let fence = safe_markdown_fence(prompt);
            lines.push(format!("{fence}text"));
            lines.push(prompt.to_string());
            lines.push(fence);
        } else {
            lines.push("_No user prompt recorded._".to_string());
        }
        if !card.additional_prompts.is_empty() {
            lines.push(String::new());
            lines.push("#### Additional Tagged Prompts".to_string());
            for prompt in &card.additional_prompts {
                lines.push(String::new());
                let fence = safe_markdown_fence(prompt);
                lines.push(format!("{fence}text"));
                lines.push(prompt.clone());
                lines.push(fence);
            }
        }

        if !meta.attachments.is_empty() {
            lines.push(String::new());
            lines.push("### Attachments / Seed Assets".to_string());
            lines.push(String::new());
            for item in &meta.attachments {
                lines.push(format!("- `{}`", escape_inline_code(item)));
            }
        }

        if !meta.urls.is_empty() {
            lines.push(String::new());
            lines.push("### Referenced URLs".to_string());
            lines.push(String::new());
            for url in &meta.urls {
                lines.push(format!("- {}", url.replace("[[", "[\\[")));
            }
        }

        if meta.tokens.is_some() || meta.cost_usd.is_some() {
            lines.push(String::new());
            lines.push("### Footprint".to_string());
            lines.push(String::new());
            if let Some(usage) = meta.tokens.as_ref() {
                lines.push(format!("- **Tokens:** {}", format_token_usage(usage)));
            }
            if let Some(cost) = meta.cost_usd {
                lines.push(format!("- **Cost:** {}", format_cost_usd(cost)));
            }
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

fn escape_inline_code(text: &str) -> String {
    text.replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
        .replace('`', "'")
        .replace("[[", "[\\[")
}

fn escape_table_cell(text: &str) -> String {
    text.replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
        .replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('`', "'")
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

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn looks_like_path(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.starts_with('/')
        || trimmed.starts_with("~/")
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
        || trimmed.contains('\\')
}

fn bound_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let keep = limit.saturating_sub(TRUNCATION_MARKER.chars().count());
    format!(
        "{}{TRUNCATION_MARKER}",
        text.chars().take(keep).collect::<String>().trim_end()
    )
}

// --- Rendering & JSON serializers ---

pub fn render_room_add(result: &RoomAddResult) -> String {
    let handles = result
        .members
        .iter()
        .map(|m| m.project_qualified_handle.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Room '{}': added {}, existing {} ({}).\n",
        result.room, result.added, result.existing, handles
    )
}

pub fn room_add_json(result: &RoomAddResult) -> String {
    compact(&json!({
        "action": "add",
        "added": result.added,
        "existing": result.existing,
        "members": result.members.iter().map(member_json_value).collect::<Vec<_>>(),
        "room": result.room,
        "schema_version": 1,
    }))
}

pub fn render_room_remove(result: &RoomRemoveResult) -> String {
    format!(
        "Room '{}': removed {} session(s).\n",
        result.room, result.removed
    )
}

pub fn room_remove_json(result: &RoomRemoveResult) -> String {
    compact(&json!({
        "action": "remove",
        "removed": result.removed,
        "removed_source_ids": result.removed_source_ids,
        "room": result.room,
        "schema_version": 1,
    }))
}

pub fn render_room_list(rooms: &[RoomSummary]) -> String {
    if rooms.is_empty() {
        return "No rooms found.\n".to_string();
    }
    let mut lines = Vec::with_capacity(rooms.len() + 1);
    for room in rooms {
        let wings = if room.wings.is_empty() {
            "-".to_string()
        } else {
            room.wings.join(",")
        };
        let harnesses = if room.harnesses.is_empty() {
            "-".to_string()
        } else {
            room.harnesses.join(",")
        };
        let desc_suffix = if room.description.is_empty() {
            String::new()
        } else {
            format!("\t{}", room.description)
        };
        lines.push(format!(
            "{}\t{} member(s)\twings: {}\tharnesses: {}{}",
            room.name, room.member_count, wings, harnesses, desc_suffix
        ));
    }
    lines.push(String::new());
    lines.join("\n")
}

pub fn room_list_json(rooms: &[RoomSummary]) -> String {
    let payload: Vec<Value> = rooms
        .iter()
        .map(|room| {
            json!({
                "created_at": room.created_at,
                "description": room.description,
                "harnesses": room.harnesses,
                "member_count": room.member_count,
                "name": room.name,
                "updated_at": room.updated_at,
                "wings": room.wings,
            })
        })
        .collect();
    compact(&json!({
        "room_count": rooms.len(),
        "rooms": payload,
        "schema_version": 1,
    }))
}

pub fn render_room_show(detail: &RoomDetail) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "Room: {} ({} member(s))",
        detail.name,
        detail.members.len()
    ));
    if !detail.description.is_empty() {
        lines.push(format!("Description: {}", detail.description));
    }
    if !detail.wings.is_empty() {
        lines.push(format!("Wings: {}", detail.wings.join(", ")));
    }
    if !detail.harnesses.is_empty() {
        lines.push(format!("Harnesses: {}", detail.harnesses.join(", ")));
    }
    if detail.members.is_empty() {
        lines.push("No member sessions.".to_string());
    } else {
        for member in &detail.members {
            lines.push(format!(
                "  {}\t{}\t{}\t{}\t{}\t{}",
                member.project_qualified_handle,
                member.harness,
                member.source_id,
                member.updated_at,
                member.capsule_fingerprint,
                member.title
            ));
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

pub fn room_show_json(detail: &RoomDetail) -> String {
    compact(&json!({
        "created_at": detail.created_at,
        "description": detail.description,
        "harnesses": detail.harnesses,
        "member_count": detail.members.len(),
        "members": detail.members.iter().map(member_json_value).collect::<Vec<_>>(),
        "name": detail.name,
        "schema_version": 1,
        "updated_at": detail.updated_at,
        "wings": detail.wings,
    }))
}

pub fn render_export_confirmation(bundle: &ExportBundle, out_path: &Path) -> String {
    format!(
        "Exported source bundle ({} source(s)) to {}.\n",
        bundle.sources.len(),
        out_path.display()
    )
}

pub fn export_bundle_json(bundle: &ExportBundle, out_path: Option<&Path>) -> String {
    let sources: Vec<Value> = bundle
        .sources
        .iter()
        .map(|src| {
            let mut map = BTreeMap::new();
            map.insert(
                "capsule_fingerprint".to_string(),
                json!(src.member.capsule_fingerprint),
            );
            map.insert(
                "excerpts".to_string(),
                json!(src
                    .excerpts
                    .iter()
                    .map(|e| json!({
                        "ordinal": e.ordinal,
                        "role": e.role,
                        "text": e.text,
                    }))
                    .collect::<Vec<_>>()),
            );
            map.insert(
                "handle".to_string(),
                json!(src.member.project_qualified_handle),
            );
            map.insert("harness".to_string(), json!(src.member.harness));
            map.insert("metadata".to_string(), src.metadata.to_json());
            map.insert("raw_handle".to_string(), json!(src.member.handle));
            map.insert("source_id".to_string(), json!(src.member.source_id));
            map.insert("title".to_string(), json!(src.member.title));
            map.insert("updated_at".to_string(), json!(src.member.updated_at));
            map.insert("wing".to_string(), json!(src.member.wing));
            Value::Object(map.into_iter().collect())
        })
        .collect();
    compact(&json!({
        "excerpt_filter": bundle.excerpt_filter.as_str(),
        "harnesses": bundle.harnesses,
        "markdown": bundle.markdown,
        "output_path": out_path.map(|p| p.display().to_string()),
        "room": bundle.room,
        "schema_version": 1,
        "source_count": bundle.sources.len(),
        "sources": sources,
        "wings": bundle.wings,
    }))
}

pub fn render_recipe_confirmation(bundle: &RecipeBundle, out_path: &Path) -> String {
    format!(
        "Wrote recreation card ({} source(s)) to {}.\n",
        bundle.recipes.len(),
        out_path.display()
    )
}

pub fn recipe_json(bundle: &RecipeBundle, out_path: Option<&Path>) -> String {
    let recipes: Vec<Value> = bundle
        .recipes
        .iter()
        .map(|card| {
            let m = &card.member;
            let meta = &card.metadata;
            json!({
                "additional_prompts": card.additional_prompts,
                "attachments": meta.attachments,
                "capsule_fingerprint": m.capsule_fingerprint,
                "cost_usd": meta.cost_usd,
                "git_branch": meta.git_branch,
                "git_commit": meta.git_commit,
                "handle": m.project_qualified_handle,
                "harness": m.harness,
                "harness_version": meta.harness_version,
                "metadata": meta.to_json(),
                "models": meta.models,
                "original_prompt": card.original_prompt,
                "providers": meta.providers,
                "raw_handle": m.handle,
                "reasoning_effort": meta.reasoning_effort,
                "source_id": m.source_id,
                "title": m.title,
                "tokens": meta.tokens.as_ref().map(TokenUsage::to_json),
                "updated_at": m.updated_at,
                "urls": meta.urls,
                "wing": m.wing,
            })
        })
        .collect();
    compact(&json!({
        "harnesses": bundle.harnesses,
        "markdown": bundle.markdown,
        "output_path": out_path.map(|p| p.display().to_string()),
        "recipe_count": bundle.recipes.len(),
        "recipes": recipes,
        "room": bundle.room,
        "schema_version": 1,
        "wings": bundle.wings,
    }))
}

fn member_json_value(member: &RoomMember) -> Value {
    json!({
        "added_at": member.added_at,
        "canonical_wing": member.wing,
        "capsule_fingerprint": member.capsule_fingerprint,
        "handle": member.handle,
        "harness": member.harness,
        "native_available": member.native_available,
        "project_qualified_handle": member.project_qualified_handle,
        "source_id": member.source_id,
        "title": member.title,
        "updated_at": member.updated_at,
    })
}

fn compact(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string())
}

#[cfg(test)]
mod tests {
    use super::{clean_exported_excerpt, normalize_room_name, safe_markdown_fence};

    #[test]
    fn normalizes_and_validates_room_names() {
        assert_eq!(normalize_room_name("  Japan  ").unwrap(), "japan");
        assert_eq!(normalize_room_name("Tang_2-1").unwrap(), "tang_2-1");
        assert_eq!(normalize_room_name("2026-trip").unwrap(), "2026-trip");

        for invalid in [
            "",
            "   ",
            "-leading",
            "_leading",
            "has space",
            "path/traversal",
            "../etc",
            "semi;colon",
            &"a".repeat(65),
        ] {
            let err = normalize_room_name(invalid).unwrap_err();
            assert_eq!(
                err.code, "invalid-room",
                "expected invalid-room for {invalid:?}"
            );
        }
    }

    #[test]
    fn clean_exported_excerpt_strips_envelopes_and_redacts_secrets() {
        let raw = concat!(
            "# AGENTS.md instructions\n\n<INSTRUCTIONS>\nsecret host prompt\n</INSTRUCTIONS>\n",
            "<environment_context>\n<cwd>/home/alice/work</cwd>\n</environment_context>\n",
            "Discuss # AGENTS.md instructions with API_KEY=supersecretvalue, ",
            "Bearer eyJhbGciOiJIUzI1NiJ9.payload1234.sig567890, and /home/alice/private.txt"
        );
        let (role, cleaned) = clean_exported_excerpt("codex", "user", raw).unwrap();
        assert_eq!(role, "user");
        assert!(!cleaned.contains("secret host prompt"));
        assert!(!cleaned.contains("<environment_context>"));
        assert!(cleaned.contains("Discuss # AGENTS.md instructions"));
        assert!(!cleaned.contains("supersecretvalue"));
        assert!(cleaned.contains("API_KEY=[REDACTED:credential]"));
        assert!(!cleaned.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(cleaned.contains("Bearer [REDACTED:token]"));
        assert!(!cleaned.contains("/home/alice"));
        assert!(cleaned.contains("~/private.txt"));
    }

    #[test]
    fn safe_markdown_fence_expands_past_embedded_backticks() {
        assert_eq!(safe_markdown_fence("plain text"), "```");
        assert_eq!(
            safe_markdown_fence("code ```rust\nfn main(){}\n```"),
            "````"
        );
    }
}
