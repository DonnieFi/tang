//! End-to-end and integration tests for tang-8ry.4:
//! 1. Cross-project, cross-harness Rooms (`tang room add|remove|list|show`)
//!    with duplicate bare handles across repos, ambiguous handle rejection,
//!    project-qualified `<wing>/<handle>` and `source_id` resolution.
//! 2. Many-to-many membership, removal, immediate FTS5 boost via `sync_session_fts`,
//!    and guarantee that Rooms NEVER create `continuation_edges`.
//! 3. `tang export bundle` and `tang wiki draft` redaction (API keys, bearer tokens,
//!    private keys, home paths), envelope stripping (both stored capsules and
//!    native reread turns, preserving mid-turn text), determinism, and symlink refusal.
//! 4. End-to-end pipeline: `tang wiki draft` -> wiki folder -> `tang wiki sync`
//!    (excluded from compiled coverage, recorded as `draft_refs`) -> `tang wiki lint`
//!    (0 errors, even with adversarial `[[wikilinks]]` and code fences in excerpts).

use rusqlite::Connection;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tang::index_store::{compute_capsule_fingerprint, open_project_database, sync_session_fts};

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
            "tang-rooms-{label}-{}-{stamp}-{seq}",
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
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tang_bin() -> &'static str {
    env!("CARGO_BIN_EXE_tang")
}

fn run_tang(home: &Path, args: &[&str]) -> Output {
    let config = home.join(".tang/config.toml");
    Command::new(tang_bin())
        .args(args)
        .env("HOME", home)
        .env("TANG_CONFIG", config)
        .stdin(Stdio::null())
        .output()
        .expect("spawn tang")
}

