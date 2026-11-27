//! Pinned acceptance tests for tang-8ry.1:
//! 1. Structural per-adapter host-envelope stripping (Codex, OpenClaw, Cursor)
//!    preserving mid-turn mentions of `# AGENTS.md instructions`.
//! 2. Canonical Wing / alias mapping without mutating historical `source_id`,
//!    `project_key`, `session_handle`, or `continuation_edges`.
//! 3. Persisted deterministic `capsule_fingerprint` (SHA-256 of cleaned capsule bytes).
//! 4. `tang index --all` single WAL writer: skips absent stores, reports failed
//!    stores, and never prunes previously indexed rows on read failure.

use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tang::index_store::compute_capsule_fingerprint;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "tang-hygiene-{label}-{}-{stamp}-{seq}",
        std::process::id()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

fn tang_bin() -> &'static str {
    env!("CARGO_BIN_EXE_tang")
}

fn write_codex_session(codex_home: &Path, uuid: &str, cwd: &str, user_turns: &[&str]) -> PathBuf {
    let dir = codex_home.join("sessions/2026/11/27");
    fs::create_dir_all(&dir).unwrap();
    let log = dir.join(format!("rollout-2026-11-27T12-00-00-{uuid}.jsonl"));
    let mut lines = Vec::new();
    lines.push(
        serde_json::json!({
            "timestamp": "2026-11-27T12:00:00Z",
            "type": "session_meta",
            "payload": {
                "id": uuid,
                "cwd": cwd,
                "timestamp": "2026-11-27T12:00:00Z"
            }
        })
        .to_string(),
    );
    for (idx, text) in user_turns.iter().enumerate() {
        lines.push(
            serde_json::json!({
                "timestamp": format!("2026-11-27T12:00:0{}Z", idx + 1),
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{"type": "input_text", "text": text}]
                }
            })
            .to_string(),
        );
    }
    lines.push(
        serde_json::json!({
            "timestamp": "2026-11-27T12:00:59Z",
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "Done and verified."}]
            }
        })
        .to_string(),
    );
    fs::write(&log, lines.join("\n") + "\n").unwrap();
    log
}

fn write_cursor_session(cursor_home: &Path, slug: &str, id: &str, user_text: &str) -> PathBuf {
    let dir = cursor_home
        .join("projects")
        .join(slug)
        .join("agent-transcripts")
        .join(id);
    fs::create_dir_all(&dir).unwrap();
    let log = dir.join(format!("{id}.jsonl"));
    let lines = [
        serde_json::json!({
            "role": "user",
            "timestamp": "2026-11-27T12:05:00Z",
            "message": {"content": [{"type": "text", "text": user_text}]}
        })
        .to_string(),
        serde_json::json!({
            "role": "assistant",
            "timestamp": "2026-11-27T12:05:10Z",
            "message": {"content": [{"type": "text", "text": "Reviewed cleanly."}]}
        })
        .to_string(),
    ];
    fs::write(&log, lines.join("\n") + "\n").unwrap();
    log
}

fn write_openclaw_session(openclaw_home: &Path, session_key: &str, user_text: &str) -> PathBuf {
    let agent_dir = openclaw_home.join("agents/main/agent");
    fs::create_dir_all(&agent_dir).unwrap();
    let db_path = agent_dir.join("openclaw-agent.sqlite");
    let conn = Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "CREATE TABLE session_nodes (
            session_key TEXT PRIMARY KEY,
            display_name TEXT,
            created_at INTEGER,
            updated_at INTEGER,
            last_activity_at INTEGER
        );
        CREATE TABLE session_windows (
            session_id TEXT PRIMARY KEY,
            session_key TEXT NOT NULL,
            started_at INTEGER,
            ended_at INTEGER
        );
        CREATE TABLE transcript_events (
            seq INTEGER PRIMARY KEY,
            session_id TEXT NOT NULL,
            event_json TEXT
        );",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_nodes VALUES (?1, ?2, 1764244800000, 1764244860000, 1764244860000)",
        rusqlite::params![
            session_key,
            r#"<external_openclaw_current_sender>{"sender":{"name":"Donnie"}}</external_openclaw_current_sender>"#
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_windows VALUES ('win-1', ?1, 1764244800000, 1764244860000)",
        [session_key],
    )
    .unwrap();
    let event = serde_json::json!({
        "type": "message",
        "message": {
            "role": "user",
            "content": [{"type": "text", "text": user_text}]
        }
    })
    .to_string();
    conn.execute(
        "INSERT INTO transcript_events VALUES (1, 'win-1', ?1)",
        [event],
    )
    .unwrap();
    db_path
}

