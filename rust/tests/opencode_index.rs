use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use serde_json::{json, Value};
use tang::cli::run_with;
use tang::project::resolve_project;

fn scratch() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path = std::env::temp_dir().join(format!("tang-opencode-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&path).unwrap();
    path
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/opencode/session-export.json")
}

fn write_export(path: &Path, directory: &Path, session_id: &str, secret: bool) {
    let mut value: Value = serde_json::from_str(&fs::read_to_string(fixture()).unwrap()).unwrap();
    value["info"]["id"] = json!(session_id);
    value["info"]["directory"] = json!(directory.display().to_string());
    if secret {
        value["messages"].as_array_mut().unwrap().push(json!({
            "info": {"role": "user"},
            "parts": [{"type": "text", "text": "API_KEY=supersecretvalue"}]
        }));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, serde_json::to_string(&value).unwrap()).unwrap();
}

#[test]
fn index_reads_opencode_export_then_recall_redacts_it() {
    let root = scratch();
    let project_dir = root.join("work");
    let foreign_dir = root.join("foreign");
    fs::create_dir_all(&project_dir).unwrap();
    fs::create_dir_all(&foreign_dir).unwrap();
    let home = root.join("opencode");
    let export = home.join("session-export.json");
    let original = fs::read(fixture()).unwrap();
    write_export(
        &export,
        &project_dir,
        "ses_tang00000000000000000000001",
        true,
    );
    write_export(
        &home.join("foreign-export.json"),
        &foreign_dir,
        "ses_tang00000000000000000000099",
        false,
    );
    symlink(&export, home.join("linked-export.json")).unwrap();

    let mut stdout = Vec::new();
    run_with(
        &[
            "index".into(),
            "--cwd".into(),
            project_dir.display().to_string(),
            "--database".into(),
            root.join("index.db").display().to_string(),
            "--opencode-home".into(),
            home.display().to_string(),
            "--json".into(),
        ],
        &mut stdout,
    )
    .unwrap();
    let document: Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(document["indexed"], 2);
    assert_eq!(document["skipped"], 0);
    assert_eq!(fs::read(fixture()).unwrap(), original);

    let project = resolve_project(&project_dir).unwrap();
    let database = Connection::open(root.join("index.db")).unwrap();
    let search: String = database
        .query_row(
            "SELECT search_text FROM capsules WHERE project_key = ?1",
            [project.key.clone()],
            |row| row.get(0),
        )
        .unwrap();
    assert!(search.contains("source-cited OpenCode continuation"));
    assert!(search.contains("supported source and destination seams"));
    assert!(!search.contains("HIDDEN_REASONING_CANARY"));
    assert!(!search.contains("TOOL_INPUT_CANARY"));
    assert!(!search.contains("TOOL_OUTPUT_CANARY"));
    assert!(!search.contains("supersecretvalue"));
    assert!(search.contains("[REDACTED:credential]"));

    let catalog = root.join("catalog.db");
    stdout.clear();
    run_with(
        &[
            "catalog".into(),
            "sync".into(),
            "--cwd".into(),
            project_dir.display().to_string(),
            "--database".into(),
            root.join("index.db").display().to_string(),
            "--catalog".into(),
            catalog.display().to_string(),
        ],
        &mut stdout,
    )
    .unwrap();
    stdout.clear();
    run_with(
        &[
            "recall".into(),
            "continuation".into(),
            "--database".into(),
            root.join("index.db").display().to_string(),
            "--catalog".into(),
            catalog.display().to_string(),
            "--json".into(),
        ],
        &mut stdout,
    )
    .unwrap();
    let recall: Value = serde_json::from_slice(&stdout).unwrap();
    assert!(recall["result_count"].as_i64().unwrap() >= 1);
    assert!(recall["results"]
        .as_array()
        .unwrap()
        .iter()
        .any(|result| result["harness"] == "opencode"));
    assert!(recall["results"].as_array().unwrap().iter().all(|result| {
        !result["summary"]
            .as_str()
            .unwrap_or("")
            .contains("supersecretvalue")
    }));

    fs::remove_file(&export).unwrap();
    stdout.clear();
    run_with(
        &[
            "index".into(),
            "--cwd".into(),
            project_dir.display().to_string(),
            "--database".into(),
            root.join("index.db").display().to_string(),
            "--opencode-home".into(),
            home.display().to_string(),
            "--json".into(),
        ],
        &mut stdout,
    )
    .unwrap();
    let again: Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(again["deleted"], 1);
    assert_eq!(again["indexed"], 0);
}

#[test]
fn incidental_json_is_ignored_and_a_malformed_export_keeps_its_row() {
    let root = scratch();
    let project_dir = root.join("work");
    fs::create_dir_all(&project_dir).unwrap();
    let home = root.join("opencode");
    let export = home.join("session-export.json");
    let session_id = "ses_tang00000000000000000000001";
    write_export(&export, &project_dir, session_id, false);
    fs::write(home.join("session-list.json"), "{\"items\":[]}").unwrap();
    fs::write(home.join("tool-context.json"), "{\"cwd\":\"/tmp\"}").unwrap();
    let arguments = [
        "index".to_string(),
        "--cwd".to_string(),
        project_dir.display().to_string(),
        "--opencode-home".to_string(),
        home.display().to_string(),
        "--database".to_string(),
        root.join("index.db").display().to_string(),
        "--json".to_string(),
    ];
    let mut stdout = Vec::new();
    run_with(&arguments, &mut stdout).unwrap();
    let first: Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(first["indexed"], 1);
    assert!(first["warnings"].as_array().unwrap().is_empty());

    fs::write(
        &export,
        format!("{{\"info\":{{\"id\":\"{session_id}\", \"directory\": \"not closed"),
    )
    .unwrap();
    stdout.clear();
    run_with(&arguments, &mut stdout).unwrap();
    let again: Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(again["indexed"], 0);
    assert_eq!(again["deleted"], 0);
    assert!(!again["warnings"].as_array().unwrap().is_empty());
    let database = Connection::open(root.join("index.db")).unwrap();
    let count: i64 = database
        .query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1);
}

