//! Read OpenCode session exports (v1 & v2 JSON) and SQLite stores (`opencode.db`)
//! into the index database.

use crate::error::{storage, Result, TangError};
use crate::index_store::{
    finish_session, load_checkpoint, write_sessions, Checkpoint, IndexScope, SavedSession,
    SessionDraft,
};
use crate::metadata::{SessionMetadata, TokenUsage};
use crate::project::ProjectIdentity;
use crate::timeutil::rfc3339_secs;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub struct OpenCodeIndexResult {
    pub indexed: i64,
    pub deleted: i64,
    pub unchanged: i64,
    pub skipped: i64,
    pub warnings: Vec<String>,
}

pub fn index_opencode(
    opencode_home: &Path,
    project: &ProjectIdentity,
    database_path: &Path,
) -> Result<OpenCodeIndexResult> {
    if is_symlink(opencode_home) && opencode_home.is_file() {
        return Err(TangError::new(
            "unsafe-session-source",
            "The OpenCode database is a symlink and was not read.",
        ));
    }
    let home = opencode_home.canonicalize().map_err(|_| {
        TangError::new(
            "missing-store",
            "The configured OpenCode export directory is unavailable.",
        )
    })?;
    let namespace = opencode_namespace();
    let prior = load_checkpoint(database_path, &project.key, "opencode", &namespace)?;
    let mut checkpoint = Checkpoint::default();
    let mut saved = Vec::new();
    let mut warnings = Vec::new();
    let mut protected = HashSet::new();
    let mut seen_ids = HashSet::new();
    let mut checkpoint_safe = true;
    let mut skipped = 0;

    let db_candidate = if home.is_file() {
        Some(home.clone())
    } else {
        let candidate = home.join("opencode.db");
        if candidate.exists() || candidate.symlink_metadata().is_ok() {
            Some(candidate)
        } else {
            None
        }
    };

    if let Some(db_path) = db_candidate {
        if is_symlink(&db_path) {
            if home.is_file() {
                return Err(TangError::new(
                    "unsafe-session-source",
                    "The OpenCode database is a symlink and was not read.",
                ));
            }
            warnings.push(format!(
                "skipped symlinked OpenCode database {}",
                db_path.display()
            ));
        } else if db_path.is_file() {
            read_opencode_database(
                &db_path,
                &namespace,
                &prior,
                &mut DbRead {
                    saved: &mut saved,
                    warnings: &mut warnings,
                    protected: &mut protected,
                    seen_ids: &mut seen_ids,
                    skipped: &mut skipped,
                    checkpoint: &mut checkpoint,
                },
            )?;
        }
    }

    if home.is_dir() {
        let mut exports = Vec::new();
        collect_exports(&home, &mut exports)?;
        exports.sort();
        for path in exports {
            if is_symlink(&path) {
                checkpoint_safe = false;
                warnings.push(format!(
                    "skipped symlinked OpenCode export {}",
                    path.display()
                ));
                continue;
            }
            let peeked = fs::read(&path)
                .ok()
                .and_then(|bytes| peek_export_id(&bytes));
            if let Some(native_id) = &peeked {
                if seen_ids.contains(native_id) {
                    continue;
                }
            }
            if let Some((source_id, fingerprint)) = export_fingerprint(&path, &namespace) {
                if prior.should_skip(&source_id, &fingerprint) {
                    if let Some(native_id) = &peeked {
                        seen_ids.insert(native_id.clone());
                    }
                    checkpoint.remember(&source_id, &fingerprint, true);
                    continue;
                }
            }
            match read_export(&path, &namespace) {
                Ok(Some(record)) => {
                    seen_ids.insert(record.native_id.clone());
                    checkpoint.remember(&record.source_id, &record.fingerprint, true);
                    saved.push(record);
                }
                Ok(None) => skipped += 1,
                Err(message) => {
                    if let Some(native_id) = peeked {
                        let source_id = format!("opencode:{namespace}:{native_id}");
                        if let Some(prior_fp) = prior.fingerprints.get(&source_id).cloned() {
                            checkpoint.remember(&source_id, &prior_fp, false);
                        }
                        protected.insert(source_id);
                    } else {
                        checkpoint_safe = false;
                    }
                    warnings.push(message);
                }
            }
        }
    }

    let wrote = write_sessions(
        database_path,
        IndexScope {
            project_key: &project.key,
            adapter: "opencode",
            namespace: &namespace,
            handle_prefix: "O",
        },
        &saved,
        &protected,
        &mut checkpoint,
        checkpoint_safe,
    )?;
    Ok(OpenCodeIndexResult {
        indexed: wrote.indexed,
        deleted: wrote.deleted,
        unchanged: wrote.unchanged,
        skipped,
        warnings,
    })
}

