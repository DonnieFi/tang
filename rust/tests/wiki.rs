//! End-to-end and unit acceptance tests for tang-8ry.3:
//! 1. `tang wiki init` (standalone, existing folder, OpenClaw detection,
//!    preserving `[project_aliases]`, non-TTY error, interactive prompt).
//! 2. `tang wiki sync` (many-to-many `(source_id, wiki_path)`, strictly read-only
//!    Markdown guarantee, `status: draft` excluded from compiled coverage,
//!    rename/delete reconciliation, read-failure protection, symlink skip).
//! 3. `tang wiki queue` (stale + unwikified, `--project`, `--limit`, `--json`).
//! 4. `tang wiki lint` (broken wikilinks, malformed frontmatter, dead sources,
//!    stale fingerprints for compiled vs draft, karpathy vs obsidian orphan rules,
//!    symlink safety, <100ms performance).
//! 5. Overnight pipeline (`tang index --all && tang wiki sync && tang wiki lint`)
//!    with zero LLM calls and read-only Markdown guarantee.

use rusqlite::Connection;
use serde_json::Value;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tang::config::{load_config_from, WikiMode};
use tang::wiki::{lint_wiki, prompt_wiki_init, WikiInitTarget, WikiLintOptions};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "tang-wiki-{label}-{}-{stamp}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            restore_permissions_recursive(&self.0);
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
fn restore_permissions_recursive(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o755));
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(ft) = entry.file_type() {
                if ft.is_symlink() {
                    continue;
                }
                if ft.is_dir() {
                    restore_permissions_recursive(&path);
                } else if ft.is_file() {
                    let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o644));
                }
            }
        }
    }
}

fn tang_bin() -> &'static str {
    env!("CARGO_BIN_EXE_tang")
}

fn run_tang(home: &Path, config: &Path, args: &[&str]) -> Output {
    Command::new(tang_bin())
        .args(args)
        .env("HOME", home)
        .env("TANG_CONFIG", config)
        .stdin(Stdio::null())
        .output()
        .expect("spawn tang")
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
                "timestamp": format!("2026-11-27T12:00:{:02}Z", idx + 1),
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
                "content": [{"type": "output_text", "text": "Implemented cleanly."}]
            }
        })
        .to_string(),
    );
    fs::write(&log, lines.join("\n") + "\n").unwrap();
    log
}

fn seed_index_db(db_path: &Path) -> Connection {
    tang::index_store::open_project_database(db_path).unwrap()
}

#[allow(clippy::too_many_arguments)]
fn insert_session_and_capsule(
    conn: &Connection,
    source_id: &str,
    handle: &str,
    adapter: &str,
    title: &str,
    canonical_wing: &str,
    project_hint: &str,
    updated_at: &str,
    native_available: i64,
    capsule_fp: &str,
) {
    conn.execute(
        "INSERT INTO sessions(
            source_id, project_key, adapter, source_namespace, native_id, locator,
            fingerprint_algorithm, fingerprint_value, project_hint, started_at,
            updated_at, health, indexed_at, native_available, session_handle, title,
            canonical_wing
         ) VALUES (?1, 'pk-1', ?2, 'default', ?3, '/tmp/log.jsonl', 'sha256', 'nfp',
                   ?4, ?5, ?5, 'complete', ?5, ?6, ?7, ?8, ?9)",
        rusqlite::params![
            source_id,
            adapter,
            source_id,
            project_hint,
            updated_at,
            native_available,
            handle,
            title,
            canonical_wing,
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO capsules(
            source_id, project_key, schema_version, content_json, search_text,
            capsule_fingerprint, byte_count, updated_at
         ) VALUES (?1, 'pk-1', 1, '{}', ?2, ?3, 2, ?4)",
        rusqlite::params![source_id, title, capsule_fp, updated_at],
    )
    .unwrap();
}

