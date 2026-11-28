//! Shared writer for per-project session rows. Native logs are never modified.

use crate::config::{load_config, TangConfig};
pub use crate::envelope::{is_host_envelope, strip_leading_host_envelopes};
use crate::error::{storage, Result, TangError};
use crate::metadata::{
    extract_attachments, extract_auto_prompt_rooms, extract_first_prompt_for_adapter,
    extract_sanitized_urls, SessionMetadata,
};
use crate::project::{normalize_hint, resolve_canonical_wing};
use crate::redact::{redact, ContentKind};
use crate::timeutil::rfc3339_now;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::Path;
use std::time::Duration;

const GLOBAL_INDEX_SCOPE: &str = "global";
const INDEX_SCHEMA_VERSION: i64 = 11;
const CHECKPOINT_SCHEMA_VERSION: i64 = 6;
const CAPSULES_FTS_V2_COLUMNS: [&str; 6] = [
    "source_id",
    "project_key",
    "title",
    "labels",
    "project",
    "search_text",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CapsulesFtsSchema {
    Missing,
    Legacy,
    MultiColumn,
}

/// Deterministic SHA-256 fingerprint of cleaned capsule bytes (shared
/// invalidation key for wiki staleness and embedding updates).
pub fn compute_capsule_fingerprint(content_json: &str, search_text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(content_json.as_bytes());
    hasher.update(b"\0");
    hasher.update(search_text.as_bytes());
    format!("{:x}", hasher.finalize())
}

/// Fallback timestamp for stores whose transcript rows carry no usable time.
pub fn file_updated_at(path: &Path) -> String {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|duration| crate::timeutil::rfc3339_secs(duration.as_secs()))
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
}

#[derive(Debug, Clone)]
pub struct SavedSession {
    pub source_id: String,
    pub native_id: String,
    pub namespace: String,
    pub locator: String,
    pub fingerprint: String,
    pub project_hint: String,
    pub started_at: String,
    pub updated_at: String,
    pub health: String,
    pub title: Option<String>,
    pub search_text: String,
    pub content_json: String,
    pub capsule_fingerprint: String,
    pub byte_count: i64,
    pub metadata: SessionMetadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexWrite {
    pub indexed: i64,
    pub deleted: i64,
    pub unchanged: i64,
}

/// The Python adapter checkpoint shape: source id to native fingerprint, plus
/// the subset that parsed cleanly on the last scan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checkpoint {
    pub fingerprints: BTreeMap<String, String>,
    pub validated: HashSet<String>,
}

impl Checkpoint {
    pub fn should_skip(&self, source_id: &str, fingerprint: &str) -> bool {
        self.fingerprints
            .get(source_id)
            .is_some_and(|stored| stored == fingerprint)
            && self.validated.contains(source_id)
    }

    pub fn remember(&mut self, source_id: &str, fingerprint: &str, valid: bool) {
        self.fingerprints
            .insert(source_id.to_string(), fingerprint.to_string());
        if valid {
            self.validated.insert(source_id.to_string());
        } else {
            self.validated.remove(source_id);
        }
    }

    pub fn forget(&mut self, source_id: &str) {
        self.fingerprints.remove(source_id);
        self.validated.remove(source_id);
    }
}

pub struct SessionDraft<'a> {
    pub adapter: &'a str,
    pub namespace: &'a str,
    pub native_id: &'a str,
    pub locator: &'a str,
    pub fingerprint: &'a str,
    pub project_hint: &'a str,
    pub started_at: &'a str,
    pub updated_at: &'a str,
    pub health: &'a str,
    pub title: Option<String>,
    pub turns: Vec<(String, String)>,
    pub metadata: SessionMetadata,
}

pub fn finish_session(draft: SessionDraft<'_>) -> std::result::Result<SavedSession, String> {
    let SessionDraft {
        adapter,
        namespace,
        native_id,
        locator,
        fingerprint,
        project_hint,
        started_at,
        updated_at,
        health,
        title,
        turns,
        mut metadata,
    } = draft;
    let stripped = turns
        .into_iter()
        .map(|(role, text)| {
            let cleaned = if role == "user" {
                strip_leading_host_envelopes(adapter, &text)
            } else {
                text
            };
            (role, cleaned)
        })
        .collect::<Vec<_>>();
    if metadata.first_prompt.is_none() {
        metadata.first_prompt = extract_first_prompt_for_adapter(adapter, &stripped);
    }
    metadata.urls.extend(extract_sanitized_urls(&stripped));
    metadata.attachments.extend(extract_attachments(&stripped));
    metadata
        .auto_rooms
        .extend(extract_auto_prompt_rooms(&stripped));
    metadata.normalize();
    let redacted = stripped
        .into_iter()
        .map(|(role, cleaned)| (role, redact(&cleaned, ContentKind::VisibleText)))
        .filter(|(_, text)| !text.trim().is_empty())
        .collect::<Vec<_>>();
    // Match the Python capsule: keep the first user task plus the most recent
    // turns, instead of the oldest four turns of a long session.
    let selected = selected_turns(&redacted);
    let derived = selected
        .iter()
        .find(|&&index| redacted[index].0 == "user")
        .map(|&index| bound_chars(&redacted[index].1, 96));
    let title = title
        .map(|value| strip_leading_host_envelopes(adapter, &value))
        .map(|value| redact(&value, ContentKind::Title))
        .filter(|value| !value.trim().is_empty())
        .or(derived);
    let search_text = bound_chars(
        &selected
            .iter()
            .map(|&index| redacted[index].1.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        6_000,
    );
    let excerpts = selected
        .iter()
        .map(|&index| {
            let (role, text) = &redacted[index];
            json!({
                "role": role,
                "text": bound_chars(text, 500),
            })
        })
        .collect::<Vec<_>>();
    let content = json!({
        "display_name": title.clone().unwrap_or_else(|| format!("{adapter} session")),
        "excerpts": excerpts,
        "harness": adapter,
        "schema_version": 1,
        "source_title": title,
    });
    let encoded = serde_json::to_string(&content).unwrap_or_else(|_| "{}".to_string());
    if encoded.len() > 8_192 {
        return Err(format!("{adapter} capsule exceeds 8 KiB for {locator}"));
    }
    let capsule_fingerprint = compute_capsule_fingerprint(&encoded, &search_text);
    Ok(SavedSession {
        source_id: format!("{adapter}:{namespace}:{native_id}"),
        native_id: native_id.to_string(),
        namespace: namespace.to_string(),
        locator: locator.to_string(),
        fingerprint: fingerprint.to_string(),
        project_hint: project_hint.to_string(),
        started_at: started_at.to_string(),
        updated_at: updated_at.to_string(),
        health: health.to_string(),
        title,
        search_text,
        capsule_fingerprint,
        byte_count: encoded.len() as i64,
        content_json: encoded,
        metadata,
    })
}

fn selected_turns(turns: &[(String, String)]) -> Vec<usize> {
    let mut selected = (turns.len().saturating_sub(4)..turns.len()).collect::<Vec<_>>();
    if let Some(first_user) = turns.iter().position(|(role, _)| role.as_str() == "user") {
        if !selected.contains(&first_user) {
            selected.push(first_user);
        }
    }
    selected.sort_unstable();
    selected
}

fn bound_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let keep = limit.saturating_sub("…[Truncated]".chars().count());
    format!(
        "{}…[Truncated]",
        text.chars().take(keep).collect::<String>().trim_end()
    )
}

