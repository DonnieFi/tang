//! Opt-in embeddings, room suggestions, and hybrid recall for tang-8ry.5.
//!
//! The cargo tests load `golden_embeddings_nomic.json` and never call Ollama.
//! Fusion constants are checked against a tuning-split objective. Held-out
//! queries are evaluated only after those constants are frozen.

use rusqlite::{params, Connection};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tang::cli::run_with;
use tang::discovery::{recall_index_sorted, SortMode};
use tang::embed::{
    cosine_shortlist_unit, decode_f32_le, document_embed_text, embed_fingerprint, encode_f32_le,
    has_current_embeddings, hybrid_recall, hybrid_recall_with_query_vector,
    parse_loopback_endpoint, query_embed_text, reciprocal_rank_fusion, render_suggest,
    resolve_display_title, suggest_rooms, suggest_rooms_with_options, validate_embedding,
    FusionParams, OllamaEmbedder, RoomSuggestOptions, TextEmbedder, CLUSTER_MIN_COSINE,
    COSINE_FLOOR, DEFAULT_EMBED_MODEL, DRIFT_MAX_COSINE, FTS_CANDIDATE_BUDGET, RRF_K,
    SUGGEST_MIN_COSINE, VEC_CANDIDATE_BUDGET,
};
use tang::error::TangError;
use tang::index_store::{compute_capsule_fingerprint, open_project_database, sync_session_fts};
use tang::titles::{clear_title, set_title};

const FIXTURE_JSON: &str = include_str!("fixtures/golden_recall_30.json");
const EMBEDDINGS_JSON: &str = include_str!("fixtures/golden_embeddings_nomic.json");

/// Every tuning-split query. Held-out ids must not appear here.
const TUNING_IDS: &[&str] = &[
    "q01", "q02", "q03", "q04", "q05", "q11", "q12", "q13", "q14", "q15", "q21", "q22", "q26",
    "q27",
];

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
            "tang-embed-{name}-{}-{nanos}-{seq}",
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

struct ScriptedEmbedder<F>(F);

impl<F> TextEmbedder for ScriptedEmbedder<F>
where
    F: Fn(&[String]) -> tang::Result<Vec<Vec<f32>>>,
{
    fn embed_batch(&self, texts: &[String]) -> tang::Result<Vec<Vec<f32>>> {
        (self.0)(texts)
    }
}

fn sha256_hex(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn percentile(sorted_ms: &[f64], p: f64) -> f64 {
    if sorted_ms.is_empty() {
        return 0.0;
    }
    let idx = ((sorted_ms.len() as f64) * p).ceil().max(1.0) as usize - 1;
    sorted_ms[idx.min(sorted_ms.len() - 1)]
}

fn fixture() -> Value {
    serde_json::from_str(FIXTURE_JSON).unwrap()
}

fn sidecar() -> Value {
    serde_json::from_str(EMBEDDINGS_JSON).unwrap()
}

fn seed_golden_db(db_path: &Path, fixture: &Value) {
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
                "INSERT INTO session_labels(source_id, label, created_at) VALUES (?1, ?2, ?3)",
                params![source_id, label.as_str().unwrap(), now],
            )
            .unwrap();
        }
        for room in session["rooms"].as_array().unwrap() {
            db.execute(
                "INSERT INTO room_members(room_name, source_id, added_at) VALUES (?1, ?2, ?3)",
                params![room.as_str().unwrap(), source_id, now],
            )
            .unwrap();
        }
        sync_session_fts(&db, source_id).unwrap();
    }
}

fn current_embed_fp(conn: &Connection, source_id: &str) -> String {
    let (custom, title, search_text, capsule_fp): (
        Option<String>,
        Option<String>,
        String,
        String,
    ) = conn
        .query_row(
            "SELECT o.custom_title, s.title, COALESCE(c.search_text, ''), COALESCE(c.capsule_fingerprint, '')
             FROM capsules AS c
             LEFT JOIN sessions AS s ON s.source_id = c.source_id
             LEFT JOIN session_overrides AS o
                ON o.source_id = c.source_id AND o.project_key = c.project_key
             WHERE c.source_id = ?1",
            [source_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    let display = resolve_display_title(custom.as_deref(), title.as_deref().unwrap_or(""));
    embed_fingerprint(&capsule_fp, &document_embed_text(&display, &search_text))
}

fn install_sidecar(conn: &Connection, sidecar: &Value) {
    let model = sidecar["model"].as_str().unwrap();
    let dims = sidecar["dims"].as_u64().unwrap() as usize;
    assert_eq!(model, DEFAULT_EMBED_MODEL);
    assert_eq!(dims, 768);
    let sessions = sidecar["sessions"].as_object().unwrap();
    for (source_id, vector) in sessions {
        let fp = current_embed_fp(conn, source_id);
        let values = json_f32(vector);
        assert_eq!(values.len(), dims, "{source_id}");
        let blob = encode_f32_le(&values).unwrap();
        conn.execute(
            "INSERT INTO capsule_embeddings(
                source_id, model, dims, capsule_fingerprint, vec, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, '2026-10-01T00:00:00Z')",
            params![source_id, model, dims as i64, fp, blob],
        )
        .unwrap();
    }
}

fn json_f32(value: &Value) -> Vec<f32> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|number| number.as_f64().unwrap() as f32)
        .collect()
}

fn unit(values: &[f32]) -> Vec<f32> {
    let mut norm_sq = 0.0f32;
    for value in values {
        norm_sq += value * value;
    }
    let scale = 1.0 / norm_sq.sqrt();
    values.iter().map(|value| value * scale).collect()
}

fn dot(left: &[f32], right: &[f32]) -> f32 {
    let mut acc = 0.0f32;
    for index in 0..left.len() {
        acc += left[index] * right[index];
    }
    acc
}

#[derive(Clone)]
struct TuneQuery {
    id: String,
    category: String,
    expected: Vec<String>,
    forbidden: Vec<String>,
    fts_ids: Vec<String>,
    cosines: Vec<(String, f32)>,
}

struct TuneChoice {
    paraphrase: usize,
    exact: usize,
    superseded: usize,
    floor: f32,
    vec_budget: usize,
    fts_budget: usize,
    k: f64,
}

fn prepare_tuning(db: &Connection, fixture: &Value, sidecar: &Value) -> Vec<TuneQuery> {
    let mut queries = Vec::new();
    for query in fixture["queries"].as_array().unwrap() {
        let id = query["id"].as_str().unwrap();
        if query["split"].as_str() != Some("tuning") {
            continue;
        }
        let vector = unit(&json_f32(&sidecar["queries"][id]));
        let mut cosines = Vec::new();
        for (source_id, values) in sidecar["sessions"].as_object().unwrap() {
            cosines.push((source_id.clone(), dot(&vector, &unit(&json_f32(values)))));
        }
        cosines.sort_by(|left, right| {
            right
                .1
                .total_cmp(&left.1)
                .then_with(|| left.0.cmp(&right.0))
        });
        let text = query["query"].as_str().unwrap();
        let fts = recall_index_sorted(db, text, 30, SortMode::Relevance).unwrap();
        queries.push(TuneQuery {
            id: id.to_string(),
            category: query["category"].as_str().unwrap().to_string(),
            expected: string_array(&query["expected_ids"]),
            forbidden: string_array(&query["forbidden_ids"]),
            fts_ids: fts.into_iter().map(|hit| hit.source_id).collect(),
            cosines,
        });
    }
    let ids: Vec<&str> = queries.iter().map(|query| query.id.as_str()).collect();
    assert_eq!(
        ids, TUNING_IDS,
        "tuning objective must use every tuning id and nothing else"
    );
    queries
}

fn string_array(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item.as_str().unwrap().to_string())
        .collect()
}

fn evaluate_choice(
    queries: &[TuneQuery],
    choice: &TuneChoice,
) -> (usize, usize, usize, usize, usize) {
    let mut paraphrase = 0usize;
    let mut exact = 0usize;
    let mut superseded = 0usize;
    let mut neg_fp = 0usize;
    let mut forbidden = 0usize;
    for query in queries {
        let fts: Vec<String> = query
            .fts_ids
            .iter()
            .take(choice.fts_budget)
            .cloned()
            .collect();
        let vec_ids: Vec<String> = query
            .cosines
            .iter()
            .filter(|(_, score)| *score >= choice.floor)
            .take(choice.vec_budget)
            .map(|(id, _)| id.clone())
            .collect();
        let fused = reciprocal_rank_fusion(&fts, &vec_ids, choice.k);
        let top: Vec<&str> = fused.iter().take(5).map(|(id, _)| id.as_str()).collect();
        if query.forbidden.iter().any(|id| top.contains(&id.as_str())) {
            forbidden += 1;
        }
        match query.category.as_str() {
            "negative_control" => {
                if !top.is_empty() {
                    neg_fp += 1;
                }
            }
            "paraphrase" => {
                if query.expected.iter().any(|id| top.contains(&id.as_str())) {
                    paraphrase += 1;
                }
            }
            "exact_lookup" => {
                if query.expected.iter().any(|id| top.contains(&id.as_str())) {
                    exact += 1;
                }
            }
            "superseded_decision" => {
                if query.expected.iter().any(|id| top.contains(&id.as_str())) {
                    superseded += 1;
                }
            }
            other => panic!("unexpected category {other}"),
        }
    }
    (paraphrase, exact, superseded, neg_fp, forbidden)
}