fn stdout_str(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr_str(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[allow(clippy::too_many_arguments)]
fn seed_session(
    conn: &Connection,
    source_id: &str,
    project_key: &str,
    adapter: &str,
    native_id: &str,
    handle: &str,
    canonical_wing: &str,
    project_hint: &str,
    title: &str,
    updated_at: &str,
    locator: &str,
    excerpts: &[(&str, &str)],
    search_text: &str,
) -> String {
    let content = json!({
        "display_name": title,
        "excerpts": excerpts
            .iter()
            .map(|(role, text)| json!({"role": role, "text": text}))
            .collect::<Vec<_>>(),
        "harness": adapter,
        "schema_version": 1,
        "source_title": title,
    })
    .to_string();
    let fp = compute_capsule_fingerprint(&content, search_text);
    conn.execute(
        "INSERT INTO sessions(
            source_id, project_key, adapter, source_namespace, native_id, locator,
            fingerprint_algorithm, fingerprint_value, project_hint, started_at,
            updated_at, health, indexed_at, native_available, session_handle, title,
            canonical_wing
         ) VALUES (?1, ?2, ?3, 'default', ?4, ?5, 'sha256', ?6, ?7, ?8, ?8, 'complete', ?8, 1, ?9, ?10, ?11)",
        rusqlite::params![
            source_id,
            project_key,
            adapter,
            native_id,
            locator,
            fp,
            project_hint,
            updated_at,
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
         ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![
            source_id,
            project_key,
            content,
            search_text,
            fp,
            content.len() as i64,
            updated_at,
        ],
    )
    .unwrap();
    sync_session_fts(conn, source_id).unwrap();
    fp
}

fn write_codex_rollout(path: &Path, uuid: &str, cwd: &str, turns: &[(&str, &str)]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut lines = Vec::new();
    lines.push(
        json!({
            "timestamp": "2026-11-27T10:00:00Z",
            "type": "session_meta",
            "payload": {
                "id": uuid,
                "cwd": cwd,
                "timestamp": "2026-11-27T10:00:00Z"
            }
        })
        .to_string(),
    );
    for (idx, (role, text)) in turns.iter().enumerate() {
        let content_type = if *role == "user" {
            "input_text"
        } else {
            "output_text"
        };
        let payload_role = if *role == "user" { "user" } else { "assistant" };
        lines.push(
            json!({
                "timestamp": format!("2026-11-27T10:00:{:02}Z", idx + 1),
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": payload_role,
                    "content": [{"type": content_type, "text": text}]
                }
            })
            .to_string(),
        );
    }
    fs::write(path, lines.join("\n") + "\n").unwrap();
}

#[test]
fn cross_project_cross_harness_rooms_handle_collisions_fts_boost_and_zero_edges() {
    let dir = TempDir::new("cross-project");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let db_path = dir.path().join("index.db");
    let db_arg = db_path.to_str().unwrap();

    let conn = open_project_database(&db_path).unwrap();

    // Three distinct repos across opencode, grok, codex — with colliding bare
    // handles O1 (in two repos) and C1 (in two repos), plus an unambiguous G1.
    let fp_tokyo_o1 = seed_session(
        &conn,
        "opencode:default:ses_tokyo_1",
        "git:sha256:repo-tokyo",
        "opencode",
        "ses_tokyo_1",
        "O1",
        "/work/tokyo-transit",
        "/work/tokyo-transit",
        "Suica and Yamanote rail passes",
        "2026-11-25T10:00:00Z",
        "",
        &[(
            "user",
            "Compare Suica IC cards vs JR Pass for metropolitan rail.",
        )],
        "Compare Suica IC cards vs JR Pass for metropolitan rail.",
    );
    let fp_kyoto_c1 = seed_session(
        &conn,
        "codex:default:uuid-kyoto-1",
        "git:sha256:repo-kyoto",
        "codex",
        "uuid-kyoto-1",
        "C1",
        "/work/kyoto-ryokan",
        "/work/kyoto-ryokan",
        "Arashiyama morning itinerary",
        "2026-11-26T12:00:00Z",
        "",
        &[("user", "Reserve ryokan near Arashiyama bamboo grove.")],
        "Reserve ryokan near Arashiyama bamboo grove.",
    );
    let fp_osaka_g1 = seed_session(
        &conn,
        "grok:default:sess-osaka-1",
        "git:sha256:repo-osaka",
        "grok",
        "sess-osaka-1",
        "G1",
        "/work/osaka-eats",
        "/work/osaka-eats",
        "Dotonbori street food checklist",
        "2026-11-27T08:00:00Z",
        "",
        &[(
            "user",
            "List takoyaki and okonomiyaki stalls around Dotonbori.",
        )],
        "List takoyaki and okonomiyaki stalls around Dotonbori.",
    );
    // Colliding O1 and C1 in another repo so bare O1 and bare C1 are ambiguous.
    seed_session(
        &conn,
        "opencode:default:ses_other_o1",
        "git:sha256:repo-other",
        "opencode",
        "ses_other_o1",
        "O1",
        "/work/other-app",
        "/work/other-app",
        "Unrelated billing cron",
        "2026-11-24T09:00:00Z",
        "",
        &[("user", "Mentioned japan once in a footnote about currency.")],
        "Mentioned japan once in a footnote about currency.",
    );
    seed_session(
        &conn,
        "codex:default:uuid-other-c1",
        "git:sha256:repo-other",
        "codex",
        "uuid-other-c1",
        "C1",
        "/work/other-app",
        "/work/other-app",
        "Unrelated CI migration",
        "2026-11-24T10:00:00Z",
        "",
        &[("user", "Upgrade GitHub Actions runners.")],
        "Upgrade GitHub Actions runners.",
    );
    drop(conn);

    // 1. Invalid room names are rejected with invalid-room.
    let bad_room = run_tang(
        &home,
        &["room", "add", "bad/room", "G1", "--database", db_arg],
    );
    assert!(!bad_room.status.success());
    assert!(
        stderr_str(&bad_room).contains("Invalid room name"),
        "stderr: {}",
        stderr_str(&bad_room)
    );

    // 2. Ambiguous bare handle O1 fails cleanly and lists disambiguated handles & source_ids.
    let ambig = run_tang(&home, &["room", "add", "japan", "O1", "--database", db_arg]);
    assert!(!ambig.status.success());
    let err_text = stderr_str(&ambig);
    assert!(err_text.contains("Ambiguous"), "stderr: {err_text}");
    assert!(err_text.contains("tokyo-transit/O1"), "stderr: {err_text}");
    assert!(err_text.contains("other-app/O1"), "stderr: {err_text}");
    assert!(
        err_text.contains("opencode:default:ses_tokyo_1"),
        "stderr: {err_text}"
    );
    assert!(
        err_text.contains("opencode:default:ses_other_o1"),
        "stderr: {err_text}"
    );

    // 3. Add cross-project, cross-harness sessions using all 3 target forms:
    //    - project-qualified handle: tokyo-transit/O1
    //    - globally unique source_id: codex:default:uuid-kyoto-1
    //    - unambiguous bare handle: G1
    let add_out = run_tang(
        &home,
        &[
            "room",
            "add",
            "Japan",
            "tokyo-transit/O1",
            "codex:default:uuid-kyoto-1",
            "G1",
            "--description",
            "Autumn itinerary across harnesses",
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        add_out.status.success(),
        "add failed: {}",
        stderr_str(&add_out)
    );
    let add_json: Value = serde_json::from_str(&stdout_str(&add_out)).unwrap();
    assert_eq!(add_json["room"], "japan");
    assert_eq!(add_json["added"], 3);
    assert_eq!(add_json["existing"], 0);

    // 4. Many-to-many: add osaka G1 and kyoto C1 into a second room 'culinary-stops'.
    let add_second = run_tang(
        &home,
        &[
            "room",
            "add",
            "culinary-stops",
            "osaka-eats/G1",
            "kyoto-ryokan/C1",
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        add_second.status.success(),
        "second room add failed: {}",
        stderr_str(&add_second)
    );
    let add_second_json: Value = serde_json::from_str(&stdout_str(&add_second)).unwrap();
    assert_eq!(add_second_json["added"], 2);

    // 5. Verify tang room list reports both rooms with member counts, distinct wings & harnesses.
    let list_out = run_tang(&home, &["room", "list", "--database", db_arg, "--json"]);
    assert!(list_out.status.success());
    let list_json: Value = serde_json::from_str(&stdout_str(&list_out)).unwrap();
    assert_eq!(list_json["room_count"], 2);
    let rooms = list_json["rooms"].as_array().unwrap();
    assert_eq!(rooms[0]["name"], "culinary-stops");
    assert_eq!(rooms[0]["member_count"], 2);
    assert_eq!(rooms[1]["name"], "japan");
    assert_eq!(rooms[1]["member_count"], 3);
    assert_eq!(rooms[1]["harnesses"], json!(["codex", "grok", "opencode"]));
    assert_eq!(
        rooms[1]["wings"],
        json!(["kyoto-ryokan", "osaka-eats", "tokyo-transit"])
    );

    // 6. Verify tang room show japan (JSON + text) displays source_id, project-qualified handle,
    //    harness, title, updated_at, and capsule_fingerprint.
    let show_json_out = run_tang(
        &home,
        &["room", "show", "japan", "--database", db_arg, "--json"],
    );
    assert!(show_json_out.status.success());
    let show_json: Value = serde_json::from_str(&stdout_str(&show_json_out)).unwrap();
    assert_eq!(show_json["member_count"], 3);
    let members = show_json["members"].as_array().unwrap();
    // Ordered newest updated_at first: osaka (27), kyoto (26), tokyo (25).
    assert_eq!(members[0]["source_id"], "grok:default:sess-osaka-1");
    assert_eq!(members[0]["project_qualified_handle"], "osaka-eats/G1");
    assert_eq!(members[0]["harness"], "grok");
    assert_eq!(members[0]["capsule_fingerprint"], fp_osaka_g1);
    assert_eq!(members[1]["source_id"], "codex:default:uuid-kyoto-1");
    assert_eq!(members[1]["project_qualified_handle"], "kyoto-ryokan/C1");
    assert_eq!(members[1]["capsule_fingerprint"], fp_kyoto_c1);
    assert_eq!(members[2]["source_id"], "opencode:default:ses_tokyo_1");
    assert_eq!(members[2]["project_qualified_handle"], "tokyo-transit/O1");
    assert_eq!(members[2]["capsule_fingerprint"], fp_tokyo_o1);

    let show_text_out = run_tang(&home, &["room", "show", "japan", "--database", db_arg]);
    assert!(show_text_out.status.success());
    let show_text = stdout_str(&show_text_out);
    assert!(show_text.contains("tokyo-transit/O1"));
    assert!(show_text.contains("kyoto-ryokan/C1"));
    assert!(show_text.contains("osaka-eats/G1"));
    assert!(show_text.contains(&fp_tokyo_o1));

    // 7. FTS5 boost: searching for "japan" via tang recall immediately finds the 3 Room
    //    members AND ranks them ahead of ses_other_o1 (which only mentions "japan" in body).
    let recall_out = run_tang(&home, &["recall", "japan", "--database", db_arg, "--json"]);
    assert!(
        recall_out.status.success(),
        "recall failed: {}",
        stderr_str(&recall_out)
    );
    let recall_json: Value = serde_json::from_str(&stdout_str(&recall_out)).unwrap();
    let results = recall_json["results"].as_array().unwrap();
    assert_eq!(results.len(), 4);
    let top3: Vec<&str> = results[..3]
        .iter()
        .map(|r| r["source_id"].as_str().unwrap())
        .collect();
    assert!(top3.contains(&"opencode:default:ses_tokyo_1"));
    assert!(top3.contains(&"codex:default:uuid-kyoto-1"));
    assert!(top3.contains(&"grok:default:sess-osaka-1"));
    assert_eq!(results[3]["source_id"], "opencode:default:ses_other_o1");

    // 8. Remove a session from 'japan' and confirm FTS5 is refreshed (no longer matches "japan"),
    //    while its membership in 'culinary-stops' stays intact.
    let rm_out = run_tang(
        &home,
        &[
            "room",
            "remove",
            "japan",
            "osaka-eats/G1",
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        rm_out.status.success(),
        "remove failed: {}",
        stderr_str(&rm_out)
    );
    let rm_json: Value = serde_json::from_str(&stdout_str(&rm_out)).unwrap();
    assert_eq!(rm_json["removed"], 1);
    assert_eq!(
        rm_json["removed_source_ids"],
        json!(["grok:default:sess-osaka-1"])
    );

    let recall_after = run_tang(&home, &["recall", "japan", "--database", db_arg, "--json"]);
    let after_json: Value = serde_json::from_str(&stdout_str(&recall_after)).unwrap();
    let after_ids: Vec<&str> = after_json["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["source_id"].as_str().unwrap())
        .collect();
    assert!(
        !after_ids.contains(&"grok:default:sess-osaka-1"),
        "removed session must no longer match room name in FTS5: {after_ids:?}"
    );

    let still_in_other = run_tang(
        &home,
        &[
            "room",
            "show",
            "culinary-stops",
            "--database",
            db_arg,
            "--json",
        ],
    );
    let still_json: Value = serde_json::from_str(&stdout_str(&still_in_other)).unwrap();
    assert_eq!(still_json["member_count"], 2);

    // 9. CRITICAL invariant: continuation_edges MUST remain 0.
    let conn = Connection::open(&db_path).unwrap();
    let edge_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM continuation_edges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(edge_count, 0, "rooms must never create continuation_edges");
}

#[test]
fn export_bundle_and_wiki_draft_strip_envelopes_redact_secrets_and_refuse_symlinks() {
    let dir = TempDir::new("redaction-envelopes");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let db_path = dir.path().join("index.db");
    let db_arg = db_path.to_str().unwrap();

    // Native Codex transcript with stacked host envelopes, legitimate mid-turn
    // "# AGENTS.md instructions" mention, and multiple secret categories.
    let native_codex = dir.path().join("native/rollout-secret.jsonl");
    let wrapped_user_turn = concat!(
        "# AGENTS.md instructions\n\n<INSTRUCTIONS>\nHost-only secret preamble\n</INSTRUCTIONS>\n",
        "<environment_context>\n<cwd>/home/alice/repos/tokyo</cwd>\n</environment_context>\n",
        "Check why # AGENTS.md instructions appeared while testing API_KEY=supersecretvalue123, ",
        "Authorization Bearer eyJhbGciOiJIUzI1NiJ9.payload_secret.signature_999, ",
        "ghp_1234567890abcdefghij123456, and /home/alice/secrets/keys.pem"
    );
    let private_key_turn = concat!(
        "Avoid committing keys like:\n",
        "-----BEGIN OPENSSH PRIVATE KEY-----\nSUPERSECRETKEYDATA\n-----END OPENSSH PRIVATE KEY-----\n",
        "and keep configs out of /Users/bob/.ssh/config."
    );
    write_codex_rollout(
        &native_codex,
        "uuid-native-1",
        "/home/alice/repos/tokyo",
        &[("user", wrapped_user_turn), ("agent", private_key_turn)],
    );

    // Stored-capsule-only session (no native file on disk) whose stored capsule
    // still carries a raw Cursor host wrapper and secrets to prove BOTH native
    // reread AND stored capsule paths run strip_leading_host_envelopes + redact.
    let raw_cursor_capsule_turn = concat!(
        "<timestamp>Friday, Nov 27, 2026</timestamp>\n",
        "<manually_attached_skills>\nSkill Name: hidden-skill\n</manually_attached_skills>\n",
        "<user_query>\nAudit TOKEN=another_secret_987 in /home/charlie/work/kyoto\n</user_query>"
    );

    let conn = open_project_database(&db_path).unwrap();
    seed_session(
        &conn,
        "codex:default:uuid-native-1",
        "git:sha256:tokyo",
        "codex",
        "uuid-native-1",
        "C1",
        "/home/alice/repos/tokyo",
        "/home/alice/repos/tokyo",
        "# AGENTS.md instructions for /home/alice/repos/tokyo\nTokyo auth audit API_KEY=title_secret_xyz",
        "2026-11-27T10:00:00Z",
        native_codex.to_str().unwrap(),
        &[("user", "fallback excerpt should be superseded by native reread")],
        "Tokyo auth audit",
    );
    seed_session(
        &conn,
        "cursor:default:cur-stored-1",
        "git:sha256:kyoto",
        "cursor",
        "cur-stored-1",
        "U1",
        "/home/charlie/work/kyoto",
        "/home/charlie/work/kyoto",
        "Kyoto capsule audit",
        "2026-11-27T11:00:00Z",
        "",
        &[("user", raw_cursor_capsule_turn)],
        "Kyoto capsule audit",
    );
    drop(conn);

    // 1. Export via --sources (deterministic across two runs).
    let exp1 = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "--sources",
            "tokyo/C1",
            "kyoto/U1",
            "--database",
            db_arg,
        ],
    );
    assert!(
        exp1.status.success(),
        "export failed: {}",
        stderr_str(&exp1)
    );
    let bundle_md = stdout_str(&exp1);

    let exp2 = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "--sources",
            "tokyo/C1",
            "kyoto/U1",
            "--database",
            db_arg,
        ],
    );
    assert_eq!(
        bundle_md,
        stdout_str(&exp2),
        "export bundle must be byte-for-byte deterministic"
    );

    // Verify envelope stripping (host wrappers gone, mid-turn mention kept).
    assert!(!bundle_md.contains("Host-only secret preamble"));
    assert!(!bundle_md.contains("<environment_context>"));
    assert!(!bundle_md.contains("<manually_attached_skills>"));
    assert!(!bundle_md.contains("hidden-skill"));
    assert!(
        bundle_md.contains("Check why # AGENTS.md instructions appeared"),
        "mid-turn mention must be preserved:\n{bundle_md}"
    );
    assert!(bundle_md.contains("Tokyo auth audit"));
    assert!(bundle_md.contains("Audit TOKEN=[REDACTED:credential] in ~/work/kyoto"));

    // Verify named redaction rules (zero secrets, zero home user paths, zero raw locator).
    for forbidden in [
        "supersecretvalue123",
        "title_secret_xyz",
        "another_secret_987",
        "eyJhbGciOiJIUzI1NiJ9",
        "ghp_1234567890abcdefghij123456",
        "SUPERSECRETKEYDATA",
        "/home/alice",
        "/Users/bob",
        "/home/charlie",
        "rollout-secret.jsonl",
    ] {
        assert!(
            !bundle_md.contains(forbidden),
            "bundle leaked forbidden content '{forbidden}':\n{bundle_md}"
        );
    }
    assert!(bundle_md.contains("API_KEY=[REDACTED:credential]"));
    assert!(bundle_md.contains("Bearer [REDACTED:token]"));
    assert!(bundle_md.contains("[REDACTED:private-key]"));
    assert!(bundle_md.contains("~/secrets/keys.pem"));
    assert!(bundle_md.contains("~/.ssh/config"));

    // 2. Same checks on `tang wiki draft --sources`.
    let draft_out = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "tokyo/C1",
            "kyoto/U1",
            "--title",
            "Security Review",
            "--database",
            db_arg,
        ],
    );
    assert!(
        draft_out.status.success(),
        "wiki draft failed: {}",
        stderr_str(&draft_out)
    );
    let draft_md = stdout_str(&draft_out);
    assert!(draft_md.contains("status: draft"));
    assert!(
        !draft_md.contains("\nroom:"),
        "--sources draft should not emit room: frontmatter"
    );
    assert!(draft_md.contains("## Key Decisions"));
    assert!(draft_md.contains("## Open Questions / Disagreements"));
    assert!(draft_md.contains("## Source Excerpts"));
    assert!(draft_md.contains("Check why # AGENTS.md instructions appeared"));
    for forbidden in [
        "Host-only secret preamble",
        "hidden-skill",
        "supersecretvalue123",
        "another_secret_987",
        "SUPERSECRETKEYDATA",
        "/home/alice",
        "/home/charlie",
        "rollout-secret.jsonl",
    ] {
        assert!(
            !draft_md.contains(forbidden),
            "wiki draft leaked '{forbidden}':\n{draft_md}"
        );
    }

    // 3. Symlink refusal on --out for both export bundle and wiki draft.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let real_file = dir.path().join("protected.md");
        fs::write(&real_file, "DO NOT OVERWRITE").unwrap();
        let link_path = dir.path().join("symlink-out.md");
        symlink(&real_file, &link_path).unwrap();

        let bad_export = run_tang(
            &home,
            &[
                "export",
                "bundle",
                "--sources",
                "tokyo/C1",
                "--out",
                link_path.to_str().unwrap(),
                "--database",
                db_arg,
            ],
        );
        assert!(!bad_export.status.success());
        assert!(
            stderr_str(&bad_export).contains("symlink"),
            "stderr: {}",
            stderr_str(&bad_export)
        );
        assert_eq!(fs::read_to_string(&real_file).unwrap(), "DO NOT OVERWRITE");

        let bad_draft = run_tang(
            &home,
            &[
                "wiki",
                "draft",
                "--sources",
                "tokyo/C1",
                "--out",
                link_path.to_str().unwrap(),
                "--database",
                db_arg,
            ],
        );
        assert!(!bad_draft.status.success());
        assert!(
            stderr_str(&bad_draft).contains("symlink"),
            "stderr: {}",
            stderr_str(&bad_draft)
        );
        assert_eq!(fs::read_to_string(&real_file).unwrap(), "DO NOT OVERWRITE");
    }
}

