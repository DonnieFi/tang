//! Golden 30-query recall benchmark, controlled FTS5 BM25 ranking tests,
//! idempotent shadow FTS5 migration tests, and --sort relevance|recent checks
//! for tang-8ry.2.

use rusqlite::{params, Connection, OpenFlags};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tang::catalog::{open_catalog, recall, sync_project, RecallQuery};
use tang::cli::run_with;
use tang::discovery::{recall_index_sorted, search_project, DiscoveryQuery, SortMode};
use tang::index_store::{
    compute_capsule_fingerprint, ensure_project_search, open_project_database, sync_session_fts,
};
use tang::titles::{clear_title, set_title};

const FIXTURE_JSON: &str = include_str!("fixtures/golden_recall_30.json");

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "tang-bench-{name}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn seed_golden_db(db_path: &Path, fixture: &Value) -> HashMap<String, String> {
    let db = open_project_database(db_path).unwrap();
    let now = "2026-10-01T00:00:00Z";
    for room in fixture["rooms"].as_array().unwrap() {
        db.execute(
            "INSERT INTO rooms(name, description, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3)",
            params![
                room["name"].as_str().unwrap(),
                room["description"].as_str().unwrap(),
                now
            ],
        )
        .unwrap();
    }

    let mut project_by_id = HashMap::new();
    for session in fixture["sessions"].as_array().unwrap() {
        let source_id = session["source_id"].as_str().unwrap();
        let project_key = session["project_key"].as_str().unwrap();
        let canonical_wing = session["canonical_wing"].as_str().unwrap();
        let project_hint = session["project_hint"].as_str().unwrap();
        let adapter = session["adapter"].as_str().unwrap();
        let native_id = session["native_id"].as_str().unwrap();
        let handle = session["handle"].as_str().unwrap();
        let title = session["title"].as_str().unwrap();
        let custom_title = session["custom_title"].as_str();
        let updated_at = session["updated_at"].as_str().unwrap();
        let health = session["health"].as_str().unwrap();
        let search_text = session["search_text"].as_str().unwrap();

        project_by_id.insert(source_id.to_string(), project_key.to_string());

        let content_json = serde_json::json!({
            "display_name": title,
            "excerpts": [{ "role": "user", "text": search_text }],
            "harness": adapter,
            "schema_version": 1,
            "source_title": title,
        })
        .to_string();
        let fp = compute_capsule_fingerprint(&content_json, search_text);

        db.execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, ?2, ?3, 'fixture', ?4, ?4, 'sha256', ?5, ?6, ?7, ?7, ?8, ?9, 1, ?10, ?11, ?12)",
            params![
                source_id,
                project_key,
                adapter,
                native_id,
                fp,
                project_hint,
                updated_at,
                health,
                now,
                handle,
                custom_title.unwrap_or(title),
                canonical_wing,
            ],
        )
        .unwrap();

        db.execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7)",
            params![
                source_id,
                project_key,
                content_json,
                search_text,
                fp,
                content_json.len() as i64,
                updated_at,
            ],
        )
        .unwrap();

        db.execute(
            "INSERT INTO session_tags(source_id, tag) VALUES (?1, ?2)",
            params![source_id, canonical_wing],
        )
        .unwrap();

        if let Some(override_title) = custom_title {
            db.execute(
                "INSERT INTO session_overrides(
                    source_id, project_key, custom_title, previous_title, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![source_id, project_key, override_title, title, updated_at],
            )
            .unwrap();
        }

        for label in session["labels"].as_array().unwrap() {
            db.execute(
                "INSERT INTO session_labels(source_id, label, created_at)
                 VALUES (?1, ?2, ?3)",
                params![source_id, label.as_str().unwrap(), now],
            )
            .unwrap();
        }

        for room in session["rooms"].as_array().unwrap() {
            db.execute(
                "INSERT INTO room_members(room_name, source_id, added_at)
                 VALUES (?1, ?2, ?3)",
                params![room.as_str().unwrap(), source_id, now],
            )
            .unwrap();
        }

        sync_session_fts(&db, source_id).unwrap();
    }
    project_by_id
}