pub struct IndexScope<'a> {
    pub project_key: &'a str,
    pub adapter: &'a str,
    pub namespace: &'a str,
    pub handle_prefix: &'a str,
}

pub fn write_sessions(
    database_path: &Path,
    scope: IndexScope<'_>,
    sessions: &[SavedSession],
    protected: &HashSet<String>,
    checkpoint: &mut Checkpoint,
    checkpoint_safe: bool,
) -> Result<IndexWrite> {
    let mut database = open_project_database(database_path)?;
    let config = load_config();
    let indexed_at = rfc3339_now();
    let tx = database
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    let mut place_cache: std::collections::HashMap<String, crate::project::SessionPlace> =
        std::collections::HashMap::new();
    let mut wing_cache: std::collections::HashMap<
        (String, String),
        crate::project::WingResolution,
    > = std::collections::HashMap::new();
    let mut indexed = 0;
    for session in sessions {
        let place = place_cache
            .entry(session.project_hint.clone())
            .or_insert_with(|| {
                crate::project::place_session(&session.project_hint, scope.project_key)
            });
        let wing = wing_cache
            .entry((session.project_hint.clone(), place.project_key.clone()))
            .or_insert_with(|| {
                resolve_canonical_wing(&session.project_hint, &place.project_key, &config)
            });
        upsert(
            &tx,
            scope.adapter,
            scope.handle_prefix,
            session,
            &place.project_key,
            &wing.canonical_wing,
            &indexed_at,
        )?;
        upsert_session_metadata(
            &tx,
            &session.source_id,
            &session.metadata,
            &session.updated_at,
        )?;
        upsert_project_alias(
            &tx,
            &session.project_hint,
            &place.project_key,
            &wing.canonical_wing,
            &wing.resolution_source,
            &indexed_at,
        )?;
        replace_directory_tag(&tx, &session.source_id, &place.directory_tag)?;
        enroll_auto_rooms(
            &tx,
            &session.source_id,
            &session.metadata.auto_rooms,
            &indexed_at,
        )?;
        sync_session_fts(&tx, &session.source_id)?;
        checkpoint.remember(&session.source_id, &session.fingerprint, true);
        indexed += 1;
    }
    let deleted = if checkpoint_safe {
        delete_missing(
            &tx,
            scope.project_key,
            scope.adapter,
            scope.namespace,
            checkpoint,
            protected,
        )?
    } else {
        0
    };
    let unchanged = checkpoint.validated.len().saturating_sub(indexed as usize) as i64;
    if checkpoint_safe {
        save_checkpoint(
            &tx,
            scope.adapter,
            scope.namespace,
            scope.project_key,
            checkpoint,
            &indexed_at,
        )?;
    }
    tx.commit().map_err(storage)?;
    Ok(IndexWrite {
        indexed,
        deleted,
        unchanged,
    })
}

pub fn load_checkpoint(
    database_path: &Path,
    _project_key: &str,
    adapter: &str,
    namespace: &str,
) -> Result<Checkpoint> {
    let database = open_project_database(database_path)?;
    load_checkpoint_from(&database, adapter, namespace)
}