#[test]
fn envelope_fixture_cleans_codex_openclaw_cursor_and_preserves_mid_turn_mentions() {
    let root = temp_dir("envelopes");
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let codex_home = home.join(".codex");
    let openclaw_home = home.join(".openclaw");
    let cursor_home = home.join(".cursor");
    let db_path = root.join("index.db");

    // 1. Codex session with stacked leading wrappers.
    let wrapped_codex = concat!(
        "# AGENTS.md instructions\n\n<INSTRUCTIONS>\n## Worktree location\n</INSTRUCTIONS>\n",
        "<environment_context>\n  <cwd>/tmp/repo</cwd>\n</environment_context>\n",
        r#"<external_openclaw_current_sender>{"sender":{"id":"gateway-owner","name":"Donnie"}}</external_openclaw_current_sender>"#,
        "\n",
        r#"[OpenClaw conversation info: sender={"id":"09da6eb2","name":"donnie"}]"#,
        "\n",
        "Conversation info: ⟦openclaw:ctx⟧\n",
        "```json\n",
        r#"{"requester_profile":{"id":"09da6eb2"}}"#,
        "\n```\n\n",
        "OpenClaw runtime context for this turn:\nTreat as reference.\n\n",
        "OpenClaw assembled context for this turn:\n<conversation_context>\nold\n</conversation_context>\n\n",
        "Current user request:\n",
        "Implement deterministic FTS5 hygiene for Tang"
    );
    write_codex_session(
        &codex_home,
        "11111111-1111-1111-1111-111111111111",
        &repo.to_string_lossy(),
        &[wrapped_codex],
    );

    // 2. Codex session with a legitimate mid-turn mention of "# AGENTS.md instructions".
    write_codex_session(
        &codex_home,
        "22222222-2222-2222-2222-222222222222",
        &repo.to_string_lossy(),
        &["Please inspect why # AGENTS.md instructions leaked into titles"],
    );

    // 3. OpenClaw session with inter-session wrapper and polluted display_name.
    let oc_text = concat!(
        "[Inter-session message] sourceSession=agent:main:dashboard:abc isUser=false\n",
        "This content was routed by OpenClaw from another session or internal tool.\n",
        "Ship Tang 2.1 hygiene bead cleanly"
    );
    let oc_db = write_openclaw_session(&openclaw_home, "agent:main:dashboard:test-1", oc_text);
    let oc_bytes_before = fs::read(&oc_db).unwrap();

    // 4. Cursor session with timestamp + attached skills + user_query wrapper.
    let cursor_text = concat!(
        "<timestamp>Thursday, Nov 27, 2026, 9:00 AM (UTC-4)</timestamp>\n",
        "<manually_attached_skills>\nSkill Name: demo\n</manually_attached_skills>\n",
        "<user_query>\nAudit SQLite WAL checkpoint safety\n</user_query>"
    );
    write_cursor_session(
        &cursor_home,
        "tmp-demo-slug",
        "33333333-3333-3333-3333-333333333333",
        cursor_text,
    );

    let output = Command::new(tang_bin())
        .args([
            "index",
            "--all",
            "--cwd",
            repo.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ])
        .env("HOME", &home)
        .env("CODEX_HOME", &codex_home)
        .env("TANG_CONFIG", root.join("missing-config.toml"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "tang index --all failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let doc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(doc["indexed"], 4);
    assert_eq!(doc["failed_stores"].as_array().unwrap().len(), 0);

    // Native OpenClaw log must remain untouched.
    assert_eq!(fs::read(&oc_db).unwrap(), oc_bytes_before);

    let conn = Connection::open(&db_path).unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT s.adapter, s.native_id, s.title, c.search_text, c.content_json, c.capsule_fingerprint
             FROM sessions s JOIN capsules c ON c.source_id = s.source_id",
        )
        .unwrap();
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    assert_eq!(rows.len(), 4);
    let mut polluted_titles = 0usize;
    for (adapter, native_id, title, search_text, content_json, fp) in &rows {
        // Capsule fingerprint is persisted and deterministic.
        assert_eq!(fp.len(), 64);
        assert_eq!(fp, &compute_capsule_fingerprint(content_json, search_text));

        if title.starts_with("<external_openclaw")
            || title.starts_with("[OpenClaw conversation info")
            || title.starts_with("Conversation info:")
            || title.starts_with("# AGENTS.md")
            || title.starts_with("OpenClaw runtime context")
            || title.starts_with("OpenClaw assembled context")
            || title.starts_with("<timestamp>")
            || title.starts_with("<manually_attached_skills>")
            || title.starts_with("<user_query>")
            || title.starts_with("[Inter-session message]")
        {
            polluted_titles += 1;
        }

        if native_id == "11111111-1111-1111-1111-111111111111" {
            assert_eq!(title, "Implement deterministic FTS5 hygiene for Tang");
            assert!(!search_text.contains("external_openclaw_current_sender"));
            assert!(!search_text.contains("openclaw:ctx"));
        } else if native_id == "22222222-2222-2222-2222-222222222222" {
            assert!(title.contains("# AGENTS.md instructions"));
            assert!(search_text.contains("# AGENTS.md instructions"));
        } else if adapter == "openclaw" {
            assert_eq!(title, "Ship Tang 2.1 hygiene bead cleanly");
            assert!(!search_text.contains("[Inter-session message]"));
        } else if adapter == "cursor" {
            assert_eq!(title, "Audit SQLite WAL checkpoint safety");
            assert!(!search_text.contains("<timestamp>"));
            assert!(!search_text.contains("<user_query>"));
        }
    }
    assert_eq!(polluted_titles, 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn canonical_wing_merges_trailing_slash_and_config_aliases_without_mutating_keys_or_edges() {
    let root = temp_dir("wings");
    let home = root.join("home");
    let codex_home = home.join(".codex");
    let repo_a = root.join("moved-gone-repo");
    // Deliberately keep repo_a non-existent to test missing/moved path + trailing slash.
    let work_cwd = root.join("work");
    fs::create_dir_all(&work_cwd).unwrap();
    let db_path = root.join("index.db");
    let config_path = root.join("config.toml");

    let hint_plain = repo_a.to_string_lossy().to_string();
    let hint_slash = format!("{hint_plain}/");
    let hint_alias = root.join("legacy-alias-repo").to_string_lossy().to_string();

    fs::write(
        &config_path,
        format!("[project_aliases]\n\"{hint_alias}\" = \"{hint_plain}\"\n"),
    )
    .unwrap();

    write_codex_session(
        &codex_home,
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        &hint_plain,
        &["Session one without trailing slash"],
    );
    write_codex_session(
        &codex_home,
        "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
        &hint_slash,
        &["Session two with trailing slash"],
    );
    write_codex_session(
        &codex_home,
        "cccccccc-cccc-cccc-cccc-cccccccccccc",
        &hint_alias,
        &["Session three via config alias"],
    );

    let first = Command::new(tang_bin())
        .args([
            "index",
            "--codex-home",
            codex_home.to_str().unwrap(),
            "--cwd",
            work_cwd.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
        ])
        .env("HOME", &home)
        .env("TANG_CONFIG", &config_path)
        .output()
        .unwrap();
    assert!(first.status.success());

    let conn = Connection::open(&db_path).unwrap();
    let rows: Vec<(String, String, String, String)> = conn
        .prepare(
            "SELECT native_id, source_id, project_key, canonical_wing
             FROM sessions ORDER BY native_id",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(rows.len(), 3);

    // All three resolve to one canonical Wing!
    assert_eq!(rows[0].3, hint_plain);
    assert_eq!(rows[1].3, hint_plain);
    assert_eq!(rows[2].3, hint_plain);

    // Raw project_keys remain distinct and untouched.
    assert_ne!(rows[0].2, rows[1].2);
    assert_ne!(rows[0].2, rows[2].2);

    // Insert a continuation edge referencing historical source_ids & project_key.
    conn.execute(
        "INSERT INTO continuation_edges(source_id, target_id, project_key, confirmation_mode, confirmed_at)
         VALUES (?1, ?2, ?3, 'explicit', '2026-11-27T12:10:00Z')",
        rusqlite::params![rows[0].1, rows[1].1, rows[0].2],
    )
    .unwrap();
    drop(conn);

    // Update config.toml to map the wing to a named Wing and re-run index.
    fs::write(
        &config_path,
        format!(
            "[project_aliases]\n\"{hint_plain}\" = \"tang-wing\"\n\"{hint_alias}\" = \"tang-wing\"\n"
        ),
    )
    .unwrap();

    let second = Command::new(tang_bin())
        .args([
            "index",
            "--codex-home",
            codex_home.to_str().unwrap(),
            "--cwd",
            work_cwd.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
        ])
        .env("HOME", &home)
        .env("TANG_CONFIG", &config_path)
        .output()
        .unwrap();
    assert!(second.status.success());

    let conn = Connection::open(&db_path).unwrap();
    let after: Vec<(String, String, String, String)> = conn
        .prepare(
            "SELECT native_id, source_id, project_key, canonical_wing
             FROM sessions ORDER BY native_id",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    for idx in 0..3 {
        // Historical source_id and project_key are immutable.
        assert_eq!(after[idx].1, rows[idx].1);
        assert_eq!(after[idx].2, rows[idx].2);
        // Canonical wing updated cleanly via project_aliases!
        assert_eq!(after[idx].3, "tang-wing");
    }

    // Continuation edge is completely intact.
    let edge_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM continuation_edges WHERE source_id = ?1 AND target_id = ?2 AND project_key = ?3",
            rusqlite::params![rows[0].1, rows[1].1, rows[0].2],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(edge_count, 1);

    // project_aliases table recorded the mappings.
    let alias_count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM project_aliases WHERE canonical_wing = 'tang-wing'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(alias_count, 3);

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn index_all_skips_absent_stores_reports_failures_and_never_prunes_prior_rows() {
    use std::os::unix::fs::PermissionsExt;

    let root = temp_dir("index-all");
    let home = root.join("home");
    let codex_home = home.join(".codex");
    let cursor_home = home.join(".cursor");
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let db_path = root.join("index.db");

    write_codex_session(
        &codex_home,
        "dddddddd-dddd-dddd-dddd-dddddddddddd",
        &repo.to_string_lossy(),
        &["Codex session survives"],
    );
    write_cursor_session(
        &cursor_home,
        "tmp-cursor-repo",
        "eeeeeeee-eeee-eeee-eeee-eeeeeeeeeeee",
        "Cursor session must not be pruned on failure",
    );

    // First run: Codex + Cursor indexed; absent Grok/Claude/OpenCode/OpenClaw/Antigravity skipped.
    let first = Command::new(tang_bin())
        .args([
            "index",
            "--all",
            "--cwd",
            repo.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ])
        .env("HOME", &home)
        .env("CODEX_HOME", &codex_home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("TANG_CONFIG", root.join("no-config.toml"))
        .output()
        .unwrap();
    assert!(first.status.success());
    let first_doc: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(first_doc["indexed"], 2);
    assert_eq!(first_doc["failed_stores"].as_array().unwrap().len(), 0);

    // Verify WAL mode is active on the single database.
    let conn = Connection::open(&db_path).unwrap();
    let journal_mode: String = conn
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
    drop(conn);

    // Make Cursor projects directory unreadable to simulate a read failure.
    let cursor_projects = cursor_home.join("projects");
    fs::set_permissions(&cursor_projects, fs::Permissions::from_mode(0o000)).unwrap();

    let second = Command::new(tang_bin())
        .args([
            "index",
            "--all",
            "--cwd",
            repo.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ])
        .env("HOME", &home)
        .env("CODEX_HOME", &codex_home)
        .env("XDG_DATA_HOME", home.join(".local/share"))
        .env("TANG_CONFIG", root.join("no-config.toml"))
        .output()
        .unwrap();

    // Always restore permissions before assertions so cleanup works even on panic.
    let _ = fs::set_permissions(&cursor_projects, fs::Permissions::from_mode(0o755));

    assert!(second.status.success());
    let second_doc: serde_json::Value = serde_json::from_slice(&second.stdout).unwrap();
    let failed = second_doc["failed_stores"].as_array().unwrap();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].as_str().unwrap().contains("cursor"));
    assert_eq!(second_doc["deleted"], 0);

    // Previously indexed Cursor row MUST still be present in sessions and capsules!
    let conn = Connection::open(&db_path).unwrap();
    let cursor_rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE adapter = 'cursor'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cursor_rows, 1);

    let _ = fs::remove_dir_all(&root);
}