fn better(left: &TuneChoice, right: &TuneChoice) -> bool {
    if left.paraphrase != right.paraphrase {
        return left.paraphrase > right.paraphrase;
    }
    if left.exact != right.exact {
        return left.exact > right.exact;
    }
    if left.superseded != right.superseded {
        return left.superseded > right.superseded;
    }
    if left.floor.to_bits() != right.floor.to_bits() {
        return left.floor > right.floor;
    }
    if left.vec_budget != right.vec_budget {
        return left.vec_budget < right.vec_budget;
    }
    if left.fts_budget != right.fts_budget {
        return left.fts_budget < right.fts_budget;
    }
    (left.k - 60.0).abs() < (right.k - 60.0).abs()
}

fn fts_hit_at_5(queries: &[TuneQuery], category: &str) -> (usize, usize) {
    let mut hits = 0usize;
    let mut total = 0usize;
    for query in queries.iter().filter(|query| query.category == category) {
        total += 1;
        let top: Vec<&str> = query.fts_ids.iter().take(5).map(String::as_str).collect();
        if query.expected.iter().any(|id| top.contains(&id.as_str())) {
            hits += 1;
        }
    }
    (hits, total)
}

#[test]
fn sidecar_matches_canonical_embed_text_and_model() {
    let fixture = fixture();
    let sidecar = sidecar();
    assert_eq!(sidecar["model"], "nomic-embed-text");
    assert_eq!(sidecar["dims"], 768);
    let digest = sidecar["digest"].as_str().unwrap();
    assert!(
        digest.starts_with("0a109f422b47"),
        "sidecar digest {digest} does not match nomic-embed-text:latest"
    );
    assert_eq!(
        sidecar["embed_text"],
        "search_document: {display_title}\\n{search_text}"
    );
    assert_eq!(sidecar["query_text"], "search_query: {query}");
    assert_eq!(sidecar["sessions"].as_object().unwrap().len(), 36);
    assert_eq!(sidecar["queries"].as_object().unwrap().len(), 30);
    for session in fixture["sessions"].as_array().unwrap() {
        let source_id = session["source_id"].as_str().unwrap();
        let title = resolve_display_title(
            session["custom_title"].as_str(),
            session["title"].as_str().unwrap(),
        );
        let text = document_embed_text(&title, session["search_text"].as_str().unwrap());
        assert_eq!(
            sidecar["session_sha256"][source_id].as_str().unwrap(),
            sha256_hex(&text),
            "{source_id} embed string drifted from the committed vectors"
        );
        validate_embedding(&json_f32(&sidecar["sessions"][source_id]), Some(768)).unwrap();
    }
    for query in fixture["queries"].as_array().unwrap() {
        let id = query["id"].as_str().unwrap();
        let text = query_embed_text(query["query"].as_str().unwrap());
        assert_eq!(
            sidecar["query_sha256"][id].as_str().unwrap(),
            sha256_hex(&text),
            "{id} query embed string drifted"
        );
    }
}

#[test]
fn frozen_constants_match_tuning_split_objective() {
    let fixture = fixture();
    let sidecar = sidecar();
    let scratch = Scratch::new("tune");
    let db_path = scratch.path().join("index.db");
    seed_golden_db(&db_path, &fixture);
    let db = Connection::open(&db_path).unwrap();
    install_sidecar(&db, &sidecar);
    let queries = prepare_tuning(&db, &fixture, &sidecar);
    let (fts_paraphrase, paraphrase_total) = fts_hit_at_5(&queries, "paraphrase");
    eprintln!("tuning FTS paraphrase Hit@5 = {fts_paraphrase}/{paraphrase_total}");

    let floors = [
        0.30, 0.40, 0.50, 0.55, 0.58, 0.60, 0.62, 0.63, 0.635, 0.64, 0.645,
    ];
    let fts_budgets = [5usize, 10, 15, 20, 30];
    let vec_budgets = [2usize, 5, 10, 15, 20];
    let ks = [10.0f64, 30.0, 60.0];
    let mut best: Option<TuneChoice> = None;
    for floor in floors {
        for vec_budget in vec_budgets {
            for fts_budget in fts_budgets {
                for k in ks {
                    let choice = TuneChoice {
                        paraphrase: 0,
                        exact: 0,
                        superseded: 0,
                        floor,
                        vec_budget,
                        fts_budget,
                        k,
                    };
                    let (paraphrase, exact, superseded, neg_fp, forbidden) =
                        evaluate_choice(&queries, &choice);
                    if neg_fp != 0 || forbidden != 0 {
                        continue;
                    }
                    let choice = TuneChoice {
                        paraphrase,
                        exact,
                        superseded,
                        floor,
                        vec_budget,
                        fts_budget,
                        k,
                    };
                    if best.as_ref().is_none_or(|current| better(&choice, current)) {
                        best = Some(choice);
                    }
                }
            }
        }
    }
    let best = best.expect("no tuning config kept negative controls and forbidden ids clean");
    eprintln!(
        "tuning winner paraphrase {}/{} exact {} superseded {} floor {} vec {} fts {} k {}",
        best.paraphrase,
        paraphrase_total,
        best.exact,
        best.superseded,
        best.floor,
        best.vec_budget,
        best.fts_budget,
        best.k
    );
    assert_eq!(
        best.fts_budget, FTS_CANDIDATE_BUDGET,
        "retune FTS_CANDIDATE_BUDGET to {} from the tuning objective",
        best.fts_budget
    );
    assert_eq!(
        best.vec_budget, VEC_CANDIDATE_BUDGET,
        "retune VEC_CANDIDATE_BUDGET to {} from the tuning objective",
        best.vec_budget
    );
    assert_eq!(
        best.floor.to_bits(),
        COSINE_FLOOR.to_bits(),
        "retune COSINE_FLOOR to {} from the tuning objective",
        best.floor
    );
    assert_eq!(
        best.k.to_bits(),
        RRF_K.to_bits(),
        "retune RRF_K to {} from the tuning objective",
        best.k
    );
    assert!(
        best.paraphrase >= fts_paraphrase,
        "tuning paraphrase hybrid {} regressed below FTS {}",
        best.paraphrase,
        fts_paraphrase
    );
}

#[test]
fn held_out_hybrid_beats_fts_and_blocks_negatives() {
    let fixture = fixture();
    let sidecar = sidecar();
    let scratch = Scratch::new("held");
    let db_path = scratch.path().join("index.db");
    seed_golden_db(&db_path, &fixture);
    let db = Connection::open(&db_path).unwrap();
    install_sidecar(&db, &sidecar);
    let params = FusionParams::default();
    let mut paraphrase_fts = 0usize;
    let mut paraphrase_hybrid = 0usize;
    let mut paraphrase_total = 0usize;
    let mut neg_fp = 0usize;
    let mut neg_total = 0usize;
    let mut forbidden = 0usize;
    let mut latencies = Vec::new();
    let _ = hybrid_recall_with_query_vector(
        &db,
        "warmup",
        &json_f32(&sidecar["queries"]["q01"]),
        5,
        DEFAULT_EMBED_MODEL,
        params,
    );

    for query in fixture["queries"].as_array().unwrap() {
        if query["split"].as_str() != Some("held_out") {
            continue;
        }
        let id = query["id"].as_str().unwrap();
        let text = query["query"].as_str().unwrap();
        let category = query["category"].as_str().unwrap();
        let expected = string_array(&query["expected_ids"]);
        let forbidden_ids: HashSet<String> =
            string_array(&query["forbidden_ids"]).into_iter().collect();
        let vector = json_f32(&sidecar["queries"][id]);
        let started = Instant::now();
        let hybrid =
            hybrid_recall_with_query_vector(&db, text, &vector, 5, DEFAULT_EMBED_MODEL, params)
                .unwrap_or_else(|error| {
                    panic!("{id} hybrid failed: {} {}", error.code, error.message)
                });
        latencies.push(started.elapsed().as_secs_f64() * 1000.0);
        let hybrid_ids: Vec<&str> = hybrid.iter().map(|hit| hit.source_id.as_str()).collect();
        let fts = recall_index_sorted(&db, text, 5, SortMode::Relevance).unwrap();
        let fts_ids: Vec<&str> = fts.iter().map(|hit| hit.source_id.as_str()).collect();
        let forbidden_count = hybrid_ids
            .iter()
            .filter(|source_id| forbidden_ids.contains(**source_id))
            .count();
        assert_eq!(
            forbidden_count, 0,
            "{id} hybrid returned forbidden ids {hybrid_ids:?}"
        );
        forbidden += forbidden_count;
        if category == "negative_control" {
            neg_total += 1;
            if !hybrid_ids.is_empty() {
                neg_fp += 1;
            }
            assert!(
                hybrid_ids.is_empty(),
                "{id} negative control returned {hybrid_ids:?}"
            );
        } else if category == "paraphrase" {
            paraphrase_total += 1;
            if expected.iter().any(|id| fts_ids.contains(&id.as_str())) {
                paraphrase_fts += 1;
            }
            if expected.iter().any(|id| hybrid_ids.contains(&id.as_str())) {
                paraphrase_hybrid += 1;
            }
        }
    }
    latencies.sort_by(|left, right| left.total_cmp(right));
    let p95 = percentile(&latencies, 0.95);
    eprintln!(
        "held-out paraphrase FTS Hit@5 = {paraphrase_fts}/{paraphrase_total}; hybrid Hit@5 = {paraphrase_hybrid}/{paraphrase_total}; negative FP = {neg_fp}/{neg_total}; forbidden = {forbidden}; in-process fusion p95 = {p95:.3}ms"
    );
    assert!(
        paraphrase_hybrid > paraphrase_fts,
        "held-out paraphrase hybrid Hit@5 {paraphrase_hybrid}/{paraphrase_total} is not strictly greater than FTS {paraphrase_fts}/{paraphrase_total}. Do not weaken this assertion or retune on held-out; report the tuning and held-out tables."
    );
    assert_eq!(neg_fp, 0);
    assert_eq!(forbidden, 0);
    assert!(
        p95 < 25.0,
        "golden in-process fusion p95 {p95:.3}ms exceeded 25ms"
    );
}