fn load_checkpoint_from(
    connection: &Connection,
    adapter: &str,
    namespace: &str,
) -> Result<Checkpoint> {
    let raw: Option<String> = connection
        .query_row(
            "SELECT cursor FROM adapter_checkpoints
             WHERE adapter = ?1 AND source_namespace = ?2 AND project_key = ?3",
            rusqlite::params![adapter, namespace, GLOBAL_INDEX_SCOPE],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    let Some(raw) = raw else {
        return Ok(Checkpoint::default());
    };
    let Ok(value) = serde_json::from_str::<Value>(&raw) else {
        return Ok(Checkpoint::default());
    };
    if value.get("schema_version").and_then(Value::as_i64) != Some(CHECKPOINT_SCHEMA_VERSION) {
        return Ok(Checkpoint::default());
    }
    let Some(fingerprints) = value.get("fingerprints").and_then(Value::as_object) else {
        return Ok(Checkpoint::default());
    };
    let mut checkpoint = Checkpoint::default();
    for (source_id, fingerprint) in fingerprints {
        let Some(fingerprint) = fingerprint.as_str() else {
            return Ok(Checkpoint::default());
        };
        checkpoint
            .fingerprints
            .insert(source_id.clone(), fingerprint.to_string());
    }
    if let Some(validated) = value.get("validated").and_then(Value::as_array) {
        for source_id in validated {
            if let Some(source_id) = source_id.as_str() {
                if checkpoint.fingerprints.contains_key(source_id) {
                    checkpoint.validated.insert(source_id.to_string());
                }
            }
        }
    }
    Ok(checkpoint)
}

fn save_checkpoint(
    connection: &Connection,
    adapter: &str,
    namespace: &str,
    _project_key: &str,
    checkpoint: &Checkpoint,
    updated_at: &str,
) -> Result<()> {
    let mut validated = checkpoint
        .validated
        .iter()
        .filter(|source_id| checkpoint.fingerprints.contains_key(*source_id))
        .cloned()
        .collect::<Vec<_>>();
    validated.sort();
    let cursor = serde_json::to_string(&json!({
        "schema_version": CHECKPOINT_SCHEMA_VERSION,
        "fingerprints": checkpoint.fingerprints,
        "validated": validated,
    }))
    .unwrap_or_else(|_| "{}".to_string());
    connection
        .execute(
            "INSERT INTO adapter_checkpoints(
                adapter, source_namespace, project_key, cursor, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(adapter, source_namespace, project_key) DO UPDATE SET
                cursor = excluded.cursor,
                updated_at = excluded.updated_at",
            rusqlite::params![adapter, namespace, GLOBAL_INDEX_SCOPE, cursor, updated_at],
        )
        .map_err(storage)?;
    Ok(())
}

pub fn open_project_database(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        let existed = parent.exists();
        fs::create_dir_all(parent)
            .map_err(|error| TangError::new("storage-unavailable", error.to_string()))?;
        if !existed {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
    }
    let connection = Connection::open(path).map_err(storage)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    connection
        .busy_timeout(Duration::from_millis(5_000))
        .map_err(storage)?;
    connection
        .pragma_update(None, "foreign_keys", "ON")
        .map_err(storage)?;
    connection
        .pragma_update(None, "journal_mode", "WAL")
        .map_err(storage)?;
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                source_id TEXT PRIMARY KEY,
                project_key TEXT NOT NULL,
                adapter TEXT NOT NULL,
                source_namespace TEXT NOT NULL,
                native_id TEXT NOT NULL,
                locator TEXT NOT NULL,
                fingerprint_algorithm TEXT NOT NULL,
                fingerprint_value TEXT NOT NULL,
                project_hint TEXT NOT NULL,
                started_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                health TEXT NOT NULL,
                indexed_at TEXT NOT NULL,
                native_available INTEGER NOT NULL DEFAULT 1,
                session_handle TEXT,
                title TEXT,
                canonical_wing TEXT,
                UNIQUE(adapter, source_namespace, native_id)
            );
            CREATE UNIQUE INDEX IF NOT EXISTS sessions_project_handle
                ON sessions(project_key, session_handle);
            CREATE INDEX IF NOT EXISTS sessions_project_updated
                ON sessions(project_key, updated_at DESC, source_id);
            CREATE TABLE IF NOT EXISTS capsules (
                source_id TEXT PRIMARY KEY,
                project_key TEXT NOT NULL,
                schema_version INTEGER NOT NULL,
                content_json TEXT NOT NULL,
                search_text TEXT NOT NULL,
                capsule_fingerprint TEXT NOT NULL DEFAULT '',
                byte_count INTEGER NOT NULL CHECK(byte_count <= 8192),
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS project_aliases (
                raw_hint TEXT PRIMARY KEY,
                project_key TEXT NOT NULL,
                canonical_wing TEXT NOT NULL,
                resolution_source TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS project_aliases_wing
                ON project_aliases(canonical_wing);
            CREATE TABLE IF NOT EXISTS continuation_edges (
                source_id TEXT NOT NULL,
                target_id TEXT NOT NULL,
                project_key TEXT NOT NULL,
                confirmation_mode TEXT NOT NULL,
                confirmed_at TEXT NOT NULL,
                schema_version INTEGER NOT NULL DEFAULT 1,
                PRIMARY KEY(source_id, target_id)
            );
            CREATE INDEX IF NOT EXISTS continuation_edges_target
                ON continuation_edges(target_id, source_id);
            CREATE INDEX IF NOT EXISTS continuation_edges_project
                ON continuation_edges(project_key, source_id, target_id);
            CREATE TABLE IF NOT EXISTS adapter_checkpoints (
                adapter TEXT NOT NULL,
                source_namespace TEXT NOT NULL,
                project_key TEXT NOT NULL,
                cursor TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                PRIMARY KEY(adapter, source_namespace, project_key)
            );",
        )
        .map_err(storage)?;
    ensure_session_overrides(&connection)?;
    ensure_session_tags(&connection)?;
    ensure_session_labels(&connection)?;
    ensure_tang21_tables(&connection)?;
    ensure_session_metadata_table(&connection)?;
    ensure_hygiene_schema(&connection)?;
    ensure_capsules_fts(&connection)?;
    bump_user_version(&connection, INDEX_SCHEMA_VERSION)?;
    Ok(connection)
}

fn upsert(
    connection: &Connection,
    adapter: &str,
    handle_prefix: &str,
    record: &SavedSession,
    project_key: &str,
    canonical_wing: &str,
    indexed_at: &str,
) -> Result<()> {
    let existing: Option<(String, Option<String>)> = connection
        .query_row(
            "SELECT project_key, session_handle FROM sessions WHERE source_id = ?1",
            [&record.source_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    // Preserve historical project_key and session_handle on existing sessions so
    // continuation_edges and user-facing handles never dangle when paths or aliases change.
    let (effective_project_key, handle) = match existing {
        Some((existing_project, Some(handle))) => (existing_project, handle),
        Some((existing_project, None)) => {
            let handle = next_handle(connection, &existing_project, handle_prefix)?;
            (existing_project, handle)
        }
        None => {
            let handle = next_handle(connection, project_key, handle_prefix)?;
            (project_key.to_string(), handle)
        }
    };
    // A custom title is user-owned. Reindexing may derive a new label, but an
    // existing session_overrides row keeps that label on the session.
    let title = session_override_title(connection, &record.source_id, &effective_project_key)?
        .or_else(|| record.title.clone());
    connection
        .execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'sha256', ?7, ?8, ?9, ?10, ?11, ?12, 1, ?13, ?14, ?15)
             ON CONFLICT(source_id) DO UPDATE SET
                locator=excluded.locator,
                fingerprint_value=excluded.fingerprint_value,
                project_hint=excluded.project_hint,
                started_at=excluded.started_at,
                updated_at=excluded.updated_at,
                health=excluded.health,
                indexed_at=excluded.indexed_at,
                native_available=1,
                title=COALESCE(excluded.title, sessions.title),
                canonical_wing=excluded.canonical_wing",
            rusqlite::params![
                record.source_id,
                effective_project_key,
                adapter,
                record.namespace,
                record.native_id,
                record.locator,
                record.fingerprint,
                record.project_hint,
                record.started_at,
                record.updated_at,
                record.health,
                indexed_at,
                handle,
                title,
                canonical_wing,
            ],
        )
        .map_err(storage)?;
    connection
        .execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(source_id) DO UPDATE SET
                content_json=excluded.content_json,
                search_text=excluded.search_text,
                capsule_fingerprint=excluded.capsule_fingerprint,
                byte_count=excluded.byte_count,
                updated_at=excluded.updated_at",
            rusqlite::params![
                record.source_id,
                effective_project_key,
                record.content_json,
                record.search_text,
                record.capsule_fingerprint,
                record.byte_count,
                record.updated_at,
            ],
        )
        .map_err(storage)?;
    Ok(())
}