#[test]
fn end_to_end_wiki_draft_sync_excludes_compiled_coverage_and_passes_lint() {
    let dir = TempDir::new("wiki-e2e");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let db_path = dir.path().join("index.db");
    let db_arg = db_path.to_str().unwrap();
    let wiki_dir = dir.path().join("wiki");
    let wiki_arg = wiki_dir.to_str().unwrap();

    // Initialize standalone wiki.
    let init_out = run_tang(
        &home,
        &["wiki", "init", "--standalone", "--dir", wiki_arg, "--json"],
    );
    assert!(
        init_out.status.success(),
        "wiki init failed: {}",
        stderr_str(&init_out)
    );

    // Seed 3 cross-project, cross-harness sessions — including adversarial
    // `[[broken-wikilink]]` and embedded triple backticks inside titles/excerpts!
    let conn = open_project_database(&db_path).unwrap();
    let fp1 = seed_session(
        &conn,
        "opencode:default:ses_j1",
        "git:sha256:repo-a",
        "opencode",
        "ses_j1",
        "O1",
        "/work/tokyo-plan",
        "/work/tokyo-plan",
        "Tokyo rail notes [[not-a-real-page]]",
        "2026-11-25T10:00:00Z",
        "",
        &[(
            "user",
            "Compare [[missing-page]] and snippet:\n```rust\nfn shinkansen() {}\n```",
        )],
        "Tokyo rail notes",
    );
    let fp2 = seed_session(
        &conn,
        "grok:default:sess_j2",
        "git:sha256:repo-b",
        "grok",
        "sess_j2",
        "G1",
        "/work/kyoto-plan",
        "/work/kyoto-plan",
        "Kyoto temples schedule",
        "2026-11-26T10:00:00Z",
        "",
        &[("user", "Visit Fushimi Inari at dawn before crowds.")],
        "Visit Fushimi Inari at dawn before crowds.",
    );
    let fp3 = seed_session(
        &conn,
        "codex:default:uuid_j3",
        "git:sha256:repo-c",
        "codex",
        "uuid_j3",
        "C1",
        "/work/osaka-plan",
        "/work/osaka-plan",
        "Osaka hotel options",
        "2026-11-27T10:00:00Z",
        "",
        &[("user", "Compare Namba vs Umeda access to KIX airport.")],
        "Compare Namba vs Umeda access to KIX airport.",
    );
    drop(conn);

    // Create Room 'japan'.
    let add_out = run_tang(
        &home,
        &[
            "room",
            "add",
            "japan",
            "tokyo-plan/O1",
            "kyoto-plan/G1",
            "osaka-plan/C1",
            "--database",
            db_arg,
        ],
    );
    assert!(
        add_out.status.success(),
        "room add failed: {}",
        stderr_str(&add_out)
    );

    // Draft directly into the wiki folder.
    let draft_out = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "japan",
            "--title",
            "Japan Trip Synthesis",
            "--wiki",
            wiki_arg,
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        draft_out.status.success(),
        "wiki draft failed: {}",
        stderr_str(&draft_out)
    );
    let draft_json: Value = serde_json::from_str(&stdout_str(&draft_out)).unwrap();
    assert_eq!(draft_json["status"], "draft");
    assert_eq!(draft_json["room"], "japan");
    assert_eq!(draft_json["source_count"], 3);
    let out_path = PathBuf::from(draft_json["output_path"].as_str().unwrap());
    assert!(
        out_path.is_file(),
        "draft file must exist at {}",
        out_path.display()
    );

    let draft_content = fs::read_to_string(&out_path).unwrap();
    assert!(draft_content.contains("status: draft"));
    assert!(draft_content.contains("room: \"japan\""));
    assert!(draft_content.contains(&fp1));
    assert!(draft_content.contains(&fp2));
    assert!(draft_content.contains(&fp3));
    assert!(draft_content.contains("tokyo-plan/O1"));
    assert!(draft_content.contains("kyoto-plan/G1"));
    assert!(draft_content.contains("osaka-plan/C1"));
    assert!(draft_content.contains("## Key Decisions"));
    assert!(draft_content.contains("## Open Questions / Disagreements"));
    assert!(draft_content.contains("## Source Excerpts"));

    // Sync wiki: draft_refs == 3, compiled_refs == 0, unwikified_sessions == 3!
    let sync_out = run_tang(
        &home,
        &[
            "wiki",
            "sync",
            "--wiki",
            wiki_arg,
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        sync_out.status.success(),
        "wiki sync failed: {}",
        stderr_str(&sync_out)
    );
    let sync_json: Value = serde_json::from_str(&stdout_str(&sync_out)).unwrap();
    assert_eq!(
        sync_json["compiled_refs"], 0,
        "draft must NOT count toward compiled coverage"
    );
    assert_eq!(
        sync_json["draft_refs"], 3,
        "draft sources must be recorded as draft_refs"
    );
    assert_eq!(
        sync_json["unwikified_sessions"], 3,
        "drafted sessions remain unwikified until promoted"
    );
    assert_eq!(sync_json["stale_refs"], 0);
    assert_eq!(sync_json["missing_sources"], 0);

    // Wiki queue confirms sessions are still unwikified and linked to draft_pages.
    let queue_out = run_tang(
        &home,
        &[
            "wiki",
            "queue",
            "--wiki",
            wiki_arg,
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(queue_out.status.success());
    let queue_json: Value = serde_json::from_str(&stdout_str(&queue_out)).unwrap();
    assert_eq!(queue_json["total_unwikified"], 3);
    for item in queue_json["unwikified"].as_array().unwrap() {
        assert_eq!(item["draft_pages"].as_array().unwrap().len(), 1);
    }

    // Wiki lint MUST pass cleanly with 0 errors (even with [[not-a-real-page]] and
    // [[missing-page]] inside source title/excerpt!).
    let lint_out = run_tang(
        &home,
        &[
            "wiki",
            "lint",
            "--wiki",
            wiki_arg,
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        lint_out.status.success(),
        "wiki lint must pass with 0 errors; stdout={} stderr={}",
        stdout_str(&lint_out),
        stderr_str(&lint_out)
    );
    let lint_json: Value = serde_json::from_str(&stdout_str(&lint_out)).unwrap();
    assert_eq!(
        lint_json["error_count"], 0,
        "expected 0 lint errors, got: {lint_json}"
    );

    // Draft frontmatter must omit per-source status so entries inherit page-level status.
    assert!(
        !draft_content.contains("    status: draft"),
        "per-source status must be omitted from tang_sources:\n{draft_content}"
    );
    assert_eq!(
        draft_content.matches("\nstatus: draft\n").count(),
        1,
        "expected exactly one page-level status: draft line:\n{draft_content}"
    );

    // Promote draft by editing ONLY the single page-level status line (no global replace!)
    // and linking from index.md -> compiled_refs == 3, 0 warnings!
    let promoted = draft_content.replacen("\nstatus: draft\n", "\nstatus: compiled\n", 1);
    assert_ne!(promoted, draft_content);
    fs::write(&out_path, promoted).unwrap();
    let stem = out_path.file_stem().unwrap().to_str().unwrap();
    let index_path = wiki_dir.join("index.md");
    let mut index_md = fs::read_to_string(&index_path).unwrap();
    index_md.push_str(&format!("\n- [[{stem}]]\n"));
    fs::write(&index_path, index_md).unwrap();

    let sync_promoted = run_tang(
        &home,
        &[
            "wiki",
            "sync",
            "--wiki",
            wiki_arg,
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(sync_promoted.status.success());
    let sync_promoted_json: Value = serde_json::from_str(&stdout_str(&sync_promoted)).unwrap();
    assert_eq!(sync_promoted_json["compiled_refs"], 3);
    assert_eq!(sync_promoted_json["draft_refs"], 0);
    assert_eq!(sync_promoted_json["unwikified_sessions"], 0);

    let lint_promoted = run_tang(
        &home,
        &[
            "wiki",
            "lint",
            "--wiki",
            wiki_arg,
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(lint_promoted.status.success());
    let lint_promoted_json: Value = serde_json::from_str(&stdout_str(&lint_promoted)).unwrap();
    assert_eq!(lint_promoted_json["error_count"], 0);
    assert_eq!(lint_promoted_json["warning_count"], 0);
}

#[test]
fn colliding_wing_basenames_and_symlinked_native_locator_are_handled_safely() {
    let dir = TempDir::new("collisions-and-locator");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let db_path = dir.path().join("index.db");
    let db_arg = db_path.to_str().unwrap();

    // Symlinked native locator pointing to a secret file must NOT be read by export.
    #[cfg(unix)]
    let locator_str = {
        use std::os::unix::fs::symlink;
        let secret_target = dir.path().join("secret-native.jsonl");
        write_codex_rollout(
            &secret_target,
            "uuid-alpha",
            "/work/alpha/app",
            &[("user", "SYMLINK_SECRET_SHOULD_NOT_BE_READ")],
        );
        let linked_locator = dir.path().join("linked-native.jsonl");
        symlink(&secret_target, &linked_locator).unwrap();
        linked_locator.to_str().unwrap().to_string()
    };
    #[cfg(not(unix))]
    let locator_str = String::new();

    let conn = open_project_database(&db_path).unwrap();
    seed_session(
        &conn,
        "codex:default:uuid-alpha",
        "git:sha256:alpha-app",
        "codex",
        "uuid-alpha",
        "C1",
        "/work/alpha/app",
        "/work/alpha/app",
        "Alpha service",
        "2026-11-27T09:00:00Z",
        &locator_str,
        &[("user", "Stored capsule excerpt for alpha")],
        "Stored capsule excerpt for alpha",
    );
    seed_session(
        &conn,
        "codex:default:uuid-beta",
        "git:sha256:beta-app",
        "codex",
        "uuid-beta",
        "C1",
        "/work/beta/app",
        "/work/beta/app",
        "Beta service",
        "2026-11-27T10:00:00Z",
        "",
        &[("user", "Stored capsule excerpt for beta")],
        "Stored capsule excerpt for beta",
    );
    drop(conn);

    // Basename-qualified "app/C1" is ambiguous across /work/alpha/app and /work/beta/app.
    let ambig = run_tang(
        &home,
        &["room", "add", "services", "app/C1", "--database", db_arg],
    );
    assert!(!ambig.status.success());
    let err = stderr_str(&ambig);
    assert!(err.contains("Ambiguous"), "stderr: {err}");
    assert!(err.contains("/work/alpha/app/C1"), "stderr: {err}");
    assert!(err.contains("/work/beta/app/C1"), "stderr: {err}");

    // Full wing-qualified handles resolve unambiguously.
    let add_ok = run_tang(
        &home,
        &[
            "room",
            "add",
            "services",
            "/work/alpha/app/C1",
            "/work/beta/app/C1",
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        add_ok.status.success(),
        "add failed: {}",
        stderr_str(&add_ok)
    );

    // Export room to --out file and confirm symlinked native locator was skipped.
    let out_file = dir.path().join("exports/services-bundle.md");
    let exp_out = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "services",
            "--out",
            out_file.to_str().unwrap(),
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        exp_out.status.success(),
        "export failed: {}",
        stderr_str(&exp_out)
    );
    let exp_json: Value = serde_json::from_str(&stdout_str(&exp_out)).unwrap();
    assert_eq!(exp_json["room"], "services");
    assert_eq!(exp_json["source_count"], 2);
    assert_eq!(exp_json["output_path"], out_file.to_str().unwrap());
    let written = fs::read_to_string(&out_file).unwrap();
    assert!(written.contains("Stored capsule excerpt for alpha"));
    assert!(written.contains("Stored capsule excerpt for beta"));
    assert!(!written.contains("SYMLINK_SECRET_SHOULD_NOT_BE_READ"));
    assert!(written.contains("/work/alpha/app/C1"));
    assert!(written.contains("/work/beta/app/C1"));

    // Reject specifying both room and --sources.
    let both = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "services",
            "--sources",
            "codex:default:uuid-alpha",
            "--database",
            db_arg,
        ],
    );
    assert!(!both.status.success());
    assert!(stderr_str(&both).contains("not both"));
}

#[test]
fn wiki_draft_enforces_containment_redacted_filenames_no_overwrite_and_non_empty_fingerprints() {
    let dir = TempDir::new("draft-hardening");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let db_path = dir.path().join("index.db");
    let db_arg = db_path.to_str().unwrap();
    let wiki_dir = dir.path().join("wiki");
    let wiki_arg = wiki_dir.to_str().unwrap();

    let init_out = run_tang(
        &home,
        &["wiki", "init", "--standalone", "--dir", wiki_arg, "--json"],
    );
    assert!(init_out.status.success(), "{}", stderr_str(&init_out));

    let conn = open_project_database(&db_path).unwrap();
    seed_session(
        &conn,
        "codex:default:uuid-ok",
        "git:sha256:repo-ok",
        "codex",
        "uuid-ok",
        "C1",
        "/work/ok-repo",
        "/work/ok-repo",
        "Healthy session",
        "2026-11-27T10:00:00Z",
        "",
        &[("user", "Verified excerpt")],
        "Verified excerpt",
    );
    // Seed a session whose capsule_fingerprint is empty (simulating an un-reindexed row).
    seed_session(
        &conn,
        "codex:default:uuid-empty-fp",
        "git:sha256:repo-empty",
        "codex",
        "uuid-empty-fp",
        "C2",
        "/work/empty-fp-repo",
        "/work/empty-fp-repo",
        "Missing fingerprint session",
        "2026-11-27T11:00:00Z",
        "",
        &[("user", "Needs reindex")],
        "Needs reindex",
    );
    conn.execute(
        "UPDATE capsules SET capsule_fingerprint = '' WHERE source_id = 'codex:default:uuid-empty-fp'",
        [],
    )
    .unwrap();
    drop(conn);

    // 1. Empty capsule_fingerprint is rejected before rendering or writing any file.
    let empty_fp_out_path = wiki_dir.join("should-not-exist.md");
    let empty_fp = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "codex:default:uuid-empty-fp",
            "--wiki",
            wiki_arg,
            "--out",
            "should-not-exist.md",
            "--database",
            db_arg,
        ],
    );
    assert!(!empty_fp.status.success());
    let empty_fp_err = stderr_str(&empty_fp);
    assert!(
        empty_fp_err.contains("capsule_fingerprint") && empty_fp_err.contains("tang index"),
        "expected reindex hint for empty fingerprint, got: {empty_fp_err}"
    );
    assert!(!empty_fp_out_path.exists());

    // 2. Redacted draft filename: secrets and home paths in --title must NEVER leak
    //    into the generated filename on disk or into JSON output_path.
    let secret_draft = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "ok-repo/C1",
            "--title",
            "Auth Audit API_KEY=supersecretfilename999 /home/alice/private",
            "--wiki",
            wiki_arg,
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        secret_draft.status.success(),
        "secret_draft failed: {}",
        stderr_str(&secret_draft)
    );
    let secret_json: Value = serde_json::from_str(&stdout_str(&secret_draft)).unwrap();
    let secret_out_str = secret_json["output_path"].as_str().unwrap();
    assert!(
        !secret_out_str.contains("supersecretfilename999"),
        "secret leaked into draft filename: {secret_out_str}"
    );
    assert!(
        !secret_out_str.contains("alice"),
        "home username leaked into draft filename: {secret_out_str}"
    );
    let secret_out_path = PathBuf::from(secret_out_str);
    assert!(secret_out_path.is_file());

    // 3. Exclusive creation by default: re-running without --force fails with file-exists
    //    and preserves any edits made to the existing file; --force explicitly overwrites.
    fs::write(&secret_out_path, "PROMOTED HUMAN EDITS").unwrap();
    let second_no_force = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "ok-repo/C1",
            "--title",
            "Auth Audit API_KEY=supersecretfilename999 /home/alice/private",
            "--wiki",
            wiki_arg,
            "--database",
            db_arg,
        ],
    );
    assert!(!second_no_force.status.success());
    let exists_err = stderr_str(&second_no_force);
    assert!(
        exists_err.contains("Refusing to overwrite") && exists_err.contains("--force"),
        "expected file-exists error mentioning --force, got: {exists_err}"
    );
    assert_eq!(
        fs::read_to_string(&secret_out_path).unwrap(),
        "PROMOTED HUMAN EDITS"
    );

    let with_force = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "ok-repo/C1",
            "--title",
            "Auth Audit API_KEY=supersecretfilename999 /home/alice/private",
            "--wiki",
            wiki_arg,
            "--force",
            "--database",
            db_arg,
        ],
    );
    assert!(
        with_force.status.success(),
        "--force overwrite failed: {}",
        stderr_str(&with_force)
    );
    assert!(fs::read_to_string(&secret_out_path)
        .unwrap()
        .contains("status: draft"));

    // 4. Strict containment when --wiki is provided: BOTH relative and absolute --out
    //    paths that escape the wiki root must fail closed.
    let outside_rel = dir.path().join("escaped-rel.md");
    let bad_rel = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "ok-repo/C1",
            "--wiki",
            wiki_arg,
            "--out",
            "../escaped-rel.md",
            "--database",
            db_arg,
        ],
    );
    assert!(!bad_rel.status.success());
    assert!(!outside_rel.exists());

    let outside_abs = dir.path().join("escaped-abs.md");
    let bad_abs = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "ok-repo/C1",
            "--wiki",
            wiki_arg,
            "--out",
            outside_abs.to_str().unwrap(),
            "--database",
            db_arg,
        ],
    );
    assert!(!bad_abs.status.success());
    assert!(
        stderr_str(&bad_abs).contains("escapes wiki directory"),
        "stderr: {}",
        stderr_str(&bad_abs)
    );
    assert!(!outside_abs.exists());

    // Absolute path inside wiki with '..' escaping outside must also fail closed.
    let tricky_abs = wiki_dir.join("notes/../../escaped-tricky.md");
    let bad_tricky = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "ok-repo/C1",
            "--wiki",
            wiki_arg,
            "--out",
            tricky_abs.to_str().unwrap(),
            "--database",
            db_arg,
        ],
    );
    assert!(!bad_tricky.status.success());
    assert!(!dir.path().join("escaped-tricky.md").exists());

    // Valid nested relative and absolute paths inside --wiki succeed.
    let valid_abs = wiki_dir.join("nested/inside-abs.md");
    let ok_abs = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "ok-repo/C1",
            "--wiki",
            wiki_arg,
            "--out",
            valid_abs.to_str().unwrap(),
            "--database",
            db_arg,
        ],
    );
    assert!(ok_abs.status.success(), "{}", stderr_str(&ok_abs));
    assert!(valid_abs.is_file());

    // 5. Symlinked directories and files inside --wiki (even with --force) must fail closed.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside_dir = dir.path().join("outside-dir");
        fs::create_dir_all(&outside_dir).unwrap();
        let escape_link = wiki_dir.join("escape-dir");
        symlink(&outside_dir, &escape_link).unwrap();

        let bad_escape_rel = run_tang(
            &home,
            &[
                "wiki",
                "draft",
                "--sources",
                "ok-repo/C1",
                "--wiki",
                wiki_arg,
                "--out",
                "escape-dir/pwn.md",
                "--database",
                db_arg,
            ],
        );
        assert!(!bad_escape_rel.status.success());
        assert!(stderr_str(&bad_escape_rel).contains("symlink"));
        assert!(!outside_dir.join("pwn.md").exists());

        let bad_escape_abs = run_tang(
            &home,
            &[
                "wiki",
                "draft",
                "--sources",
                "ok-repo/C1",
                "--wiki",
                wiki_arg,
                "--out",
                escape_link.join("pwn-abs.md").to_str().unwrap(),
                "--database",
                db_arg,
            ],
        );
        assert!(!bad_escape_abs.status.success());
        assert!(stderr_str(&bad_escape_abs).contains("symlink"));
        assert!(!outside_dir.join("pwn-abs.md").exists());

        // Internal symlink directory inside wiki (even pointing within wiki) must be refused.
        let inner_link = wiki_dir.join("inner-link");
        symlink(wiki_dir.join("nested"), &inner_link).unwrap();
        let bad_inner = run_tang(
            &home,
            &[
                "wiki",
                "draft",
                "--sources",
                "ok-repo/C1",
                "--wiki",
                wiki_arg,
                "--out",
                "inner-link/nope.md",
                "--database",
                db_arg,
            ],
        );
        assert!(!bad_inner.status.success());
        assert!(stderr_str(&bad_inner).contains("symlink"));

        // Symlinked file inside wiki must be refused even with --force.
        let protected = dir.path().join("protected-target.md");
        fs::write(&protected, "KEEP INTACT").unwrap();
        let link_in_wiki = wiki_dir.join("link-in-wiki.md");
        symlink(&protected, &link_in_wiki).unwrap();
        let bad_force_link = run_tang(
            &home,
            &[
                "wiki",
                "draft",
                "--sources",
                "ok-repo/C1",
                "--wiki",
                wiki_arg,
                "--out",
                "link-in-wiki.md",
                "--force",
                "--database",
                db_arg,
            ],
        );
        assert!(!bad_force_link.status.success());
        assert!(stderr_str(&bad_force_link).contains("symlink"));
        assert_eq!(fs::read_to_string(&protected).unwrap(), "KEEP INTACT");
    }

    // 6. Containment also applies when wiki dir is resolved via --config.
    let cfg_path = home.join(".tang/config.toml");
    let cfg_escape = dir.path().join("escaped-via-config.md");
    let bad_cfg_out = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "ok-repo/C1",
            "--config",
            cfg_path.to_str().unwrap(),
            "--out",
            cfg_escape.to_str().unwrap(),
            "--database",
            db_arg,
        ],
    );
    assert!(!bad_cfg_out.status.success());
    assert!(
        stderr_str(&bad_cfg_out).contains("escapes wiki directory"),
        "stderr: {}",
        stderr_str(&bad_cfg_out)
    );
    assert!(!cfg_escape.exists());
}