#[test]
fn index_reads_opencode_v2_export_and_direct_sqlite_database() {
    let root = scratch();
    let project_dir = root.join("trap");
    fs::create_dir_all(&project_dir).unwrap();

    // 1. OpenCode v2 export JSON (info.location.directory + type/text/content)
    let export_home = root.join("opencode-v2-exports");
    fs::create_dir_all(&export_home).unwrap();
    let v2_export = serde_json::json!({
        "info": {
            "id": "ses_v2export0000000000000001",
            "title": "Clay buoy v6 enclosure",
            "location": { "directory": project_dir.display().to_string() },
            "time": { "created": 1795729044236_i64, "updated": 1795743016687_i64 }
        },
        "messages": [
            {
                "type": "user",
                "metadata": { "displayText": "redesign v6 case with hex airflow" },
                "text": ""
            },
            {
                "type": "assistant",
                "content": [
                    { "type": "reasoning", "text": "PRIVATE_REASONING_CANARY" },
                    { "type": "tool", "name": "edit", "state": { "input": { "path": "TOOL_CANARY" } } },
                    { "type": "text", "text": "Built v6 fit draft with 15 right-side hex cells." }
                ]
            },
            { "type": "idle", "outcome": "succeeded" }
        ]
    });
    fs::write(
        export_home.join("session-export-v2.json"),
        serde_json::to_vec(&v2_export).unwrap(),
    )
    .unwrap();

    let mut stdout = Vec::new();
    run_with(
        &[
            "index".into(),
            "--cwd".into(),
            project_dir.display().to_string(),
            "--database".into(),
            root.join("v2-export.db").display().to_string(),
            "--opencode-home".into(),
            export_home.display().to_string(),
            "--json".into(),
        ],
        &mut stdout,
    )
    .unwrap();
    let export_res: Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(export_res["indexed"], 1);
    let export_db = Connection::open(root.join("v2-export.db")).unwrap();
    let search_text: String = export_db
        .query_row("SELECT search_text FROM capsules", [], |row| row.get(0))
        .unwrap();
    assert!(search_text.contains("hex airflow"));
    assert!(search_text.contains("15 right-side hex cells"));
    assert!(!search_text.contains("PRIVATE_REASONING_CANARY"));
    assert!(!search_text.contains("TOOL_CANARY"));

    // 2. Direct opencode.db with session_v2 + session_message AND legacy session + message + part
    let db_home = root.join("opencode-share");
    fs::create_dir_all(&db_home).unwrap();
    let oc_db_path = db_home.join("opencode.db");
    let oc_db = Connection::open(&oc_db_path).unwrap();
    oc_db
        .execute_batch(
            "CREATE TABLE session_v2 (
                id TEXT PRIMARY KEY,
                directory TEXT NOT NULL,
                title TEXT,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL
            );
            CREATE TABLE session_message (
                id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                type TEXT NOT NULL,
                seq INTEGER NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL,
                data TEXT NOT NULL
            );
            CREATE TABLE session (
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
                time_updated INTEGER NOT NULL,
                data TEXT NOT NULL
            );
            CREATE TABLE part (
                id TEXT PRIMARY KEY,
                message_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                time_created INTEGER NOT NULL,
                time_updated INTEGER NOT NULL,
                data TEXT NOT NULL
            );",
        )
        .unwrap();
    oc_db
        .execute(
            "INSERT INTO session_v2 VALUES ('ses_v2db_1', ?1, 'Clay buoy case redesign', 1795729044236, 1795743016687)",
            [project_dir.display().to_string()],
        )
        .unwrap();
    oc_db
        .execute(
            "INSERT INTO session_message VALUES ('m1', 'ses_v2db_1', 'user', 0, 1795729044236, 1795729044236, ?1)",
            [serde_json::json!({"metadata": {"displayText": "redesign clay buoy v6 airflow"}}).to_string()],
        )
        .unwrap();
    oc_db
        .execute(
            "INSERT INTO session_message VALUES ('m2', 'ses_v2db_1', 'assistant', 1, 1795730410924, 1795730417643, ?1)",
            [serde_json::json!({"content": [{"type": "reasoning", "text": "REASONING_SKIP"}, {"type": "text", "text": "Here is the v6 right-side hex vent view."}]}).to_string()],
        )
        .unwrap();
    oc_db
        .execute(
            "INSERT INTO session VALUES ('ses_v1db_1', ?1, 'Legacy v1 session', 1777156899458, 1777156921038)",
            [project_dir.display().to_string()],
        )
        .unwrap();
    oc_db
        .execute(
            "INSERT INTO message VALUES ('lm1', 'ses_v1db_1', 1777156899470, 1777156899470, ?1)",
            [serde_json::json!({"role": "user"}).to_string()],
        )
        .unwrap();
    oc_db
        .execute(
            "INSERT INTO part VALUES ('lp1', 'lm1', 'ses_v1db_1', 1777156899470, 1777156899470, ?1)",
            [serde_json::json!({"type": "text", "text": "legacy opencode v1 turn"}).to_string()],
        )
        .unwrap();
    drop(oc_db);

    let index_db = root.join("opencode-db-index.db");
    stdout.clear();
    run_with(
        &[
            "index".into(),
            "--cwd".into(),
            project_dir.display().to_string(),
            "--database".into(),
            index_db.display().to_string(),
            "--opencode-home".into(),
            db_home.display().to_string(),
            "--json".into(),
        ],
        &mut stdout,
    )
    .unwrap();
    let first_db: Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(first_db["indexed"], 2);

    // Second run must skip both unchanged sessions incrementally.
    stdout.clear();
    run_with(
        &[
            "index".into(),
            "--cwd".into(),
            project_dir.display().to_string(),
            "--database".into(),
            index_db.display().to_string(),
            "--opencode-home".into(),
            db_home.display().to_string(),
            "--json".into(),
        ],
        &mut stdout,
    )
    .unwrap();
    let second_db: Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(second_db["indexed"], 0);
    assert_eq!(second_db["unchanged"], 2);

    // Search + context pack reread directly from opencode.db.
    stdout.clear();
    run_with(
        &[
            "search".into(),
            "right-side".into(),
            "--cwd".into(),
            project_dir.display().to_string(),
            "--database".into(),
            index_db.display().to_string(),
            "--harness".into(),
            "opencode".into(),
        ],
        &mut stdout,
    )
    .unwrap();
    let found = String::from_utf8_lossy(&stdout);
    assert!(found.contains("Clay buoy case redesign"));

    stdout.clear();
    run_with(
        &[
            "context".into(),
            "O1".into(),
            "--cwd".into(),
            project_dir.display().to_string(),
            "--database".into(),
            index_db.display().to_string(),
        ],
        &mut stdout,
    )
    .unwrap();
    let pack = String::from_utf8_lossy(&stdout);
    assert!(
        pack.contains("v6 right-side hex vent view") || pack.contains("legacy opencode v1 turn")
    );
    assert!(!pack.contains("REASONING_SKIP"));
}