fn next_handle(connection: &Connection, project_key: &str, prefix: &str) -> Result<String> {
    let pattern = format!("{prefix}%");
    let mut statement = connection
        .prepare(
            "SELECT session_handle FROM sessions WHERE project_key = ?1 AND session_handle LIKE ?2",
        )
        .map_err(storage)?;
    let handles = statement
        .query_map(rusqlite::params![project_key, pattern], |row| {
            row.get::<_, Option<String>>(0)
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let max = handles
        .into_iter()
        .flatten()
        .filter_map(|handle| handle.strip_prefix(prefix)?.parse::<i64>().ok())
        .max()
        .unwrap_or(0);
    Ok(format!("{prefix}{}", max + 1))
}

fn delete_missing(
    connection: &Connection,
    _project_key: &str,
    adapter: &str,
    namespace: &str,
    checkpoint: &Checkpoint,
    protected: &HashSet<String>,
) -> Result<i64> {
    let mut statement = connection
        .prepare(
            "SELECT source_id FROM sessions
             WHERE adapter = ?1 AND source_namespace = ?2",
        )
        .map_err(storage)?;
    let ids = statement
        .query_map(rusqlite::params![adapter, namespace], |row| {
            row.get::<_, String>(0)
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(statement);
    let mut deleted = 0;
    for source_id in ids {
        if checkpoint.fingerprints.contains_key(&source_id) || protected.contains(&source_id) {
            continue;
        }
        connection
            .execute("DELETE FROM capsules WHERE source_id = ?1", [&source_id])
            .map_err(storage)?;
        remove_search(connection, &source_id)?;
        // Match the Python repository: a session referenced by the graph is a
        // tombstone, not a row that may silently take its continuation edges.
        let referenced: Option<i64> = connection
            .query_row(
                "SELECT 1 FROM continuation_edges WHERE source_id = ?1 OR target_id = ?1 LIMIT 1",
                [&source_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(storage)?;
        if referenced.is_some() {
            connection
                .execute(
                    "UPDATE sessions SET native_available = 0 WHERE source_id = ?1",
                    [&source_id],
                )
                .map_err(storage)?;
        } else {
            connection
                .execute(
                    "DELETE FROM session_tags WHERE source_id = ?1",
                    [&source_id],
                )
                .map_err(storage)?;
            for aux in [
                "session_labels",
                "room_members",
                "wiki_refs",
                "capsule_embeddings",
                "session_metadata",
            ] {
                if table_exists(connection, aux)? {
                    let sql = format!("DELETE FROM {aux} WHERE source_id = ?1");
                    connection.execute(&sql, [&source_id]).map_err(storage)?;
                }
            }
            connection
                .execute("DELETE FROM sessions WHERE source_id = ?1", [&source_id])
                .map_err(storage)?;
        }
        deleted += 1;
    }
    Ok(deleted)
}

fn table_exists(connection: &Connection, name: &str) -> Result<bool> {
    let found: Option<i64> = connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE name = ?1",
            [name],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    Ok(found.is_some())
}

fn bump_user_version(connection: &Connection, target: i64) -> Result<()> {
    let current: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(storage)?;
    if current < target {
        connection
            .pragma_update(None, "user_version", target)
            .map_err(storage)?;
    }
    Ok(())
}

pub(crate) fn capsules_fts_schema(connection: &Connection) -> Result<CapsulesFtsSchema> {
    if !table_exists(connection, "capsules_fts")? {
        return Ok(CapsulesFtsSchema::Missing);
    }
    let cols = table_columns(connection, "capsules_fts")?;
    if cols.len() == CAPSULES_FTS_V2_COLUMNS.len()
        && cols
            .iter()
            .zip(CAPSULES_FTS_V2_COLUMNS.iter())
            .all(|(actual, expected)| actual == expected)
    {
        Ok(CapsulesFtsSchema::MultiColumn)
    } else {
        Ok(CapsulesFtsSchema::Legacy)
    }
}

fn create_capsules_fts_table(connection: &Connection, table_name: &str) -> Result<()> {
    let sql = format!(
        "CREATE VIRTUAL TABLE IF NOT EXISTS {table_name} USING fts5(
            source_id UNINDEXED,
            project_key UNINDEXED,
            title,
            labels,
            project,
            search_text,
            tokenize = 'porter unicode61'
        );"
    );
    connection.execute_batch(&sql).map_err(storage)
}

fn with_savepoint<F>(connection: &Connection, name: &str, body: F) -> Result<()>
where
    F: FnOnce(&Connection) -> Result<()>,
{
    connection
        .execute_batch(&format!("SAVEPOINT {name};"))
        .map_err(storage)?;
    match body(connection) {
        Ok(()) => {
            connection
                .execute_batch(&format!("RELEASE SAVEPOINT {name};"))
                .map_err(storage)?;
            Ok(())
        }
        Err(error) => {
            let _ = connection.execute_batch(&format!(
                "ROLLBACK TO SAVEPOINT {name}; RELEASE SAVEPOINT {name};"
            ));
            Err(error)
        }
    }
}

fn drop_triggers_referencing(connection: &Connection, table_name: &str) -> Result<()> {
    let pattern = format!("%{table_name}%");
    let mut stmt = connection
        .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger' AND sql LIKE ?1")
        .map_err(storage)?;
    let triggers = stmt
        .query_map([&pattern], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(stmt);
    for name in triggers {
        let escaped = name.replace('"', "\"\"");
        let sql = format!("DROP TRIGGER IF EXISTS \"{escaped}\"");
        connection.execute(&sql, []).map_err(storage)?;
    }
    Ok(())
}

/// Ensure `capsules_fts` exists with the multi-column v2 schema.
/// - When `capsules_fts` is missing on an existing DB with `capsules` rows,
///   creates and backfills `capsules_fts` inside a single savepoint.
/// - When a legacy 3-column `capsules_fts` table is detected, performs an
///   idempotent transactional shadow rebuild (`capsules_fts_v2` -> backfill ->
///   drop conflicting triggers -> drop -> rename) and bumps `user_version` to 10.
pub(crate) fn ensure_capsules_fts(connection: &Connection) -> Result<()> {
    match capsules_fts_schema(connection)? {
        CapsulesFtsSchema::MultiColumn => Ok(()),
        CapsulesFtsSchema::Missing => {
            with_savepoint(connection, "capsules_fts_create_backfill", |conn| {
                create_capsules_fts_table(conn, "capsules_fts")?;
                backfill_fts_table(conn, "capsules_fts")
            })?;
            bump_user_version(connection, INDEX_SCHEMA_VERSION)?;
            Ok(())
        }
        CapsulesFtsSchema::Legacy => {
            with_savepoint(connection, "capsules_fts_shadow_rebuild", |conn| {
                conn.execute_batch("DROP TABLE IF EXISTS capsules_fts_v2;")
                    .map_err(storage)?;
                create_capsules_fts_table(conn, "capsules_fts_v2")?;
                backfill_fts_table(conn, "capsules_fts_v2")?;
                drop_triggers_referencing(conn, "capsules_fts")?;
                conn.execute_batch(
                    "DROP TABLE capsules_fts;
                     ALTER TABLE capsules_fts_v2 RENAME TO capsules_fts;",
                )
                .map_err(storage)?;
                Ok(())
            })?;
            bump_user_version(connection, INDEX_SCHEMA_VERSION)?;
            Ok(())
        }
    }
}

/// Create or upgrade the project FTS index and rebuild it from capsule/session rows.
pub fn ensure_project_search(db: &Connection) -> Result<()> {
    ensure_capsules_fts(db)?;
    with_savepoint(db, "ensure_project_search_rebuild", |conn| {
        conn.execute("DELETE FROM capsules_fts", [])
            .map_err(storage)?;
        backfill_fts_table(conn, "capsules_fts")
    })
}

fn is_path_like_tag(tag: &str) -> bool {
    tag.contains('/') || tag.contains('\\')
}

fn assemble_fts_facets(
    canonical_wing: Option<&str>,
    project_hint: Option<&str>,
    tags: &[String],
    labels: &[String],
    rooms: &[String],
) -> (String, String) {
    let mut label_terms: BTreeSet<String> = BTreeSet::new();
    let mut project_terms: Vec<String> = Vec::new();
    let mut seen_project: HashSet<String> = HashSet::new();

    let mut push_project = |value: &str| {
        let redacted = redact(value, ContentKind::VisibleText);
        let trimmed = redacted.trim();
        if trimmed.is_empty() {
            return;
        }
        let key = normalize_hint(trimmed).to_ascii_lowercase();
        if seen_project.insert(key) {
            project_terms.push(trimmed.to_string());
        }
    };

    if let Some(wing) = canonical_wing {
        push_project(wing);
    }
    if let Some(hint) = project_hint {
        push_project(hint);
    }
    for tag in tags {
        let trimmed = tag.trim();
        if trimmed.is_empty() {
            continue;
        }
        if is_path_like_tag(trimmed) {
            push_project(trimmed);
        } else {
            label_terms.insert(trimmed.to_string());
        }
    }
    for label in labels {
        let trimmed = label.trim();
        if !trimmed.is_empty() {
            label_terms.insert(trimmed.to_string());
        }
    }
    for room in rooms {
        let trimmed = room.trim();
        if !trimmed.is_empty() {
            label_terms.insert(trimmed.to_string());
        }
    }

    let labels_text = label_terms.into_iter().collect::<Vec<_>>().join(" ");
    let project_text = project_terms.join(" ");
    (labels_text, project_text)
}

fn load_grouped_column(
    connection: &Connection,
    table: &str,
    value_col: &str,
) -> Result<std::collections::HashMap<String, Vec<String>>> {
    let mut map: std::collections::HashMap<String, Vec<String>> = std::collections::HashMap::new();
    if !table_exists(connection, table)? {
        return Ok(map);
    }
    let sql = format!("SELECT source_id, {value_col} FROM {table} ORDER BY source_id, {value_col}");
    let mut stmt = connection.prepare(&sql).map_err(storage)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?;
    for row in rows {
        let (source_id, value) = row.map_err(storage)?;
        map.entry(source_id).or_default().push(value);
    }
    Ok(map)
}

fn load_single_column_values(
    connection: &Connection,
    table: &str,
    value_col: &str,
    source_id: &str,
) -> Result<Vec<String>> {
    if !table_exists(connection, table)? {
        return Ok(Vec::new());
    }
    let sql = format!("SELECT {value_col} FROM {table} WHERE source_id = ?1 ORDER BY {value_col}");
    let mut stmt = connection.prepare(&sql).map_err(storage)?;
    let rows = stmt
        .query_map([source_id], |row| row.get::<_, String>(0))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(rows)
}

struct FtsBaseRow {
    source_id: String,
    project_key: String,
    title: String,
    canonical_wing: Option<String>,
    project_hint: Option<String>,
    search_text: String,
}

fn fts_base_select_sql(connection: &Connection, filter_clause: &str) -> Result<String> {
    let has_sessions = table_exists(connection, "sessions")?;
    let session_cols = if has_sessions {
        table_columns(connection, "sessions")?
    } else {
        Vec::new()
    };
    let has_title = session_cols.iter().any(|col| col == "title");
    let has_canonical_wing = session_cols.iter().any(|col| col == "canonical_wing");
    let has_project_hint = session_cols.iter().any(|col| col == "project_hint");
    let has_overrides = has_sessions && table_exists(connection, "session_overrides")?;

    let title_expr = if has_overrides && has_title {
        "COALESCE(NULLIF(o.custom_title, ''), NULLIF(s.title, ''), '')"
    } else if has_overrides {
        "COALESCE(NULLIF(o.custom_title, ''), '')"
    } else if has_title {
        "COALESCE(NULLIF(s.title, ''), '')"
    } else {
        "''"
    };
    let wing_expr = if has_canonical_wing {
        "s.canonical_wing"
    } else {
        "NULL"
    };
    let hint_expr = if has_project_hint {
        "s.project_hint"
    } else {
        "NULL"
    };
    let session_join = if has_sessions {
        "LEFT JOIN sessions AS s ON s.source_id = c.source_id"
    } else {
        ""
    };
    let override_join = if has_overrides {
        "LEFT JOIN session_overrides AS o ON o.source_id = c.source_id AND o.project_key = c.project_key"
    } else {
        ""
    };

    Ok(format!(
        "SELECT c.source_id, c.project_key, {title_expr}, {wing_expr}, {hint_expr}, COALESCE(c.search_text, '')
         FROM capsules AS c
         {session_join}
         {override_join}
         {filter_clause}"
    ))
}

fn fts_base_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<FtsBaseRow> {
    Ok(FtsBaseRow {
        source_id: row.get(0)?,
        project_key: row.get(1)?,
        title: row.get(2)?,
        canonical_wing: row.get(3)?,
        project_hint: row.get(4)?,
        search_text: row.get(5)?,
    })
}

fn backfill_fts_table(connection: &Connection, target_table: &str) -> Result<()> {
    if !table_exists(connection, "capsules")? {
        return Ok(());
    }
    let select_sql = fts_base_select_sql(connection, "")?;
    let mut stmt = connection.prepare(&select_sql).map_err(storage)?;
    let base_rows = stmt
        .query_map([], fts_base_from_row)
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(stmt);

    let tags_by_id = load_grouped_column(connection, "session_tags", "tag")?;
    let labels_by_id = load_grouped_column(connection, "session_labels", "label")?;
    let rooms_by_id = load_grouped_column(connection, "room_members", "room_name")?;

    let insert_sql = format!(
        "INSERT INTO {target_table}(source_id, project_key, title, labels, project, search_text)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)"
    );
    let mut insert_stmt = connection.prepare(&insert_sql).map_err(storage)?;
    let empty: Vec<String> = Vec::new();
    for row in base_rows {
        let tags = tags_by_id.get(&row.source_id).unwrap_or(&empty);
        let labels = labels_by_id.get(&row.source_id).unwrap_or(&empty);
        let rooms = rooms_by_id.get(&row.source_id).unwrap_or(&empty);
        let (labels_text, project_text) = assemble_fts_facets(
            row.canonical_wing.as_deref(),
            row.project_hint.as_deref(),
            tags,
            labels,
            rooms,
        );
        insert_stmt
            .execute(rusqlite::params![
                row.source_id,
                row.project_key,
                row.title,
                labels_text,
                project_text,
                row.search_text,
            ])
            .map_err(storage)?;
    }
    Ok(())
}

/// Synchronize a single session's multi-column `capsules_fts` row from
/// `sessions`, `capsules`, `session_overrides`, `session_tags`,
/// `session_labels`, and `room_members`.
///
/// Call this whenever a session's capsule, custom title, labels, tags,
/// canonical wing, or Room membership changes.
pub fn sync_session_fts(connection: &Connection, source_id: &str) -> Result<()> {
    if !table_exists(connection, "capsules")? {
        return Ok(());
    }
    ensure_capsules_fts(connection)?;
    connection
        .execute("DELETE FROM capsules_fts WHERE source_id = ?1", [source_id])
        .map_err(storage)?;

    let sql = fts_base_select_sql(connection, "WHERE c.source_id = ?1")?;
    let record = connection
        .query_row(&sql, [source_id], fts_base_from_row)
        .optional()
        .map_err(storage)?;
    let Some(row) = record else {
        return Ok(());
    };

    let tags = load_single_column_values(connection, "session_tags", "tag", source_id)?;
    let labels = load_single_column_values(connection, "session_labels", "label", source_id)?;
    let rooms = load_single_column_values(connection, "room_members", "room_name", source_id)?;
    let (labels_text, project_text) = assemble_fts_facets(
        row.canonical_wing.as_deref(),
        row.project_hint.as_deref(),
        &tags,
        &labels,
        &rooms,
    );

    connection
        .execute(
            "INSERT INTO capsules_fts(source_id, project_key, title, labels, project, search_text)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                row.source_id,
                row.project_key,
                row.title,
                labels_text,
                project_text,
                row.search_text,
            ],
        )
        .map_err(storage)?;
    Ok(())
}

fn table_columns(connection: &Connection, table: &str) -> Result<Vec<String>> {
    let sql = format!("PRAGMA table_info({table})");
    let mut statement = connection.prepare(&sql).map_err(storage)?;
    let cols = statement
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(cols)
}

fn ensure_hygiene_schema(connection: &Connection) -> Result<()> {
    let session_cols = table_columns(connection, "sessions")?;
    if !session_cols.iter().any(|col| col == "canonical_wing") {
        connection
            .execute("ALTER TABLE sessions ADD COLUMN canonical_wing TEXT", [])
            .map_err(storage)?;
    }
    connection
        .execute(
            "CREATE INDEX IF NOT EXISTS sessions_canonical_wing
                ON sessions(canonical_wing, updated_at DESC, source_id)",
            [],
        )
        .map_err(storage)?;

    let capsule_cols = table_columns(connection, "capsules")?;
    if !capsule_cols.iter().any(|col| col == "capsule_fingerprint") {
        connection
            .execute(
                "ALTER TABLE capsules ADD COLUMN capsule_fingerprint TEXT NOT NULL DEFAULT ''",
                [],
            )
            .map_err(storage)?;
    }

    // Deterministically backfill any empty capsule_fingerprint rows.
    let mut stmt = connection
        .prepare(
            "SELECT source_id, content_json, search_text
             FROM capsules
             WHERE capsule_fingerprint IS NULL OR capsule_fingerprint = ''",
        )
        .map_err(storage)?;
    let missing = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(stmt);
    for (source_id, content_json, search_text) in missing {
        let fp = compute_capsule_fingerprint(&content_json, &search_text);
        connection
            .execute(
                "UPDATE capsules SET capsule_fingerprint = ?1 WHERE source_id = ?2",
                rusqlite::params![fp, source_id],
            )
            .map_err(storage)?;
    }
    Ok(())
}

fn upsert_project_alias(
    connection: &Connection,
    raw_hint: &str,
    project_key: &str,
    canonical_wing: &str,
    resolution_source: &str,
    updated_at: &str,
) -> Result<()> {
    let trimmed = raw_hint.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    connection
        .execute(
            "INSERT INTO project_aliases(
                raw_hint, project_key, canonical_wing, resolution_source, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(raw_hint) DO UPDATE SET
                project_key = excluded.project_key,
                canonical_wing = excluded.canonical_wing,
                resolution_source = excluded.resolution_source,
                updated_at = excluded.updated_at",
            rusqlite::params![
                trimmed,
                project_key,
                canonical_wing,
                resolution_source,
                updated_at,
            ],
        )
        .map_err(storage)?;
    Ok(())
}

/// Refresh `sessions.canonical_wing` and `project_aliases` across existing rows
/// without mutating `source_id`, `project_key`, `session_handle`, or
/// `continuation_edges`.
pub fn refresh_project_aliases(database_path: &Path, config: &TangConfig) -> Result<usize> {
    let mut database = open_project_database(database_path)?;
    let now = rfc3339_now();
    let tx = database
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    let mut stmt = tx
        .prepare("SELECT source_id, project_key, project_hint, canonical_wing FROM sessions")
        .map_err(storage)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(stmt);
    let mut wing_cache: std::collections::HashMap<
        (String, String),
        crate::project::WingResolution,
    > = std::collections::HashMap::new();
    let mut seen_aliases: HashSet<String> = HashSet::new();
    let mut updated = 0usize;
    for (source_id, project_key, project_hint, existing_wing) in rows {
        let wing = wing_cache
            .entry((project_hint.clone(), project_key.clone()))
            .or_insert_with(|| resolve_canonical_wing(&project_hint, &project_key, config));
        let wing_changed = existing_wing.as_deref() != Some(wing.canonical_wing.as_str());
        tx.execute(
            "UPDATE sessions SET canonical_wing = ?1 WHERE source_id = ?2",
            rusqlite::params![wing.canonical_wing, source_id],
        )
        .map_err(storage)?;
        if wing_changed {
            sync_session_fts(&tx, &source_id)?;
        }
        if seen_aliases.insert(project_hint.clone()) {
            upsert_project_alias(
                &tx,
                &project_hint,
                &project_key,
                &wing.canonical_wing,
                &wing.resolution_source,
                &now,
            )?;
        }
        updated += 1;
    }
    tx.commit().map_err(storage)?;
    Ok(updated)
}

fn ensure_session_tags(connection: &Connection) -> Result<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS session_tags (
                source_id TEXT NOT NULL,
                tag TEXT NOT NULL,
                PRIMARY KEY(source_id, tag)
            );",
        )
        .map_err(storage)
}

/// Mirror a label add/remove mutation into `index.db`'s `session_labels`
/// table and refresh that session's multi-column `capsules_fts` row.
pub fn sync_session_label(
    database_path: &Path,
    source_id: &str,
    label: &str,
    add: bool,
    created_at: &str,
) -> Result<()> {
    let mut database = open_project_database(database_path)?;
    let tx = database
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(storage)?;
    if add {
        tx.execute(
            "INSERT OR IGNORE INTO session_labels(source_id, label, created_at)
             VALUES (?1, ?2, ?3)",
            rusqlite::params![source_id, label, created_at],
        )
        .map_err(storage)?;
    } else {
        tx.execute(
            "DELETE FROM session_labels WHERE source_id = ?1 AND label = ?2",
            rusqlite::params![source_id, label],
        )
        .map_err(storage)?;
    }
    sync_session_fts(&tx, source_id)?;
    tx.commit().map_err(storage)?;
    Ok(())
}

fn ensure_session_labels(connection: &Connection) -> Result<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS session_labels (
                source_id TEXT NOT NULL,
                label TEXT NOT NULL CHECK(length(label) > 0),
                created_at TEXT NOT NULL DEFAULT '',
                PRIMARY KEY(source_id, label)
            );
            CREATE INDEX IF NOT EXISTS session_labels_label
                ON session_labels(label, source_id);",
        )
        .map_err(storage)
}

/// Establish `~/.tang/index.db` as the single schema owner for Tang 2.1 tables:
/// `rooms`, `room_members`, `wiki_refs`, and `capsule_embeddings`.
/// Room names are indexed into `capsules_fts.labels` via `sync_session_fts` so
/// `tang-8ry.4` avoids a second FTS5 rebuild.
fn ensure_tang21_tables(connection: &Connection) -> Result<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS rooms (
                name TEXT PRIMARY KEY,
                description TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS room_members (
                room_name TEXT NOT NULL REFERENCES rooms(name) ON DELETE CASCADE,
                source_id TEXT NOT NULL,
                added_at TEXT NOT NULL,
                PRIMARY KEY(room_name, source_id)
            );
            CREATE INDEX IF NOT EXISTS room_members_source
                ON room_members(source_id, room_name);
            CREATE TABLE IF NOT EXISTS wiki_refs (
                source_id TEXT NOT NULL,
                wiki_path TEXT NOT NULL,
                compiled_fingerprint TEXT NOT NULL,
                compiled_at TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'compiled',
                PRIMARY KEY (source_id, wiki_path)
            );
            CREATE INDEX IF NOT EXISTS wiki_refs_path
                ON wiki_refs(wiki_path, source_id);
            CREATE TABLE IF NOT EXISTS capsule_embeddings (
                source_id TEXT NOT NULL,
                model TEXT NOT NULL,
                dims INTEGER NOT NULL,
                capsule_fingerprint TEXT NOT NULL,
                vec BLOB NOT NULL,
                updated_at TEXT NOT NULL DEFAULT '',
                PRIMARY KEY(source_id, model)
            );",
        )
        .map_err(storage)
}