struct DbRead<'a> {
    saved: &'a mut Vec<SavedSession>,
    warnings: &'a mut Vec<String>,
    protected: &'a mut HashSet<String>,
    seen_ids: &'a mut HashSet<String>,
    skipped: &'a mut i64,
    checkpoint: &'a mut Checkpoint,
}

fn read_opencode_database(
    db_path: &Path,
    namespace: &str,
    prior: &Checkpoint,
    out: &mut DbRead<'_>,
) -> Result<()> {
    let connection =
        Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(storage)?;
    let _ = connection.busy_timeout(Duration::from_millis(5_000));
    let locator = db_path.to_string_lossy().to_string();

    if table_exists(&connection, "session_v2")? && table_exists(&connection, "session_message")? {
        read_v2_sessions(&connection, &locator, namespace, prior, out)?;
    }
    if table_exists(&connection, "session")?
        && table_exists(&connection, "message")?
        && table_exists(&connection, "part")?
    {
        read_v1_sessions(&connection, &locator, namespace, prior, out)?;
    }
    Ok(())
}

fn read_v2_sessions(
    connection: &Connection,
    locator: &str,
    namespace: &str,
    prior: &Checkpoint,
    out: &mut DbRead<'_>,
) -> Result<()> {
    let mut stats: HashMap<String, (i64, i64, i64)> = HashMap::new();
    {
        let mut stmt = connection
            .prepare(
                "SELECT session_id, COUNT(*), COALESCE(MAX(seq), 0), COALESCE(MAX(time_updated), 0)
                 FROM session_message
                 GROUP BY session_id",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    (
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                    ),
                ))
            })
            .map_err(storage)?;
        for row in rows {
            let (sid, tuple) = row.map_err(storage)?;
            stats.insert(sid, tuple);
        }
    }

    let mut stmt = connection
        .prepare(
            "SELECT id, directory, title, time_created, time_updated
             FROM session_v2
             ORDER BY time_updated DESC, id",
        )
        .map_err(storage)?;
    let sessions = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;

    let mut msg_stmt = connection
        .prepare(
            "SELECT type, data FROM session_message
             WHERE session_id = ?1 AND type IN ('user', 'assistant') AND data IS NOT NULL
             ORDER BY seq",
        )
        .map_err(storage)?;

    for (native_id, directory, title, created_ms, updated_ms) in sessions {
        if native_id.trim().is_empty() || !out.seen_ids.insert(native_id.clone()) {
            continue;
        }
        let source_id = format!("opencode:{namespace}:{native_id}");
        let (msg_count, max_seq, max_msg_updated) =
            stats.get(&native_id).copied().unwrap_or((0, 0, 0));
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "v2:{native_id}\0{directory}\0{}\0{created_ms}\0{updated_ms}\0{msg_count}\0{max_seq}\0{max_msg_updated}",
                    title.as_deref().unwrap_or("")
                )
                .as_bytes()
            )
        );
        if prior.should_skip(&source_id, &fingerprint) {
            out.checkpoint.remember(&source_id, &fingerprint, true);
            continue;
        }

        let rows = msg_stmt
            .query_map([&native_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(storage)?;
        let mut turns = Vec::new();
        let mut session_meta = SessionMetadata::default();
        let mut tokens_acc: Option<TokenUsage> = None;
        let mut cost_acc: Option<f64> = None;
        for row in rows {
            let (msg_type, raw) = row.map_err(storage)?;
            if let Ok(value) = serde_json::from_str::<Value>(&raw) {
                extract_opencode_message_metadata(
                    &value,
                    &mut session_meta,
                    &mut tokens_acc,
                    &mut cost_acc,
                );
                extract_v2_message_turns(&msg_type, &value, &mut turns);
            }
        }
        session_meta.tokens = tokens_acc;
        session_meta.cost_usd = cost_acc;
        if turns.is_empty() && title.as_deref().map(str::trim).unwrap_or("").is_empty() {
            *out.skipped += 1;
            continue;
        }
        let started = millis_i64(created_ms);
        let revised = millis_i64(updated_ms);
        match finish_session(SessionDraft {
            adapter: "opencode",
            namespace,
            native_id: &native_id,
            locator,
            fingerprint: &fingerprint,
            project_hint: &directory,
            started_at: &started,
            updated_at: &revised,
            health: "unknown",
            title,
            turns,
            metadata: session_meta,
        }) {
            Ok(record) => {
                out.checkpoint
                    .remember(&record.source_id, &record.fingerprint, true);
                out.saved.push(record);
            }
            Err(message) => {
                if let Some(prior_fp) = prior.fingerprints.get(&source_id).cloned() {
                    out.checkpoint.remember(&source_id, &prior_fp, false);
                }
                out.protected.insert(source_id);
                out.warnings.push(message);
            }
        }
    }
    Ok(())
}