#[test]
fn synthetic_vector_shortlist_p95_stays_under_50ms() {
    let mut state = 0x1234_5678_9abc_def0u64;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let bits = (state >> 40) as u32;
        (bits as f32) / ((1u32 << 24) as f32) * 2.0 - 1.0
    };
    let dims = 768usize;
    let mut docs = Vec::with_capacity(2_000);
    for index in 0..2_000 {
        let mut raw = Vec::with_capacity(dims);
        for _ in 0..dims {
            raw.push(next());
        }
        docs.push((format!("doc-{index:04}"), unit(&raw)));
    }
    let mut query_raw = Vec::with_capacity(dims);
    for _ in 0..dims {
        query_raw.push(next());
    }
    let query = unit(&query_raw);
    let fts: Vec<String> = (0..50).map(|index| format!("doc-{index:04}")).collect();
    let _ = cosine_shortlist_unit(&query, &docs, 0.0, 50);
    let mut samples = Vec::new();
    for _ in 0..30 {
        let started = Instant::now();
        let short = cosine_shortlist_unit(&query, &docs, 0.0, 50);
        let vec_ids: Vec<String> = short.into_iter().map(|(id, _)| id).collect();
        let _fused = reciprocal_rank_fusion(&fts, &vec_ids, RRF_K);
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(|left, right| left.total_cmp(right));
    let p95 = percentile(&samples, 0.95);
    eprintln!("synthetic 2000-vector cosine+RRF p95 = {p95:.3}ms");
    assert!(
        p95 < 50.0,
        "synthetic shortlist p95 {p95:.3}ms exceeded 50ms"
    );
}

#[test]
fn loopback_refusal_is_stable_and_immediate() {
    let started = Instant::now();
    let error = parse_loopback_endpoint("http://example.com:11434").unwrap_err();
    assert_eq!(error.code, "embed-endpoint-refused");
    assert!(started.elapsed() < Duration::from_millis(500));
    let mut stdout = Vec::new();
    let error = run_with(
        &[
            "index".into(),
            "--embed".into(),
            "--embed-endpoint".into(),
            "http://169.254.169.254:11434".into(),
            "--database".into(),
            "/tmp/tang-embed-does-not-need-to-exist.db".into(),
        ],
        &mut stdout,
    )
    .unwrap_err();
    assert_eq!(error.code, "embed-endpoint-refused");
}

#[test]
fn incremental_skip_replaces_stale_fingerprint_and_rejects_nan() {
    let scratch = Scratch::new("incremental");
    let db_path = scratch.path().join("index.db");
    let conn = open_project_database(&db_path).unwrap();
    let fp = insert_simple(&conn, "codex:test:keep", "Keep", "alpha body", None);
    let stale = "stale-fingerprint";
    conn.execute(
        "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at)
         VALUES ('codex:test:keep', 'unit-test', 4, ?1, ?2, '')",
        params![stale, encode_f32_le(&[1.0, 0.0, 0.0, 0.0]).unwrap()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at)
         VALUES ('codex:test:orphan', 'unit-test', 4, 'gone', ?1, '')",
        params![encode_f32_le(&[0.0, 1.0, 0.0, 0.0]).unwrap()],
    )
    .unwrap();
    drop(conn);

    let mut conn = Connection::open(&db_path).unwrap();
    let calls = std::cell::Cell::new(0usize);
    let embedder = ScriptedEmbedder(|texts: &[String]| {
        calls.set(calls.get() + 1);
        Ok(texts.iter().map(|_| vec![0.25, 0.5, 0.0, 1.0]).collect())
    });
    let report = tang::embed::embed_capsules(&mut conn, "unit-test", Some(4), &embedder).unwrap();
    assert_eq!(calls.get(), 1, "stale row must be re-embedded once");
    assert_eq!(report.replaced, 1);
    assert_eq!(report.embedded, 0);
    assert_eq!(report.deleted, 1);
    let (stored_fp, blob): (String, Vec<u8>) = conn
        .query_row(
            "SELECT capsule_fingerprint, vec FROM capsule_embeddings WHERE source_id = 'codex:test:keep'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(stored_fp, fp);
    assert_eq!(blob, encode_f32_le(&[0.25, 0.5, 0.0, 1.0]).unwrap());
    let orphans: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM capsule_embeddings WHERE source_id = 'codex:test:orphan'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(orphans, 0);

    let calls = std::cell::Cell::new(0usize);
    let embedder = ScriptedEmbedder(|texts: &[String]| {
        calls.set(calls.get() + texts.len());
        Err(TangError::new(
            "invalid-embedding",
            "embedder should not be called",
        ))
    });
    let report = tang::embed::embed_capsules(&mut conn, "unit-test", Some(4), &embedder).unwrap();
    assert_eq!(calls.get(), 0);
    assert_eq!(report.skipped, 1);
    assert_eq!(report.replaced, 0);
    assert_eq!(report.embedded, 0);

    let embedder = ScriptedEmbedder(|texts: &[String]| {
        Ok(texts
            .iter()
            .map(|_| vec![f32::NAN, 0.0, 0.0, 1.0])
            .collect())
    });
    conn.execute(
        "UPDATE capsules SET capsule_fingerprint = 'changed', search_text = 'changed body' WHERE source_id = 'codex:test:keep'",
        [],
    )
    .unwrap();
    let error =
        tang::embed::embed_capsules(&mut conn, "unit-test", Some(4), &embedder).unwrap_err();
    assert_eq!(error.code, "invalid-embedding");
    let still: String = conn
        .query_row(
            "SELECT capsule_fingerprint FROM capsule_embeddings WHERE source_id = 'codex:test:keep'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        still, fp,
        "NaN rejection must not replace the stored vector"
    );
}

#[test]
fn suggest_is_read_only_and_json_shape_is_stable() {
    let scratch = Scratch::new("suggest");
    let db_path = scratch.path().join("index.db");
    let conn = open_project_database(&db_path).unwrap();
    let now = "2026-01-01T00:00:00Z";
    for (name, description) in [("alpha", "Alpha"), ("beta", "Beta")] {
        conn.execute(
            "INSERT INTO rooms(name, description, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            params![name, description, now],
        )
        .unwrap();
    }
    let rows = [
        ("s:a1", "alpha", Some("alpha"), [1.0f32, 0.0, 0.0, 0.0]),
        ("s:a2", "alpha-2", Some("alpha"), [1.0, 0.0, 0.0, 0.0]),
        ("s:outsider", "near alpha", None, [1.0, 0.0, 0.0, 0.0]),
        ("s:b1", "beta", Some("beta"), [0.0, 1.0, 0.0, 0.0]),
        ("s:b2", "beta-2", Some("beta"), [0.0, 1.0, 0.0, 0.0]),
        ("s:drift", "misfit", Some("beta"), [1.0, 0.0, 0.0, 0.0]),
        ("s:c1", "cluster", None, [0.0, 0.0, 1.0, 0.0]),
        ("s:c2", "cluster-2", None, [0.0, 0.0, 1.0, 0.0]),
        ("s:loner", "alone", None, [0.0, 0.0, 0.0, 1.0]),
    ];
    for (source_id, title, room, vector) in rows {
        let fp = insert_simple(&conn, source_id, title, title, room);
        conn.execute(
            "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at)
             VALUES (?1, 'unit-test', 4, ?2, ?3, ?4)",
            params![source_id, fp, encode_f32_le(&vector).unwrap(), now],
        )
        .unwrap();
    }
    let before = snapshot_counts(&conn);
    let changes = conn.total_changes();
    let report = suggest_rooms(&conn, "unit-test").unwrap();
    assert_eq!(conn.total_changes(), changes);
    assert_eq!(snapshot_counts(&conn), before);
    assert_eq!(report.model, "unit-test");
    assert!(
        report.suggestions.iter().any(|row| {
            row.source_id == "s:outsider" && row.room == "alpha" && row.cosine > 0.9
        }),
        "expected outsider -> alpha, got {:?}",
        report
            .suggestions
            .iter()
            .map(|row| format!("{} {}", row.source_id, row.room))
            .collect::<Vec<_>>()
    );
    assert!(
        report
            .drift
            .iter()
            .any(|row| row.source_id == "s:drift" && row.room == "beta" && row.cosine < 0.2),
        "expected drift flag, got {:?}",
        report
            .drift
            .iter()
            .map(|row| format!("{} {} {:.3}", row.source_id, row.room, row.cosine))
            .collect::<Vec<_>>()
    );
    assert!(report.emerging_clusters.iter().any(|cluster| {
        cluster.members == ["s:c1".to_string(), "s:c2".to_string()] && cluster.min_cosine > 0.9
    }));
    drop(conn);

    let mut stdout = Vec::new();
    run_with(
        &[
            "room".into(),
            "--suggest".into(),
            "--database".into(),
            db_path.display().to_string(),
            "--embed-model".into(),
            "unit-test".into(),
            "--json".into(),
        ],
        &mut stdout,
    )
    .unwrap();
    let parsed: Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["model"], "unit-test");
    for key in ["suggestions", "drift", "emerging_clusters"] {
        assert!(parsed.get(key).unwrap().is_array(), "{key}");
    }
    assert_eq!(parsed["total_candidates"], report.total_candidates);
    let suggestion = &parsed["suggestions"][0];
    assert!(suggestion.get("source_id").unwrap().is_string());
    assert!(suggestion.get("handle").unwrap().is_string());
    assert!(suggestion.get("harness").unwrap().is_string());
    assert!(suggestion.get("title").unwrap().is_string());
    assert!(suggestion.get("canonical_wing").unwrap().is_string());
    assert!(suggestion.get("room").unwrap().is_string());
    assert!(suggestion.get("cosine").unwrap().is_number());
    let drift_row = &parsed["drift"][0];
    assert_eq!(drift_row["source_id"], "s:drift");
    assert_eq!(drift_row["harness"], "codex");
    assert_eq!(drift_row["title"], "misfit");
    let cluster = parsed["emerging_clusters"]
        .as_array()
        .unwrap()
        .iter()
        .find(|cluster| cluster["members"].as_array().unwrap().len() == 2)
        .unwrap();
    assert!(cluster["min_cosine"].is_number());
    assert!(cluster["mean_cosine"].is_number());
    assert_eq!(cluster["size"], 2);
    let details = cluster["member_details"].as_array().unwrap();
    assert_eq!(details.len(), 2);
    assert_eq!(details[0]["source_id"], "s:c1");
    assert_eq!(details[0]["harness"], "codex");
    assert_eq!(details[0]["title"], "cluster");
    let after = Connection::open(&db_path).unwrap();
    assert_eq!(snapshot_counts(&after), before);
}