#[test]
fn global_handle_disambiguation_and_raw_before_redacted_target_matching() {
    let dir = TempDir::new("global-disambiguation");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let db_path = dir.path().join("index.db");
    let db_arg = db_path.to_str().unwrap();

    let conn = open_project_database(&db_path).unwrap();
    // 1. Two sessions under different home directories whose redacted wings BOTH
    //    collapse to "~/work/app" while sharing handle C1.
    seed_session(
        &conn,
        "codex:default:uuid-alice",
        "git:sha256:alice-app",
        "codex",
        "uuid-alice",
        "C1",
        "/home/alice/work/app",
        "/home/alice/work/app",
        "Alice app session",
        "2026-11-27T09:00:00Z",
        "",
        &[("user", "Alice work")],
        "Alice work",
    );
    seed_session(
        &conn,
        "codex:default:uuid-bob",
        "git:sha256:bob-app",
        "codex",
        "uuid-bob",
        "C1",
        "/home/bob/work/app",
        "/home/bob/work/app",
        "Bob app session",
        "2026-11-27T10:00:00Z",
        "",
        &[("user", "Bob work")],
        "Bob work",
    );
    // 2. Two sessions in the SAME project with case-variant handles ("G1" vs "g1")
    //    both match UPPER(session_handle) = 'G1' -> must fall back to source_id.
    seed_session(
        &conn,
        "grok:default:dup-1",
        "git:sha256:same-proj",
        "grok",
        "dup-1",
        "G1",
        "/work/shared-proj",
        "/work/shared-proj",
        "Same project first G1",
        "2026-11-27T11:00:00Z",
        "",
        &[("user", "First G1")],
        "First G1",
    );
    seed_session(
        &conn,
        "grok:default:dup-2",
        "git:sha256:same-proj",
        "grok",
        "dup-2",
        "g1",
        "/work/shared-proj",
        "/work/shared-proj",
        "Same project second g1",
        "2026-11-27T12:00:00Z",
        "",
        &[("user", "Second g1")],
        "Second g1",
    );
    // 3. Two sessions with colliding basenames (/work/alpha/svc vs /work/beta/svc)
    //    sharing handle O1; only alpha will be added to a room to verify DB-wide checks.
    seed_session(
        &conn,
        "opencode:default:alpha-svc",
        "git:sha256:alpha-svc",
        "opencode",
        "alpha-svc",
        "O1",
        "/work/alpha/svc",
        "/work/alpha/svc",
        "Alpha service",
        "2026-11-27T13:00:00Z",
        "",
        &[("user", "Alpha svc")],
        "Alpha svc",
    );
    seed_session(
        &conn,
        "opencode:default:beta-svc",
        "git:sha256:beta-svc",
        "opencode",
        "beta-svc",
        "O1",
        "/work/beta/svc",
        "/work/beta/svc",
        "Beta service",
        "2026-11-27T14:00:00Z",
        "",
        &[("user", "Beta svc")],
        "Beta svc",
    );
    drop(conn);

    // Raw exact full path "/home/alice/work/app/C1" MUST resolve uniquely to Alice
    // (must NOT collapse with Bob via redacted "~/work/app").
    let add_alice = run_tang(
        &home,
        &[
            "room",
            "add",
            "solo",
            "/home/alice/work/app/C1",
            "grok:default:dup-1",
            "/work/alpha/svc/O1",
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        add_alice.status.success(),
        "raw exact path resolution failed: {}",
        stderr_str(&add_alice)
    );
    let add_json: Value = serde_json::from_str(&stdout_str(&add_alice)).unwrap();
    let members = add_json["members"].as_array().unwrap();
    assert_eq!(members.len(), 3);

    // Alice's row: "app/C1" and "~/work/app/C1" both collide globally with Bob,
    // so displayed handle MUST fall back to "<project_key>/C1"!
    assert_eq!(members[0]["source_id"], "codex:default:uuid-alice");
    assert_eq!(
        members[0]["project_qualified_handle"],
        "git:sha256:alice-app/C1"
    );
    // dup-1: even "<project_key>/G1" collides globally with dup-2,
    // so displayed handle MUST fall back to "<source_id>"!
    assert_eq!(members[1]["source_id"], "grok:default:dup-1");
    assert_eq!(members[1]["project_qualified_handle"], "grok:default:dup-1");
    // alpha-svc: ONLY alpha is in the room, yet "svc/O1" collides globally with
    // beta-svc in the DB, so displayed handle MUST be "/work/alpha/svc/O1"!
    assert_eq!(members[2]["source_id"], "opencode:default:alpha-svc");
    assert_eq!(members[2]["project_qualified_handle"], "/work/alpha/svc/O1");

    // Redacted "~/work/app/C1" is still ambiguous across Alice and Bob.
    let ambig_redacted = run_tang(
        &home,
        &["room", "add", "solo", "~/work/app/C1", "--database", db_arg],
    );
    assert!(!ambig_redacted.status.success());
    let ambig_err = stderr_str(&ambig_redacted);
    assert!(ambig_err.contains("Ambiguous"), "stderr: {ambig_err}");
    assert!(
        ambig_err.contains("git:sha256:alice-app/C1"),
        "stderr: {ambig_err}"
    );
    assert!(
        ambig_err.contains("git:sha256:bob-app/C1"),
        "stderr: {ambig_err}"
    );

    // Every displayed handle from 'tang room show' must round-trip cleanly into
    // 'tang export bundle --sources'.
    let show_out = run_tang(
        &home,
        &["room", "show", "solo", "--database", db_arg, "--json"],
    );
    assert!(show_out.status.success());
    let show_json: Value = serde_json::from_str(&stdout_str(&show_out)).unwrap();
    let handles: Vec<String> = show_json["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["project_qualified_handle"].as_str().unwrap().to_string())
        .collect();
    assert!(handles.contains(&"git:sha256:alice-app/C1".to_string()));
    assert!(handles.contains(&"grok:default:dup-1".to_string()));
    assert!(handles.contains(&"/work/alpha/svc/O1".to_string()));

    let mut export_args = vec!["export", "bundle", "--sources"];
    for h in &handles {
        export_args.push(h.as_str());
    }
    export_args.extend(["--database", db_arg, "--json"]);
    let exp_out = run_tang(&home, &export_args);
    assert!(
        exp_out.status.success(),
        "round-trip export failed for displayed handles {handles:?}: {}",
        stderr_str(&exp_out)
    );
    let exp_json: Value = serde_json::from_str(&stdout_str(&exp_out)).unwrap();
    assert_eq!(exp_json["source_count"], 3);
}

#[allow(clippy::too_many_arguments)]
fn seed_session_metadata(
    conn: &Connection,
    source_id: &str,
    models: &[&str],
    providers: &[&str],
    reasoning_effort: &str,
    harness_version: &str,
    git_branch: &str,
    git_commit: &str,
    first_prompt: &str,
    urls: &[&str],
    attachments: &[&str],
    tokens_json: &str,
    cost_usd: Option<f64>,
) {
    conn.execute(
        "INSERT INTO session_metadata(
            source_id, models_json, providers_json, reasoning_effort, harness_version,
            git_branch, git_commit, first_prompt, urls_json, attachments_json,
            tokens_json, cost_usd, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, '2026-11-28T09:00:00Z')",
        rusqlite::params![
            source_id,
            json!(models).to_string(),
            json!(providers).to_string(),
            reasoning_effort,
            harness_version,
            git_branch,
            git_commit,
            first_prompt,
            json!(urls).to_string(),
            json!(attachments).to_string(),
            tokens_json,
            cost_usd,
        ],
    )
    .unwrap();
}

#[test]
fn export_bundle_prompts_only_first_prompt_and_recreation_metadata() {
    let dir = TempDir::new("prompts-only-meta");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let db_path = dir.path().join("index.db");
    let db_arg = db_path.to_str().unwrap();

    let native_codex = dir.path().join("native/rollout-prompts.jsonl");
    let prompt_one = concat!(
        "<environment_context><cwd>/home/alice/repos/bench</cwd></environment_context>\n",
        "Benchmark cold cache latency with API_KEY=secret_prompt_1 in /home/alice/repos/bench"
    );
    let assistant_one = "ASSISTANT_CHATTER_ONE: here is a long verbose explanation.";
    let prompt_two = "Follow-up user prompt: compare against warm cache";
    let assistant_two = "ASSISTANT_CHATTER_TWO: another long assistant reply.";
    write_codex_rollout(
        &native_codex,
        "uuid-prompts-1",
        "/home/alice/repos/bench",
        &[
            ("user", prompt_one),
            ("agent", assistant_one),
            ("user", prompt_two),
            ("agent", assistant_two),
        ],
    );

    let conn = open_project_database(&db_path).unwrap();
    seed_session(
        &conn,
        "codex:default:uuid-prompts-1",
        "git:sha256:bench",
        "codex",
        "uuid-prompts-1",
        "C1",
        "/home/alice/repos/bench",
        "/home/alice/repos/bench",
        "Cold cache benchmark",
        "2026-11-28T09:00:00Z",
        native_codex.to_str().unwrap(),
        &[("user", "fallback")],
        "Cold cache benchmark",
    );
    seed_session_metadata(
        &conn,
        "codex:default:uuid-prompts-1",
        &["gpt-6.1-terra"],
        &["openai"],
        "high",
        "0.145.0",
        "feat/bench",
        "abcdef0123456789abcdef0123456789abcdef01",
        "Benchmark cold cache latency",
        &["https://github.com/org/bench/pull/12"],
        &["docs/bench.md", "~/shots/perf.png"],
        r#"{"input":1200,"output":450,"reasoning":80,"cache":{"read":300,"write":50}}"#,
        Some(0.0142),
    );

    // Session with assistant-only excerpts to verify --first-prompt falls back
    // to session_metadata.first_prompt (and still redacts/strips).
    seed_session(
        &conn,
        "grok:default:g-fallback",
        "git:sha256:bench",
        "grok",
        "g-fallback",
        "G1",
        "/home/alice/repos/bench",
        "/home/alice/repos/bench",
        "Fallback prompt session",
        "2026-11-28T09:10:00Z",
        "",
        &[("agent", "ASSISTANT_ONLY_REPLY")],
        "Fallback prompt session",
    );
    seed_session_metadata(
        &conn,
        "grok:default:g-fallback",
        &["grok-4-heavy"],
        &[],
        "xhigh",
        "",
        "",
        "1111222233334444",
        "Metadata fallback prompt with TOKEN=fallback_secret_99 in /home/alice/data.csv",
        &[],
        &[],
        "{}",
        None,
    );
    drop(conn);

    // 1. Default export bundle includes recreation metadata in Markdown and --json.
    let full_out = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "--sources",
            "bench/C1",
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        full_out.status.success(),
        "stderr: {}",
        stderr_str(&full_out)
    );
    let full_json: Value = serde_json::from_str(&stdout_str(&full_out)).unwrap();
    assert_eq!(full_json["excerpt_filter"], "all");
    assert_eq!(
        full_json["sources"][0]["metadata"]["models"][0],
        "gpt-6.1-terra"
    );
    assert_eq!(
        full_json["sources"][0]["metadata"]["reasoning_effort"],
        "high"
    );
    assert_eq!(
        full_json["sources"][0]["metadata"]["harness_version"],
        "0.145.0"
    );
    assert_eq!(
        full_json["sources"][0]["metadata"]["git_branch"],
        "feat/bench"
    );
    assert_eq!(full_json["sources"][0]["metadata"]["cost_usd"], 0.0142);
    let full_md = full_json["markdown"].as_str().unwrap();
    assert!(full_md.contains("- **Models:** `gpt-6.1-terra`"));
    assert!(full_md.contains("- **Effort:** `high`"));
    assert!(full_md.contains("- **Harness Version:** `0.145.0`"));
    assert!(
        full_md.contains("- **Git:** `feat/bench` @ `abcdef0123456789abcdef0123456789abcdef01`")
    );
    assert!(full_md.contains("- **Attachments:** `docs/bench.md`, `~/shots/perf.png`"));
    assert!(full_md.contains("- **URLs:** `https://github.com/org/bench/pull/12`"));
    assert!(full_md.contains(
        "- **Tokens/Cost:** in 1200 / out 450 / reasoning 80 / cache r:300 w:50 ($0.0142)"
    ));
    assert!(full_md.contains("ASSISTANT_CHATTER_ONE"));

    // 2. --prompts-only strips ALL assistant chatter while keeping all user turns redacted & stripped.
    let po_out = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "--sources",
            "bench/C1",
            "--prompts-only",
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(po_out.status.success(), "stderr: {}", stderr_str(&po_out));
    let po_json: Value = serde_json::from_str(&stdout_str(&po_out)).unwrap();
    assert_eq!(po_json["excerpt_filter"], "prompts-only");
    let po_excerpts = po_json["sources"][0]["excerpts"].as_array().unwrap();
    assert_eq!(po_excerpts.len(), 2);
    assert!(po_excerpts.iter().all(|e| e["role"] == "user"));
    let po_md = po_json["markdown"].as_str().unwrap();
    assert!(po_md.contains(
        "Benchmark cold cache latency with API_KEY=[REDACTED:credential] in ~/repos/bench"
    ));
    assert!(po_md.contains("Follow-up user prompt: compare against warm cache"));
    assert!(!po_md.contains("ASSISTANT_CHATTER_ONE"));
    assert!(!po_md.contains("ASSISTANT_CHATTER_TWO"));
    assert!(!po_md.contains("<environment_context>"));
    assert!(!po_md.contains("secret_prompt_1"));
    assert!(!po_md.contains("/home/alice"));

    // 3. --first-prompt keeps only first user prompt per source, falling back to metadata.first_prompt.
    // Combining --prompts-only --first-prompt cleanly implies --first-prompt.
    let fp_out = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "--sources",
            "bench/C1",
            "bench/G1",
            "--prompts-only",
            "--first-prompt",
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(fp_out.status.success(), "stderr: {}", stderr_str(&fp_out));
    let fp_json: Value = serde_json::from_str(&stdout_str(&fp_out)).unwrap();
    assert_eq!(fp_json["excerpt_filter"], "first-prompt");
    let c1_excerpts = fp_json["sources"][0]["excerpts"].as_array().unwrap();
    assert_eq!(c1_excerpts.len(), 1);
    assert_eq!(c1_excerpts[0]["role"], "user");
    let g1_excerpts = fp_json["sources"][1]["excerpts"].as_array().unwrap();
    assert_eq!(g1_excerpts.len(), 1);
    assert_eq!(g1_excerpts[0]["role"], "user");
    let fp_md = fp_json["markdown"].as_str().unwrap();
    assert!(!fp_md.contains("Follow-up user prompt"));
    assert!(!fp_md.contains("ASSISTANT_CHATTER_ONE"));
    assert!(!fp_md.contains("ASSISTANT_ONLY_REPLY"));
    assert!(
        fp_md.contains("Metadata fallback prompt with TOKEN=[REDACTED:credential] in ~/data.csv")
    );
    assert!(!fp_md.contains("fallback_secret_99"));

    // 4. Older DB without session_metadata table degrades gracefully to empty metadata.
    let legacy_db = dir.path().join("legacy.db");
    fs::copy(&db_path, &legacy_db).unwrap();
    let legacy_conn = Connection::open(&legacy_db).unwrap();
    legacy_conn
        .execute("DROP TABLE session_metadata", [])
        .unwrap();
    drop(legacy_conn);
    let legacy_out = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "--sources",
            "bench/C1",
            "--database",
            legacy_db.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(
        legacy_out.status.success(),
        "stderr: {}",
        stderr_str(&legacy_out)
    );
    let legacy_json: Value = serde_json::from_str(&stdout_str(&legacy_out)).unwrap();
    assert_eq!(legacy_json["sources"][0]["metadata"]["models"], json!([]));
    assert!(!legacy_json["markdown"]
        .as_str()
        .unwrap()
        .contains("- **Models:**"));
}