fn read_v1_sessions(
    connection: &Connection,
    locator: &str,
    namespace: &str,
    prior: &Checkpoint,
    out: &mut DbRead<'_>,
) -> Result<()> {
    let mut part_stats: HashMap<String, (i64, i64)> = HashMap::new();
    {
        let mut stmt = connection
            .prepare(
                "SELECT session_id, COUNT(*), COALESCE(MAX(time_updated), 0)
                 FROM part
                 GROUP BY session_id",
            )
            .map_err(storage)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    (row.get::<_, i64>(1)?, row.get::<_, i64>(2)?),
                ))
            })
            .map_err(storage)?;
        for row in rows {
            let (sid, tuple) = row.map_err(storage)?;
            part_stats.insert(sid, tuple);
        }
    }

    let mut stmt = connection
        .prepare(
            "SELECT id, directory, title, time_created, time_updated
             FROM session
             ORDER BY time_updated DESC, id",
        )
        .map_err(storage)?;
    let sessions = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;

    let mut part_stmt = connection
        .prepare(
            "SELECT m.id, m.data, p.data
             FROM message AS m
             JOIN part AS p ON p.message_id = m.id
             WHERE m.session_id = ?1 AND m.data IS NOT NULL AND p.data IS NOT NULL
             ORDER BY m.time_created, m.id, p.id",
        )
        .map_err(storage)?;

    for (native_id, directory, title, created_ms, updated_ms) in sessions {
        if native_id.trim().is_empty() || !out.seen_ids.insert(native_id.clone()) {
            continue;
        }
        let source_id = format!("opencode:{namespace}:{native_id}");
        let (part_count, max_part_updated) = part_stats.get(&native_id).copied().unwrap_or((0, 0));
        let fingerprint = format!(
            "{:x}",
            Sha256::digest(
                format!(
                    "v1:{native_id}\0{directory}\0{}\0{created_ms}\0{updated_ms}\0{part_count}\0{max_part_updated}",
                    title.as_deref().unwrap_or("")
                )
                .as_bytes()
            )
        );
        if prior.should_skip(&source_id, &fingerprint) {
            out.checkpoint.remember(&source_id, &fingerprint, true);
            continue;
        }

        let rows = part_stmt
            .query_map([&native_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(storage)?;
        let mut turns = Vec::new();
        let mut seen_messages = HashSet::new();
        let mut session_meta = SessionMetadata::default();
        let mut tokens_acc: Option<TokenUsage> = None;
        let mut cost_acc: Option<f64> = None;
        for row in rows {
            let (msg_id, msg_raw, part_raw) = row.map_err(storage)?;
            let Ok(msg) = serde_json::from_str::<Value>(&msg_raw) else {
                continue;
            };
            if seen_messages.insert(msg_id) {
                extract_opencode_message_metadata(
                    &msg,
                    &mut session_meta,
                    &mut tokens_acc,
                    &mut cost_acc,
                );
            }
            let role = match msg.get("role").and_then(Value::as_str) {
                Some("user") => "user",
                Some("assistant") => "agent",
                _ => continue,
            };
            let Ok(part) = serde_json::from_str::<Value>(&part_raw) else {
                continue;
            };
            if part.get("type").and_then(Value::as_str) != Some("text") {
                continue;
            }
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                if !text.trim().is_empty() {
                    turns.push((role.to_string(), text.to_string()));
                }
            }
        }
        session_meta.tokens = tokens_acc;
        session_meta.cost_usd = cost_acc;
        if turns.is_empty() && title.as_deref().map(str::trim).unwrap_or("").is_empty() {
            *out.skipped += 1;
            continue;
        }
        let started = millis_i64(created_ms);
        let revised = millis_i64(updated_ms);
        match finish_session(SessionDraft {
            adapter: "opencode",
            namespace,
            native_id: &native_id,
            locator,
            fingerprint: &fingerprint,
            project_hint: &directory,
            started_at: &started,
            updated_at: &revised,
            health: "unknown",
            title,
            turns,
            metadata: session_meta,
        }) {
            Ok(record) => {
                out.checkpoint
                    .remember(&record.source_id, &record.fingerprint, true);
                out.saved.push(record);
            }
            Err(message) => {
                if let Some(prior_fp) = prior.fingerprints.get(&source_id).cloned() {
                    out.checkpoint.remember(&source_id, &prior_fp, false);
                }
                out.protected.insert(source_id);
                out.warnings.push(message);
            }
        }
    }
    Ok(())
}