#[test]
fn suggest_complete_linkage_prevents_transitive_chaining_and_caps_clusters() {
    let scratch = Scratch::new("suggest-antichain");
    let db_path = scratch.path().join("index.db");
    let conn = open_project_database(&db_path).unwrap();
    let now = "2026-01-01T00:00:00Z";

    // Four unit vectors in R^4 with exact pairwise cosines:
    //   cos(A, B) = 0.86, cos(B, C) = 0.86, cos(C, D) = 0.86
    //   cos(A, C) = 0.65, cos(B, D) = 0.65, cos(A, D) = 0.40
    // Single-link at 0.85 would collapse A-B-C-D into one runaway cluster.
    let chain = [
        ("chain:a", "Chain A", [1.0f32, 0.0, 0.0, 0.0]),
        ("chain:b", "Chain B", [0.86, 0.510294, 0.0, 0.0]),
        ("chain:c", "Chain C", [0.65, 0.589856, 0.479135, 0.0]),
        ("chain:d", "Chain D", [0.40, 0.599654, 0.514032, 0.464958]),
    ];
    let dot =
        |u: &[f32; 4], v: &[f32; 4]| -> f32 { u.iter().zip(v.iter()).map(|(a, b)| a * b).sum() };
    assert!((dot(&chain[0].2, &chain[1].2) - 0.86).abs() < 1e-4);
    assert!((dot(&chain[1].2, &chain[2].2) - 0.86).abs() < 1e-4);
    assert!((dot(&chain[2].2, &chain[3].2) - 0.86).abs() < 1e-4);
    assert!((dot(&chain[0].2, &chain[3].2) - 0.40).abs() < 1e-4);

    for (source_id, title, vector) in chain {
        let fp = insert_simple(&conn, source_id, title, title, None);
        conn.execute(
            "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at)
             VALUES (?1, 'unit-test', 4, ?2, ?3, ?4)",
            params![source_id, fp, encode_f32_le(&vector).unwrap(), now],
        )
        .unwrap();
    }

    let report = suggest_rooms(&conn, "unit-test").unwrap();
    assert!(
        !report.emerging_clusters.is_empty(),
        "expected tight sub-clusters from adjacent 0.86 pairs"
    );
    for cluster in &report.emerging_clusters {
        assert!(
            !(cluster.members.contains(&"chain:a".to_string())
                && cluster.members.contains(&"chain:d".to_string())),
            "A and D (cos=0.40) must NEVER be chained into the same cluster: {:?}",
            cluster.members
        );
        assert!(
            cluster.members.len() < 4,
            "chain A-B-C-D must not collapse into a 4-member cluster: {:?}",
            cluster.members
        );
        assert!(
            cluster.min_cosine >= CLUSTER_MIN_COSINE - 1e-4,
            "greedy all-pairs-threshold min_cosine must be >= {CLUSTER_MIN_COSINE}, got {}",
            cluster.min_cosine
        );
    }
    assert_eq!(report.emerging_clusters.len(), 2);
    let mut member_sets: Vec<Vec<String>> = report
        .emerging_clusters
        .iter()
        .map(|cluster| cluster.members.clone())
        .collect();
    member_sets.sort();
    assert_eq!(
        member_sets,
        vec![
            vec!["chain:a".to_string(), "chain:b".to_string()],
            vec!["chain:c".to_string(), "chain:d".to_string()],
        ]
    );

    // Verify max_cluster_size cap and cluster ranking (mean_cosine DESC, size DESC, first_source_id ASC).
    // Add 6 identical vectors on an orthogonal axis (in R^5 -> let's use a separate DB to keep 4D clean).
    let scratch2 = Scratch::new("suggest-cluster-caps");
    let db2_path = scratch2.path().join("index.db");
    let conn2 = open_project_database(&db2_path).unwrap();
    for idx in 0..6 {
        let source_id = format!("tight:{idx:02}");
        let fp = insert_simple(&conn2, &source_id, "Tight", "Tight", None);
        conn2
            .execute(
                "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at)
                 VALUES (?1, 'unit-test', 4, ?2, ?3, ?4)",
                params![source_id, fp, encode_f32_le(&[1.0, 0.0, 0.0, 0.0]).unwrap(), now],
            )
            .unwrap();
    }
    // Add a slightly looser pair (cos=0.90) on an orthogonal plane.
    for (source_id, vec) in [
        ("mid:01", [0.0f32, 0.0, 1.0, 0.0]),
        ("mid:02", [0.0f32, 0.0, 0.90, 0.43589]),
    ] {
        let fp = insert_simple(&conn2, source_id, "Mid", "Mid", None);
        conn2
            .execute(
                "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at)
                 VALUES (?1, 'unit-test', 4, ?2, ?3, ?4)",
                params![source_id, fp, encode_f32_le(&vec).unwrap(), now],
            )
            .unwrap();
    }
    let opts = RoomSuggestOptions {
        max_cluster_size: 4,
        max_clusters: 2,
        ..RoomSuggestOptions::default()
    };
    let bounded = suggest_rooms_with_options(&conn2, "unit-test", opts).unwrap();
    assert_eq!(bounded.emerging_clusters.len(), 2);
    // Both tight sub-clusters have mean_cosine=1.0 > mid's 0.90; size 4 ranks before size 2.
    assert_eq!(bounded.emerging_clusters[0].members.len(), 4);
    assert_eq!(bounded.emerging_clusters[1].members.len(), 2);
    assert!(bounded.emerging_clusters[0].mean_cosine > 0.99);
}

