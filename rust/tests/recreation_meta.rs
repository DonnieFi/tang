use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde_json::{json, Value};
use tang::cli::run_with;
use tang::index_store::open_project_database;
use tang::project::resolve_project;
use tang::project_purge::purge_project;

fn scratch(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!(
        "tang-recreation-meta-{label}-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&path).unwrap();
    path
}

fn run_json(args: &[String]) -> Value {
    let mut stdout = Vec::new();
    run_with(args, &mut stdout)
        .unwrap_or_else(|err| panic!("command {:?} failed: {} ({})", args, err.message, err.code));
    serde_json::from_slice(&stdout).unwrap_or_else(|err| {
        panic!(
            "invalid json from {:?}: {err}; raw={}",
            args,
            String::from_utf8_lossy(&stdout)
        )
    })
}

#[test]
fn extracts_native_metadata_from_codex_grok_opencode_claude_and_openclaw() {
    let root = scratch("native-meta");
    let project_dir = root.join("proj");
    fs::create_dir_all(&project_dir).unwrap();
    let db_path = root.join("index.db");

    // 1. Codex session with session_meta + turn_context + URLs + attachments
    let codex_home = root.join("codex");
    let codex_log = codex_home
        .join("sessions/2026/11/28/rollout-2026-11-28T09-00-00-019f6000-1111-7000-8000-000000000001.jsonl");
    fs::create_dir_all(codex_log.parent().unwrap()).unwrap();
    let codex_lines = [
        json!({
            "timestamp": "2026-11-28T09:00:00Z",
            "type": "session_meta",
            "payload": {
                "id": "019f6000-1111-7000-8000-000000000001",
                "timestamp": "2026-11-28T09:00:00Z",
                "cwd": project_dir.display().to_string(),
                "cli_version": "0.145.0",
                "model_provider": "openai",
                "git": {
                    "branch": "feat/recreation-meta",
                    "commit_hash": "abcdef0123456789abcdef0123456789abcdef01"
                }
            }
        }),
        json!({
            "timestamp": "2026-11-28T09:00:01Z",
            "type": "turn_context",
            "payload": {
                "model": "gpt-6.1-terra",
                "effort": "high"
            }
        }),
        json!({
            "timestamp": "2026-11-28T09:00:02Z",
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "user",
                "content": [{
                    "type": "input_text",
                    "text": "<environment_context><cwd>/tmp</cwd></environment_context>
        Inspect https://github.com/org/tang/pull/77 and https://portal.example.com/view?openclaw_portal=topsecret&token=leak123&tab=2 with @docs/plan.md [media attached: /home/red/shots/board.png]"
                }]
            }
        }),
        json!({
            "timestamp": "2026-11-28T09:00:05Z",
            "type": "response_item",
            "payload": {
                "type": "message",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": "Reviewed PR and board screenshot."
                }]
            }
        }),
    ];
    fs::write(
        &codex_log,
        codex_lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n",
    )
    .unwrap();

    // 2. Grok session with summary.json native fields
    let grok_home = root.join("grok");
    let grok_session = grok_home.join("sessions/work/019f6000-2222-7000-8000-000000000002");
    fs::create_dir_all(&grok_session).unwrap();
    fs::write(
        grok_session.join("summary.json"),
        serde_json::to_string_pretty(&json!({
            "git_root_dir": project_dir.display().to_string(),
            "generated_title": "Grok kernel benchmark",
            "created_at": "2026-11-28T08:00:00Z",
            "updated_at": "2026-11-28T08:15:00Z",
            "current_model_id": "grok-4-heavy",
            "reasoning_effort": "xhigh",
            "head_branch": "bench/kernel",
            "head_commit": "1111222233334444555566667777888899990000"
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        grok_session.join("updates.jsonl"),
        format!(
            "{}\n",
            json!({
                "method": "session/update",
                "params": {
                    "sessionId": "019f6000-2222-7000-8000-000000000002",
                    "update": {
                        "sessionUpdate": "user_message_chunk",
                        "content": {
                            "type": "text",
                            "text": "Compare weights at https://huggingface.co/xai-org/grok-4?sig=deadbeef"
                        }
                    }
                }
            })
        ),
    )
    .unwrap();

    // 3. OpenCode SQLite (v1 schema: session + message + part) with tokens & cost
    let opencode_home = root.join("opencode");
    fs::create_dir_all(&opencode_home).unwrap();
    let opencode_db = opencode_home.join("opencode.db");
    {
        let conn = Connection::open(&opencode_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE session (
                id TEXT PRIMARY KEY,
                directory TEXT NOT NULL,
                title TEXT,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );
            CREATE TABLE message (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                data TEXT NOT NULL
            );
            CREATE TABLE part (
                id TEXT PRIMARY KEY,
                message_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                time_updated INTEGER NOT NULL,
                data TEXT NOT NULL
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session VALUES ('ses_oc_meta_1', ?1, 'OpenCode cost tracking', 1795852800000, 1795852900000)",
            [project_dir.display().to_string()],
        )
        .unwrap();
        let msg_u = json!({
            "role": "user",
            "modelID": "claude-opus-4-6",
            "providerID": "anthropic"
        });
        let msg_a = json!({
            "role": "assistant",
            "modelID": "claude-opus-4-6",
            "providerID": "anthropic",
            "tokens": {
                "input": 1200,
                "output": 450,
                "reasoning": 300,
                "cache": { "read": 500, "write": 120 }
            },
            "cost": 0.0425
        });
        conn.execute(
            "INSERT INTO message VALUES ('m1', 'ses_oc_meta_1', 1795852801000, ?1)",
            [msg_u.to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO message VALUES ('m2', 'ses_oc_meta_1', 1795852802000, ?1)",
            [msg_a.to_string()],
        )
        .unwrap();
        // Insert TWO parts for m2 to verify tokens & cost are NOT double-counted!
        conn.execute(
            "INSERT INTO part VALUES ('p1', 'm1', 'ses_oc_meta_1', 1795852801000, ?1)",
            [json!({"type": "text", "text": "Audit token accounting in OpenCode."}).to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p2', 'm2', 'ses_oc_meta_1', 1795852802000, ?1)",
            [json!({"type": "text", "text": "First assistant part."}).to_string()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO part VALUES ('p3', 'm2', 'ses_oc_meta_1', 1795852803000, ?1)",
            [json!({"type": "text", "text": "Second assistant part."}).to_string()],
        )
        .unwrap();
    }

    // 4. Claude transcript with model, gitBranch, version
    let claude_home = root.join("claude");
    let claude_log = claude_home.join("projects/-tmp-work/claude-meta-1.jsonl");
    fs::create_dir_all(claude_log.parent().unwrap()).unwrap();
    let claude_lines = [
        json!({
            "type": "user",
            "cwd": project_dir.display().to_string(),
            "timestamp": "2026-11-28T07:00:00Z",
            "version": "2.2.1",
            "gitBranch": "feat/claude-meta",
            "message": { "role": "user", "content": "Review Claude metadata." }
        }),
        json!({
            "type": "assistant",
            "cwd": project_dir.display().to_string(),
            "timestamp": "2026-11-28T07:00:05Z",
            "version": "2.2.1",
            "gitBranch": "feat/claude-meta",
            "message": {
                "role": "assistant",
                "model": "claude-sonnet-4-6",
                "content": [{ "type": "text", "text": "Checked Claude metadata." }]
            }
        }),
    ];
    fs::write(
        &claude_log,
        claude_lines
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n",
    )
    .unwrap();

    // 5. OpenClaw sqlite with model & provider in event JSON
    let openclaw_home = root.join("openclaw");
    let openclaw_db = openclaw_home.join("agents/main/agent/openclaw-agent.sqlite");
    fs::create_dir_all(openclaw_db.parent().unwrap()).unwrap();
    {
        let conn = Connection::open(&openclaw_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE session_nodes (
                session_key TEXT PRIMARY KEY,
                display_name TEXT,
                label TEXT,
                created_at INTEGER,
                updated_at INTEGER,
                last_activity_at INTEGER
            );
            CREATE TABLE session_windows (
                session_id TEXT,
                session_key TEXT,
                started_at INTEGER,
                ended_at INTEGER,
                status TEXT,
                display_name TEXT
            );
            CREATE TABLE transcript_events (
                session_id TEXT,
                seq INTEGER,
                event_json TEXT,
                created_at INTEGER,
                PRIMARY KEY (session_id, seq)
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_nodes VALUES ('agent:main:oc1', 'OpenClaw meta thread', NULL, 1795850000000, 1795850050000, 1795850050000)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_windows VALUES ('win1', 'agent:main:oc1', 1795850000000, 1795850050000, 'done', 'OpenClaw meta thread')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transcript_events VALUES ('win1', 1, ?1, 1795850001000)",
            [json!({
                "type": "message",
                "cwd": project_dir.display().to_string(),
                "provider": "google",
                "model": "gemini-4-neon",
                "message": { "role": "user", "content": "Check OpenClaw metadata." }
            })
            .to_string()],
        )
        .unwrap();
    }

    // Index each store into the same index.db
    for (flag, home) in [
        ("--codex-home", &codex_home),
        ("--grok-home", &grok_home),
        ("--opencode-home", &opencode_home),
        ("--claude-home", &claude_home),
        ("--openclaw-home", &openclaw_home),
    ] {
        let doc = run_json(&[
            "index".into(),
            "--cwd".into(),
            project_dir.display().to_string(),
            "--database".into(),
            db_path.display().to_string(),
            flag.into(),
            home.display().to_string(),
            "--json".into(),
        ]);
        assert_eq!(doc["indexed"], 1, "expected 1 indexed for {flag}");
    }

    let db = Connection::open(&db_path).unwrap();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 11);

    // Verify Codex metadata row
    let (models, providers, effort, harness_ver, branch, commit, first_prompt, urls, attachments): (
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
    ) = db
        .query_row(
            "SELECT m.models_json, m.providers_json, m.reasoning_effort, m.harness_version,
                    m.git_branch, m.git_commit, m.first_prompt, m.urls_json, m.attachments_json
             FROM session_metadata AS m
             JOIN sessions AS s ON s.source_id = m.source_id
             WHERE s.adapter = 'codex'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&models).unwrap(),
        json!(["gpt-6.1-terra"])
    );
    assert_eq!(
        serde_json::from_str::<Value>(&providers).unwrap(),
        json!(["openai"])
    );
    assert_eq!(effort, "high");
    assert_eq!(harness_ver, "0.145.0");
    assert_eq!(branch, "feat/recreation-meta");
    assert_eq!(commit, "abcdef0123456789abcdef0123456789abcdef01");
    assert!(first_prompt.starts_with("Inspect https://github.com/org/tang/pull/77"));
    assert!(!first_prompt.contains("<environment_context>"));
    let parsed_urls: Vec<String> = serde_json::from_str(&urls).unwrap();
    assert_eq!(
        parsed_urls,
        vec![
            "https://github.com/org/tang/pull/77",
            "https://portal.example.com/view?tab=2",
        ]
    );
    assert!(!urls.contains("topsecret"));
    assert!(!urls.contains("leak123"));
    let parsed_attachments: Vec<String> = serde_json::from_str(&attachments).unwrap();
    assert_eq!(
        parsed_attachments,
        vec!["docs/plan.md", "~/shots/board.png"]
    );

    // Verify Grok metadata row
    let (g_models, g_effort, g_branch, g_commit, g_urls): (String, String, String, String, String) =
        db.query_row(
            "SELECT m.models_json, m.reasoning_effort, m.git_branch, m.git_commit, m.urls_json
             FROM session_metadata AS m
             JOIN sessions AS s ON s.source_id = m.source_id
             WHERE s.adapter = 'grok'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&g_models).unwrap(),
        json!(["grok-4-heavy"])
    );
    assert_eq!(g_effort, "xhigh");
    assert_eq!(g_branch, "bench/kernel");
    assert_eq!(g_commit, "1111222233334444555566667777888899990000");
    assert_eq!(
        serde_json::from_str::<Value>(&g_urls).unwrap(),
        json!(["https://huggingface.co/xai-org/grok-4"])
    );

    // Verify OpenCode metadata row (including deduplicated tokens & cost)
    let (oc_models, oc_providers, oc_tokens, oc_cost): (String, String, String, Option<f64>) = db
        .query_row(
            "SELECT m.models_json, m.providers_json, m.tokens_json, m.cost_usd
             FROM session_metadata AS m
             JOIN sessions AS s ON s.source_id = m.source_id
             WHERE s.adapter = 'opencode'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&oc_models).unwrap(),
        json!(["claude-opus-4-6"])
    );
    assert_eq!(
        serde_json::from_str::<Value>(&oc_providers).unwrap(),
        json!(["anthropic"])
    );
    assert_eq!(
        serde_json::from_str::<Value>(&oc_tokens).unwrap(),
        json!({
            "input": 1200,
            "output": 450,
            "reasoning": 300,
            "cache": { "read": 500, "write": 120 }
        })
    );
    assert!((oc_cost.unwrap() - 0.0425).abs() < 1e-9);

    // Verify Claude metadata row
    let (cl_models, cl_branch, cl_ver): (String, String, String) = db
        .query_row(
            "SELECT m.models_json, m.git_branch, m.harness_version
             FROM session_metadata AS m
             JOIN sessions AS s ON s.source_id = m.source_id
             WHERE s.adapter = 'claude'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&cl_models).unwrap(),
        json!(["claude-sonnet-4-6"])
    );
    assert_eq!(cl_branch, "feat/claude-meta");
    assert_eq!(cl_ver, "2.2.1");

    // Verify OpenClaw metadata row
    let (ow_models, ow_providers): (String, String) = db
        .query_row(
            "SELECT m.models_json, m.providers_json
             FROM session_metadata AS m
             JOIN sessions AS s ON s.source_id = m.source_id
             WHERE s.adapter = 'openclaw'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&ow_models).unwrap(),
        json!(["gemini-4-neon"])
    );
    assert_eq!(
        serde_json::from_str::<Value>(&ow_providers).unwrap(),
        json!(["google"])
    );

    // Verify CLI filters: tang recall --model (without text query), --url (without text query),
    // with text query, and tang search --model --url.
    let by_model = run_json(&[
        "recall".into(),
        "--model".into(),
        "GPT-6.1-TERRA".into(),
        "--database".into(),
        db_path.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(by_model["result_count"], 1);
    assert_eq!(by_model["results"][0]["harness"], "codex");

    let by_url = run_json(&[
        "recall".into(),
        "--url".into(),
        "huggingface.co".into(),
        "--database".into(),
        db_path.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(by_url["result_count"], 1);
    assert_eq!(by_url["results"][0]["harness"], "grok");

    let by_query_and_model = run_json(&[
        "recall".into(),
        "token accounting".into(),
        "--model".into(),
        "opus-4-6".into(),
        "--database".into(),
        db_path.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(by_query_and_model["result_count"], 1);
    assert_eq!(by_query_and_model["results"][0]["harness"], "opencode");

    let mismatch = run_json(&[
        "recall".into(),
        "token accounting".into(),
        "--model".into(),
        "gpt-6.1-terra".into(),
        "--database".into(),
        db_path.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(mismatch["result_count"], 0);

    let search_filters_only = run_json(&[
        "search".into(),
        "--model".into(),
        "gpt-6.1-terra".into(),
        "--url".into(),
        "github.com/org/tang".into(),
        "--database".into(),
        db_path.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(search_filters_only["results"].as_array().unwrap().len(), 1);
    assert_eq!(search_filters_only["results"][0]["harness"], "codex");

    let search_query_and_url = run_json(&[
        "search".into(),
        "weights".into(),
        "--url".into(),
        "huggingface.co".into(),
        "--database".into(),
        db_path.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(search_query_and_url["results"].as_array().unwrap().len(), 1);
    assert_eq!(search_query_and_url["results"][0]["harness"], "grok");

    // Verify help output mentions --model and --url
    let mut help_out = Vec::new();
    run_with(&["--help".into()], &mut help_out).unwrap();
    let help = String::from_utf8(help_out).unwrap();
    assert!(help.contains("--model SUBSTR"));
    assert!(help.contains("--url SUBSTR"));
}

#[test]
fn auto_enrolls_prompt_and_benchmark_prompt_rooms_without_touching_edges() {
    let root = scratch("auto-rooms");
    let project_dir = root.join("work");
    fs::create_dir_all(&project_dir).unwrap();
    let db_path = root.join("index.db");
    let codex_home = root.join("codex");
    let sessions_dir = codex_home.join("sessions/2026/11/28");
    fs::create_dir_all(&sessions_dir).unwrap();

    let write_codex = |uuid: &str, user_text: &str, agent_text: &str| {
        let log = sessions_dir.join(format!("rollout-2026-11-28T09-00-00-{uuid}.jsonl"));
        let lines = [
            json!({
                "timestamp": "2026-11-28T09:00:00Z",
                "type": "session_meta",
                "payload": {
                    "id": uuid,
                    "timestamp": "2026-11-28T09:00:00Z",
                    "cwd": project_dir.display().to_string(),
                    "model_provider": "openai"
                }
            }),
            json!({
                "timestamp": "2026-11-28T09:00:01Z",
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": user_text }]
                }
            }),
            json!({
                "timestamp": "2026-11-28T09:00:02Z",
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "assistant",
                    "content": [{ "type": "output_text", "text": agent_text }]
                }
            }),
        ];
        fs::write(
            log,
            lines
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
                + "\n",
        )
        .unwrap();
    };

    // Session 1: #prompt
    write_codex(
        "019f6000-aaaa-7000-8000-000000000001",
        "Keep this reusable checklist #prompt for incident triage.",
        "Saved checklist.",
    );
    // Session 2: #benchmark-prompt -> enrolls in BOTH benchmark-prompts AND prompts
    write_codex(
        "019f6000-bbbb-7000-8000-000000000002",
        "#benchmark-prompt Evaluate zero-copy ring throughput.",
        "Benchmark ready.",
    );
    // Session 3: false positives only (URL fragment, #prompting, code fence, assistant mention)
    write_codex(
        "019f6000-cccc-7000-8000-000000000003",
        "Check https://x.com/#prompt and #prompting.\n```\n#prompt\n#benchmark-prompt\n```",
        "Sure, #prompt and #benchmark-prompt in assistant replies are ignored.",
    );

    let indexed = run_json(&[
        "index".into(),
        "--cwd".into(),
        project_dir.display().to_string(),
        "--database".into(),
        db_path.display().to_string(),
        "--codex-home".into(),
        codex_home.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(indexed["indexed"], 3);

    let db = Connection::open(&db_path).unwrap();
    let edge_count: i64 = db
        .query_row("SELECT COUNT(*) FROM continuation_edges", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        edge_count, 0,
        "auto-rooms must NEVER create continuation_edges"
    );

    let prompts_members: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM room_members WHERE room_name = 'prompts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(prompts_members, 2);

    let bench_members: i64 = db
        .query_row(
            "SELECT COUNT(*) FROM room_members WHERE room_name = 'benchmark-prompts'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(bench_members, 1);

    // FTS5 must index the auto-enrolled room names in labels column!
    let bench_recall = run_json(&[
        "recall".into(),
        "labels:\"benchmark-prompts\"".into(),
        "--database".into(),
        db_path.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(bench_recall["result_count"], 1);
    assert!(bench_recall["results"][0]["source_id"]
        .as_str()
        .unwrap()
        .contains("019f6000-bbbb-7000-8000-000000000002"));

    let prompt_recall = run_json(&[
        "recall".into(),
        "labels:prompts".into(),
        "--database".into(),
        db_path.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(prompt_recall["result_count"], 2);
}

#[test]
fn v10_database_upgrades_seamlessly_and_purge_cleans_orphan_metadata() {
    let root = scratch("upgrade-and-purge");
    let project_dir = root.join("work");
    fs::create_dir_all(&project_dir).unwrap();
    let db_path = root.join("index.db");
    let project = resolve_project(&project_dir).unwrap();

    // Create a minimal v10 database without session_metadata.
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA user_version = 10;
             CREATE TABLE sessions (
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
            CREATE TABLE capsules (
                source_id TEXT PRIMARY KEY,
                project_key TEXT NOT NULL,
                schema_version INTEGER NOT NULL,
                content_json TEXT NOT NULL,
                search_text TEXT NOT NULL,
                capsule_fingerprint TEXT NOT NULL DEFAULT '',
                byte_count INTEGER NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE continuation_edges (
                source_id TEXT NOT NULL,
                target_id TEXT NOT NULL,
                project_key TEXT NOT NULL,
                confirmation_mode TEXT NOT NULL,
                confirmed_at TEXT NOT NULL,
                schema_version INTEGER NOT NULL DEFAULT 1,
                PRIMARY KEY(source_id, target_id)
            );
            CREATE TABLE adapter_checkpoints (
                adapter TEXT NOT NULL,
                source_namespace TEXT NOT NULL,
                project_key TEXT NOT NULL,
                cursor TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                PRIMARY KEY(adapter, source_namespace, project_key)
            );",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO sessions VALUES (
                'codex:ns:existing', ?1, 'codex', 'ns', 'existing', '/tmp/a.jsonl',
                'sha256', 'fp1', ?2, '2026-11-28T00:00:00Z', '2026-11-28T00:00:00Z',
                'complete', '2026-11-28T00:00:00Z', 1, 'C1', 'Existing v10 session', 'work'
            )",
            rusqlite::params![project.key, project_dir.display().to_string()],
        )
        .unwrap();
        conn.execute(
            r#"INSERT INTO capsules VALUES (
                'codex:ns:existing', ?1, 1, '{"schema_version":1,"excerpts":[]}',
                'existing v10 text', 'fp-cap', 33, '2026-11-28T00:00:00Z'
            )"#,
            [&project.key],
        )
        .unwrap();
    }

    // Opening via open_project_database must upgrade v10 -> v11 without losing existing data.
    let mut db = open_project_database(&db_path).unwrap();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 11);
    let existing_count: i64 = db
        .query_row("SELECT COUNT(*) FROM sessions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(existing_count, 1);

    // Seed metadata for both the existing session and an orphan session_id, then purge.
    db.execute(
        r#"INSERT INTO session_metadata(source_id, models_json) VALUES ('codex:ns:existing', '["gpt-6.1-terra"]')"#,
        [],
    )
    .unwrap();
    db.execute(
        r#"INSERT INTO session_metadata(source_id, models_json) VALUES ('codex:ns:orphan', '["orphan-model"]')"#,
        [],
    )
    .unwrap();

    purge_project(&mut db, &project.key).unwrap();
    let remaining_meta: i64 = db
        .query_row("SELECT COUNT(*) FROM session_metadata", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        remaining_meta, 0,
        "purge must remove project and orphan session_metadata rows"
    );
}

#[test]
fn cursor_antigravity_and_v5_checkpoint_invalidation_populate_metadata() {
    let root = scratch("cursor-ag-ckpt");
    let project_dir = root.join("work");
    fs::create_dir_all(&project_dir).unwrap();
    let db_path = root.join("index.db");

    // 1. Cursor transcript with model, URL, attachment, and #prompt
    let cursor_home = root.join("cursor");
    let cursor_log = cursor_home.join("projects/work/agent-transcripts/cur-1.jsonl");
    fs::create_dir_all(cursor_log.parent().unwrap()).unwrap();
    fs::write(
        &cursor_log,
        format!(
            "{}\n{}\n",
            json!({
                "role": "user",
                "timestamp": "2026-11-28T06:00:00Z",
                "message": {
                    "content": [{
                        "type": "text",
                        "text": "<user_query>Audit https://github.com/org/cursor-repo?token=secret99 with @src/main.rs and @notes/checklist.md #prompt</user_query>"
                    }]
                }
            }),
            json!({
                "role": "assistant",
                "model": "cursor-composer-2",
                "timestamp": "2026-11-28T06:00:05Z",
                "message": {
                    "content": [{ "type": "text", "text": "Audit complete." }]
                }
            })
        ),
    )
    .unwrap();

    // 2. Antigravity history + transcript with model and URL
    let ag_home = root.join("antigravity");
    let ag_transcript = ag_home.join("brain/ag-1/.system_generated/logs/transcript.jsonl");
    fs::create_dir_all(ag_transcript.parent().unwrap()).unwrap();
    fs::write(
        ag_home.join("history.jsonl"),
        format!(
            "{}\n",
            json!({
                "conversationId": "ag-1",
                "workspace": project_dir.display().to_string(),
                "timestamp": 1795850000000_i64,
                "display": "Antigravity metadata run"
            })
        ),
    )
    .unwrap();
    fs::write(
        &ag_transcript,
        format!(
            "{}\n{}\n",
            json!({
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "created_at": "2026-11-28T06:10:00Z",
                "content": "<USER_REQUEST>Benchmark https://huggingface.co/datasets/tang-eval?api_key=leak</USER_REQUEST>"
            }),
            json!({
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "model": "gemini-4-pro",
                "created_at": "2026-11-28T06:10:05Z",
                "content": "Dataset evaluated."
            })
        ),
    )
    .unwrap();

    let cur_doc = run_json(&[
        "index".into(),
        "--cwd".into(),
        project_dir.display().to_string(),
        "--database".into(),
        db_path.display().to_string(),
        "--cursor-home".into(),
        cursor_home.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(cur_doc["indexed"], 1);

    let ag_doc = run_json(&[
        "index".into(),
        "--cwd".into(),
        project_dir.display().to_string(),
        "--database".into(),
        db_path.display().to_string(),
        "--antigravity-home".into(),
        ag_home.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(ag_doc["indexed"], 1);

    // Verify both Cursor and Antigravity metadata rows
    let db = Connection::open(&db_path).unwrap();
    let (cur_models, cur_urls, cur_att): (String, String, String) = db
        .query_row(
            "SELECT m.models_json, m.urls_json, m.attachments_json
             FROM session_metadata AS m
             JOIN sessions AS s ON s.source_id = m.source_id
             WHERE s.adapter = 'cursor'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&cur_models).unwrap(),
        json!(["cursor-composer-2"])
    );
    assert_eq!(
        serde_json::from_str::<Value>(&cur_urls).unwrap(),
        json!(["https://github.com/org/cursor-repo"])
    );
    assert_eq!(
        serde_json::from_str::<Value>(&cur_att).unwrap(),
        json!(["notes/checklist.md"])
    );

    let (ag_models, ag_urls): (String, String) = db
        .query_row(
            "SELECT m.models_json, m.urls_json
             FROM session_metadata AS m
             JOIN sessions AS s ON s.source_id = m.source_id
             WHERE s.adapter = 'antigravity'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&ag_models).unwrap(),
        json!(["gemini-4-pro"])
    );
    assert_eq!(
        serde_json::from_str::<Value>(&ag_urls).unwrap(),
        json!(["https://huggingface.co/datasets/tang-eval"])
    );

    // Simulate a legacy v5 checkpoint and cleared session_metadata; re-indexing must
    // automatically invalidate the v5 checkpoint and repopulate session_metadata + v6 checkpoint.
    db.execute(
        r#"UPDATE adapter_checkpoints SET cursor = replace(cursor, '"schema_version":6', '"schema_version":5') WHERE adapter = 'cursor'"#,
        [],
    )
    .unwrap();
    db.execute(
        "DELETE FROM session_metadata WHERE source_id IN (SELECT source_id FROM sessions WHERE adapter = 'cursor')",
        [],
    )
    .unwrap();
    drop(db);

    let reindexed = run_json(&[
        "index".into(),
        "--cwd".into(),
        project_dir.display().to_string(),
        "--database".into(),
        db_path.display().to_string(),
        "--cursor-home".into(),
        cursor_home.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(reindexed["indexed"], 1);

    let db = Connection::open(&db_path).unwrap();
    let refreshed_models: String = db
        .query_row(
            "SELECT m.models_json
             FROM session_metadata AS m
             JOIN sessions AS s ON s.source_id = m.source_id
             WHERE s.adapter = 'cursor'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&refreshed_models).unwrap(),
        json!(["cursor-composer-2"])
    );
}

#[test]
fn hybrid_recall_rejects_model_and_url_before_checking_embeddings_or_ollama() {
    let root = scratch("hybrid-reject-meta");
    let missing_db = root.join("does-not-exist.db");

    for flag in ["--model", "--url"] {
        let mut stdout = Vec::new();
        let err = run_with(
            &[
                "recall".into(),
                "edo".into(),
                "--hybrid".into(),
                flag.into(),
                "gpt-6.1".into(),
                "--embed-endpoint".into(),
                "http://127.0.0.1:1".into(),
                "--database".into(),
                missing_db.display().to_string(),
            ],
            &mut stdout,
        )
        .expect_err("--hybrid with --model/--url must fail immediately");
        assert_eq!(err.code, "invalid-argument");
        assert!(
            err.message
                .contains("--hybrid cannot be combined with --model or --url"),
            "unexpected message: {}",
            err.message
        );
    }
}

#[test]
fn catalog_recall_with_label_and_model_filters_before_applying_limit() {
    let root = scratch("catalog-limit-order");
    let project_dir = root.join("proj");
    fs::create_dir_all(&project_dir).unwrap();
    let db_path = root.join("index.db");
    let catalog_path = root.join("catalog.db");

    let codex_home = root.join("codex");
    // Create 4 sessions: the 3 newest use gpt-5, while the oldest uses target-model-9.
    for (idx, (ts, model)) in [
        ("2026-11-28T10:00:00Z", "target-model-9"),
        ("2026-11-28T11:00:00Z", "gpt-5"),
        ("2026-11-28T12:00:00Z", "gpt-5"),
        ("2026-11-28T13:00:00Z", "gpt-5"),
    ]
    .into_iter()
    .enumerate()
    {
        let log = codex_home.join(format!(
            "sessions/2026/11/28/rollout-2026-11-28T1{idx}-00-00-019f7000-0000-7000-8000-00000000000{idx}.jsonl"
        ));
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        let lines = [
            json!({
                "timestamp": ts,
                "type": "session_meta",
                "payload": {
                    "id": format!("019f7000-0000-7000-8000-00000000000{idx}"),
                    "timestamp": ts,
                    "cwd": project_dir.display().to_string(),
                    "cli_version": "0.145.0"
                }
            }),
            json!({
                "timestamp": ts,
                "type": "turn_context",
                "payload": { "model": model }
            }),
            json!({
                "timestamp": ts,
                "type": "response_item",
                "payload": {
                    "type": "message",
                    "role": "user",
                    "content": [{ "type": "input_text", "text": format!("Run benchmark case {idx}") }]
                }
            }),
        ];
        let body = lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&log, body).unwrap();
    }

    let _ = run_json(&[
        "index".into(),
        "--cwd".into(),
        project_dir.display().to_string(),
        "--database".into(),
        db_path.display().to_string(),
        "--codex-home".into(),
        codex_home.display().to_string(),
        "--json".into(),
    ]);
    let _ = run_json(&[
        "catalog".into(),
        "sync".into(),
        "--cwd".into(),
        project_dir.display().to_string(),
        "--database".into(),
        db_path.display().to_string(),
        "--catalog".into(),
        catalog_path.display().to_string(),
        "--json".into(),
    ]);
    // Label all 4 catalog handles with 'bench'.
    let cat_db = Connection::open(&catalog_path).unwrap();
    let mut stmt = cat_db
        .prepare("SELECT catalog_handle FROM catalog_sessions ORDER BY catalog_handle")
        .unwrap();
    let handles: Vec<String> = stmt
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<std::result::Result<Vec<_>, _>>()
        .unwrap();
    drop(stmt);
    drop(cat_db);
    assert_eq!(handles.len(), 4);
    for handle in handles {
        let mut out = Vec::new();
        run_with(
            &[
                "label".into(),
                "add".into(),
                handle,
                "bench".into(),
                "--catalog".into(),
                catalog_path.display().to_string(),
            ],
            &mut out,
        )
        .unwrap();
    }

    // With --limit 1 and --label bench --model target-model-9, the filter MUST run
    // BEFORE applying limit so the 4th/oldest session is still returned!
    let filtered = run_json(&[
        "recall".into(),
        "--label".into(),
        "bench".into(),
        "--model".into(),
        "target-model-9".into(),
        "--limit".into(),
        "1".into(),
        "--catalog".into(),
        catalog_path.display().to_string(),
        "--database".into(),
        db_path.display().to_string(),
        "--json".into(),
    ]);
    assert_eq!(filtered["result_count"], 1);
    assert!(filtered["results"][0]["source_id"]
        .as_str()
        .unwrap()
        .ends_with("000000000000"));
}