/// Extract visible user/agent text turns from an OpenCode v2 message object
/// (used by both `session_message.data` and v2 export JSON entries).
pub(crate) fn extract_v2_message_turns(
    msg_type: &str,
    message: &Value,
    turns: &mut Vec<(String, String)>,
) {
    match msg_type {
        "user" => {
            let text = message
                .get("text")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    message
                        .get("metadata")
                        .and_then(|meta| meta.get("displayText"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                });
            if let Some(text) = text {
                turns.push(("user".to_string(), text.to_string()));
            }
        }
        "assistant" => {
            if let Some(content) = message.get("content").and_then(Value::as_array) {
                for item in content {
                    if item.get("type").and_then(Value::as_str) != Some("text") {
                        continue;
                    }
                    if let Some(text) = item.get("text").and_then(Value::as_str) {
                        if !text.trim().is_empty() {
                            turns.push(("agent".to_string(), text.to_string()));
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

/// Extract visible user/agent text turns from an OpenCode export JSON payload
/// (supports both v1 `info.role + parts` and v2 `type + text/content`).
pub(crate) fn extract_export_turns(value: &Value) -> Vec<(String, String)> {
    let Some(messages) = value.get("messages").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut turns = Vec::new();
    for message in messages {
        if let Some(role) = message
            .get("info")
            .and_then(|info| info.get("role"))
            .and_then(Value::as_str)
        {
            let role = match role {
                "user" => "user",
                "assistant" => "agent",
                _ => continue,
            };
            let Some(parts) = message.get("parts").and_then(Value::as_array) else {
                continue;
            };
            for part in parts {
                if part.get("type").and_then(Value::as_str) != Some("text") {
                    continue;
                }
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    if !text.trim().is_empty() {
                        turns.push((role.to_string(), text.to_string()));
                    }
                }
            }
        } else if let Some(msg_type) = message.get("type").and_then(Value::as_str) {
            extract_v2_message_turns(msg_type, message, &mut turns);
        }
    }
    turns
}

fn extract_opencode_message_metadata(
    value: &Value,
    meta: &mut SessionMetadata,
    tokens_acc: &mut Option<TokenUsage>,
    cost_acc: &mut Option<f64>,
) {
    let nested_meta = value.get("metadata");
    for container in [Some(value), nested_meta].into_iter().flatten() {
        if let Some(model_id) = container
            .get("modelID")
            .or_else(|| container.get("modelId"))
            .and_then(Value::as_str)
        {
            meta.add_model(model_id);
        }
        if let Some(provider_id) = container
            .get("providerID")
            .or_else(|| container.get("providerId"))
            .or_else(|| container.get("provider"))
            .and_then(Value::as_str)
        {
            meta.add_provider(provider_id);
        }
        match container.get("model") {
            Some(Value::String(model)) => meta.add_model(model),
            Some(Value::Object(obj)) => {
                if let Some(id) = obj
                    .get("modelID")
                    .or_else(|| obj.get("id"))
                    .and_then(Value::as_str)
                {
                    meta.add_model(id);
                }
                if let Some(provider) = obj
                    .get("providerID")
                    .or_else(|| obj.get("providerId"))
                    .and_then(Value::as_str)
                {
                    meta.add_provider(provider);
                }
                if let Some(variant) = obj.get("variant").and_then(Value::as_str) {
                    meta.set_reasoning_effort(variant);
                }
            }
            _ => {}
        }
        if let Some(effort) = container
            .get("reasoning_effort")
            .or_else(|| container.get("variant"))
            .and_then(Value::as_str)
        {
            meta.set_reasoning_effort(effort);
        }
    }
    if let Some(tokens_val) = value
        .get("tokens")
        .or_else(|| nested_meta.and_then(|m| m.get("tokens")))
    {
        if let Some(usage) = TokenUsage::from_json(tokens_val) {
            match tokens_acc {
                Some(acc) => acc.add_assign(&usage),
                None => *tokens_acc = Some(usage),
            }
        }
    }
    if let Some(cost) = value
        .get("cost")
        .or_else(|| nested_meta.and_then(|m| m.get("cost")))
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
    {
        *cost_acc = Some(cost_acc.unwrap_or(0.0) + cost);
    }
}

fn extract_export_metadata(info: &Value, root: &Value) -> SessionMetadata {
    let mut meta = SessionMetadata::default();
    if let Some(version) = info.get("version").and_then(Value::as_str) {
        meta.set_harness_version(version);
    }
    let mut info_tokens: Option<TokenUsage> = None;
    let mut info_cost: Option<f64> = None;
    extract_opencode_message_metadata(info, &mut meta, &mut info_tokens, &mut info_cost);

    let mut msg_tokens: Option<TokenUsage> = None;
    let mut msg_cost: Option<f64> = None;
    if let Some(messages) = root.get("messages").and_then(Value::as_array) {
        for message in messages {
            let source = message.get("info").unwrap_or(message);
            extract_opencode_message_metadata(source, &mut meta, &mut msg_tokens, &mut msg_cost);
        }
    }
    meta.tokens = match (msg_tokens, info_tokens) {
        (Some(m), Some(i)) if m.is_zero() && !i.is_zero() => Some(i),
        (Some(m), _) => Some(m),
        (None, i) => i,
    };
    meta.cost_usd = match (msg_cost, info_cost) {
        (Some(m), Some(i)) if m == 0.0 && i > 0.0 => Some(i),
        (Some(m), _) => Some(m),
        (None, i) => i,
    };
    meta
}

fn table_exists(connection: &Connection, name: &str) -> Result<bool> {
    let found: Option<i64> = connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .map(Some)
        .or_else(|error| match error {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
        .map_err(storage)?;
    Ok(found.is_some())
}

fn opencode_namespace() -> String {
    let executable = find_executable("opencode")
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|| {
            std::env::current_dir()
                .unwrap_or_default()
                .join("opencode")
                .to_string_lossy()
                .into_owned()
        });
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".local")
                .join("share")
        });
    let digest =
        Sha256::digest(format!("{executable}\0{}", data_home.to_string_lossy()).as_bytes());
    format!("store-{:x}", digest)
}

fn find_executable(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&path) {
        let candidate = directory.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn read_export(path: &Path, namespace: &str) -> std::result::Result<Option<SavedSession>, String> {
    let bytes = fs::read(path).map_err(|_| format!("cannot read {}", path.display()))?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| format!("malformed OpenCode export {}", path.display()))?;
    let info = value
        .get("info")
        .ok_or_else(|| format!("OpenCode export has no info object: {}", path.display()))?;
    let native_id = info
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("OpenCode export has no session id: {}", path.display()))?
        .to_string();
    let hint = info
        .get("directory")
        .and_then(Value::as_str)
        .or_else(|| {
            info.get("location")
                .and_then(|loc| loc.get("directory"))
                .and_then(Value::as_str)
        })
        .ok_or_else(|| format!("OpenCode export has no directory: {}", path.display()))?
        .to_string();
    let title = info
        .get("title")
        .and_then(Value::as_str)
        .map(str::to_string);
    let created = millis(info.get("time").and_then(|time| time.get("created")));
    let updated = millis(info.get("time").and_then(|time| time.get("updated"))).or(created.clone());
    if !value.get("messages").is_some_and(Value::is_array) {
        return Err(format!(
            "OpenCode export has no messages: {}",
            path.display()
        ));
    }
    let turns = extract_export_turns(&value);
    let session_meta = extract_export_metadata(info, &value);
    let fingerprint = format!("{:x}", Sha256::digest(&bytes));
    let locator = path.to_string_lossy();
    let started = created.unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string());
    let revised = updated.unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string());
    finish_session(SessionDraft {
        adapter: "opencode",
        namespace,
        native_id: &native_id,
        locator: locator.as_ref(),
        fingerprint: &fingerprint,
        project_hint: &hint,
        started_at: &started,
        updated_at: &revised,
        health: "unknown",
        title,
        turns,
        metadata: session_meta,
    })
    .map(Some)
}

fn export_fingerprint(path: &Path, namespace: &str) -> Option<(String, String)> {
    let bytes = fs::read(path).ok()?;
    let native_id = peek_export_id(&bytes)?;
    Some((
        format!("opencode:{namespace}:{native_id}"),
        format!("{:x}", Sha256::digest(&bytes)),
    ))
}

fn peek_export_id(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let marker = "\"id\"";
    let start = text.find(marker)? + marker.len();
    let rest = text[start..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    let native_id = &rest[..end];
    if native_id.is_empty() || native_id.contains('\\') {
        None
    } else {
        Some(native_id.to_string())
    }
}

fn millis(value: Option<&Value>) -> Option<String> {
    let millis = value?.as_i64()?;
    Some(millis_i64(millis))
}

fn millis_i64(millis: i64) -> String {
    rfc3339_secs((millis / 1000).max(0) as u64)
}

fn collect_exports(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.is_dir() {
        return Err(TangError::new(
            "missing-store",
            "The configured OpenCode export directory is unavailable.",
        ));
    }
    let entries = fs::read_dir(dir).map_err(|_| {
        TangError::new(
            "missing-store",
            "The configured OpenCode export directory cannot be read.",
        )
    })?;
    for entry in entries {
        let path = entry
            .map_err(|_| {
                TangError::new(
                    "missing-store",
                    "The configured OpenCode export directory cannot be read.",
                )
            })?
            .path();
        if is_symlink(&path) {
            continue;
        }
        if path.is_dir() {
            collect_exports(&path, found)?;
        } else if is_export_file(&path) {
            found.push(path);
        }
    }
    Ok(())
}

fn is_export_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    name.ends_with(".json") && name.contains("export")
}

fn is_symlink(path: &Path) -> bool {
    path.symlink_metadata()
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(true)
}