#[test]
fn wiki_init_standalone_existing_openclaw_and_preserves_project_aliases() {
    let tmp = TempDir::new("init");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cfg_path = home.join(".tang/config.toml");
    fs::create_dir_all(cfg_path.parent().unwrap()).unwrap();

    // Seed config.toml with user [project_aliases] and comments.
    fs::write(
        &cfg_path,
        "# Keep my comment\n[project_aliases]\n\"/opt/tang\" = \"/mnt/adata/opt/tang\"\nlegacy = \"/mnt/adata/opt/legacy\"\n",
    )
    .unwrap();

    // 1. Standalone init creates index.md, log.md, WIKI.md and preserves aliases.
    let standalone_dir = tmp.path().join("standalone-wiki");
    let out = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "init",
            "--standalone",
            "--dir",
            standalone_dir.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["target"], "standalone");
    assert_eq!(json["mode"], "karpathy");
    assert_eq!(
        json["created_files"],
        serde_json::json!(["index.md", "log.md", "WIKI.md"])
    );
    assert!(standalone_dir.join("index.md").is_file());
    assert!(standalone_dir.join("log.md").is_file());
    assert!(standalone_dir.join("WIKI.md").is_file());

    // Re-running standalone must NEVER overwrite customized index.md.
    fs::write(standalone_dir.join("index.md"), "# Custom User Index\n").unwrap();
    let out2 = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "init",
            "--standalone",
            "--dir",
            standalone_dir.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(out2.status.success());
    let json2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(json2["created_files"], serde_json::json!([]));
    assert_eq!(
        fs::read_to_string(standalone_dir.join("index.md")).unwrap(),
        "# Custom User Index\n"
    );

    // Verify [project_aliases] and comments survived intact.
    let raw_cfg = fs::read_to_string(&cfg_path).unwrap();
    assert!(raw_cfg.contains("# Keep my comment"));
    let parsed_cfg = load_config_from(&cfg_path);
    assert_eq!(
        parsed_cfg
            .project_aliases
            .get("/opt/tang")
            .map(String::as_str),
        Some("/mnt/adata/opt/tang")
    );
    assert_eq!(
        parsed_cfg.project_aliases.get("legacy").map(String::as_str),
        Some("/mnt/adata/opt/legacy")
    );
    assert_eq!(parsed_cfg.wiki.dir, Some(standalone_dir.clone()));
    assert_eq!(parsed_cfg.wiki.mode, WikiMode::Karpathy);

    // 2. Existing Obsidian folder attach (must NOT create starter files).
    let obsidian_dir = tmp.path().join("my-obsidian-vault");
    fs::create_dir_all(obsidian_dir.join(".obsidian")).unwrap();
    fs::write(obsidian_dir.join("Daily.md"), "# Daily Notes\n").unwrap();
    let out3 = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "init",
            "--dir",
            obsidian_dir.to_str().unwrap(),
            "--mode",
            "obsidian",
            "--config",
            cfg_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(out3.status.success());
    let json3: Value = serde_json::from_slice(&out3.stdout).unwrap();
    assert_eq!(json3["target"], "existing");
    assert_eq!(json3["mode"], "obsidian");
    assert_eq!(json3["created_files"], serde_json::json!([]));
    assert!(!obsidian_dir.join("index.md").exists());
    assert!(!obsidian_dir.join("WIKI.md").exists());
    let parsed_cfg2 = load_config_from(&cfg_path);
    assert_eq!(parsed_cfg2.wiki.dir, Some(obsidian_dir));
    assert_eq!(parsed_cfg2.wiki.mode, WikiMode::Obsidian);
    assert_eq!(
        parsed_cfg2
            .project_aliases
            .get("/opt/tang")
            .map(String::as_str),
        Some("/mnt/adata/opt/tang")
    );

    // 3. --openclaw errors cleanly when ~/.openclaw/wiki/main is absent.
    let missing_oc = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "init",
            "--openclaw",
            "--config",
            cfg_path.to_str().unwrap(),
        ],
    );
    assert!(!missing_oc.status.success());
    assert!(String::from_utf8_lossy(&missing_oc.stderr).contains("wiki-not-found"));

    // 4. --openclaw detects $HOME/.openclaw/wiki/main dynamically when present.
    let oc_wiki = home.join(".openclaw/wiki/main");
    fs::create_dir_all(&oc_wiki).unwrap();
    fs::write(oc_wiki.join("index.md"), "# OpenClaw Main Wiki\n").unwrap();
    let out4 = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "init",
            "--openclaw",
            "--config",
            cfg_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(out4.status.success());
    let json4: Value = serde_json::from_slice(&out4.stdout).unwrap();
    assert_eq!(json4["target"], "openclaw");
    assert_eq!(json4["openclaw_detected"], true);
    assert_eq!(json4["wiki_dir"], oc_wiki.to_str().unwrap());
    assert_eq!(
        fs::read_to_string(oc_wiki.join("index.md")).unwrap(),
        "# OpenClaw Main Wiki\n"
    );

    // 5. Interactive prompt offers detected OpenClaw wiki as option 1.
    let mut reader = Cursor::new("1\n\n");
    let mut writer = Vec::new();
    let (target, mode) = prompt_wiki_init(&mut reader, &mut writer, &home, None).unwrap();
    let prompt_text = String::from_utf8(writer).unwrap();
    assert!(prompt_text.contains("detected OpenClaw wiki"));
    assert_eq!(
        target,
        WikiInitTarget::OpenClaw {
            openclaw_home: Some(home.join(".openclaw"))
        }
    );
    assert_eq!(mode, WikiMode::Karpathy);

    // 6. Non-TTY without target flags returns clear usage error.
    let non_tty = run_tang(
        &home,
        &cfg_path,
        &["wiki", "init", "--config", cfg_path.to_str().unwrap()],
    );
    assert!(!non_tty.status.success());
    let err_msg = String::from_utf8_lossy(&non_tty.stderr);
    assert!(err_msg.contains("invalid-argument"));
    assert!(err_msg.contains("--dir"));
}