fn ensure_session_metadata_table(connection: &Connection) -> Result<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS session_metadata (
                source_id TEXT PRIMARY KEY,
                models_json TEXT NOT NULL DEFAULT '[]',
                providers_json TEXT NOT NULL DEFAULT '[]',
                reasoning_effort TEXT NOT NULL DEFAULT '',
                harness_version TEXT NOT NULL DEFAULT '',
                git_branch TEXT NOT NULL DEFAULT '',
                git_commit TEXT NOT NULL DEFAULT '',
                first_prompt TEXT NOT NULL DEFAULT '',
                urls_json TEXT NOT NULL DEFAULT '[]',
                attachments_json TEXT NOT NULL DEFAULT '[]',
                tokens_json TEXT NOT NULL DEFAULT '{}',
                cost_usd REAL,
                updated_at TEXT NOT NULL DEFAULT ''
            );",
        )
        .map_err(storage)
}

fn upsert_session_metadata(
    connection: &Connection,
    source_id: &str,
    metadata: &SessionMetadata,
    updated_at: &str,
) -> Result<()> {
    let models_json = serde_json::to_string(&metadata.models).unwrap_or_else(|_| "[]".to_string());
    let providers_json =
        serde_json::to_string(&metadata.providers).unwrap_or_else(|_| "[]".to_string());
    let urls_json = serde_json::to_string(&metadata.urls).unwrap_or_else(|_| "[]".to_string());
    let attachments_json =
        serde_json::to_string(&metadata.attachments).unwrap_or_else(|_| "[]".to_string());
    let tokens_json = metadata
        .tokens
        .as_ref()
        .map(|usage| serde_json::to_string(&usage.to_json()).unwrap_or_else(|_| "{}".to_string()))
        .unwrap_or_else(|| "{}".to_string());
    connection
        .execute(
            "INSERT INTO session_metadata(
                source_id, models_json, providers_json, reasoning_effort, harness_version,
                git_branch, git_commit, first_prompt, urls_json, attachments_json,
                tokens_json, cost_usd, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT(source_id) DO UPDATE SET
                models_json = excluded.models_json,
                providers_json = excluded.providers_json,
                reasoning_effort = excluded.reasoning_effort,
                harness_version = excluded.harness_version,
                git_branch = excluded.git_branch,
                git_commit = excluded.git_commit,
                first_prompt = excluded.first_prompt,
                urls_json = excluded.urls_json,
                attachments_json = excluded.attachments_json,
                tokens_json = excluded.tokens_json,
                cost_usd = excluded.cost_usd,
                updated_at = excluded.updated_at",
            rusqlite::params![
                source_id,
                models_json,
                providers_json,
                metadata.reasoning_effort.as_deref().unwrap_or(""),
                metadata.harness_version.as_deref().unwrap_or(""),
                metadata.git_branch.as_deref().unwrap_or(""),
                metadata.git_commit.as_deref().unwrap_or(""),
                metadata.first_prompt.as_deref().unwrap_or(""),
                urls_json,
                attachments_json,
                tokens_json,
                metadata.cost_usd,
                updated_at,
            ],
        )
        .map_err(storage)?;
    Ok(())
}