#[test]
fn suggest_cli_flags_bounds_and_hydrated_output() {
    let scratch = Scratch::new("suggest-cli-scale");
    let db_path = scratch.path().join("index.db");
    let mut conn = open_project_database(&db_path).unwrap();
    let now = "2026-01-01T00:00:00Z";
    conn.execute(
        "INSERT INTO rooms(name, description, created_at, updated_at) VALUES ('alpha', 'Alpha room', ?1, ?1)",
        params![now],
    )
    .unwrap();

    // Helper to insert a session with custom handle, adapter, title, wing, and unit vector.
    let insert_rich = |conn: &Connection,
                       source_id: &str,
                       handle: &str,
                       adapter: &str,
                       title: &str,
                       wing: &str,
                       room: Option<&str>,
                       vec: [f32; 4]| {
        let content = serde_json::json!({
            "schema_version": 1,
            "excerpts": [{ "role": "user", "text": title }],
        })
        .to_string();
        let fp = compute_capsule_fingerprint(&content, title);
        conn.execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, 'git:sha256:rich', ?2, 'rich', ?1, ?1, 'sha256', ?3, ?4, ?5, ?5, 'complete', ?5, 1, ?6, ?7, ?4)",
            params![source_id, adapter, fp, wing, now, handle, title],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, 'git:sha256:rich', 1, ?2, ?3, ?4, ?5, ?6)",
            params![source_id, content, title, fp, content.len() as i64, now],
        )
        .unwrap();
        if let Some(r) = room {
            conn.execute(
                "INSERT INTO room_members(room_name, source_id, added_at) VALUES (?1, ?2, ?3)",
                params![r, source_id, now],
            )
            .unwrap();
        }
        let embed_fp = embed_fingerprint(&fp, &document_embed_text(title, title));
        conn.execute(
            "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at)
             VALUES (?1, 'unit-test', 4, ?2, ?3, ?4)",
            params![source_id, embed_fp, encode_f32_le(&vec).unwrap(), now],
        )
        .unwrap();
    };

    // Room alpha centroid sits at [1, 0, 0, 0].
    insert_rich(
        &conn,
        "codex:rich:m1",
        "C1",
        "codex",
        "Alpha core 1",
        "wing/alpha",
        Some("alpha"),
        [1.0, 0.0, 0.0, 0.0],
    );
    insert_rich(
        &conn,
        "claude:rich:m2",
        "L2",
        "claude",
        "Alpha core 2",
        "wing/alpha",
        Some("alpha"),
        [1.0, 0.0, 0.0, 0.0],
    );

    // 12 candidates with cosine >= 0.72 (0.98 down to 0.76) plus 2 candidates below 0.72 (0.68, 0.64).
    let candidate_cosines: [f32; 14] = [
        0.98, 0.96, 0.94, 0.92, 0.90, 0.88, 0.86, 0.84, 0.82, 0.80, 0.78, 0.76, 0.68, 0.64,
    ];
    for (idx, &cos) in candidate_cosines.iter().enumerate() {
        let sin = (1.0 - cos * cos).sqrt();
        let adapter = if idx % 2 == 0 { "claude" } else { "codex" };
        let source_id = format!("{adapter}:rich:cand{:02}", idx + 1);
        let handle = format!("H{:02}", idx + 1);
        let title = format!("Candidate topic {:02}", idx + 1);
        insert_rich(
            &conn,
            &source_id,
            &handle,
            adapter,
            &title,
            "wing/beta",
            None,
            [cos, sin, 0.0, 0.0],
        );
    }

    // Override the top candidate's title to confirm custom titles hydrate cleanly.
    set_title(
        &mut conn,
        "git:sha256:rich",
        "claude:rich:cand01",
        "Custom Top Title",
    )
    .unwrap();
    // Refresh the stored embedding fingerprint to match the new display title.
    let cand01_capsule_fp: String = conn
        .query_row(
            "SELECT capsule_fingerprint FROM capsules WHERE source_id = 'claude:rich:cand01'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let updated_embed_fp = embed_fingerprint(
        &cand01_capsule_fp,
        &document_embed_text("Custom Top Title", "Candidate topic 01"),
    );
    conn.execute(
        "UPDATE capsule_embeddings SET capsule_fingerprint = ?1 WHERE source_id = 'claude:rich:cand01'",
        params![updated_embed_fp],
    )
    .unwrap();

    // Add two orthogonal unassigned clusters to test --max-clusters.
    insert_rich(
        &conn,
        "opencode:rich:k1a",
        "O1",
        "opencode",
        "Cluster One A",
        "wing/gamma",
        None,
        [0.0, 0.0, 1.0, 0.0],
    );
    insert_rich(
        &conn,
        "opencode:rich:k1b",
        "O2",
        "opencode",
        "Cluster One B",
        "wing/gamma",
        None,
        [0.0, 0.0, 1.0, 0.0],
    );
    insert_rich(
        &conn,
        "codex:rich:k2a",
        "C9",
        "codex",
        "Cluster Two A",
        "wing/delta",
        None,
        [0.0, 0.0, 0.0, 1.0],
    );
    insert_rich(
        &conn,
        "claude:rich:k2b",
        "L9",
        "claude",
        "Cluster Two B",
        "wing/delta",
        None,
        [0.0, 0.0, 0.0, 1.0],
    );

    let before = snapshot_counts(&conn);
    let changes = conn.total_changes();

    // Default options: min_cosine=0.72, limit_per_room=10 -> 12 matched, 10 returned.
    assert!((SUGGEST_MIN_COSINE - 0.72).abs() < 1e-6);
    assert!((DRIFT_MAX_COSINE - 0.45).abs() < 1e-6);
    assert!((CLUSTER_MIN_COSINE - 0.85).abs() < 1e-6);
    let default_report = suggest_rooms(&conn, "unit-test").unwrap();
    assert_eq!(default_report.total_candidates, 12);
    assert_eq!(default_report.suggestions.len(), 10);
    assert_eq!(default_report.suggestions[0].handle, "H01");
    assert_eq!(default_report.suggestions[0].harness, "claude");
    assert_eq!(default_report.suggestions[0].title, "Custom Top Title");
    assert_eq!(default_report.suggestions[0].canonical_wing, "wing/beta");
    assert!(default_report
        .suggestions
        .iter()
        .all(|row| row.cosine >= SUGGEST_MIN_COSINE));
    assert_eq!(conn.total_changes(), changes);
    assert_eq!(snapshot_counts(&conn), before);
    let rendered = render_suggest(&default_report);
    assert!(
        rendered.contains("showing 10 of 12 candidates"),
        "{rendered}"
    );
    assert!(
        rendered.contains("H01 [claude] \"Custom Top Title\" (claude:rich:cand01)"),
        "{rendered}"
    );
    drop(conn);

    // CLI JSON run with --limit 3 --min-cosine 0.60 --max-clusters 1.
    let mut stdout = Vec::new();
    run_with(
        &[
            "room".into(),
            "--suggest".into(),
            "--database".into(),
            db_path.display().to_string(),
            "--embed-model".into(),
            "unit-test".into(),
            "--limit".into(),
            "3".into(),
            "--min-cosine".into(),
            "0.60".into(),
            "--max-clusters".into(),
            "1".into(),
            "--json".into(),
        ],
        &mut stdout,
    )
    .unwrap();
    let parsed: Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["total_candidates"], 14);
    assert_eq!(parsed["suggestions"].as_array().unwrap().len(), 3);
    assert_eq!(parsed["suggestions"][0]["handle"], "H01");
    assert_eq!(parsed["suggestions"][0]["harness"], "claude");
    assert_eq!(parsed["suggestions"][0]["title"], "Custom Top Title");
    assert_eq!(parsed["suggestions"][0]["canonical_wing"], "wing/beta");
    assert_eq!(parsed["emerging_clusters"].as_array().unwrap().len(), 1);
    let first_cluster = &parsed["emerging_clusters"][0];
    assert!(first_cluster["member_details"].as_array().unwrap().len() >= 2);
    assert!(first_cluster["member_details"][0]["handle"].is_string());
    assert!(first_cluster["member_details"][0]["harness"].is_string());
    assert!(first_cluster["member_details"][0]["title"].is_string());

    // CLI text run with --limit 3 --min-cosine 0.60 --max-clusters 1.
    let mut text_out = Vec::new();
    run_with(
        &[
            "room".into(),
            "--suggest".into(),
            "--database".into(),
            db_path.display().to_string(),
            "--embed-model".into(),
            "unit-test".into(),
            "--limit".into(),
            "3".into(),
            "--min-cosine".into(),
            "0.60".into(),
            "--max-clusters".into(),
            "1".into(),
        ],
        &mut text_out,
    )
    .unwrap();
    let text = String::from_utf8(text_out).unwrap();
    assert!(text.contains("showing 3 of 14 candidates"), "{text}");
    assert!(text.contains("H01 [claude] \"Custom Top Title\""), "{text}");
    assert!(
        text.contains("H02 [codex] \"Candidate topic 02\""),
        "{text}"
    );
    assert!(text.contains("mean_cosine="), "{text}");

    // --max-clusters 0 suppresses all emerging clusters.
    let mut zero_out = Vec::new();
    run_with(
        &[
            "room".into(),
            "--suggest".into(),
            "--database".into(),
            db_path.display().to_string(),
            "--embed-model".into(),
            "unit-test".into(),
            "--max-clusters".into(),
            "0".into(),
            "--json".into(),
        ],
        &mut zero_out,
    )
    .unwrap();
    let zero_parsed: Value = serde_json::from_slice(&zero_out).unwrap();
    assert!(zero_parsed["emerging_clusters"]
        .as_array()
        .unwrap()
        .is_empty());

    // Reject out-of-range flag values and suggest-only flags on other room subcommands.
    for bad_args in [
        vec!["room", "--suggest", "--limit", "0"],
        vec!["room", "--suggest", "--limit", "101"],
        vec!["room", "--suggest", "--min-cosine", "-0.1"],
        vec!["room", "--suggest", "--min-cosine", "1.1"],
        vec!["room", "--suggest", "--max-clusters", "51"],
        vec!["room", "list", "--limit", "5"],
        vec!["room", "list", "--min-cosine", "0.7"],
        vec!["room", "list", "--max-clusters", "2"],
    ] {
        let mut sink = Vec::new();
        let args: Vec<String> = bad_args.into_iter().map(String::from).collect();
        assert!(
            run_with(&args, &mut sink).is_err(),
            "expected error for args {args:?}"
        );
    }

    // Strict read-only invariant preserved across all CLI invocations.
    let after = Connection::open(&db_path).unwrap();
    assert_eq!(snapshot_counts(&after), before);
}