#[derive(Default)]
struct BucketStats {
    total: usize,
    positive: usize,
    hits_at_5: usize,
    wrong_project_hits: usize,
    negative_total: usize,
    negative_fps: usize,
    forbidden_hits: usize,
}

fn percentile(sorted_ms: &[f64], p: f64) -> f64 {
    if sorted_ms.is_empty() {
        return 0.0;
    }
    let idx = ((sorted_ms.len() as f64) * p).ceil().max(1.0) as usize - 1;
    sorted_ms[idx.min(sorted_ms.len() - 1)]
}

#[test]
fn golden_30_query_benchmark_metrics_and_invariants() {
    let fixture: Value = serde_json::from_str(FIXTURE_JSON).unwrap();
    let queries = fixture["queries"].as_array().unwrap();
    assert_eq!(
        queries.len(),
        30,
        "golden benchmark must contain 30 queries"
    );

    let mut category_counts: BTreeMap<&str, usize> = BTreeMap::new();
    let mut split_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for q in queries {
        *category_counts
            .entry(q["category"].as_str().unwrap())
            .or_default() += 1;
        *split_counts
            .entry(q["split"].as_str().unwrap())
            .or_default() += 1;
        assert!(q.get("expected_ids").unwrap().is_array());
        assert!(q.get("forbidden_ids").unwrap().is_array());
    }
    assert_eq!(category_counts.get("exact_lookup"), Some(&10));
    assert_eq!(category_counts.get("paraphrase"), Some(&10));
    assert_eq!(category_counts.get("superseded_decision"), Some(&5));
    assert_eq!(category_counts.get("negative_control"), Some(&5));
    assert!(split_counts.get("tuning").copied().unwrap_or(0) > 0);
    assert!(split_counts.get("held_out").copied().unwrap_or(0) > 0);

    let scratch = Scratch::new("golden-30");
    let db_path = scratch.path().join("index.db");
    let project_by_id = seed_golden_db(&db_path, &fixture);

    let mut overall = BucketStats::default();
    let mut by_split: BTreeMap<String, BucketStats> = BTreeMap::new();
    let mut by_category: BTreeMap<String, BucketStats> = BTreeMap::new();
    let mut cold_latencies_ms: Vec<f64> = Vec::with_capacity(queries.len());

    for q in queries {
        let id = q["id"].as_str().unwrap();
        let split = q["split"].as_str().unwrap();
        let category = q["category"].as_str().unwrap();
        let text = q["query"].as_str().unwrap();
        let sort_str = q["sort"].as_str().unwrap_or("relevance");
        let sort_mode = SortMode::parse(sort_str).unwrap();
        let expected_project = q["expected_project_key"].as_str();
        let expected_ids: Vec<&str> = q["expected_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let forbidden_ids: HashSet<&str> = q["forbidden_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();

        // Measure genuine cold-start query latency on a fresh readonly connection.
        let started = Instant::now();
        let ro_db =
            Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let rows = search_project(
            &ro_db,
            None,
            &DiscoveryQuery {
                text: Some(text),
                harness: None,
                directory: None,
                include_unavailable: false,
                limit: 5,
                sort: Some(sort_str),
            },
        )
        .unwrap_or_else(|e| panic!("query {id} ({text}) failed: {} {}", e.code, e.message));
        let elapsed_ms = started.elapsed().as_secs_f64() * 1_000.0;
        cold_latencies_ms.push(elapsed_ms);

        // Verify recall_index_sorted returns identical ordering on the same DB.
        let recall_rows = recall_index_sorted(&ro_db, text, 5, sort_mode).unwrap();
        let row_ids: Vec<&str> = rows.iter().map(|r| r.source_id.as_str()).collect();
        let recall_ids: Vec<&str> = recall_rows.iter().map(|r| r.source_id.as_str()).collect();
        assert_eq!(
            row_ids, recall_ids,
            "search_project and recall_index_sorted diverged on {id}"
        );

        let forbidden_count = row_ids
            .iter()
            .filter(|sid| forbidden_ids.contains(**sid))
            .count();
        assert_eq!(
            forbidden_count, 0,
            "query {id} ({text}) returned forbidden id(s): {row_ids:?}"
        );

        let wrong_project_count = if let Some(exp_proj) = expected_project {
            row_ids
                .iter()
                .filter(|sid| {
                    project_by_id
                        .get(**sid)
                        .is_some_and(|proj| proj != exp_proj)
                })
                .count()
        } else {
            0
        };

        let is_negative = category == "negative_control";
        let hit_at_5 = !is_negative && expected_ids.iter().any(|exp| row_ids.contains(exp));
        let neg_fp = is_negative && !row_ids.is_empty();

        // Category-specific invariants:
        if category == "exact_lookup" {
            assert!(
                hit_at_5,
                "exact_lookup {id} ({text}) missed expected {expected_ids:?}; got {row_ids:?}"
            );
            if id == "q02" {
                assert_eq!(
                    row_ids.first().copied(),
                    Some("claude:fixture:helios-02"),
                    "title match for zero-copy must outrank body-only mention"
                );
            }
        } else if category == "superseded_decision" {
            assert!(
                hit_at_5,
                "superseded_decision {id} ({text}) missed expected {expected_ids:?}; got {row_ids:?}"
            );
            assert_eq!(
                row_ids.first().copied(),
                expected_ids.first().copied(),
                "superseded_decision {id} under --sort recent must rank superseding session #1; got {row_ids:?}"
            );
            if let Some(superseded) = q.get("superseded_ids").and_then(Value::as_array) {
                for old in superseded {
                    let old_id = old.as_str().unwrap();
                    let new_pos = row_ids.iter().position(|r| *r == expected_ids[0]).unwrap();
                    if let Some(old_pos) = row_ids.iter().position(|r| *r == old_id) {
                        assert!(
                            new_pos < old_pos,
                            "{id}: superseding session {} must rank before superseded {}",
                            expected_ids[0],
                            old_id
                        );
                    }
                }
            }
        } else if is_negative {
            assert!(
                row_ids.is_empty(),
                "negative_control {id} ({text}) produced false positive(s): {row_ids:?}"
            );
        }

        for stats in [
            &mut overall,
            by_split.entry(split.to_string()).or_default(),
            by_category.entry(category.to_string()).or_default(),
        ] {
            stats.total += 1;
            stats.wrong_project_hits += wrong_project_count;
            stats.forbidden_hits += forbidden_count;
            if is_negative {
                stats.negative_total += 1;
                if neg_fp {
                    stats.negative_fps += 1;
                }
            } else {
                stats.positive += 1;
                if hit_at_5 {
                    stats.hits_at_5 += 1;
                }
            }
        }
    }

    cold_latencies_ms.sort_by(|a, b| a.total_cmp(b));
    let p50_ms = percentile(&cold_latencies_ms, 0.50);
    let p95_ms = percentile(&cold_latencies_ms, 0.95);

    println!("=== Golden 30-Query FTS5 Benchmark Summary (tang-8ry.2) ===");
    println!(
        "Overall: Hit@5 = {}/{} ({:.1}%), wrong_project_hits = {}, neg_control_fps = {}/{}, forbidden_hits = {}, cold_p50 = {:.2}ms, cold_p95 = {:.2}ms",
        overall.hits_at_5,
        overall.positive,
        (overall.hits_at_5 as f64 / overall.positive as f64) * 100.0,
        overall.wrong_project_hits,
        overall.negative_fps,
        overall.negative_total,
        overall.forbidden_hits,
        p50_ms,
        p95_ms,
    );
    for (split, s) in &by_split {
        println!(
            "  split={split:<8}: Hit@5 = {}/{} ({:.1}%), wrong_project = {}, neg_fps = {}/{}",
            s.hits_at_5,
            s.positive,
            if s.positive > 0 {
                (s.hits_at_5 as f64 / s.positive as f64) * 100.0
            } else {
                0.0
            },
            s.wrong_project_hits,
            s.negative_fps,
            s.negative_total,
        );
    }
    for (cat, s) in &by_category {
        if s.positive > 0 {
            println!(
                "  cat={cat:<20}: Hit@5 = {}/{} ({:.1}%), wrong_project = {}",
                s.hits_at_5,
                s.positive,
                (s.hits_at_5 as f64 / s.positive as f64) * 100.0,
                s.wrong_project_hits,
            );
        } else {
            println!(
                "  cat={cat:<20}: FPs = {}/{}",
                s.negative_fps, s.negative_total,
            );
        }
    }

    assert_eq!(overall.negative_fps, 0);
    assert_eq!(overall.forbidden_hits, 0);
    assert_eq!(overall.wrong_project_hits, 0);
    assert_eq!(by_category["exact_lookup"].hits_at_5, 10);
    assert_eq!(by_category["superseded_decision"].hits_at_5, 5);
    assert!(
        p95_ms < 50.0,
        "cold-start p95 latency unexpectedly high: {p95_ms:.2}ms"
    );
}

#[test]
fn controlled_ranking_weights_and_deterministic_tie_breakers() {
    let scratch = Scratch::new("ranking");
    let db_path = scratch.path().join("index.db");
    let db = open_project_database(&db_path).unwrap();
    let now = "2026-10-01T00:00:00Z";

    db.execute(
        "INSERT INTO rooms(name, description, created_at, updated_at)
         VALUES ('zephyr', 'Controlled ranking room', ?1, ?1)",
        [now],
    )
    .unwrap();

    // 4 controlled documents with equal token lengths so BM25 weights
    // (title=5.0 > labels=3.0 > project=2.0 > body=1.0) strictly govern relevance
    // even though recency is inverted (body is newest, title is oldest).
    let rows = [
        (
            "codex:ctrl:title",
            "C1",
            "git:sha256:alpha",
            "/workspace/alpha",
            "zephyr alpha",
            "alpha beta gamma delta",
            "2026-01-01T00:00:00Z",
            false,
        ),
        (
            "codex:ctrl:label",
            "C2",
            "git:sha256:beta",
            "/workspace/beta",
            "beta alpha",
            "alpha beta gamma delta",
            "2026-01-02T00:00:00Z",
            true,
        ),
        (
            "codex:ctrl:project",
            "C3",
            "git:sha256:zephyr",
            "/workspace/zephyr",
            "gamma alpha",
            "alpha beta gamma delta",
            "2026-01-03T00:00:00Z",
            false,
        ),
        (
            "codex:ctrl:body",
            "C4",
            "git:sha256:delta",
            "/workspace/delta",
            "delta alpha",
            "zephyr beta gamma delta",
            "2026-01-04T00:00:00Z",
            false,
        ),
    ];

    for (sid, handle, pkey, wing, title, body, updated_at, in_room) in rows {
        let content_json = r#"{"schema_version":1,"excerpts":[]}"#;
        let fp = compute_capsule_fingerprint(content_json, body);
        db.execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, ?2, 'codex', 'ctrl', ?1, ?1, 'sha256', ?3, ?4, ?5, ?5, 'complete', ?6, 1, ?7, ?8, ?4)",
            params![sid, pkey, fp, wing, updated_at, now, handle, title],
        )
        .unwrap();
        db.execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7)",
            params![
                sid,
                pkey,
                content_json,
                body,
                fp,
                content_json.len() as i64,
                updated_at
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO session_tags(source_id, tag) VALUES (?1, ?2)",
            params![sid, wing],
        )
        .unwrap();
        if in_room {
            db.execute(
                "INSERT INTO room_members(room_name, source_id, added_at)
                 VALUES ('zephyr', ?1, ?2)",
                params![sid, now],
            )
            .unwrap();
        }
        sync_session_fts(&db, sid).unwrap();
    }

    let rel = search_project(
        &db,
        None,
        &DiscoveryQuery {
            text: Some("zephyr"),
            harness: None,
            directory: None,
            include_unavailable: false,
            limit: 10,
            sort: Some("relevance"),
        },
    )
    .unwrap();
    let rel_ids: Vec<&str> = rel.iter().map(|r| r.source_id.as_str()).collect();
    assert_eq!(
        rel_ids,
        vec![
            "codex:ctrl:title",
            "codex:ctrl:label",
            "codex:ctrl:project",
            "codex:ctrl:body",
        ],
        "weighted BM25 must rank title (5.0) > labels (3.0) > project (2.0) > body (1.0)"
    );

    let recent = search_project(
        &db,
        None,
        &DiscoveryQuery {
            text: Some("zephyr"),
            harness: None,
            directory: None,
            include_unavailable: false,
            limit: 10,
            sort: Some("recent"),
        },
    )
    .unwrap();
    let recent_ids: Vec<&str> = recent.iter().map(|r| r.source_id.as_str()).collect();
    assert_eq!(
        recent_ids,
        vec![
            "codex:ctrl:body",
            "codex:ctrl:project",
            "codex:ctrl:label",
            "codex:ctrl:title",
        ],
        "--sort recent must order strictly by updated_at DESC"
    );

    // Deterministic tie-breaking: identical BM25 text -> updated_at DESC -> source_id ASC.
    for (sid, handle, updated_at) in [
        ("codex:tie:b", "C10", "2026-03-01T00:00:00Z"),
        ("codex:tie:a", "C11", "2026-03-01T00:00:00Z"),
        ("codex:tie:c", "C12", "2026-03-05T00:00:00Z"),
    ] {
        let content_json = r#"{"schema_version":1,"excerpts":[]}"#;
        let body = "quasar identical tiebreak body";
        let fp = compute_capsule_fingerprint(content_json, body);
        db.execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, 'git:sha256:tie', 'codex', 'tie', ?1, ?1, 'sha256', ?2, '/workspace/tie', ?3, ?3, 'complete', ?4, 1, ?5, 'Quasar', '/workspace/tie')",
            params![sid, fp, updated_at, now, handle],
        )
        .unwrap();
        db.execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, 'git:sha256:tie', 1, ?2, ?3, ?4, ?5, ?6)",
            params![
                sid,
                content_json,
                body,
                fp,
                content_json.len() as i64,
                updated_at
            ],
        )
        .unwrap();
        sync_session_fts(&db, sid).unwrap();
    }

    let tied_rel = search_project(
        &db,
        None,
        &DiscoveryQuery {
            text: Some("quasar"),
            harness: None,
            directory: None,
            include_unavailable: false,
            limit: 10,
            sort: None,
        },
    )
    .unwrap();
    assert_eq!(
        tied_rel
            .iter()
            .map(|r| r.source_id.as_str())
            .collect::<Vec<_>>(),
        vec!["codex:tie:c", "codex:tie:a", "codex:tie:b"]
    );

    // Recent-mode timestamp tie-breaker: same updated_at -> weighted bm25 ASC -> source_id ASC.
    for (sid, handle, title, body) in [
        ("codex:rtie:body", "C20", "Plain note", "solstice details"),
        ("codex:rtie:title", "C21", "Solstice plan", "plain details"),
    ] {
        let content_json = r#"{"schema_version":1,"excerpts":[]}"#;
        let fp = compute_capsule_fingerprint(content_json, body);
        db.execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, 'git:sha256:rtie', 'codex', 'rtie', ?1, ?1, 'sha256', ?2, '/workspace/rtie', '2026-04-01T00:00:00Z', '2026-04-01T00:00:00Z', 'complete', ?3, 1, ?4, ?5, '/workspace/rtie')",
            params![sid, fp, now, handle, title],
        )
        .unwrap();
        db.execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, 'git:sha256:rtie', 1, ?2, ?3, ?4, ?5, '2026-04-01T00:00:00Z')",
            params![sid, content_json, body, fp, content_json.len() as i64],
        )
        .unwrap();
        sync_session_fts(&db, sid).unwrap();
    }

    let recent_tied = search_project(
        &db,
        None,
        &DiscoveryQuery {
            text: Some("solstice"),
            harness: None,
            directory: None,
            include_unavailable: false,
            limit: 10,
            sort: Some("recent"),
        },
    )
    .unwrap();
    assert_eq!(
        recent_tied
            .iter()
            .map(|r| r.source_id.as_str())
            .collect::<Vec<_>>(),
        vec!["codex:rtie:title", "codex:rtie:body"]
    );
}