fn auto_room_description(room_name: &str) -> &'static str {
    match room_name {
        "prompts" => "Sessions tagged #prompt",
        "benchmark-prompts" => "Sessions tagged #benchmark-prompt",
        _ => "Auto-enrolled sessions",
    }
}

fn enroll_auto_rooms(
    connection: &Connection,
    source_id: &str,
    auto_rooms: &[String],
    added_at: &str,
) -> Result<()> {
    for room_name in auto_rooms {
        let trimmed = room_name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let description = auto_room_description(trimmed);
        connection
            .execute(
                "INSERT OR IGNORE INTO rooms(name, description, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?3)",
                rusqlite::params![trimmed, description, added_at],
            )
            .map_err(storage)?;
        connection
            .execute(
                "INSERT OR IGNORE INTO room_members(room_name, source_id, added_at)
                 VALUES (?1, ?2, ?3)",
                rusqlite::params![trimmed, source_id, added_at],
            )
            .map_err(storage)?;
    }
    Ok(())
}

fn replace_directory_tag(connection: &Connection, source_id: &str, tag: &str) -> Result<()> {
    connection
        .execute(
            "DELETE FROM session_tags
             WHERE source_id = ?1 AND (instr(tag, '/') > 0 OR instr(tag, '\\') > 0)",
            [source_id],
        )
        .map_err(storage)?;
    let tag = tag.trim();
    if tag.is_empty() {
        return Ok(());
    }
    connection
        .execute(
            "INSERT OR IGNORE INTO session_tags(source_id, tag) VALUES (?1, ?2)",
            rusqlite::params![source_id, tag],
        )
        .map_err(storage)?;
    Ok(())
}