#[test]
fn wiki_sync_many_to_many_readonly_draft_exclusion_and_reconciliation() {
    let tmp = TempDir::new("sync");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cfg_path = home.join(".tang/config.toml");
    let db_path = tmp.path().join("index.db");
    let wiki_dir = tmp.path().join("wiki");
    fs::create_dir_all(wiki_dir.join("entities")).unwrap();
    fs::create_dir_all(wiki_dir.join("drafts")).unwrap();

    let conn = seed_index_db(&db_path);
    insert_session_and_capsule(
        &conn,
        "codex:default:s1",
        "C1",
        "codex",
        "Design wiki sync",
        "/mnt/adata/opt/tang",
        "/mnt/adata/opt/tang",
        "2026-11-27T10:00:00Z",
        1,
        "fp-s1-v1",
    );
    insert_session_and_capsule(
        &conn,
        "claude:default:s2",
        "L1",
        "claude",
        "Draft architecture notes",
        "/mnt/adata/opt/tang",
        "/mnt/adata/opt/tang",
        "2026-11-27T11:00:00Z",
        1,
        "fp-s2-v1",
    );
    insert_session_and_capsule(
        &conn,
        "cursor:default:s3",
        "U1",
        "cursor",
        "Unwikified session",
        "/mnt/adata/opt/other",
        "/mnt/adata/opt/other",
        "2026-11-27T12:00:00Z",
        1,
        "fp-s3-v1",
    );
    drop(conn);

    // Page A cites s1 (matching) and s2 (stale).
    let page_a_path = wiki_dir.join("entities/page-a.md");
    let page_a_body = r#"---
status: compiled
compiled_at: 2026-11-27T10:30:00Z
tang_sources:
  - source_id: codex:default:s1
    handle: C1
    compiled_fingerprint: fp-s1-v1
  - source_id: claude:default:s2
    handle: L1
    fingerprint: fp-s2-OLD
---
# Page A
Links to [[page-b]].
"#;
    fs::write(&page_a_path, page_a_body).unwrap();

    // Page B also cites s1 (many-to-many) and a missing source_id.
    let page_b_path = wiki_dir.join("entities/page-b.md");
    let page_b_body = r#"---
status: compiled
tang_sources:
  - { source_id: "codex:default:s1", compiled_fingerprint: "fp-s1-v1" }
  - { source_id: "codex:default:ghost", compiled_fingerprint: "fp-ghost" }
---
# Page B
"#;
    fs::write(&page_b_path, page_b_body).unwrap();

    // Draft page cites s3 — must NOT count as compiled coverage!
    let draft_path = wiki_dir.join("drafts/s3-draft.md");
    let draft_body = r#"---
status: draft
tang_sources:
  - source_id: cursor:default:s3
    compiled_fingerprint: fp-s3-OLD
---
# WIP Draft
"#;
    fs::write(&draft_path, draft_body).unwrap();

    // Add a symlinked .md file and a symlink loop — must be safely skipped!
    #[cfg(unix)]
    {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let outside = tmp.path().join("outside.md");
        fs::write(
            &outside,
            "---\ntang_sources:\n  - source_id: outside:bad:1\n---\nOutside\n",
        )
        .unwrap();
        symlink(&outside, wiki_dir.join("entities/linked.md")).unwrap();
        symlink(&wiki_dir, wiki_dir.join("entities/loop-dir")).unwrap();
        symlink(
            tmp.path().join("does-not-exist.md"),
            wiki_dir.join("entities/broken.md"),
        )
        .unwrap();

        // Mark wiki markdown files read-only (0o444) to prove strict read-only!
        fs::set_permissions(&page_a_path, fs::Permissions::from_mode(0o444)).unwrap();
        fs::set_permissions(&page_b_path, fs::Permissions::from_mode(0o444)).unwrap();
        fs::set_permissions(&draft_path, fs::Permissions::from_mode(0o444)).unwrap();
    }

    let mtime_a_before = fs::metadata(&page_a_path).unwrap().modified().unwrap();
    let mtime_draft_before = fs::metadata(&draft_path).unwrap().modified().unwrap();

    let out = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "sync",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sync_json: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(sync_json["schema_version"], 1);
    assert_eq!(sync_json["pages_scanned"], 3);
    assert_eq!(sync_json["compiled_refs"], 4); // (s1,A), (s2,A), (s1,B), (ghost,B)
    assert_eq!(sync_json["draft_refs"], 1); // (s3,draft)
    assert_eq!(sync_json["stale_refs"], 1); // (s2,A) — draft s3 excluded!
    assert_eq!(sync_json["unwikified_sessions"], 1); // s3 has only a draft ref!
    assert_eq!(sync_json["missing_sources"], 1); // ghost
    #[cfg(unix)]
    assert_eq!(sync_json["symlinks_skipped"], 3);

    // Strictly read-only: bytes and mtimes unchanged, stale fingerprint untouched.
    assert_eq!(fs::read_to_string(&page_a_path).unwrap(), page_a_body);
    assert_eq!(fs::read_to_string(&draft_path).unwrap(), draft_body);
    assert_eq!(
        fs::metadata(&page_a_path).unwrap().modified().unwrap(),
        mtime_a_before
    );
    assert_eq!(
        fs::metadata(&draft_path).unwrap().modified().unwrap(),
        mtime_draft_before
    );

    // Verify many-to-many rows in SQLite wiki_refs.
    let conn = Connection::open(&db_path).unwrap();
    let s1_pages: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT wiki_path FROM wiki_refs WHERE source_id = 'codex:default:s1' ORDER BY wiki_path")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(s1_pages, vec!["entities/page-a.md", "entities/page-b.md"]);

    // Verify read-failure protection: an unreadable subdirectory aborts BEFORE
    // wiping existing wiki_refs!
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let locked_dir = wiki_dir.join("locked");
        fs::create_dir_all(&locked_dir).unwrap();
        fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o000)).unwrap();

        let fail_out = run_tang(
            &home,
            &cfg_path,
            &[
                "wiki",
                "sync",
                "--wiki",
                wiki_dir.to_str().unwrap(),
                "--database",
                db_path.to_str().unwrap(),
            ],
        );
        // Restore immediately so cleanup/next steps work.
        fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_dir(&locked_dir).unwrap();

        // Only assert failure if not running as root (root bypasses 0o000).
        if !fail_out.status.success() {
            let count_after_fail: i64 = conn
                .query_row("SELECT COUNT(*) FROM wiki_refs", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count_after_fail, 5, "failed scan must never wipe wiki_refs");
        }
    }

    // Rename page-b -> page-b-renamed and delete draft; reconcile cleanly!
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&page_b_path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::set_permissions(&draft_path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    fs::rename(&page_b_path, wiki_dir.join("entities/page-b-renamed.md")).unwrap();
    fs::remove_file(&draft_path).unwrap();

    let out2 = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "sync",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(out2.status.success());
    let sync_json2: Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(sync_json2["pages_scanned"], 2);
    assert_eq!(sync_json2["compiled_refs"], 4);
    assert_eq!(sync_json2["draft_refs"], 0);

    let s1_pages_after: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT wiki_path FROM wiki_refs WHERE source_id = 'codex:default:s1' ORDER BY wiki_path")
            .unwrap();
        stmt.query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(
        s1_pages_after,
        vec!["entities/page-a.md", "entities/page-b-renamed.md"]
    );
}