#[test]
fn shadow_fts5_migration_is_idempotent_and_readonly_legacy_safe() {
    let scratch = Scratch::new("legacy-migration");
    let db_path = scratch.path().join("legacy_index.db");

    // Seed a realistic legacy v9 database with 3-column capsules_fts.
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "PRAGMA user_version = 9;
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
                canonical_wing TEXT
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
             CREATE TABLE session_overrides (
                source_id TEXT PRIMARY KEY,
                project_key TEXT NOT NULL,
                custom_title TEXT,
                previous_title TEXT,
                updated_at TEXT NOT NULL
             );
             CREATE TABLE session_tags (
                source_id TEXT NOT NULL,
                tag TEXT NOT NULL,
                PRIMARY KEY(source_id, tag)
             );
             CREATE VIRTUAL TABLE capsules_fts USING fts5(
                source_id UNINDEXED,
                project_key UNINDEXED,
                search_text,
                tokenize = 'porter unicode61'
             );",
        )
        .unwrap();

        conn.execute(
            "INSERT INTO sessions VALUES (
                'codex:legacy:1', 'proj-legacy', 'codex', 'legacy', '1', 'loc',
                'sha256', 'fp1', '/workspace/cobalt-legacy', '2026-05-01T00:00:00Z',
                '2026-05-01T00:00:00Z', 'complete', '2026-05-01T00:00:00Z', 1, 'C1',
                'Original legacy title', '/workspace/cobalt-legacy'
             )",
            [],
        )
        .unwrap();
        conn.execute(
            r#"INSERT INTO capsules VALUES (
                'codex:legacy:1', 'proj-legacy', 1, '{"excerpts":[]}',
                'legacy body lighthouse token', '', 16, '2026-05-01T00:00:00Z'
             )"#,
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_overrides VALUES (
                'codex:legacy:1', 'proj-legacy', 'Pinned Custom Beacon',
                'Original legacy title', '2026-05-02T00:00:00Z'
             )",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_tags VALUES ('codex:legacy:1', '/workspace/cobalt-legacy')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_tags VALUES ('codex:legacy:1', 'priority-tag')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO capsules_fts(source_id, project_key, search_text)
             VALUES ('codex:legacy:1', 'proj-legacy', 'legacy body lighthouse token')",
            [],
        )
        .unwrap();
    }

    // 1. Readonly access against legacy 3-column DB must succeed gracefully.
    {
        let ro = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let hits = search_project(
            &ro,
            Some("proj-legacy"),
            &DiscoveryQuery {
                text: Some("lighthouse"),
                harness: None,
                directory: None,
                include_unavailable: false,
                limit: 10,
                sort: Some("relevance"),
            },
        )
        .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Pinned Custom Beacon");
        assert!(hits[0]
            .snippet
            .as_deref()
            .unwrap_or("")
            .contains("lighthouse"));

        let recalled = recall_index_sorted(&ro, "lighthouse", 10, SortMode::Recent).unwrap();
        assert_eq!(recalled.len(), 1);
        assert_eq!(recalled[0].source_id, "codex:legacy:1");
    }

    // 2. First open_project_database performs the shadow FTS5 rebuild and bumps user_version -> 10.
    {
        let db = open_project_database(&db_path).unwrap();
        let version: i64 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 10);

        let mut stmt = db.prepare("PRAGMA table_info(capsules_fts)").unwrap();
        let cols: Vec<String> = stmt
            .query_map([], |row| row.get(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            cols,
            vec![
                "source_id",
                "project_key",
                "title",
                "labels",
                "project",
                "search_text",
            ]
        );
        drop(stmt);

        let leftover_v2: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'capsules_fts_v2'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(leftover_v2, 0);

        // Verify Tang 2.1 single-owner tables were created cleanly.
        for table in ["rooms", "room_members", "wiki_refs", "capsule_embeddings"] {
            let exists: i64 = db
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(exists, 1, "expected table {table} in index.db");
        }

        // Custom title, non-path tag, project wing, and body are all searchable!
        for term in ["Beacon", "priority-tag", "cobalt-legacy", "lighthouse"] {
            let hits = search_project(
                &db,
                Some("proj-legacy"),
                &DiscoveryQuery {
                    text: Some(term),
                    harness: None,
                    directory: None,
                    include_unavailable: false,
                    limit: 10,
                    sort: None,
                },
            )
            .unwrap();
            assert_eq!(hits.len(), 1, "expected migrated FTS to match '{term}'");
            assert_eq!(hits[0].source_id, "codex:legacy:1");
        }
    }

    // 3. Second open_project_database + ensure_project_search is completely idempotent.
    {
        let db = open_project_database(&db_path).unwrap();
        ensure_project_search(&db).unwrap();
        let count: i64 = db
            .query_row("SELECT COUNT(*) FROM capsules_fts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }
}

#[test]
fn title_and_room_sync_and_cli_sort_flags_and_validation() {
    let scratch = Scratch::new("sync-and-cli");
    let project_dir = scratch.path().join("repo");
    fs::create_dir_all(&project_dir).unwrap();
    let project = tang::project::resolve_project(&project_dir).unwrap();
    let db_path = scratch.path().join("index.db");
    let now = "2026-10-01T00:00:00Z";

    let mut db = open_project_database(&db_path).unwrap();
    db.execute(
        "INSERT INTO rooms(name, description, created_at, updated_at)
         VALUES ('fjord-bundle', 'Cross-project travel room', ?1, ?1)",
        [now],
    )
    .unwrap();

    for (sid, handle, title, body, updated_at) in [
        (
            "codex:cli:old",
            "C1",
            "Aurora engine notes",
            "aurora scheduler baseline",
            "2026-01-01T00:00:00Z",
        ),
        (
            "codex:cli:new",
            "C2",
            "Weekly log",
            "reviewed aurora scheduler yesterday",
            "2026-09-01T00:00:00Z",
        ),
    ] {
        let content_json = r#"{"schema_version":1,"excerpts":[]}"#;
        let fp = compute_capsule_fingerprint(content_json, body);
        db.execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, ?2, 'codex', 'cli', ?1, ?1, 'sha256', ?3, ?4, ?5, ?5, 'complete', ?6, 1, ?7, ?8, ?4)",
            params![
                sid,
                project.key,
                fp,
                project_dir.to_string_lossy().to_string(),
                updated_at,
                now,
                handle,
                title
            ],
        )
        .unwrap();
        db.execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7)",
            params![
                sid,
                project.key,
                content_json,
                body,
                fp,
                content_json.len() as i64,
                updated_at
            ],
        )
        .unwrap();
        sync_session_fts(&db, sid).unwrap();
    }

    // Custom title updates must sync FTS5 immediately on set and clear.
    set_title(&mut db, &project.key, "C1", "Hyperion Telemetry Core").unwrap();
    let custom_hits = search_project(
        &db,
        Some(&project.key),
        &DiscoveryQuery {
            text: Some("Hyperion"),
            harness: None,
            directory: None,
            include_unavailable: false,
            limit: 10,
            sort: None,
        },
    )
    .unwrap();
    assert_eq!(custom_hits.len(), 1);
    assert_eq!(custom_hits[0].source_id, "codex:cli:old");

    clear_title(&mut db, &project.key, "C1").unwrap();
    let cleared_hits = search_project(
        &db,
        Some(&project.key),
        &DiscoveryQuery {
            text: Some("Hyperion"),
            harness: None,
            directory: None,
            include_unavailable: false,
            limit: 10,
            sort: None,
        },
    )
    .unwrap();
    assert!(cleared_hits.is_empty());

    // Room membership update + sync_session_fts makes Room name searchable in labels column.
    db.execute(
        "INSERT INTO room_members(room_name, source_id, added_at)
         VALUES ('fjord-bundle', 'codex:cli:old', ?1)",
        [now],
    )
    .unwrap();
    sync_session_fts(&db, "codex:cli:old").unwrap();
    let room_hits = recall_index_sorted(&db, "fjord-bundle", 10, SortMode::Relevance).unwrap();
    assert_eq!(room_hits.len(), 1);
    assert_eq!(room_hits[0].source_id, "codex:cli:old");

    // Verify invalid sort rejected in library APIs with error code "invalid-sort".
    let err = search_project(
        &db,
        Some(&project.key),
        &DiscoveryQuery {
            text: Some("aurora"),
            harness: None,
            directory: None,
            include_unavailable: false,
            limit: 10,
            sort: Some("alphabetical"),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, "invalid-sort");

    // Verify catalog::recall --sort and invalid-sort too.
    let catalog_path = scratch.path().join("catalog.db");
    let mut catalog = open_catalog(&catalog_path).unwrap();
    sync_project(
        &mut catalog,
        &db,
        &project.key,
        &project.display_name,
        &db_path,
        now,
    )
    .unwrap();
    let cat_err = recall(
        &catalog,
        &RecallQuery {
            text: Some("aurora"),
            label: None,
            category: None,
            harness: None,
            limit: 10,
            include_unavailable: false,
            sort: Some("bogus"),
        },
    )
    .unwrap_err();
    assert_eq!(cat_err.code, "invalid-sort");

    let cat_recent = recall(
        &catalog,
        &RecallQuery {
            text: Some("aurora"),
            label: None,
            category: None,
            harness: None,
            limit: 10,
            include_unavailable: false,
            sort: Some("recent"),
        },
    )
    .unwrap();
    assert_eq!(cat_recent.len(), 2);
    assert_eq!(cat_recent[0].source_id, "codex:cli:new");
    drop(catalog);
    drop(db);

    // Verify CLI search & recall with --sort relevance|recent and invalid --sort.
    let run = |args: &[&str]| -> Result<String, tang::TangError> {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        let mut out = Vec::new();
        run_with(&owned, &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    };
    let cwd_arg = project_dir.to_string_lossy().to_string();
    let db_arg = db_path.to_string_lossy().to_string();

    let search_rel: Value = serde_json::from_str(
        &run(&[
            "search",
            "aurora",
            "--cwd",
            &cwd_arg,
            "--database",
            &db_arg,
            "--sort",
            "relevance",
            "--json",
        ])
        .unwrap(),
    )
    .unwrap();
    assert_eq!(search_rel["results"][0]["source_id"], "codex:cli:old");

    let search_rec: Value = serde_json::from_str(
        &run(&[
            "search",
            "aurora",
            "--cwd",
            &cwd_arg,
            "--database",
            &db_arg,
            "--sort",
            "recent",
            "--json",
        ])
        .unwrap(),
    )
    .unwrap();
    assert_eq!(search_rec["results"][0]["source_id"], "codex:cli:new");

    let recall_rec: Value = serde_json::from_str(
        &run(&[
            "recall",
            "aurora",
            "--database",
            &db_arg,
            "--sort",
            "recent",
            "--json",
        ])
        .unwrap(),
    )
    .unwrap();
    assert_eq!(recall_rec["results"][0]["source_id"], "codex:cli:new");

    let cli_err = run(&[
        "recall",
        "aurora",
        "--database",
        &db_arg,
        "--sort",
        "oldest",
    ])
    .unwrap_err();
    assert_eq!(cli_err.code, "invalid-sort");
}