#[test]
fn hybrid_errors_without_embeddings_and_default_recall_ignores_ollama_host() {
    let scratch = Scratch::new("hybrid-errors");
    let db_path = scratch.path().join("index.db");
    let conn = open_project_database(&db_path).unwrap();
    insert_simple(
        &conn,
        "codex:test:one",
        "Broadphase hash grid",
        "flat uniform hash grid broadphase",
        None,
    );
    assert!(!has_current_embeddings(&conn, DEFAULT_EMBED_MODEL).unwrap());
    let embedder = ScriptedEmbedder(|_: &[String]| {
        panic!("hybrid must not contact an embedder when no current embeddings exist");
    });
    let error = match hybrid_recall(&conn, "broadphase", 5, DEFAULT_EMBED_MODEL, &embedder) {
        Err(error) => error,
        Ok(_) => panic!("expected embeddings-required"),
    };
    assert_eq!(error.code, "embeddings-required");
    drop(conn);

    let mut stdout = Vec::new();
    let error = run_with(
        &[
            "recall".into(),
            "broadphase".into(),
            "--hybrid".into(),
            "--database".into(),
            db_path.display().to_string(),
            "--embed-endpoint".into(),
            "http://192.0.2.1:9".into(),
        ],
        &mut stdout,
    )
    .unwrap_err();
    assert_eq!(error.code, "embeddings-required");

    let mut stdout = Vec::new();
    let error = run_with(
        &[
            "recall".into(),
            "broadphase".into(),
            "--hybrid".into(),
            "--sort".into(),
            "recent".into(),
            "--database".into(),
            db_path.display().to_string(),
        ],
        &mut stdout,
    )
    .unwrap_err();
    assert_eq!(error.code, "hybrid-sort-conflict");

    let plain = run_tang(
        &[
            "recall".into(),
            "broadphase".into(),
            "--database".into(),
            db_path.display().to_string(),
        ],
        &[],
        &["OLLAMA_HOST"],
    );
    let poisoned = run_tang(
        &[
            "recall".into(),
            "broadphase".into(),
            "--database".into(),
            db_path.display().to_string(),
        ],
        &[("OLLAMA_HOST", "http://192.0.2.1:9")],
        &[],
    );
    assert!(
        plain.status.success(),
        "stderr {}",
        String::from_utf8_lossy(&plain.stderr)
    );
    assert!(
        poisoned.status.success(),
        "stderr {}",
        String::from_utf8_lossy(&poisoned.stderr)
    );
    assert_eq!(plain.stdout, poisoned.stdout);
    let text = String::from_utf8(plain.stdout.clone()).unwrap();
    assert!(
        text.contains("codex:test:one") || text.contains("Broadphase"),
        "{text}"
    );
    let db = Connection::open(&db_path).unwrap();
    let fts = recall_index_sorted(&db, "broadphase", 20, SortMode::Relevance).unwrap();
    assert_eq!(fts[0].source_id, "codex:test:one");
    assert!(text.contains(&fts[0].handle), "{text}");
}

#[test]
fn hybrid_reports_embed_unavailable_when_endpoint_is_down() {
    let scratch = Scratch::new("unavailable");
    let db_path = scratch.path().join("index.db");
    let conn = open_project_database(&db_path).unwrap();
    let fp = insert_simple(&conn, "codex:test:one", "Keep", "alpha body", None);
    conn.execute(
        "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at)
         VALUES ('codex:test:one', 'unit-test', 4, ?1, ?2, '')",
        params![fp, encode_f32_le(&[1.0, 0.0, 0.0, 0.0]).unwrap()],
    )
    .unwrap();
    drop(conn);
    let output = run_tang(
        &[
            "recall".into(),
            "alpha".into(),
            "--hybrid".into(),
            "--embed-model".into(),
            "unit-test".into(),
            "--embed-endpoint".into(),
            "http://127.0.0.1:1".into(),
            "--database".into(),
            db_path.display().to_string(),
        ],
        &[],
        &["OLLAMA_HOST"],
    );
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("embed-unavailable"), "stderr was {stderr}");
    assert!(!stderr.contains("No matching sessions"));
}

#[test]
fn cli_embed_skips_current_vectors_and_help_mentions_flags() {
    let scratch = Scratch::new("cli-embed");
    let db_path = scratch.path().join("index.db");
    let conn = open_project_database(&db_path).unwrap();
    insert_simple(&conn, "codex:test:one", "Keep", "alpha body", None);
    drop(conn);
    let port = spawn_embed_server(vec![vec![0.1, 0.2, 0.3, 0.4]]);
    let mut stdout = Vec::new();
    run_with(
        &[
            "index".into(),
            "--embed".into(),
            "--embed-model".into(),
            "unit-test".into(),
            "--embed-endpoint".into(),
            format!("http://127.0.0.1:{port}"),
            "--database".into(),
            db_path.display().to_string(),
        ],
        &mut stdout,
    )
    .unwrap();
    let text = String::from_utf8(stdout).unwrap();
    assert!(text.contains("Embedded 1"), "{text}");
    let mut stdout = Vec::new();
    run_with(
        &[
            "index".into(),
            "--embed".into(),
            "--embed-model".into(),
            "unit-test".into(),
            "--embed-endpoint".into(),
            "http://127.0.0.1:1".into(),
            "--database".into(),
            db_path.display().to_string(),
        ],
        &mut stdout,
    )
    .unwrap();
    let text = String::from_utf8(stdout).unwrap();
    assert!(text.contains("skipped 1"), "{text}");
    assert!(text.contains("Embedded 0"), "{text}");

    let mut stdout = Vec::new();
    run_with(&["--help".into()], &mut stdout).unwrap();
    let help = String::from_utf8(stdout).unwrap();
    assert!(help.contains("--embed"));
    assert!(help.contains("--hybrid"));
    assert!(help.contains("--suggest"));
    assert!(help.contains("--min-cosine"));
    assert!(help.contains("--max-clusters"));
    let mut stdout = Vec::new();
    run_with(&["room".into(), "--help".into()], &mut stdout).unwrap();
    let help = String::from_utf8(stdout).unwrap();
    assert!(help.contains("--suggest"));
    assert!(help.contains("--limit"));
    assert!(help.contains("--min-cosine"));
    assert!(help.contains("--max-clusters"));
    assert!(help.contains("read-only"));
}

fn spawn_embed_server(vectors: Vec<Vec<f32>>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut sock);
        let body = serde_json::to_vec(&serde_json::json!({ "embeddings": vectors })).unwrap();
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        sock.write_all(header.as_bytes()).unwrap();
        sock.write_all(&body).unwrap();
    });
    port
}

fn read_http_request(sock: &mut std::net::TcpStream) -> Vec<u8> {
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let read = sock.read(&mut buf).unwrap_or(0);
        if read == 0 {
            break;
        }
        got.extend_from_slice(&buf[..read]);
        if let Some(pos) = got.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&got[..pos]);
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    if name.eq_ignore_ascii_case("content-length") {
                        value.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            if got.len() >= pos + 4 + length {
                break;
            }
        }
    }
    got
}

fn run_tang(args: &[String], env: &[(&str, &str)], remove: &[&str]) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tang"));
    command
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for key in remove {
        command.env_remove(key);
    }
    for (key, value) in env {
        command.env(key, value);
    }
    let child = command.spawn().expect("spawn tang");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let _ = sender.send(child.wait_with_output());
    });
    receiver
        .recv_timeout(Duration::from_secs(5))
        .expect("tang hung; default recall or hybrid may have contacted a remote embedder")
        .expect("tang output")
}

fn insert_simple(
    conn: &Connection,
    source_id: &str,
    title: &str,
    search_text: &str,
    room: Option<&str>,
) -> String {
    let content = serde_json::json!({
        "schema_version": 1,
        "excerpts": [{ "role": "user", "text": search_text }],
    })
    .to_string();
    let fp = compute_capsule_fingerprint(&content, search_text);
    let now = "2026-01-01T00:00:00Z";
    conn.execute(
        "INSERT INTO sessions(
            source_id, project_key, adapter, source_namespace, native_id, locator,
            fingerprint_algorithm, fingerprint_value, project_hint, started_at,
            updated_at, health, indexed_at, native_available, session_handle, title,
            canonical_wing
         ) VALUES (?1, 'git:sha256:test', 'codex', 'test', ?1, ?1, 'sha256', ?2, '/tmp/test', ?3, ?3, 'complete', ?3, 1, ?1, ?4, '/tmp/test')",
        params![source_id, fp, now, title],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO capsules(
            source_id, project_key, schema_version, content_json, search_text,
            capsule_fingerprint, byte_count, updated_at
         ) VALUES (?1, 'git:sha256:test', 1, ?2, ?3, ?4, ?5, ?6)",
        params![
            source_id,
            content,
            search_text,
            fp,
            content.len() as i64,
            now
        ],
    )
    .unwrap();
    if let Some(room) = room {
        conn.execute(
            "INSERT OR IGNORE INTO rooms(name, description, created_at, updated_at)
             VALUES (?1, '', ?2, ?2)",
            params![room, now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO room_members(room_name, source_id, added_at) VALUES (?1, ?2, ?3)",
            params![room, source_id, now],
        )
        .unwrap();
    }
    sync_session_fts(conn, source_id).unwrap();
    let display = resolve_display_title(None, title);
    embed_fingerprint(&fp, &document_embed_text(&display, search_text))
}

#[test]
fn chunked_response_with_huge_chunk_size_errors_without_overflow() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = read_http_request(&mut sock);
        let raw = concat!(
            "HTTP/1.1 200 OK\r\n",
            "Content-Type: application/json\r\n",
            "Transfer-Encoding: chunked\r\n",
            "Connection: close\r\n",
            "\r\n",
            "ffffffffffffffff\r\n",
        );
        let _ = sock.write_all(raw.as_bytes());
    });
    let endpoint = parse_loopback_endpoint(&format!("http://127.0.0.1:{port}")).unwrap();
    let embedder = OllamaEmbedder::with_timeout(endpoint, "unit-test", Duration::from_secs(5));
    let error = embedder.embed_batch(&["probe".to_string()]).unwrap_err();
    handle.join().unwrap();
    assert_eq!(error.code, "embed-unavailable");
}