pub(crate) fn ensure_session_overrides(connection: &Connection) -> Result<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS session_overrides (
                source_id TEXT PRIMARY KEY,
                project_key TEXT NOT NULL,
                custom_title TEXT,
                previous_title TEXT,
                updated_at TEXT NOT NULL
            );",
        )
        .map_err(storage)?;
    let mut statement = connection
        .prepare("PRAGMA table_info(session_overrides)")
        .map_err(storage)?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    drop(statement);
    if !columns.iter().any(|column| column == "previous_title") {
        connection
            .execute(
                "ALTER TABLE session_overrides ADD COLUMN previous_title TEXT",
                [],
            )
            .map_err(storage)?;
    }
    connection
        .execute(
            "CREATE INDEX IF NOT EXISTS session_overrides_project
                ON session_overrides(project_key, source_id)",
            [],
        )
        .map_err(storage)?;
    Ok(())
}

fn session_override_title(
    connection: &Connection,
    source_id: &str,
    project_key: &str,
) -> Result<Option<String>> {
    ensure_session_overrides(connection)?;
    connection
        .query_row(
            "SELECT custom_title FROM session_overrides
             WHERE source_id = ?1 AND project_key = ?2",
            rusqlite::params![source_id, project_key],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)
}

fn remove_search(connection: &Connection, source_id: &str) -> Result<()> {
    connection
        .execute("DELETE FROM capsules_fts WHERE source_id = ?1", [source_id])
        .map_err(storage)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::selected_turns;

    #[test]
    fn keeps_the_first_user_and_the_latest_turns() {
        let turns = (0..8)
            .map(|index| {
                (
                    if index == 0 { "user" } else { "agent" }.to_string(),
                    format!("turn-{index}"),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(selected_turns(&turns), vec![0, 4, 5, 6, 7]);
    }
}