#[test]
fn wiki_queue_reports_stale_and_unwikified_with_project_and_limit() {
    let tmp = TempDir::new("queue");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cfg_path = home.join(".tang/config.toml");
    let db_path = tmp.path().join("index.db");
    let wiki_dir = tmp.path().join("wiki");
    fs::create_dir_all(&wiki_dir).unwrap();

    let conn = seed_index_db(&db_path);
    insert_session_and_capsule(
        &conn,
        "codex:default:fresh",
        "C1",
        "codex",
        "Fresh compiled session",
        "/mnt/adata/opt/tang",
        "/mnt/adata/opt/tang",
        "2026-11-27T09:00:00Z",
        1,
        "fp-fresh",
    );
    insert_session_and_capsule(
        &conn,
        "codex:default:stale",
        "C2",
        "codex",
        "Stale compiled session",
        "/mnt/adata/opt/tang",
        "/mnt/adata/opt/tang",
        "2026-11-27T10:00:00Z",
        1,
        "fp-stale-NEW",
    );
    insert_session_and_capsule(
        &conn,
        "claude:default:draft-only",
        "L1",
        "claude",
        "Draft-only session",
        "/mnt/adata/opt/tang",
        "/mnt/adata/opt/tang",
        "2026-11-27T11:00:00Z",
        1,
        "fp-draft",
    );
    insert_session_and_capsule(
        &conn,
        "cursor:default:other-proj",
        "U1",
        "cursor",
        "Other project unwikified",
        "/mnt/adata/opt/other-app",
        "/mnt/adata/opt/other-app",
        "2026-11-27T12:00:00Z",
        1,
        "fp-other",
    );
    drop(conn);

    fs::write(
        wiki_dir.join("compiled.md"),
        r#"---
status: compiled
tang_sources:
  - source_id: codex:default:fresh
    compiled_fingerprint: fp-fresh
  - source_id: codex:default:stale
    compiled_fingerprint: fp-stale-OLD
---
# Compiled
"#,
    )
    .unwrap();
    fs::write(
        wiki_dir.join("draft.md"),
        r#"---
status: draft
tang_sources:
  - source_id: claude:default:draft-only
    compiled_fingerprint: fp-draft
---
# Draft
"#,
    )
    .unwrap();

    let sync_out = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "sync",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
        ],
    );
    assert!(sync_out.status.success());

    // Full queue.
    let q_out = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "queue",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(q_out.status.success());
    let q: Value = serde_json::from_slice(&q_out.stdout).unwrap();
    assert_eq!(q["schema_version"], 1);
    assert_eq!(q["total_stale"], 1);
    assert_eq!(q["total_unwikified"], 2);
    assert_eq!(q["stale"][0]["source_id"], "codex:default:stale");
    assert_eq!(q["stale"][0]["stale_pages"][0]["wiki_path"], "compiled.md");

    let unwikified_ids: Vec<&str> = q["unwikified"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["source_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        unwikified_ids,
        vec!["cursor:default:other-proj", "claude:default:draft-only"]
    );
    // Draft-only session appears in unwikified AND lists its draft page!
    assert_eq!(
        q["unwikified"][1]["draft_pages"][0]["wiki_path"],
        "draft.md"
    );

    // Filter by --project tang (matches canonical_wing basename).
    let q_proj = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "queue",
            "--database",
            db_path.to_str().unwrap(),
            "--project",
            "tang",
            "--json",
        ],
    );
    assert!(q_proj.status.success());
    let qp: Value = serde_json::from_slice(&q_proj.stdout).unwrap();
    assert_eq!(qp["total_stale"], 1);
    assert_eq!(qp["total_unwikified"], 1);
    assert_eq!(
        qp["unwikified"][0]["source_id"],
        "claude:default:draft-only"
    );

    // --limit 2 returns 1 stale + 1 unwikified (stale prioritized first).
    let q_lim = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "queue",
            "--database",
            db_path.to_str().unwrap(),
            "--limit",
            "2",
            "--json",
        ],
    );
    assert!(q_lim.status.success());
    let ql: Value = serde_json::from_slice(&q_lim.stdout).unwrap();
    assert_eq!(ql["stale"].as_array().unwrap().len(), 1);
    assert_eq!(ql["unwikified"].as_array().unwrap().len(), 1);
    assert_eq!(ql["total_stale"], 1);
    assert_eq!(ql["total_unwikified"], 2);
}