#[test]
fn refused_endpoint_error_does_not_echo_credentials() {
    let secret_url = "http://secretuser:supersecretpass@127.0.0.1:11434";
    let error = parse_loopback_endpoint(secret_url).unwrap_err();
    assert_eq!(error.code, "embed-endpoint-refused");
    assert!(
        !error.message.contains("secretuser") && !error.message.contains("supersecretpass"),
        "credentials leaked in error message: {}",
        error.message
    );

    let mut stdout = Vec::new();
    let error = run_with(
        &[
            "index".into(),
            "--embed".into(),
            "--embed-endpoint".into(),
            "http://alice:hunter2@example.com:11434".into(),
            "--database".into(),
            "/tmp/tang-embed-cred-check-unused.db".into(),
        ],
        &mut stdout,
    )
    .unwrap_err();
    assert_eq!(error.code, "embed-endpoint-refused");
    assert!(
        !error.message.contains("alice")
            && !error.message.contains("hunter2")
            && !error.message.contains("example.com"),
        "refused endpoint leaked raw URL/credentials: {}",
        error.message
    );
}

#[test]
fn title_override_invalidates_cached_embedding_and_triggers_reembed() {
    let scratch = Scratch::new("title-invalidate");
    let db_path = scratch.path().join("index.db");
    let mut conn = open_project_database(&db_path).unwrap();
    insert_simple(
        &conn,
        "codex:test:titled",
        "Original title",
        "capsule search body",
        None,
    );

    let seen = std::cell::RefCell::new(Vec::<String>::new());
    let embedder = ScriptedEmbedder(|texts: &[String]| {
        seen.borrow_mut().extend(texts.iter().cloned());
        Ok(texts.iter().map(|_| vec![1.0, 0.0, 0.0, 0.0]).collect())
    });
    let report = tang::embed::embed_capsules(&mut conn, "unit-test", Some(4), &embedder).unwrap();
    assert_eq!(report.embedded, 1);
    assert!(has_current_embeddings(&conn, "unit-test").unwrap());
    assert_eq!(
        seen.borrow().as_slice(),
        &[document_embed_text("Original title", "capsule search body")]
    );

    set_title(
        &mut conn,
        "git:sha256:test",
        "codex:test:titled",
        "Renamed title",
    )
    .unwrap();
    assert!(
        !has_current_embeddings(&conn, "unit-test").unwrap(),
        "editing a session title must invalidate its cached embedding"
    );

    seen.borrow_mut().clear();
    let report = tang::embed::embed_capsules(&mut conn, "unit-test", Some(4), &embedder).unwrap();
    assert_eq!(report.replaced, 1);
    assert_eq!(report.skipped, 0);
    assert!(has_current_embeddings(&conn, "unit-test").unwrap());
    assert_eq!(
        seen.borrow().as_slice(),
        &[document_embed_text("Renamed title", "capsule search body")]
    );

    clear_title(&mut conn, "git:sha256:test", "codex:test:titled").unwrap();
    assert!(
        !has_current_embeddings(&conn, "unit-test").unwrap(),
        "clearing a title override must invalidate its cached embedding"
    );
    seen.borrow_mut().clear();
    let report = tang::embed::embed_capsules(&mut conn, "unit-test", Some(4), &embedder).unwrap();
    assert_eq!(report.replaced, 1);
    assert_eq!(
        seen.borrow().as_slice(),
        &[document_embed_text("Original title", "capsule search body")]
    );
}