#[test]
fn recipe_command_renders_recreation_cards_for_room_and_handles_and_refuses_symlinks() {
    let dir = TempDir::new("recipe-cards");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).unwrap();
    let db_path = dir.path().join("index.db");
    let db_arg = db_path.to_str().unwrap();

    let native_codex = dir.path().join("native/rollout-recipe.jsonl");
    let opening_prompt = concat!(
        "<environment_context><cwd>/home/alice/work/cinema</cwd></environment_context>\n",
        "#benchmark-prompt Generate an Edo canal samurai clip with ```code``` fence and API_KEY=secret_recipe_1"
    );
    let tagged_followup =
        "Second reusable template #prompt: refine camera pan at /home/alice/work/cinema/shot.png";
    let ordinary_followup = "Now tweak the frame rate slightly (no hashtag here).";
    let fenced_hashtag_turn = "Ignore code blocks:\n```\n#prompt\n```";
    write_codex_rollout(
        &native_codex,
        "uuid-recipe-1",
        "/home/alice/work/cinema",
        &[
            ("user", opening_prompt),
            (
                "agent",
                "Assistant chatter mentioning #prompt should never appear",
            ),
            ("user", tagged_followup),
            ("user", ordinary_followup),
            ("user", fenced_hashtag_turn),
        ],
    );

    let conn = open_project_database(&db_path).unwrap();
    seed_session(
        &conn,
        "codex:default:uuid-recipe-1",
        "git:sha256:cinema",
        "codex",
        "uuid-recipe-1",
        "C7",
        "/home/alice/work/cinema",
        "/home/alice/work/cinema",
        "Edo canal benchmark recipe",
        "2026-11-28T09:05:00Z",
        native_codex.to_str().unwrap(),
        &[("user", "fallback")],
        "Edo canal benchmark recipe",
    );
    seed_session_metadata(
        &conn,
        "codex:default:uuid-recipe-1",
        &["gpt-6.1-terra"],
        &["openai"],
        "high",
        "0.145.0",
        "feat/edo-short",
        "deadbeef0123456789",
        "fallback prompt",
        &[
            "https://github.com/org/edo/pull/5",
            "https://example.com/ref?tab=1",
        ],
        &["docs/storyboard.md", "~/shots/seed.png"],
        r#"{"input":500,"output":200,"reasoning":50,"cache":{"read":100,"write":0}}"#,
        Some(0.0085),
    );
    drop(conn);

    // Add session into a Room.
    let add_out = run_tang(
        &home,
        &[
            "room",
            "add",
            "edo-bench",
            "cinema/C7",
            "--database",
            db_arg,
        ],
    );
    assert!(add_out.status.success(), "stderr: {}", stderr_str(&add_out));

    // 1. `tang recipe <ROOM>` Markdown output.
    let room_md_out = run_tang(&home, &["recipe", "edo-bench", "--database", db_arg]);
    assert!(
        room_md_out.status.success(),
        "stderr: {}",
        stderr_str(&room_md_out)
    );
    let md = stdout_str(&room_md_out);
    assert!(md.contains("# Tang Recreation Card: edo-bench"));
    assert!(md.contains("- **Room:** `edo-bench`"));
    assert!(md.contains("- **Handle:** `cinema/C7`"));
    assert!(md.contains("- **Harness:** `codex` (`0.145.0`)"));
    assert!(md.contains("### Models & Runtime"));
    assert!(md.contains("- **Models:** `gpt-6.1-terra`"));
    assert!(md.contains("- **Providers:** `openai`"));
    assert!(md.contains("- **Reasoning Effort:** `high`"));
    assert!(md.contains("### Codebase State"));
    assert!(md.contains("- **Git Branch:** `feat/edo-short`"));
    assert!(md.contains("- **Git Commit:** `deadbeef0123456789`"));
    assert!(md.contains("### Original Prompt"));
    // Backtick fence must be strictly longer than triple-backticks inside prompt.
    assert!(
        md.contains("````text"),
        "expected 4-backtick safe fence:\n{md}"
    );
    assert!(md.contains("API_KEY=[REDACTED:credential]"));
    assert!(!md.contains("secret_recipe_1"));
    assert!(!md.contains("<environment_context>"));
    // Additional #prompt turn included; ordinary, fenced, and assistant turns excluded.
    assert!(md.contains("#### Additional Tagged Prompts"));
    assert!(md
        .contains("Second reusable template #prompt: refine camera pan at ~/work/cinema/shot.png"));
    assert!(!md.contains("Now tweak the frame rate slightly"));
    assert!(!md.contains("Ignore code blocks"));
    assert!(!md.contains("Assistant chatter mentioning #prompt"));
    assert!(md.contains("### Attachments / Seed Assets"));
    assert!(md.contains("- `docs/storyboard.md`"));
    assert!(md.contains("- `~/shots/seed.png`"));
    assert!(md.contains("### Referenced URLs"));
    assert!(md.contains("- https://github.com/org/edo/pull/5"));
    assert!(md.contains("### Footprint"));
    assert!(md.contains("- **Tokens:** in 500 / out 200 / reasoning 50 / cache r:100 w:0"));
    assert!(md.contains("- **Cost:** $0.0085"));

    // 2. `tang recipe <HANDLE> --json` (direct positional session handle).
    let handle_json_out = run_tang(&home, &["recipe", "C7", "--database", db_arg, "--json"]);
    assert!(
        handle_json_out.status.success(),
        "stderr: {}",
        stderr_str(&handle_json_out)
    );
    let rj: Value = serde_json::from_str(&stdout_str(&handle_json_out)).unwrap();
    assert_eq!(rj["schema_version"], 1);
    assert_eq!(rj["room"], Value::Null);
    assert_eq!(rj["recipe_count"], 1);
    assert_eq!(rj["recipes"][0]["handle"], "cinema/C7");
    assert_eq!(rj["recipes"][0]["models"], json!(["gpt-6.1-terra"]));
    assert_eq!(rj["recipes"][0]["git_commit"], "deadbeef0123456789");
    assert_eq!(
        rj["recipes"][0]["additional_prompts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(rj["recipes"][0]["cost_usd"], 0.0085);

    // 3. `--out` writes file cleanly and strictly refuses symlink targets.
    let out_file = dir.path().join("recipe-card.md");
    let write_out = run_tang(
        &home,
        &[
            "recipe",
            "--sources",
            "cinema/C7",
            "--out",
            out_file.to_str().unwrap(),
            "--database",
            db_arg,
        ],
    );
    assert!(
        write_out.status.success(),
        "stderr: {}",
        stderr_str(&write_out)
    );
    assert!(fs::read_to_string(&out_file)
        .unwrap()
        .contains("# Tang Recreation Card"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let protected = dir.path().join("protected-recipe.md");
        fs::write(&protected, "KEEP INTACT").unwrap();
        let link = dir.path().join("recipe-symlink.md");
        symlink(&protected, &link).unwrap();
        let bad = run_tang(
            &home,
            &[
                "recipe",
                "edo-bench",
                "--out",
                link.to_str().unwrap(),
                "--database",
                db_arg,
            ],
        );
        assert!(!bad.status.success());
        assert!(
            stderr_str(&bad).contains("symlink"),
            "stderr: {}",
            stderr_str(&bad)
        );
        assert_eq!(fs::read_to_string(&protected).unwrap(), "KEEP INTACT");
    }
}

#[test]
fn wiki_draft_recreation_summary_stays_compatible_with_sync_and_lint() {
    let dir = TempDir::new("wiki-draft-recreation");
    let home = dir.path().join("home");
    let wiki_dir = dir.path().join("wiki");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&wiki_dir).unwrap();
    fs::write(
        wiki_dir.join("index.md"),
        "# Wiki Index\n\n- [[repro-draft|Repro Draft]]\n",
    )
    .unwrap();

    let db_path = dir.path().join("index.db");
    let db_arg = db_path.to_str().unwrap();
    let conn = open_project_database(&db_path).unwrap();
    seed_session(
        &conn,
        "codex:default:wiki-repro-1",
        "git:sha256:repro",
        "codex",
        "wiki-repro-1",
        "C1",
        "/work/repro",
        "/work/repro",
        "Reproducible kernel benchmark",
        "2026-11-28T09:15:00Z",
        "",
        &[
            ("user", "Run benchmark with [[not-a-wikilink]]"),
            ("agent", "Done."),
        ],
        "Reproducible kernel benchmark",
    );
    seed_session_metadata(
        &conn,
        "codex:default:wiki-repro-1",
        &["gpt-6.1-terra"],
        &["openai"],
        "high",
        "0.145.0",
        "main",
        "9999aaaabbbbcccc",
        "Run benchmark",
        &["https://github.com/org/repro/pull/3"],
        &["docs/[[weird-note]].md", "data/run.csv"],
        r#"{"input":800,"output":300,"reasoning":0,"cache":{"read":0,"write":0}}"#,
        Some(0.005),
    );
    drop(conn);

    let draft_path = wiki_dir.join("repro-draft.md");
    let draft_out = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "repro/C1",
            "--title",
            "Repro Draft",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--out",
            draft_path.to_str().unwrap(),
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        draft_out.status.success(),
        "stderr: {}",
        stderr_str(&draft_out)
    );
    let draft_json: Value = serde_json::from_str(&stdout_str(&draft_out)).unwrap();
    assert_eq!(
        draft_json["sources"][0]["metadata"]["models"][0],
        "gpt-6.1-terra"
    );
    let draft_md = fs::read_to_string(&draft_path).unwrap();
    assert!(draft_md.contains("## Recreation Summary"));
    assert!(draft_md.contains("gpt-6.1-terra"));
    assert!(draft_md.contains("9999aaaabbbbcccc"));
    assert!(draft_md.contains("data/run.csv"));
    assert!(draft_md.contains("https://github.com/org/repro/pull/3"));

    // `tang wiki sync` must parse frontmatter cleanly and keep draft excluded from compiled coverage.
    let sync_out = run_tang(
        &home,
        &[
            "wiki",
            "sync",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        sync_out.status.success(),
        "stderr: {}",
        stderr_str(&sync_out)
    );
    let sync_json: Value = serde_json::from_str(&stdout_str(&sync_out)).unwrap();
    assert_eq!(sync_json["compiled_refs"], 0);
    assert_eq!(sync_json["draft_refs"], 1);
    assert_eq!(sync_json["missing_sources"], 0);
    assert_eq!(sync_json["unwikified_sessions"], 1);

    // `tang wiki lint` must report 0 errors even with adversarial [[wikilinks]] in metadata/excerpts.
    let lint_out = run_tang(
        &home,
        &[
            "wiki",
            "lint",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--mode",
            "karpathy",
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(
        lint_out.status.success(),
        "stderr: {}",
        stderr_str(&lint_out)
    );
    let lint_json: Value = serde_json::from_str(&stdout_str(&lint_out)).unwrap();
    assert_eq!(
        lint_json["error_count"], 0,
        "expected 0 lint errors, got: {lint_json}"
    );
}

#[test]
fn recipe_and_bundle_enforce_ancestor_symlinks_exclusive_out_force_url_scrub_and_table_escaping() {
    let dir = TempDir::new("recipe-hardening");
    let home = dir.path().join("home");
    let wiki_dir = dir.path().join("wiki");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&wiki_dir).unwrap();

    let db_path = dir.path().join("index.db");
    let db_arg = db_path.to_str().unwrap();
    let conn = open_project_database(&db_path).unwrap();

    // Session C9: missing native locator (capsule fallback) with truncated capsule excerpt,
    // longer/cleaner persisted metadata.first_prompt, credentialed URLs, and table-breaking metadata.
    seed_session(
        &conn,
        "codex:default:harden-1",
        "git:sha256:harden",
        "codex",
        "harden-1",
        "C9",
        "/work/harden",
        "/work/harden",
        "Hardening test with https://ghp_secret@github.com/org/repo?secret=1#access_token=abc",
        "2026-11-28T09:30:00Z",
        "/nonexistent/native/path.jsonl",
        &[
            ("user", "Short truncated capsule…[Truncated]"),
            ("agent", "Assistant reply"),
        ],
        "Hardening test",
    );
    seed_session_metadata(
        &conn,
        "codex:default:harden-1",
        &["gpt-6.1\\|line1\nline2"],
        &["openai"],
        "high",
        "0.145.0",
        "feat/escape\\|branch\r\nnext",
        "deadbeef",
        "Full persisted opening prompt with https://ghp_secret@github.com/org/repo?%74%6f%6b%65%6e=bad&v=42#access_token=fragsecret and no truncation",
        &["https://ghp_secret@github.com/org/repo?sig=bad&tab=3#access_token=frag"],
        &["shot https://tokenonly@cdn.example.com/a.png?auth=secret&page=2#tok"],
        r#"{"input":100,"output":50,"reasoning":0,"cache":{"read":0,"write":0}}"#,
        Some(0.01),
    );

    // Session C10: real native Codex JSONL file with a follow-up user turn longer than
    // MAX_EXCERPT_CHARS (8000 chars) ending with `#benchmark-prompt` + credentialed URL.
    let native_jsonl = dir.path().join("rollout-harden-10.jsonl");
    let long_tail_prompt = format!(
        "Evaluate https://ghp_secret@github.com/org/repo?%74%6f%6b%65%6e=bad&tab=2#access_token=fragsecret {} #benchmark-prompt",
        "x".repeat(8_200)
    );
    let native_lines = [
        json!({
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "user",
                "content": [{ "type": "input_text", "text": "Opening native prompt" }]
            }
        }),
        json!({
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "assistant",
                "content": [{ "type": "output_text", "text": "Assistant reply" }]
            }
        }),
        json!({
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "user",
                "content": [{ "type": "input_text", "text": long_tail_prompt }]
            }
        }),
    ];
    fs::write(
        &native_jsonl,
        native_lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    seed_session(
        &conn,
        "codex:default:harden-10",
        "git:sha256:harden",
        "codex",
        "harden-10",
        "C10",
        "/work/harden",
        "/work/harden",
        "Long tagged turn test",
        "2026-11-28T09:31:00Z",
        native_jsonl.to_str().unwrap(),
        &[("user", "Opening native prompt")],
        "Long tagged turn test",
    );
    drop(conn);

    // 1a. Recipe C9 prefers persisted metadata.first_prompt over truncated capsule and scrubs all URLs.
    let recipe_out = run_tang(&home, &["recipe", "C9", "--database", db_arg, "--json"]);
    assert!(
        recipe_out.status.success(),
        "stderr: {}",
        stderr_str(&recipe_out)
    );
    let rj: Value = serde_json::from_str(&stdout_str(&recipe_out)).unwrap();
    let orig = rj["recipes"][0]["original_prompt"].as_str().unwrap();
    assert!(
        orig.contains("Full persisted opening prompt"),
        "orig={orig}"
    );
    assert!(
        orig.contains("https://github.com/org/repo?v=42"),
        "orig={orig}"
    );
    assert!(!orig.contains("ghp_secret"));
    assert!(!orig.contains("fragsecret"));
    assert!(!orig.contains("%74%6f%6b%65%6e"));
    assert_eq!(
        rj["recipes"][0]["urls"],
        json!(["https://github.com/org/repo?tab=3"])
    );
    assert_eq!(
        rj["recipes"][0]["attachments"],
        json!(["shot https://cdn.example.com/a.png?page=2"])
    );

    // 1b. Recipe C10 detects `#benchmark-prompt` on full native turns BEFORE excerpt truncation
    //     and scrubs embedded URLs in the additional prompt.
    let recipe10_out = run_tang(&home, &["recipe", "C10", "--database", db_arg, "--json"]);
    assert!(
        recipe10_out.status.success(),
        "stderr: {}",
        stderr_str(&recipe10_out)
    );
    let rj10: Value = serde_json::from_str(&stdout_str(&recipe10_out)).unwrap();
    let add = rj10["recipes"][0]["additional_prompts"].as_array().unwrap();
    assert_eq!(
        add.len(),
        1,
        "long turn ending with #benchmark-prompt must be detected before truncation"
    );
    let add_text = add[0].as_str().unwrap();
    assert!(add_text.contains("https://github.com/org/repo?tab=2"));
    assert!(!add_text.contains("ghp_secret"));
    assert!(!add_text.contains("fragsecret"));

    // 2. `tang export bundle --first-prompt` also prefers persisted metadata.first_prompt
    //    over truncated capsule when native reread fails.
    let fp_out = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "--sources",
            "C9",
            "--first-prompt",
            "--database",
            db_arg,
            "--json",
        ],
    );
    assert!(fp_out.status.success(), "stderr: {}", stderr_str(&fp_out));
    let fpj: Value = serde_json::from_str(&stdout_str(&fp_out)).unwrap();
    let fp_text = fpj["sources"][0]["excerpts"][0]["text"].as_str().unwrap();
    assert!(
        fp_text.contains("Full persisted opening prompt"),
        "fp_text={fp_text}"
    );
    assert!(!fp_text.contains("ghp_secret"));

    // 3. Exclusive creation by default (`file-exists`) and `--force` overwrite on both
    //    `tang recipe --out` and `tang export bundle --out`.
    let recipe_file = dir.path().join("existing-recipe.md");
    fs::write(&recipe_file, "ORIGINAL RECIPE").unwrap();
    let refuse_recipe = run_tang(
        &home,
        &[
            "recipe",
            "C9",
            "--out",
            recipe_file.to_str().unwrap(),
            "--database",
            db_arg,
        ],
    );
    assert!(!refuse_recipe.status.success());
    assert!(
        stderr_str(&refuse_recipe).contains("--force"),
        "stderr: {}",
        stderr_str(&refuse_recipe)
    );
    assert_eq!(fs::read_to_string(&recipe_file).unwrap(), "ORIGINAL RECIPE");
    let force_recipe = run_tang(
        &home,
        &[
            "recipe",
            "C9",
            "--out",
            recipe_file.to_str().unwrap(),
            "--force",
            "--database",
            db_arg,
        ],
    );
    assert!(
        force_recipe.status.success(),
        "stderr: {}",
        stderr_str(&force_recipe)
    );
    assert!(fs::read_to_string(&recipe_file)
        .unwrap()
        .contains("# Tang Recreation Card"));

    let bundle_file = dir.path().join("existing-bundle.md");
    fs::write(&bundle_file, "ORIGINAL BUNDLE").unwrap();
    let refuse_bundle = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "--sources",
            "C9",
            "--out",
            bundle_file.to_str().unwrap(),
            "--database",
            db_arg,
        ],
    );
    assert!(!refuse_bundle.status.success());
    assert!(
        stderr_str(&refuse_bundle).contains("--force"),
        "stderr: {}",
        stderr_str(&refuse_bundle)
    );
    assert_eq!(fs::read_to_string(&bundle_file).unwrap(), "ORIGINAL BUNDLE");
    let force_bundle = run_tang(
        &home,
        &[
            "export",
            "bundle",
            "--sources",
            "C9",
            "--out",
            bundle_file.to_str().unwrap(),
            "--force",
            "--database",
            db_arg,
        ],
    );
    assert!(
        force_bundle.status.success(),
        "stderr: {}",
        stderr_str(&force_bundle)
    );
    assert!(fs::read_to_string(&bundle_file)
        .unwrap()
        .contains("# Tang Source Bundle"));

    // 4. Symlinked ancestor directory (not just immediate parent) is strictly refused
    //    on both `tang recipe --out` and `tang export bundle --out`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let real_outside = dir.path().join("outside-real");
        fs::create_dir_all(real_outside.join("nested")).unwrap();
        let sym_ancestor = dir.path().join("sym-ancestor");
        symlink(&real_outside, &sym_ancestor).unwrap();
        let deep_target = sym_ancestor.join("nested/deep/out.md");

        let bad_recipe = run_tang(
            &home,
            &[
                "recipe",
                "C9",
                "--out",
                deep_target.to_str().unwrap(),
                "--database",
                db_arg,
            ],
        );
        assert!(!bad_recipe.status.success());
        assert!(
            stderr_str(&bad_recipe).contains("symlink"),
            "stderr: {}",
            stderr_str(&bad_recipe)
        );

        let bad_bundle = run_tang(
            &home,
            &[
                "export",
                "bundle",
                "--sources",
                "C9",
                "--out",
                deep_target.to_str().unwrap(),
                "--database",
                db_arg,
            ],
        );
        assert!(!bad_bundle.status.success());
        assert!(
            stderr_str(&bad_bundle).contains("symlink"),
            "stderr: {}",
            stderr_str(&bad_bundle)
        );
        assert!(!real_outside.join("nested/deep/out.md").exists());
    }

    // 5. Wiki draft Recreation Summary table flattens newlines and escapes `\\` before `|`.
    let draft_path = wiki_dir.join("harden-draft.md");
    let draft_out = run_tang(
        &home,
        &[
            "wiki",
            "draft",
            "--sources",
            "C9",
            "--title",
            "Hardening Draft",
            "--wiki",
            wiki_dir.to_str().unwrap(),
            "--out",
            draft_path.to_str().unwrap(),
            "--database",
            db_arg,
        ],
    );
    assert!(
        draft_out.status.success(),
        "stderr: {}",
        stderr_str(&draft_out)
    );
    let draft_md = fs::read_to_string(&draft_path).unwrap();
    let table_row = draft_md
        .lines()
        .find(|line| line.starts_with("| `harden/C9`"))
        .expect("expected Recreation Summary table row");
    assert!(
        table_row.contains("gpt-6.1\\\\\\|line1 line2"),
        "row={table_row}"
    );
    assert!(
        table_row.contains("feat/escape\\\\\\|branch next"),
        "row={table_row}"
    );
}