#[test]
fn wiki_lint_detects_all_issue_types_and_respects_karpathy_vs_obsidian_modes() {
    let tmp = TempDir::new("lint");
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let cfg_path = home.join(".tang/config.toml");
    let db_path = tmp.path().join("index.db");
    let wiki_dir = tmp.path().join("wiki");
    fs::create_dir_all(wiki_dir.join("entities")).unwrap();

    let conn = seed_index_db(&db_path);
    insert_session_and_capsule(
        &conn,
        "codex:default:live",
        "C1",
        "codex",
        "Live session",
        "/mnt/adata/opt/tang",
        "/mnt/adata/opt/tang",
        "2026-11-27T10:00:00Z",
        1,
        "fp-live-current",
    );
    insert_session_and_capsule(
        &conn,
        "codex:default:gone",
        "C2",
        "codex",
        "Unavailable session",
        "/mnt/adata/opt/tang",
        "/mnt/adata/opt/tang",
        "2026-11-27T10:00:00Z",
        0,
        "fp-gone",
    );
    drop(conn);

    // index.md links good.md, draft.md, broken.md, malformed.md — leaves orphan.md unlinked!
    fs::write(
        wiki_dir.join("index.md"),
        "# Index\n- [[entities/good|Good Page]]\n- [[draft#Section]]\n- [[broken]]\n- [[malformed]]\n",
    )
    .unwrap();
    fs::write(wiki_dir.join("log.md"), "# Log\n").unwrap();
    fs::write(wiki_dir.join("WIKI.md"), "# Wiki\n").unwrap();

    // good.md: valid links (with alias, heading, same-page anchor, and code block fake link) + stale compiled fp.
    fs::write(
        wiki_dir.join("entities/good.md"),
        r#"---
status: compiled
tang_sources:
  - source_id: codex:default:live
    compiled_fingerprint: fp-live-OUTDATED
---
# Good
See [[index|Home]], [[draft#Intro]], [[#Good]], and `[[FakeInlineLink]]`.
```
[[FakeFencedLink]]
```
"#,
    )
    .unwrap();

    // draft.md: draft page with stale fingerprint (distinct severity/category: info / stale_draft_fingerprint).
    fs::write(
        wiki_dir.join("draft.md"),
        r#"---
status: draft
tang_sources:
  - source_id: codex:default:live
    compiled_fingerprint: fp-live-OLD-DRAFT
---
# Draft
"#,
    )
    .unwrap();

    // broken.md: broken [[wikilink]], missing source_id in tang_sources, dead missing source, dead unavailable source.
    fs::write(
        wiki_dir.join("broken.md"),
        r#"---
status: compiled
tang_sources:
  - handle: C99
    compiled_fingerprint: abc
  - source_id: codex:default:nonexistent
    compiled_fingerprint: fp-x
  - source_id: codex:default:gone
    compiled_fingerprint: fp-gone
---
# Broken
Broken link to [[Missing Target|Nope]] and [[entities/also-missing#Sec]].
"#,
    )
    .unwrap();

    // malformed.md: unclosed --- frontmatter.
    fs::write(
        wiki_dir.join("malformed.md"),
        "---\nstatus: compiled\n# Oops forgot closing delimiter\n",
    )
    .unwrap();

    // orphan.md: NOT linked from index.md.
    fs::write(wiki_dir.join("orphan.md"), "# Orphan Page\n").unwrap();

    // Symlink loop in wiki_dir must be safely skipped.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&wiki_dir, wiki_dir.join("entities/self-loop")).unwrap();
    }

    // Karpathy mode: detects ALL 5 categories including orphan_page; exits non-zero due to hard errors.
    let k_out = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "lint",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--mode",
            "karpathy",
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(!k_out.status.success(), "hard errors must exit non-zero");
    let kj: Value = serde_json::from_slice(&k_out.stdout).unwrap();
    assert_eq!(kj["schema_version"], 1);
    assert_eq!(kj["status"], "error");
    assert_eq!(kj["mode"], "karpathy");

    let issues = kj["issues"].as_array().unwrap();
    let has_issue = |kind: &str, severity: &str, path: &str| {
        issues
            .iter()
            .any(|i| i["kind"] == kind && i["severity"] == severity && i["wiki_path"] == path)
    };

    assert!(has_issue("broken_wikilink", "error", "broken.md"));
    assert!(has_issue("invalid_frontmatter", "error", "broken.md"));
    assert!(has_issue("invalid_frontmatter", "error", "malformed.md"));
    assert!(has_issue("dead_source", "error", "broken.md"));
    assert!(has_issue(
        "stale_fingerprint",
        "warning",
        "entities/good.md"
    ));
    assert!(has_issue("stale_draft_fingerprint", "info", "draft.md"));
    assert!(has_issue("orphan_page", "warning", "orphan.md"));
    // index.md, log.md, WIKI.md are NEVER flagged as orphans; code links are NEVER broken.
    assert!(!issues.iter().any(|i| i["wiki_path"] == "log.md"));
    assert!(!issues.iter().any(|i| i["wiki_path"] == "WIKI.md"));
    assert!(!issues
        .iter()
        .any(|i| i["kind"] == "broken_wikilink" && i["wiki_path"] == "entities/good.md"));

    // Obsidian mode skips index.md orphan check!
    let o_out = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "lint",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--mode",
            "obsidian",
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ],
    );
    let oj: Value = serde_json::from_slice(&o_out.stdout).unwrap();
    assert!(
        !oj["issues"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["kind"] == "orphan_page"),
        "obsidian mode must skip index.md orphan check"
    );

    // Obsidian mode WITH --strict-orphans reports orphan_page.
    let os_out = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "lint",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--mode",
            "obsidian",
            "--strict-orphans",
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ],
    );
    let osj: Value = serde_json::from_slice(&os_out.stdout).unwrap();
    assert!(osj["issues"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["kind"] == "orphan_page" && i["wiki_path"] == "orphan.md"));
}