#[test]
fn corrupt_and_nan_stored_blobs_self_repair_on_index_embed() {
    let scratch = Scratch::new("self-repair");
    let db_path = scratch.path().join("index.db");
    let conn = open_project_database(&db_path).unwrap();
    let fp_ok = insert_simple(&conn, "codex:test:ok", "Healthy", "healthy body", None);
    let fp_nan = insert_simple(&conn, "codex:test:nan", "Corrupt NaN", "nan body", None);
    let fp_short = insert_simple(
        &conn,
        "codex:test:short",
        "Corrupt short",
        "short body",
        None,
    );
    let good_blob = encode_f32_le(&[1.0, 0.0, 0.0, 0.0]).unwrap();
    let mut nan_blob = good_blob.clone();
    nan_blob[..4].copy_from_slice(&f32::NAN.to_le_bytes());
    let short_blob = vec![0u8; 4];

    for (source_id, fp, blob) in [
        ("codex:test:ok", &fp_ok, &good_blob),
        ("codex:test:nan", &fp_nan, &nan_blob),
        ("codex:test:short", &fp_short, &short_blob),
    ] {
        conn.execute(
            "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at)
             VALUES (?1, 'unit-test', 4, ?2, ?3, '')",
            params![source_id, fp, blob],
        )
        .unwrap();
    }
    drop(conn);

    let port = spawn_embed_server(vec![vec![0.0, 1.0, 0.0, 0.0], vec![0.0, 0.0, 1.0, 0.0]]);
    let mut stdout = Vec::new();
    run_with(
        &[
            "index".into(),
            "--embed".into(),
            "--embed-model".into(),
            "unit-test".into(),
            "--embed-endpoint".into(),
            format!("http://127.0.0.1:{port}"),
            "--database".into(),
            db_path.display().to_string(),
        ],
        &mut stdout,
    )
    .unwrap();
    let text = String::from_utf8(stdout).unwrap();
    assert!(
        text.contains("Embedded 0 sessions, replaced 2, skipped 1"),
        "expected 2 corrupt rows replaced and 1 healthy skipped, got: {text}"
    );

    let conn = Connection::open(&db_path).unwrap();
    for source_id in ["codex:test:ok", "codex:test:nan", "codex:test:short"] {
        let (dims, blob): (i64, Vec<u8>) = conn
            .query_row(
                "SELECT dims, vec FROM capsule_embeddings WHERE source_id = ?1 AND model = 'unit-test'",
                [source_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(dims, 4);
        assert!(
            decode_f32_le(&blob, 4).is_ok(),
            "{source_id} blob should be valid after self-repair"
        );
    }
    drop(conn);

    // Subsequent embed pass should skip all 3 without touching Ollama.
    let mut stdout = Vec::new();
    run_with(
        &[
            "index".into(),
            "--embed".into(),
            "--embed-model".into(),
            "unit-test".into(),
            "--embed-endpoint".into(),
            "http://127.0.0.1:1".into(),
            "--database".into(),
            db_path.display().to_string(),
        ],
        &mut stdout,
    )
    .unwrap();
    let text = String::from_utf8(stdout).unwrap();
    assert!(
        text.contains("Embedded 0 sessions, replaced 0, skipped 3"),
        "{text}"
    );
}

#[test]
fn custom_model_query_dim_mismatch_errors_instead_of_silent_fts_fallback() {
    let scratch = Scratch::new("dim-mismatch");
    let db_path = scratch.path().join("index.db");
    let mut conn = open_project_database(&db_path).unwrap();
    insert_simple(
        &conn,
        "codex:test:custom",
        "Broadphase hash grid",
        "flat uniform hash grid broadphase",
        None,
    );
    let custom_model = "custom-embed-model";
    let seed_embedder = ScriptedEmbedder(|texts: &[String]| {
        Ok(texts.iter().map(|_| vec![1.0, 0.0, 0.0, 0.0]).collect())
    });
    let report =
        tang::embed::embed_capsules(&mut conn, custom_model, None, &seed_embedder).unwrap();
    assert_eq!(report.embedded, 1);
    assert_eq!(report.dims, 4);

    let drifted_embedder = ScriptedEmbedder(|texts: &[String]| {
        Ok(texts
            .iter()
            .map(|_| vec![1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
            .collect())
    });
    let error = match hybrid_recall(&conn, "broadphase", 5, custom_model, &drifted_embedder) {
        Err(error) => error,
        Ok(hits) => panic!(
            "expected dimension mismatch error instead of silent FTS fallback (got {} hits)",
            hits.len()
        ),
    };
    assert_eq!(error.code, "embedding-dim-mismatch");
    assert!(
        error
            .message
            .contains(&format!("tang index --embed --embed-model {custom_model}")),
        "error message should advise re-embedding: {}",
        error.message
    );

    let direct_error = match hybrid_recall_with_query_vector(
        &conn,
        "broadphase",
        &[1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        5,
        custom_model,
        FusionParams::default(),
    ) {
        Err(error) => error,
        Ok(hits) => panic!(
            "expected dimension mismatch error on query vector path (got {} hits)",
            hits.len()
        ),
    };
    assert_eq!(direct_error.code, "embedding-dim-mismatch");
}

#[test]
fn sqlite_backed_2000_session_hybrid_recall_benchmark() {
    let scratch = Scratch::new("sqlite-scale-2000");
    let db_path = scratch.path().join("index.db");
    let mut conn = open_project_database(&db_path).unwrap();

    let mut state = 0x51a7_e000_2000_7680u64;
    let mut next = || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let bits = (state >> 40) as u32;
        (bits as f32) / ((1u32 << 24) as f32) * 2.0 - 1.0
    };
    let dims = 768usize;
    let mut query_raw = Vec::with_capacity(dims);
    for _ in 0..dims {
        query_raw.push(next());
    }
    let query_vector = unit(&query_raw);

    let now = "2026-10-01T00:00:00Z";
    let tx = conn.transaction().unwrap();
    for index in 0..2_000usize {
        let source_id = format!("codex:scale:{index:04}");
        let handle = format!("C{}", index + 1);
        let title = format!("Session {index:04} architecture notes");
        let search_text = if index == 42 || index == 100 {
            format!("broadphase spatial hash grid discussion {index:04}")
        } else {
            format!("background pipeline module notes number {index:04}")
        };
        let content_json = serde_json::json!({
            "schema_version": 1,
            "excerpts": [{ "role": "user", "text": search_text }],
        })
        .to_string();
        let capsule_fp = compute_capsule_fingerprint(&content_json, &search_text);
        let embed_fp = embed_fingerprint(&capsule_fp, &document_embed_text(&title, &search_text));
        let vec_values = if index == 1337 {
            query_vector.clone()
        } else {
            let mut raw = Vec::with_capacity(dims);
            for _ in 0..dims {
                raw.push(next());
            }
            unit(&raw)
        };
        let blob = encode_f32_le(&vec_values).unwrap();
        tx.execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, 'git:sha256:scale', 'codex', 'scale', ?1, ?1, 'sha256', ?2, '/tmp/scale', ?3, ?3, 'complete', ?3, 1, ?4, ?5, '/tmp/scale')",
            params![source_id, capsule_fp, now, handle, title],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, 'git:sha256:scale', 1, ?2, ?3, ?4, ?5, ?6)",
            params![
                source_id,
                content_json,
                search_text,
                capsule_fp,
                content_json.len() as i64,
                now
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO session_tags(source_id, tag) VALUES (?1, '/tmp/scale')",
            params![source_id],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO capsule_embeddings(
                source_id, model, dims, capsule_fingerprint, vec, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                source_id,
                DEFAULT_EMBED_MODEL,
                dims as i64,
                embed_fp,
                blob,
                now
            ],
        )
        .unwrap();
        sync_session_fts(&tx, &source_id).unwrap();
    }
    tx.commit().unwrap();

    let params = FusionParams::default();
    let warm = hybrid_recall_with_query_vector(
        &conn,
        "broadphase spatial hash",
        &query_vector,
        5,
        DEFAULT_EMBED_MODEL,
        params,
    )
    .unwrap();
    let warm_ids: Vec<&str> = warm.iter().map(|hit| hit.source_id.as_str()).collect();
    assert!(
        warm_ids.contains(&"codex:scale:1337"),
        "expected vector-matched session codex:scale:1337 in hybrid results, got {warm_ids:?}"
    );
    assert!(
        warm_ids.contains(&"codex:scale:0042"),
        "expected FTS-matched session codex:scale:0042 in hybrid results, got {warm_ids:?}"
    );

    let mut samples = Vec::with_capacity(15);
    for _ in 0..15 {
        let started = Instant::now();
        let hits = hybrid_recall_with_query_vector(
            &conn,
            "broadphase spatial hash",
            &query_vector,
            5,
            DEFAULT_EMBED_MODEL,
            params,
        )
        .unwrap();
        assert!(!hits.is_empty());
        samples.push(started.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(|left, right| left.total_cmp(right));
    let p50 = percentile(&samples, 0.50);
    let p95 = percentile(&samples, 0.95);
    eprintln!(
        "sqlite 2000-session hybrid_recall_with_query_vector (FTS5 + SQLite load + cosine + RRF + hydrate; Ollama HTTP latency separate): p50 = {p50:.3}ms, p95 = {p95:.3}ms"
    );
}

fn snapshot_counts(conn: &Connection) -> BTreeMap<String, i64> {
    let mut counts = BTreeMap::new();
    for table in [
        "sessions",
        "capsules",
        "rooms",
        "room_members",
        "capsule_embeddings",
        "continuation_edges",
    ] {
        let count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        counts.insert(table.to_string(), count);
    }
    counts
}

#[test]
fn suggest_rooms_sanitizes_hydrated_titles_and_wings_and_bounds_dense_candidates() {
    let conn = open_project_database(Path::new(":memory:")).unwrap();
    let now = "2026-11-28T10:00:00Z";
    conn.execute(
        "INSERT INTO rooms(name, description, created_at, updated_at) VALUES ('sec', '', ?1, ?1)",
        params![now],
    )
    .unwrap();

    let insert_session = |source_id: &str,
                          handle: &str,
                          title: &str,
                          wing: &str,
                          updated_at: &str,
                          vec: &[f32]| {
        let search_text = format!("body for {source_id}");
        let capsule_fp = format!("fp-{source_id}");
        conn.execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, 'proj:sec', 'codex', 'sec', ?1, '', 'sha256', ?6, ?4, ?5, ?5, 'complete', ?5, 1, ?2, ?3, ?4)",
            params![source_id, handle, title, wing, updated_at, capsule_fp],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, 'proj:sec', 1, '{\"excerpts\":[]}', ?2, ?3, 16, ?4)",
            params![source_id, search_text, capsule_fp, updated_at],
        )
        .unwrap();
        let display = resolve_display_title(None, title);
        let embed_fp = embed_fingerprint(&capsule_fp, &document_embed_text(&display, &search_text));
        let mut blob = Vec::with_capacity(vec.len() * 4);
        for v in vec {
            blob.extend_from_slice(&v.to_le_bytes());
        }
        conn.execute(
            "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at)
             VALUES (?1, 'unit-test', ?2, ?3, ?4, ?5)",
            params![source_id, vec.len() as i64, embed_fp, blob, updated_at],
        )
        .unwrap();
    };

    // Room seed member.
    insert_session(
        "codex:sec:seed",
        "C1",
        "Clean seed",
        "/home/alice/work/sec",
        "2026-11-28T09:00:00Z",
        &[1.0, 0.0, 0.0, 0.0],
    );
    conn.execute(
        "INSERT INTO room_members(room_name, source_id, added_at) VALUES ('sec', 'codex:sec:seed', ?1)",
        params![now],
    )
    .unwrap();

    // Legacy session with raw host envelope, secret credential, token URL, and raw /home path.
    insert_session(
        "codex:sec:legacy",
        "C2",
        "<environment_context><cwd>/home/alice/secret</cwd></environment_context>\nFix API_KEY=supersecretvalue at https://ghp_secret@github.com/org/repo?token=bad#access_token=frag in /home/alice/repo",
        "/home/alice/work/beta",
        "2026-11-28T10:00:00Z",
        &[0.98, 0.199, 0.0, 0.0],
    );

    let report = suggest_rooms(&conn, "unit-test").unwrap();
    assert_eq!(report.suggestions.len(), 1);
    let s = &report.suggestions[0];
    assert_eq!(s.canonical_wing, "~/work/beta");
    assert!(!s.title.contains("<environment_context>"));
    assert!(!s.title.contains("supersecretvalue"));
    assert!(!s.title.contains("ghp_secret"));
    assert!(!s.title.contains("access_token"));
    assert!(!s.title.contains("/home/alice"));
    assert!(s.title.contains("Fix API_KEY=[REDACTED:credential]"));
    assert!(s.title.contains("https://github.com/org/repo"));
    let rendered = render_suggest(&report);
    let json_text = tang::embed::suggest_json(&report);
    for output in [&rendered, &json_text] {
        assert!(!output.contains("/home/alice"));
        assert!(!output.contains("supersecretvalue"));
        assert!(!output.contains("ghp_secret"));
        assert!(!output.contains("<environment_context>"));
    }

    // Bounded candidate & edge cap check: 1,600 dense identical unassigned sessions
    // (> MAX_CLUSTER_CANDIDATES) must stay bounded, deterministic, and fast.
    let conn_big = open_project_database(Path::new(":memory:")).unwrap();
    let tx = conn_big.unchecked_transaction().unwrap();
    let dense_vec = [0.0f32, 1.0, 0.0, 0.0];
    let mut dense_blob = Vec::with_capacity(16);
    for v in dense_vec {
        dense_blob.extend_from_slice(&v.to_le_bytes());
    }
    for idx in 0..(tang::embed::MAX_CLUSTER_CANDIDATES + 100) {
        let sid = format!("codex:dense:{idx:04}");
        let title = format!("Dense session {idx}");
        let search_text = format!("dense body {idx}");
        let fp = format!("fp-dense-{idx}");
        let ts = format!(
            "2026-11-{:02}T{:02}:{:02}:00Z",
            1 + (idx / 1440) % 28,
            (idx / 60) % 24,
            idx % 60
        );
        tx.execute(
            "INSERT INTO sessions(
                source_id, project_key, adapter, source_namespace, native_id, locator,
                fingerprint_algorithm, fingerprint_value, project_hint, started_at,
                updated_at, health, indexed_at, native_available, session_handle, title,
                canonical_wing
             ) VALUES (?1, 'p:dense', 'codex', 'dense', ?1, '', 'sha256', ?5, 'dense', ?4, ?4, 'complete', ?4, 1, ?2, ?3, 'dense')",
            params![sid, format!("C{idx}"), title, ts, fp],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO capsules(
                source_id, project_key, schema_version, content_json, search_text,
                capsule_fingerprint, byte_count, updated_at
             ) VALUES (?1, 'p:dense', 1, '{\"excerpts\":[]}', ?2, ?3, 16, ?4)",
            params![sid, search_text, fp, ts],
        )
        .unwrap();
        let embed_fp = embed_fingerprint(&fp, &document_embed_text(&title, &search_text));
        tx.execute(
            "INSERT INTO capsule_embeddings(source_id, model, dims, capsule_fingerprint, vec, updated_at) VALUES (?1, 'unit-test', 4, ?2, ?3, ?4)",
            params![sid, embed_fp, dense_blob, ts],
        )
        .unwrap();
    }
    tx.commit().unwrap();
    let dense_report = suggest_rooms(&conn_big, "unit-test").unwrap();
    assert_eq!(
        dense_report.emerging_clusters.len(),
        tang::embed::DEFAULT_SUGGEST_MAX_CLUSTERS
    );
    for cluster in &dense_report.emerging_clusters {
        assert_eq!(
            cluster.members.len(),
            tang::embed::DEFAULT_SUGGEST_MAX_CLUSTER_SIZE
        );
        assert!(cluster.min_cosine >= CLUSTER_MIN_COSINE - 1e-4);
    }
}