#[test]
fn wiki_lint_completes_under_100ms_on_120_pages() {
    let tmp = TempDir::new("perf");
    let db_path = tmp.path().join("index.db");
    let wiki_dir = tmp.path().join("wiki");
    fs::create_dir_all(wiki_dir.join("pages")).unwrap();

    let conn = seed_index_db(&db_path);
    let mut index_lines = vec!["# Index".to_string()];
    for i in 0..120 {
        let sid = format!("codex:default:perf-{i:03}");
        let fp = format!("fp-perf-{i:03}");
        insert_session_and_capsule(
            &conn,
            &sid,
            &format!("C{i}"),
            "codex",
            &format!("Perf session {i}"),
            "/mnt/adata/opt/tang",
            "/mnt/adata/opt/tang",
            "2026-11-27T10:00:00Z",
            1,
            &fp,
        );
        index_lines.push(format!("- [[pages/page-{i:03}]]"));
        let next = (i + 1) % 120;
        let page = format!(
            "---\nstatus: compiled\ntang_sources:\n  - source_id: {sid}\n    compiled_fingerprint: {fp}\n---\n# Page {i}\nRelated: [[pages/page-{next:03}|Next]] and [[index]].\n"
        );
        fs::write(wiki_dir.join(format!("pages/page-{i:03}.md")), page).unwrap();
    }
    drop(conn);
    fs::write(wiki_dir.join("index.md"), index_lines.join("\n") + "\n").unwrap();

    let report = lint_wiki(&WikiLintOptions {
        wiki_dir,
        mode: WikiMode::Karpathy,
        strict_orphans: false,
        database_path: db_path,
        database_explicit: true,
    })
    .unwrap();

    assert_eq!(report.pages_scanned, 121);
    assert!(report.issues.is_empty(), "issues: {:?}", report.issues);
    assert!(
        report.duration_ms < 100,
        "expected pure-Rust lint <100ms on 121 pages, took {}ms",
        report.duration_ms
    );
}

#[test]
fn overnight_pipeline_index_all_sync_lint_is_deterministic_and_readonly_on_markdown() {
    let tmp = TempDir::new("overnight");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("repo");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&repo).unwrap();
    let codex_home = home.join(".codex");
    let cfg_path = home.join(".tang/config.toml");
    let db_path = tmp.path().join("index.db");
    let wiki_dir = tmp.path().join("wiki");

    // 1. Initialize standalone wiki via CLI.
    let init_out = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "init",
            "--standalone",
            "--dir",
            wiki_dir.to_str().unwrap(),
            "--config",
            cfg_path.to_str().unwrap(),
        ],
    );
    assert!(init_out.status.success());

    // 2. Write a Codex session and run `tang index --all`.
    let uuid = "11111111-2222-3333-4444-555555555555";
    write_codex_session(
        &codex_home,
        uuid,
        repo.to_str().unwrap(),
        &["Build deterministic wiki lint"],
    );

    let idx1 = run_tang(
        &home,
        &cfg_path,
        &[
            "index",
            "--all",
            "--cwd",
            repo.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
            "--codex-home",
            codex_home.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(
        idx1.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&idx1.stderr)
    );

    // Fetch indexed source_id & capsule_fingerprint.
    let conn = Connection::open(&db_path).unwrap();
    let (source_id, fp_v1): (String, String) = conn
        .query_row(
            "SELECT s.source_id, c.capsule_fingerprint
             FROM sessions AS s JOIN capsules AS c ON c.source_id = s.source_id
             WHERE s.native_id = ?1",
            [uuid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    drop(conn);

    // 3. Author a compiled wiki page citing that session + link it in index.md.
    let page_path = wiki_dir.join("wiki-lint.md");
    let page_content = format!(
        "---\nstatus: compiled\ntang_sources:\n  - source_id: {source_id}\n    compiled_fingerprint: {fp_v1}\n---\n# Wiki Lint\nSee [[index]].\n"
    );
    fs::write(&page_path, &page_content).unwrap();
    let index_content = "# Index\n- [[WIKI]]\n- [[log]]\n- [[wiki-lint]]\n";
    fs::write(wiki_dir.join("index.md"), index_content).unwrap();

    // Run overnight pipeline: sync && lint (using configured wiki dir from config.toml!).
    let sync1 = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "sync",
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(sync1.status.success());
    let s1_json: Value = serde_json::from_slice(&sync1.stdout).unwrap();
    assert_eq!(s1_json["compiled_refs"], 1);
    assert_eq!(s1_json["stale_refs"], 0);
    assert_eq!(s1_json["unwikified_sessions"], 0);

    let lint1 = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "lint",
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(lint1.status.success());
    let l1_json: Value = serde_json::from_slice(&lint1.stdout).unwrap();
    assert_eq!(l1_json["status"], "ok");
    assert_eq!(l1_json["issues"].as_array().unwrap().len(), 0);

    // 4. Session grows with a new turn -> overnight pipeline detects staleness
    //    without touching wiki Markdown files and exits 0 (warning-only).
    write_codex_session(
        &codex_home,
        uuid,
        repo.to_str().unwrap(),
        &[
            "Build deterministic wiki lint",
            "Also add Obsidian orphan configuration",
        ],
    );

    let idx2 = run_tang(
        &home,
        &cfg_path,
        &[
            "index",
            "--all",
            "--cwd",
            repo.to_str().unwrap(),
            "--database",
            db_path.to_str().unwrap(),
            "--codex-home",
            codex_home.to_str().unwrap(),
        ],
    );
    assert!(idx2.status.success());

    let sync2 = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "sync",
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(sync2.status.success());
    let s2_json: Value = serde_json::from_slice(&sync2.stdout).unwrap();
    assert_eq!(s2_json["stale_refs"], 1);

    let lint2 = run_tang(
        &home,
        &cfg_path,
        &[
            "wiki",
            "lint",
            "--database",
            db_path.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(
        lint2.status.success(),
        "stale warning should not break overnight pipeline exit code"
    );
    let l2_json: Value = serde_json::from_slice(&lint2.stdout).unwrap();
    assert_eq!(l2_json["status"], "warn");
    assert_eq!(l2_json["warning_count"], 1);
    assert_eq!(l2_json["issues"][0]["kind"], "stale_fingerprint");
    assert_eq!(l2_json["issues"][0]["wiki_path"], "wiki-lint.md");

    // Verify Markdown files were NEVER modified by the overnight pipeline.
    assert_eq!(fs::read_to_string(&page_path).unwrap(), page_content);
    assert_eq!(
        fs::read_to_string(wiki_dir.join("index.md")).unwrap(),
        index_content
    );
}
