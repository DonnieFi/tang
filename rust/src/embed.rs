//! Opt-in local embeddings and in-process hybrid recall.
//!
//! `tang index --embed` stores little-endian f32 vectors from a loopback
//! Ollama server in `capsule_embeddings`. Default `tang recall` / `tang search`
//! never call this module, never open a socket, and never read `OLLAMA_HOST`.
//! The only override for the endpoint is `--embed-endpoint`, which still has
//! to be loopback. There is no remote escape hatch.
//!
//! The canonical document string is the display title (custom title when set,
//! otherwise the session title) plus the cleaned capsule `search_text`, with
//! the nomic-embed-text retrieval prefixes. Native transcripts are not read.

use crate::discovery::{self, IndexRecall};
use crate::error::{storage, Result, TangError};
use crate::timeutil::rfc3339_now;
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

pub const DEFAULT_EMBED_ENDPOINT: &str = "http://127.0.0.1:11434";
pub const DEFAULT_EMBED_MODEL: &str = "nomic-embed-text";
pub const NOMIC_EMBED_DIMS: usize = 768;
pub const DOCUMENT_EMBED_PREFIX: &str = "search_document: ";
pub const QUERY_EMBED_PREFIX: &str = "search_query: ";

/// Frozen from the tang-8ry.2 tuning split only.
///
/// Tuning query ids: q01, q02, q03, q04, q05, q11, q12, q13, q14, q15, q21,
/// q22, q26, q27. Objective (pre-registered, held-out queries not consulted):
/// maximize paraphrase Hit@5, then exact Hit@5, then superseded-decision
/// Hit@5, subject to zero negative-control false positives and zero forbidden
/// ids in the top 5. Ties prefer the higher cosine floor, then the smaller
/// vector budget, then the smaller FTS budget, then `RRF_K` nearest 60.
/// That objective selects paraphrase 5/5 (FTS was 3/5), exact 5/5, superseded
/// 2/2, with zero tuning negative false positives and zero forbidden ids.
/// The sweep lives in `frozen_constants_match_tuning_split_objective`.
pub const FTS_CANDIDATE_BUDGET: usize = 5;
pub const VEC_CANDIDATE_BUDGET: usize = 2;
pub const COSINE_FLOOR: f32 = 0.645;
/// Standard Reciprocal Rank Fusion constant (Cormack, Clarke, Buettcher).
pub const RRF_K: f64 = 60.0;

/// Propose a room when a non-member's cosine to the room centroid is at least this.
pub const SUGGEST_MIN_COSINE: f32 = 0.72;
/// Flag drift when a member's leave-one-out centroid cosine is strictly below this.
pub const DRIFT_MAX_COSINE: f32 = 0.45;
/// All-pairs threshold for greedy all-pairs-threshold clustering among sessions
/// that belong to no room (prevents transitive chaining because every added
/// member must meet `>= cluster_min_cosine` against all existing members).
pub const CLUSTER_MIN_COSINE: f32 = 0.85;
/// Maximum number of unassigned sessions considered for emerging cluster
/// discovery, selected deterministically by `(updated_at DESC, source_id ASC)`.
pub const MAX_CLUSTER_CANDIDATES: usize = 1_500;
/// Maximum number of high-scoring undirected pairs (`i < j`) retained during
/// emerging cluster discovery to bound peak memory on dense corpora.
pub const MAX_CLUSTER_EDGES: usize = 100_000;
/// Default maximum room suggestions returned per room.
pub const DEFAULT_SUGGEST_LIMIT_PER_ROOM: usize = 10;
/// Default maximum number of emerging clusters returned.
pub const DEFAULT_SUGGEST_MAX_CLUSTERS: usize = 10;
/// Default maximum number of members in a single emerging cluster.
pub const DEFAULT_SUGGEST_MAX_CLUSTER_SIZE: usize = 25;

const MAX_HTTP_RESPONSE: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedEndpoint {
    pub origin: String,
    pub host_header: String,
    pub addr: SocketAddr,
}

#[derive(Debug, Clone, Copy)]
pub struct FusionParams {
    pub fts_candidate_budget: usize,
    pub vec_candidate_budget: usize,
    pub cosine_floor: f32,
    pub rrf_k: f64,
}

impl Default for FusionParams {
    fn default() -> Self {
        Self {
            fts_candidate_budget: FTS_CANDIDATE_BUDGET,
            vec_candidate_budget: VEC_CANDIDATE_BUDGET,
            cosine_floor: COSINE_FLOOR,
            rrf_k: RRF_K,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedReport {
    pub embedded: usize,
    pub replaced: usize,
    pub skipped: usize,
    pub deleted: usize,
    pub model: String,
    pub dims: usize,
}

impl EmbedReport {
    pub fn render(&self) -> String {
        format!(
            "Embedded {} sessions, replaced {}, skipped {}, deleted {} stale embeddings (model {}).\n",
            self.embedded, self.replaced, self.skipped, self.deleted, self.model
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomSuggestOptions {
    pub limit_per_room: usize,
    pub max_clusters: usize,
    pub max_cluster_size: usize,
    pub min_cosine: f32,
    pub drift_max_cosine: f32,
    pub cluster_min_cosine: f32,
}

impl Default for RoomSuggestOptions {
    fn default() -> Self {
        Self {
            limit_per_room: DEFAULT_SUGGEST_LIMIT_PER_ROOM,
            max_clusters: DEFAULT_SUGGEST_MAX_CLUSTERS,
            max_cluster_size: DEFAULT_SUGGEST_MAX_CLUSTER_SIZE,
            min_cosine: SUGGEST_MIN_COSINE,
            drift_max_cosine: DRIFT_MAX_COSINE,
            cluster_min_cosine: CLUSTER_MIN_COSINE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClusterMember {
    pub source_id: String,
    pub handle: String,
    pub harness: String,
    pub title: String,
    pub canonical_wing: String,
}

#[derive(Debug, Clone)]
pub struct RoomSuggestion {
    pub source_id: String,
    pub handle: String,
    pub harness: String,
    pub title: String,
    pub canonical_wing: String,
    pub room: String,
    pub cosine: f32,
}

#[derive(Debug, Clone)]
pub struct RoomDrift {
    pub source_id: String,
    pub handle: String,
    pub harness: String,
    pub title: String,
    pub canonical_wing: String,
    pub room: String,
    pub cosine: f32,
}

#[derive(Debug, Clone)]
pub struct EmergingCluster {
    pub members: Vec<String>,
    pub member_details: Vec<ClusterMember>,
    pub min_cosine: f32,
    pub mean_cosine: f32,
}

#[derive(Debug, Clone)]
pub struct RoomSuggestReport {
    pub model: String,
    pub total_candidates: usize,
    pub suggestions: Vec<RoomSuggestion>,
    pub drift: Vec<RoomDrift>,
    pub emerging_clusters: Vec<EmergingCluster>,
}

#[derive(Debug, Clone)]
struct EmbedInput {
    source_id: String,
    text: String,
    fingerprint: String,
}

#[derive(Debug, Clone)]
struct ExistingEmbedding {
    dims: usize,
    fingerprint: String,
    blob: Vec<u8>,
}

struct PendingEmbed {
    source_id: String,
    text: String,
    fingerprint: String,
    had_row: bool,
}

#[derive(Debug, Clone)]
struct AlignedEmbedding {
    source_id: String,
    updated_at: String,
    unit: Vec<f32>,
}

pub trait TextEmbedder {
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
}

pub struct OllamaEmbedder {
    endpoint: EmbedEndpoint,
    model: String,
    timeout: Duration,
}

impl OllamaEmbedder {
    pub fn new(endpoint: EmbedEndpoint, model: impl Into<String>) -> Self {
        Self::with_timeout(endpoint, model, Duration::from_secs(120))
    }

    pub fn with_timeout(
        endpoint: EmbedEndpoint,
        model: impl Into<String>,
        timeout: Duration,
    ) -> Self {
        Self {
            endpoint,
            model: model.into(),
            timeout,
        }
    }
}

impl TextEmbedder for OllamaEmbedder {
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let body = serde_json::to_vec(&json!({
            "model": self.model,
            "input": texts,
        }))
        .map_err(|error| {
            TangError::new(
                "invalid-embedding",
                format!("Could not encode embed request: {error}"),
            )
        })?;
        let response = http_post(&self.endpoint, "/api/embed", &body, self.timeout)?;
        let parsed: Value = serde_json::from_slice(&response).map_err(|error| {
            embed_unavailable(format!(
                "Ollama at {} returned invalid JSON: {error}",
                self.endpoint.origin
            ))
        })?;
        let rows = parsed
            .get("embeddings")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                embed_unavailable(format!(
                    "Ollama at {} returned no embeddings array.",
                    self.endpoint.origin
                ))
            })?;
        if rows.len() != texts.len() {
            return Err(TangError::new(
                "invalid-embedding",
                format!(
                    "Ollama returned {} embeddings for {} inputs.",
                    rows.len(),
                    texts.len()
                ),
            ));
        }
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let values = json_embedding(row)?;
            validate_embedding(&values, None)?;
            out.push(values);
        }
        Ok(out)
    }
}

pub fn known_model_dims(model: &str) -> Option<usize> {
    match model.strip_suffix(":latest").unwrap_or(model) {
        "nomic-embed-text" => Some(NOMIC_EMBED_DIMS),
        _ => None,
    }
}

pub fn resolve_display_title(custom: Option<&str>, title: &str) -> String {
    if let Some(custom) = custom {
        let trimmed = custom.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    title.trim().to_string()
}

pub fn document_embed_text(display_title: &str, search_text: &str) -> String {
    format!("{DOCUMENT_EMBED_PREFIX}{display_title}\n{search_text}")
}

/// Deterministic SHA-256 stamp for `capsule_embeddings.capsule_fingerprint`,
/// binding both the capsule's stored fingerprint and the canonical document
/// embed string (which includes the resolved display title).
pub fn embed_fingerprint(capsule_fingerprint: &str, embed_text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(capsule_fingerprint.as_bytes());
    hasher.update(b"\0");
    hasher.update(embed_text.as_bytes());
    format!("{:x}", hasher.finalize())
}

pub fn query_embed_text(query: &str) -> String {
    format!("{QUERY_EMBED_PREFIX}{query}")
}

/// Accept only `http://127.0.0.1`, `http://localhost`, and `http://[::1]`,
/// with an optional port and an optional trailing slash. DNS names, link-local,
/// and other addresses are refused. `localhost` is connected as `127.0.0.1`
/// with no resolver call.
pub fn parse_loopback_endpoint(raw: &str) -> Result<EmbedEndpoint> {
    let trimmed = raw.trim();
    let Some(rest) = trimmed.strip_prefix("http://") else {
        return Err(endpoint_refused());
    };
    if rest.is_empty()
        || rest
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, '@' | '?' | '#' | '\\'))
    {
        return Err(endpoint_refused());
    }
    let (authority, path) = match rest.split_once('/') {
        Some((authority, path)) => (authority, path),
        None => (rest, ""),
    };
    if !path.is_empty() || authority.is_empty() {
        return Err(endpoint_refused());
    }
    let (host, port) = split_host_port(authority).map_err(|_| endpoint_refused())?;
    let (normalized, addr_ip) = match host.as_str() {
        "127.0.0.1" => ("127.0.0.1", std::net::IpAddr::V4(Ipv4Addr::LOCALHOST)),
        "localhost" => ("localhost", std::net::IpAddr::V4(Ipv4Addr::LOCALHOST)),
        "::1" => ("::1", std::net::IpAddr::V6(Ipv6Addr::LOCALHOST)),
        _ => return Err(endpoint_refused()),
    };
    if !(1..=65535).contains(&port) {
        return Err(endpoint_refused());
    }
    let addr = SocketAddr::new(addr_ip, port);
    let origin = if normalized == "::1" {
        format!("http://[::1]:{port}")
    } else {
        format!("http://{normalized}:{port}")
    };
    let host_header = if normalized == "::1" {
        format!("[::1]:{port}")
    } else {
        format!("{normalized}:{port}")
    };
    Ok(EmbedEndpoint {
        origin,
        host_header,
        addr,
    })
}

fn split_host_port(authority: &str) -> std::result::Result<(String, u16), ()> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest.split_once(']').ok_or(())?;
        if host.is_empty() || host.contains('%') {
            return Err(());
        }
        let port = if let Some(port_str) = after.strip_prefix(':') {
            if port_str.is_empty() {
                return Err(());
            }
            parse_port(port_str)?
        } else if after.is_empty() {
            80
        } else {
            return Err(());
        };
        return Ok((host.to_ascii_lowercase(), port));
    }
    if authority.contains(':') {
        let (host, port_str) = authority.rsplit_once(':').ok_or(())?;
        if host.is_empty() || port_str.is_empty() || host.contains(':') {
            return Err(());
        }
        return Ok((host.to_ascii_lowercase(), parse_port(port_str)?));
    }
    Ok((authority.to_ascii_lowercase(), 80))
}

fn parse_port(raw: &str) -> std::result::Result<u16, ()> {
    if raw.is_empty() || !raw.chars().all(|ch| ch.is_ascii_digit()) {
        return Err(());
    }
    raw.parse::<u16>().map_err(|_| ())
}

pub fn validate_embedding(values: &[f32], expected_dims: Option<usize>) -> Result<()> {
    if values.is_empty() {
        return Err(TangError::new(
            "invalid-embedding",
            "Embedding vector is empty.",
        ));
    }
    if let Some(dims) = expected_dims {
        if values.len() != dims {
            return Err(TangError::new(
                "invalid-embedding",
                format!(
                    "Embedding dimension {} does not match expected {dims}.",
                    values.len()
                ),
            ));
        }
    }
    if values.iter().any(|value| !value.is_finite()) {
        return Err(TangError::new(
            "invalid-embedding",
            "Embedding vector contains a non-finite value.",
        ));
    }
    Ok(())
}

pub fn encode_f32_le(values: &[f32]) -> Result<Vec<u8>> {
    validate_embedding(values, None)?;
    let mut out = Vec::with_capacity(values.len() * 4);
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    Ok(out)
}

pub fn decode_f32_le(bytes: &[u8], dims: usize) -> Result<Vec<f32>> {
    if dims == 0 || bytes.len() != dims.saturating_mul(4) {
        return Err(TangError::new(
            "invalid-embedding",
            format!(
                "Embedding blob length {} does not match dims {dims}.",
                bytes.len()
            ),
        ));
    }
    let mut values = Vec::with_capacity(dims);
    for chunk in bytes.chunks_exact(4) {
        let mut buf = [0u8; 4];
        buf.copy_from_slice(chunk);
        values.push(f32::from_le_bytes(buf));
    }
    validate_embedding(&values, Some(dims))?;
    Ok(values)
}

pub fn embed_capsules(
    conn: &mut Connection,
    model: &str,
    dims_hint: Option<usize>,
    embedder: &dyn TextEmbedder,
) -> Result<EmbedReport> {
    let model = model.trim();
    if model.is_empty() {
        return Err(TangError::new(
            "invalid-argument",
            "Embed model name must not be empty.",
        ));
    }
    let inputs = load_embed_inputs(conn)?;
    let existing = load_existing_embeddings(conn, model)?;
    let mut hint = dims_hint.or_else(|| consistent_dims(&existing));
    let mut skipped = 0usize;
    let mut pending: Vec<PendingEmbed> = Vec::new();
    let mut deferred: Vec<PendingEmbed> = Vec::new();

    for input in inputs {
        let had_row = existing.contains_key(&input.source_id);
        let current = had_row
            && existing.get(&input.source_id).is_some_and(|row| {
                row.fingerprint == input.fingerprint && decode_f32_le(&row.blob, row.dims).is_ok()
            });
        let stored_dims = existing
            .get(&input.source_id)
            .map(|row| row.dims)
            .unwrap_or(0);
        if current {
            if let Some(expected) = hint {
                if stored_dims == expected {
                    skipped += 1;
                    continue;
                }
            } else {
                deferred.push(PendingEmbed {
                    source_id: input.source_id,
                    text: input.text,
                    fingerprint: input.fingerprint,
                    had_row: true,
                });
                continue;
            }
        }
        pending.push(PendingEmbed {
            source_id: input.source_id,
            text: input.text,
            fingerprint: input.fingerprint,
            had_row,
        });
    }

    if hint.is_none() && pending.is_empty() && !deferred.is_empty() {
        pending.push(deferred.remove(0));
    }

    let mut writes: Vec<(PendingEmbed, Vec<f32>)> = Vec::new();
    if !pending.is_empty() {
        let vectors = embed_pending(embedder, &pending, hint)?;
        if hint.is_none() {
            hint = vectors.first().map(Vec::len);
        }
        let expected = hint;
        for (item, vector) in pending.into_iter().zip(vectors) {
            validate_embedding(&vector, expected)?;
            writes.push((item, vector));
        }
    }

    if !deferred.is_empty() {
        let learned = hint.ok_or_else(|| {
            TangError::new(
                "invalid-embedding",
                "Could not determine embedding dimensions.",
            )
        })?;
        let mut still_needed = Vec::new();
        for item in deferred {
            let stored_dims = existing
                .get(&item.source_id)
                .map(|row| row.dims)
                .unwrap_or(0);
            if stored_dims == learned {
                skipped += 1;
            } else {
                still_needed.push(item);
            }
        }
        if !still_needed.is_empty() {
            let vectors = embed_pending(embedder, &still_needed, Some(learned))?;
            for (item, vector) in still_needed.into_iter().zip(vectors) {
                validate_embedding(&vector, Some(learned))?;
                writes.push((item, vector));
            }
        }
    }

    let dims = hint.unwrap_or(0);
    let stamp = rfc3339_now();
    let tx = conn.transaction().map_err(storage)?;
    let deleted = tx
        .execute(
            "DELETE FROM capsule_embeddings
             WHERE source_id NOT IN (SELECT source_id FROM capsules)",
            [],
        )
        .map_err(storage)?;
    let mut embedded = 0usize;
    let mut replaced = 0usize;
    for (item, vector) in writes {
        let blob = encode_f32_le(&vector)?;
        tx.execute(
            "INSERT INTO capsule_embeddings(
                source_id, model, dims, capsule_fingerprint, vec, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(source_id, model) DO UPDATE SET
                dims = excluded.dims,
                capsule_fingerprint = excluded.capsule_fingerprint,
                vec = excluded.vec,
                updated_at = excluded.updated_at",
            rusqlite::params![
                item.source_id,
                model,
                i64::try_from(vector.len()).unwrap_or(i64::MAX),
                item.fingerprint,
                blob,
                stamp
            ],
        )
        .map_err(storage)?;
        if item.had_row {
            replaced += 1;
        } else {
            embedded += 1;
        }
    }
    tx.commit().map_err(storage)?;
    Ok(EmbedReport {
        embedded,
        replaced,
        skipped,
        deleted,
        model: model.to_string(),
        dims,
    })
}

fn embed_pending(
    embedder: &dyn TextEmbedder,
    pending: &[PendingEmbed],
    expected_dims: Option<usize>,
) -> Result<Vec<Vec<f32>>> {
    const BATCH: usize = 16;
    let mut vectors = Vec::with_capacity(pending.len());
    for chunk in pending.chunks(BATCH) {
        let texts: Vec<String> = chunk.iter().map(|item| item.text.clone()).collect();
        let mut got = embedder.embed_batch(&texts)?;
        if got.len() != chunk.len() {
            return Err(TangError::new(
                "invalid-embedding",
                format!(
                    "Embedder returned {} vectors for {} texts.",
                    got.len(),
                    chunk.len()
                ),
            ));
        }
        for vector in &got {
            validate_embedding(vector, expected_dims)?;
        }
        vectors.append(&mut got);
    }
    Ok(vectors)
}

pub fn has_current_embeddings(conn: &Connection, model: &str) -> Result<bool> {
    Ok(!load_aligned_embeddings(conn, model)?.is_empty())
}

pub fn hybrid_recall(
    conn: &Connection,
    query: &str,
    limit: i64,
    model: &str,
    embedder: &dyn TextEmbedder,
) -> Result<Vec<IndexRecall>> {
    hybrid_recall_with_params(conn, query, limit, model, embedder, FusionParams::default())
}

pub fn hybrid_recall_with_params(
    conn: &Connection,
    query: &str,
    limit: i64,
    model: &str,
    embedder: &dyn TextEmbedder,
    params: FusionParams,
) -> Result<Vec<IndexRecall>> {
    let aligned = load_aligned_embeddings(conn, model)?;
    if aligned.is_empty() {
        return Err(embeddings_required());
    }
    let text = query_embed_text(query);
    let mut vectors = embedder.embed_batch(&[text])?;
    let vector = vectors.pop().ok_or_else(|| {
        TangError::new(
            "invalid-embedding",
            "Embedder returned no vector for the query.",
        )
    })?;
    if !vectors.is_empty() {
        return Err(TangError::new(
            "invalid-embedding",
            "Embedder returned more than one query vector.",
        ));
    }
    ensure_query_dims_match(&vector, &aligned, model)?;
    recall_aligned(conn, query, &vector, limit, params, &aligned)
}

/// In-process fusion. The query vector is already in memory; this does not
/// open a socket. `conn` is read for FTS candidates and row metadata only.
pub fn hybrid_recall_with_query_vector(
    conn: &Connection,
    query: &str,
    query_vector: &[f32],
    limit: i64,
    model: &str,
    params: FusionParams,
) -> Result<Vec<IndexRecall>> {
    let aligned = load_aligned_embeddings(conn, model)?;
    if aligned.is_empty() {
        return Err(embeddings_required());
    }
    ensure_query_dims_match(query_vector, &aligned, model)?;
    recall_aligned(conn, query, query_vector, limit, params, &aligned)
}

fn ensure_query_dims_match(
    query_vector: &[f32],
    aligned: &[AlignedEmbedding],
    model: &str,
) -> Result<()> {
    validate_embedding(query_vector, None)?;
    if let Some(mismatched) = aligned
        .iter()
        .find(|row| row.unit.len() != query_vector.len())
    {
        return Err(TangError::new(
            "embedding-dim-mismatch",
            format!(
                "Query embedding dimension {} does not match stored embeddings (dimension {}) for model '{model}'. Re-run `tang index --embed --embed-model {model}`.",
                query_vector.len(),
                mismatched.unit.len()
            ),
        ));
    }
    validate_embedding(query_vector, known_model_dims(model))?;
    Ok(())
}

fn recall_aligned(
    conn: &Connection,
    query: &str,
    query_vector: &[f32],
    limit: i64,
    params: FusionParams,
    aligned: &[AlignedEmbedding],
) -> Result<Vec<IndexRecall>> {
    let views: Vec<AlignedView<'_>> = aligned
        .iter()
        .map(|row| AlignedView {
            source_id: row.source_id.as_str(),
            unit: row.unit.as_slice(),
        })
        .collect();
    fuse_recall(conn, query, query_vector, limit, params, &views)
}

pub fn fuse_recall(
    conn: &Connection,
    query: &str,
    query_vector: &[f32],
    limit: i64,
    params: FusionParams,
    aligned: &[AlignedView<'_>],
) -> Result<Vec<IndexRecall>> {
    if !(1..=100).contains(&limit) {
        return Err(TangError::new(
            "invalid-limit",
            "Recall limit must be between 1 and 100.",
        ));
    }
    if params.rrf_k <= 0.0 || !params.rrf_k.is_finite() {
        return Err(TangError::new(
            "invalid-argument",
            "RRF_K must be a positive finite number.",
        ));
    }
    let fts_limit = i64::try_from(params.fts_candidate_budget.clamp(1, 100)).unwrap_or(100);
    let fts =
        discovery::recall_index_sorted(conn, query, fts_limit, discovery::SortMode::Relevance)?;
    let fts_ids: Vec<String> = fts.into_iter().map(|hit| hit.source_id).collect();
    let shortlist = cosine_shortlist(
        query_vector,
        aligned,
        params.cosine_floor,
        params.vec_candidate_budget,
    );
    let vec_ids: Vec<String> = shortlist.into_iter().map(|(id, _)| id).collect();
    let fused = reciprocal_rank_fusion(&fts_ids, &vec_ids, params.rrf_k);
    let keep = usize::try_from(limit).unwrap_or(0);
    let ids: Vec<String> = fused.into_iter().take(keep).map(|(id, _)| id).collect();
    hydrate_recalls(conn, &ids)
}

#[derive(Debug, Clone, Copy)]
pub struct AlignedView<'a> {
    pub source_id: &'a str,
    pub unit: &'a [f32],
}

pub fn cosine_shortlist(
    query_vector: &[f32],
    docs: &[AlignedView<'_>],
    floor: f32,
    budget: usize,
) -> Vec<(String, f32)> {
    if budget == 0 || query_vector.is_empty() {
        return Vec::new();
    }
    let query_unit = l2_normalize(query_vector);
    let mut scored = Vec::new();
    for doc in docs {
        if doc.unit.len() != query_unit.len() {
            continue;
        }
        let score = dot(&query_unit, doc.unit);
        if score >= floor {
            scored.push((doc.source_id.to_string(), score));
        }
    }
    scored.sort_by(|left, right| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| left.0.cmp(&right.0))
    });
    scored.truncate(budget);
    scored
}

/// Unit-vector shortlist used by the scale test. `query_unit` and `docs`
/// must already be L2-normalized. Score is the dot product (cosine).
pub fn cosine_shortlist_unit(
    query_unit: &[f32],
    docs: &[(String, Vec<f32>)],
    floor: f32,
    budget: usize,
) -> Vec<(String, f32)> {
    if budget == 0 {
        return Vec::new();
    }
    let mut scored = Vec::new();
    for (source_id, vector) in docs {
        if vector.len() != query_unit.len() {
            continue;
        }
        let score = dot(query_unit, vector);
        if score >= floor {
            scored.push((source_id.clone(), score));
        }
    }
    scored.sort_by(|left, right| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| left.0.cmp(&right.0))
    });
    scored.truncate(budget);
    scored
}

pub fn reciprocal_rank_fusion(
    fts_ids: &[String],
    vec_ids: &[String],
    rrf_k: f64,
) -> Vec<(String, f64)> {
    let mut scores: BTreeMap<String, f64> = BTreeMap::new();
    for (rank, source_id) in fts_ids.iter().enumerate() {
        let score = 1.0 / (rrf_k + (rank + 1) as f64);
        *scores.entry(source_id.clone()).or_default() += score;
    }
    for (rank, source_id) in vec_ids.iter().enumerate() {
        let score = 1.0 / (rrf_k + (rank + 1) as f64);
        *scores.entry(source_id.clone()).or_default() += score;
    }
    let mut rows: Vec<(String, f64)> = scores.into_iter().collect();
    rows.sort_by(|left, right| {
        right
            .1
            .total_cmp(&left.1)
            .then_with(|| left.0.cmp(&right.0))
    });
    rows
}

pub fn suggest_rooms(conn: &Connection, model: &str) -> Result<RoomSuggestReport> {
    suggest_rooms_with_options(conn, model, RoomSuggestOptions::default())
}

pub fn suggest_rooms_with_options(
    conn: &Connection,
    model: &str,
    options: RoomSuggestOptions,
) -> Result<RoomSuggestReport> {
    validate_suggest_options(&options)?;
    let aligned = load_aligned_embeddings(conn, model)?;
    if aligned.is_empty() {
        return Err(embeddings_required());
    }
    let by_id: BTreeMap<&str, &[f32]> = aligned
        .iter()
        .map(|row| (row.source_id.as_str(), row.unit.as_slice()))
        .collect();
    let membership = load_room_members(conn)?;
    let mut in_any_room: BTreeSet<&str> = BTreeSet::new();
    for members in membership.values() {
        for source_id in members {
            in_any_room.insert(source_id.as_str());
        }
    }

    let mut raw_suggestions: Vec<(&str, String, f32)> = Vec::new();
    let mut total_candidates = 0usize;
    let mut raw_drift: Vec<(&str, String, f32)> = Vec::new();
    for (room, members) in &membership {
        let present: Vec<&str> = members
            .iter()
            .map(String::as_str)
            .filter(|source_id| by_id.contains_key(source_id))
            .collect();
        if present.is_empty() {
            continue;
        }
        let present_set: BTreeSet<&str> = present.iter().copied().collect();
        let units: Vec<&[f32]> = present.iter().map(|source_id| by_id[source_id]).collect();
        if let Some(centroid) = mean_unit(&units) {
            let mut room_candidates: Vec<(&str, f32)> = Vec::new();
            for (&source_id, vector) in &by_id {
                if present_set.contains(source_id) {
                    continue;
                }
                let score = cosine_unit(&centroid, vector);
                if score >= options.min_cosine {
                    room_candidates.push((source_id, score));
                }
            }
            total_candidates += room_candidates.len();
            room_candidates.sort_by(|left, right| {
                right.1.total_cmp(&left.1).then_with(|| left.0.cmp(right.0))
            });
            room_candidates.truncate(options.limit_per_room);
            for (source_id, score) in room_candidates {
                raw_suggestions.push((source_id, room.clone(), score));
            }
        }
        if present.len() >= 2 {
            let dims = units[0].len();
            if dims > 0 && units.iter().all(|v| v.len() == dims) {
                let mut sum = vec![0.0f32; dims];
                for vector in &units {
                    for (slot, value) in sum.iter_mut().zip(vector.iter()) {
                        *slot += *value;
                    }
                }
                let mut leave_one_out = vec![0.0f32; dims];
                for (index, &source_id) in present.iter().enumerate() {
                    let vector = units[index];
                    for d in 0..dims {
                        leave_one_out[d] = sum[d] - vector[d];
                    }
                    let centroid = l2_normalize(&leave_one_out);
                    let score = cosine_unit(&centroid, vector);
                    if score < options.drift_max_cosine {
                        raw_drift.push((source_id, room.clone(), score));
                    }
                }
            }
        }
    }
    raw_suggestions.sort_by(|left, right| {
        right
            .2
            .total_cmp(&left.2)
            .then_with(|| left.0.cmp(right.0))
            .then_with(|| left.1.cmp(&right.1))
    });
    raw_drift.sort_by(|left, right| {
        left.2
            .total_cmp(&right.2)
            .then_with(|| left.0.cmp(right.0))
            .then_with(|| left.1.cmp(&right.1))
    });

    let mut unassigned_ranked: Vec<(&str, &str)> = aligned
        .iter()
        .filter(|row| !in_any_room.contains(row.source_id.as_str()))
        .map(|row| (row.updated_at.as_str(), row.source_id.as_str()))
        .collect();
    unassigned_ranked
        .sort_unstable_by(|left, right| right.0.cmp(left.0).then_with(|| left.1.cmp(right.1)));
    unassigned_ranked.truncate(MAX_CLUSTER_CANDIDATES);
    let mut unassigned: Vec<&str> = unassigned_ranked.into_iter().map(|(_, id)| id).collect();
    unassigned.sort_unstable();
    let raw_clusters = emerging_clusters(&unassigned, &by_id, options);

    let mut needed_ids: BTreeSet<&str> = BTreeSet::new();
    for (source_id, _, _) in &raw_suggestions {
        needed_ids.insert(*source_id);
    }
    for (source_id, _, _) in &raw_drift {
        needed_ids.insert(*source_id);
    }
    for cluster in &raw_clusters {
        for source_id in &cluster.members {
            needed_ids.insert(source_id.as_str());
        }
    }
    let metadata = load_session_metadata(conn, &needed_ids)?;

    let suggestions = raw_suggestions
        .into_iter()
        .map(|(source_id, room, cosine)| {
            let meta = metadata.get(source_id);
            RoomSuggestion {
                source_id: source_id.to_string(),
                handle: meta.map(|m| m.handle.clone()).unwrap_or_default(),
                harness: meta.map(|m| m.harness.clone()).unwrap_or_default(),
                title: meta.map(|m| m.title.clone()).unwrap_or_default(),
                canonical_wing: meta.map(|m| m.canonical_wing.clone()).unwrap_or_default(),
                room,
                cosine,
            }
        })
        .collect();

    let drift = raw_drift
        .into_iter()
        .map(|(source_id, room, cosine)| {
            let meta = metadata.get(source_id);
            RoomDrift {
                source_id: source_id.to_string(),
                handle: meta.map(|m| m.handle.clone()).unwrap_or_default(),
                harness: meta.map(|m| m.harness.clone()).unwrap_or_default(),
                title: meta.map(|m| m.title.clone()).unwrap_or_default(),
                canonical_wing: meta.map(|m| m.canonical_wing.clone()).unwrap_or_default(),
                room,
                cosine,
            }
        })
        .collect();

    let emerging_clusters = raw_clusters
        .into_iter()
        .map(|cluster| {
            let member_details = cluster
                .members
                .iter()
                .map(|source_id| {
                    let meta = metadata.get(source_id.as_str());
                    ClusterMember {
                        source_id: source_id.clone(),
                        handle: meta.map(|m| m.handle.clone()).unwrap_or_default(),
                        harness: meta.map(|m| m.harness.clone()).unwrap_or_default(),
                        title: meta.map(|m| m.title.clone()).unwrap_or_default(),
                        canonical_wing: meta.map(|m| m.canonical_wing.clone()).unwrap_or_default(),
                    }
                })
                .collect();
            EmergingCluster {
                members: cluster.members,
                member_details,
                min_cosine: cluster.min_cosine,
                mean_cosine: cluster.mean_cosine,
            }
        })
        .collect();

    Ok(RoomSuggestReport {
        model: model.to_string(),
        total_candidates,
        suggestions,
        drift,
        emerging_clusters,
    })
}

fn validate_suggest_options(options: &RoomSuggestOptions) -> Result<()> {
    if !options.min_cosine.is_finite() || !(0.0..=1.0).contains(&options.min_cosine) {
        return Err(TangError::new(
            "invalid-argument",
            "min_cosine must be a finite number between 0.0 and 1.0.",
        ));
    }
    if !options.cluster_min_cosine.is_finite() || !(0.0..=1.0).contains(&options.cluster_min_cosine)
    {
        return Err(TangError::new(
            "invalid-argument",
            "cluster_min_cosine must be a finite number between 0.0 and 1.0.",
        ));
    }
    if !options.drift_max_cosine.is_finite() || !(-1.0..=1.0).contains(&options.drift_max_cosine) {
        return Err(TangError::new(
            "invalid-argument",
            "drift_max_cosine must be a finite number between -1.0 and 1.0.",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
struct SessionMeta {
    handle: String,
    harness: String,
    title: String,
    canonical_wing: String,
}

fn load_session_metadata(
    conn: &Connection,
    ids: &BTreeSet<&str>,
) -> Result<BTreeMap<String, SessionMeta>> {
    if ids.is_empty() || !table_exists(conn, "sessions")? {
        return Ok(BTreeMap::new());
    }
    let has_wing = table_has_column(conn, "sessions", "canonical_wing")?;
    let has_overrides = table_exists(conn, "session_overrides")?;
    let wing_expr = if has_wing {
        "COALESCE(s.canonical_wing, '')"
    } else {
        "''"
    };
    let title_expr = if has_overrides {
        "COALESCE(NULLIF(o.custom_title, ''), NULLIF(s.title, ''), '')"
    } else {
        "COALESCE(NULLIF(s.title, ''), '')"
    };
    let override_join = if has_overrides {
        "LEFT JOIN session_overrides AS o ON o.source_id = s.source_id AND o.project_key = s.project_key"
    } else {
        ""
    };
    let sql = format!(
        "SELECT COALESCE(s.session_handle, ''),
                COALESCE(s.adapter, ''),
                {title_expr},
                {wing_expr}
         FROM sessions AS s
         {override_join}
         WHERE s.source_id = ?1"
    );
    let mut statement = conn.prepare(&sql).map_err(storage)?;
    let mut map = BTreeMap::new();
    for source_id in ids {
        let row = statement
            .query_row([source_id], |record| {
                Ok((
                    record.get::<_, String>(0)?,
                    record.get::<_, String>(1)?,
                    record.get::<_, String>(2)?,
                    record.get::<_, String>(3)?,
                ))
            })
            .optional()
            .map_err(storage)?;
        if let Some((raw_handle, raw_harness, raw_title, raw_wing)) = row {
            let harness = sanitize_hydrated_display(&raw_harness);
            let handle = sanitize_hydrated_display(&raw_handle);
            let title = sanitize_hydrated_title(&harness, &raw_title);
            let canonical_wing = sanitize_hydrated_wing(&raw_wing);
            map.insert(
                (*source_id).to_string(),
                SessionMeta {
                    handle,
                    harness,
                    title,
                    canonical_wing,
                },
            );
        }
    }
    Ok(map)
}

fn sanitize_hydrated_display(raw: &str) -> String {
    let scrubbed = crate::metadata::scrub_urls_in_text(raw);
    let redacted = crate::redact::redact(&scrubbed, crate::redact::ContentKind::DisplayMetadata);
    single_line_title(&redacted)
}

fn sanitize_hydrated_title(adapter: &str, raw_title: &str) -> String {
    let adapter_lower = adapter.trim().to_ascii_lowercase();
    let stripped = crate::envelope::strip_leading_host_envelopes(&adapter_lower, raw_title);
    if stripped.trim().is_empty() || crate::envelope::is_host_envelope(&stripped) {
        return String::new();
    }
    let scrubbed = crate::metadata::scrub_urls_in_text(&stripped);
    let redacted = crate::redact::redact(&scrubbed, crate::redact::ContentKind::Title);
    single_line_title(&redacted)
}

fn sanitize_hydrated_wing(raw_wing: &str) -> String {
    let trimmed = raw_wing.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = trimmed.replace('\\', "/");
    let stripped = normalized.trim_end_matches('/');
    let candidate = if stripped.is_empty() { "/" } else { stripped };
    let scrubbed = crate::metadata::scrub_urls_in_text(candidate);
    let redacted = crate::redact::redact(&scrubbed, crate::redact::ContentKind::DisplayMetadata);
    single_line_title(&redacted)
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let sql = format!("PRAGMA table_info({table})");
    let mut statement = conn.prepare(&sql).map_err(storage)?;
    let columns = statement
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    Ok(columns.iter().any(|name| name == column))
}

pub fn suggest_json(report: &RoomSuggestReport) -> String {
    let suggestions: Vec<Value> = report
        .suggestions
        .iter()
        .map(|row| {
            json!({
                "canonical_wing": row.canonical_wing,
                "cosine": row.cosine,
                "handle": row.handle,
                "harness": row.harness,
                "room": row.room,
                "source_id": row.source_id,
                "title": row.title,
            })
        })
        .collect();
    let drift: Vec<Value> = report
        .drift
        .iter()
        .map(|row| {
            json!({
                "canonical_wing": row.canonical_wing,
                "cosine": row.cosine,
                "handle": row.handle,
                "harness": row.harness,
                "room": row.room,
                "source_id": row.source_id,
                "title": row.title,
            })
        })
        .collect();
    let clusters: Vec<Value> = report
        .emerging_clusters
        .iter()
        .map(|row| {
            let member_details: Vec<Value> = row
                .member_details
                .iter()
                .map(|member| {
                    json!({
                        "canonical_wing": member.canonical_wing,
                        "handle": member.handle,
                        "harness": member.harness,
                        "source_id": member.source_id,
                        "title": member.title,
                    })
                })
                .collect();
            json!({
                "mean_cosine": row.mean_cosine,
                "member_details": member_details,
                "members": row.members,
                "min_cosine": row.min_cosine,
                "size": row.members.len(),
            })
        })
        .collect();
    serde_json::to_string(&json!({
        "drift": drift,
        "emerging_clusters": clusters,
        "model": report.model,
        "schema_version": 1,
        "suggestions": suggestions,
        "total_candidates": report.total_candidates,
    }))
    .unwrap_or_else(|_| "{}".to_string())
}

fn single_line_title(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn format_session_summary(handle: &str, harness: &str, title: &str, source_id: &str) -> String {
    let mut parts = Vec::new();
    if !handle.is_empty() {
        parts.push(handle.to_string());
    }
    if !harness.is_empty() {
        parts.push(format!("[{harness}]"));
    }
    let clean_title = single_line_title(title);
    if !clean_title.is_empty() {
        parts.push(format!("\"{clean_title}\""));
    }
    if handle != source_id {
        parts.push(format!("({source_id})"));
    }
    if parts.is_empty() {
        source_id.to_string()
    } else {
        parts.join(" ")
    }
}

pub fn render_suggest(report: &RoomSuggestReport) -> String {
    let mut out = if report.total_candidates > report.suggestions.len() {
        format!(
            "Room suggestions (model {}, showing {} of {} candidates)\n",
            report.model,
            report.suggestions.len(),
            report.total_candidates
        )
    } else {
        format!("Room suggestions (model {})\n", report.model)
    };
    if report.suggestions.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for row in &report.suggestions {
            let label =
                format_session_summary(&row.handle, &row.harness, &row.title, &row.source_id);
            out.push_str(&format!(
                "  {} -> {} cosine={:.3}\n",
                label, row.room, row.cosine
            ));
        }
    }
    out.push_str("Drift\n");
    if report.drift.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for row in &report.drift {
            let label =
                format_session_summary(&row.handle, &row.harness, &row.title, &row.source_id);
            out.push_str(&format!(
                "  {} {} cosine={:.3}\n",
                label, row.room, row.cosine
            ));
        }
    }
    out.push_str("Emerging clusters\n");
    if report.emerging_clusters.is_empty() {
        out.push_str("  (none)\n");
    } else {
        for (index, cluster) in report.emerging_clusters.iter().enumerate() {
            out.push_str(&format!(
                "  {}. ({} sessions, mean_cosine={:.3}, min_cosine={:.3})\n",
                index + 1,
                cluster.members.len(),
                cluster.mean_cosine,
                cluster.min_cosine
            ));
            if cluster.member_details.is_empty() {
                for source_id in &cluster.members {
                    out.push_str(&format!("     - {source_id}\n"));
                }
            } else {
                for member in &cluster.member_details {
                    let label = format_session_summary(
                        &member.handle,
                        &member.harness,
                        &member.title,
                        &member.source_id,
                    );
                    out.push_str(&format!("     - {label}\n"));
                }
            }
        }
    }
    out
}

struct RawCluster {
    members: Vec<String>,
    min_cosine: f32,
    mean_cosine: f32,
}

/// Greedy all-pairs-threshold clustering over bounded unassigned candidates.
///
/// Prevents transitive chaining because every added member must meet
/// `>= options.cluster_min_cosine` against all existing members in the cluster.
/// Candidate count is capped at [`MAX_CLUSTER_CANDIDATES`] and stored
/// undirected seed edges (`left < right`) are capped at [`MAX_CLUSTER_EDGES`]
/// without building duplicate symmetric adjacency lists.
fn emerging_clusters(
    ids: &[&str],
    by_id: &BTreeMap<&str, &[f32]>,
    options: RoomSuggestOptions,
) -> Vec<RawCluster> {
    let ids = &ids[..ids.len().min(MAX_CLUSTER_CANDIDATES)];
    if options.max_clusters == 0 || options.max_cluster_size < 2 || ids.len() < 2 {
        return Vec::new();
    }
    let vectors: Vec<&[f32]> = ids.iter().map(|id| by_id[id]).collect();
    let per_node_edge_cap = (MAX_CLUSTER_EDGES / ids.len().max(1)).max(1);
    let mut edges: Vec<(u32, u32, f32)> = Vec::new();
    let mut row_edges: Vec<(u32, u32, f32)> = Vec::new();
    for left in 0..ids.len() {
        let left_vec = vectors[left];
        row_edges.clear();
        for (right, right_vec) in vectors.iter().enumerate().skip(left + 1) {
            let score = cosine_unit(left_vec, right_vec);
            if score >= options.cluster_min_cosine {
                row_edges.push((left as u32, right as u32, score));
            }
        }
        if row_edges.len() > per_node_edge_cap {
            compact_cluster_edges(&mut row_edges, per_node_edge_cap);
        }
        edges.extend_from_slice(&row_edges);
        if edges.len() >= MAX_CLUSTER_EDGES * 2 {
            compact_cluster_edges(&mut edges, MAX_CLUSTER_EDGES);
        }
    }
    if edges.is_empty() {
        return Vec::new();
    }
    edges.sort_unstable_by(compare_cluster_edges);
    edges.truncate(MAX_CLUSTER_EDGES);

    let mut assigned = vec![false; ids.len()];
    let mut clusters = Vec::new();
    for &(u, v, _) in &edges {
        let u = u as usize;
        let v = v as usize;
        if assigned[u] || assigned[v] {
            continue;
        }
        assigned[u] = true;
        assigned[v] = true;
        let mut members = vec![u, v];

        // Greedy all-pairs-threshold candidate pool: unassigned nodes meeting
        // `>= cluster_min_cosine` against every existing cluster member.
        let mut candidates: Vec<(usize, f32)> = Vec::new();
        if members.len() < options.max_cluster_size {
            for node in 0..ids.len() {
                if assigned[node] {
                    continue;
                }
                let su = cosine_unit(vectors[u], vectors[node]);
                if su < options.cluster_min_cosine {
                    continue;
                }
                let sv = cosine_unit(vectors[v], vectors[node]);
                if sv >= options.cluster_min_cosine {
                    candidates.push((node, su + sv));
                }
            }
        }
        while members.len() < options.max_cluster_size && !candidates.is_empty() {
            let best_pos = candidates
                .iter()
                .enumerate()
                .max_by(|(_, left), (_, right)| {
                    left.1
                        .total_cmp(&right.1)
                        .then_with(|| right.0.cmp(&left.0))
                })
                .map(|(idx, _)| idx)
                .expect("candidates non-empty");
            let (chosen, _) = candidates[best_pos];
            assigned[chosen] = true;
            members.push(chosen);
            if members.len() >= options.max_cluster_size {
                break;
            }
            let chosen_vec = vectors[chosen];
            candidates.retain_mut(|(node, sum_score)| {
                if assigned[*node] {
                    return false;
                }
                let score = cosine_unit(chosen_vec, vectors[*node]);
                if score >= options.cluster_min_cosine {
                    *sum_score += score;
                    true
                } else {
                    false
                }
            });
        }

        members.sort_unstable();
        let (min_cosine, mean_cosine) = cluster_cosine_stats(&members, &vectors);
        clusters.push(RawCluster {
            members: members
                .into_iter()
                .map(|idx| ids[idx].to_string())
                .collect(),
            min_cosine,
            mean_cosine,
        });
    }

    clusters.sort_by(|left, right| {
        right
            .mean_cosine
            .total_cmp(&left.mean_cosine)
            .then_with(|| right.members.len().cmp(&left.members.len()))
            .then_with(|| left.members.first().cmp(&right.members.first()))
            .then_with(|| left.members.cmp(&right.members))
    });
    clusters.truncate(options.max_clusters);
    clusters
}

fn compare_cluster_edges(left: &(u32, u32, f32), right: &(u32, u32, f32)) -> std::cmp::Ordering {
    right
        .2
        .total_cmp(&left.2)
        .then_with(|| left.0.cmp(&right.0))
        .then_with(|| left.1.cmp(&right.1))
}

fn compact_cluster_edges(edges: &mut Vec<(u32, u32, f32)>, cap: usize) {
    if edges.len() <= cap {
        return;
    }
    edges.select_nth_unstable_by(cap, compare_cluster_edges);
    edges.truncate(cap);
}

fn cluster_cosine_stats(members: &[usize], vectors: &[&[f32]]) -> (f32, f32) {
    let mut min_cosine = f32::MAX;
    let mut sum = 0.0f64;
    let mut pairs = 0usize;
    for (offset, &left) in members.iter().enumerate() {
        for &right in members.iter().skip(offset + 1) {
            let score = cosine_unit(vectors[left], vectors[right]);
            if score < min_cosine {
                min_cosine = score;
            }
            sum += f64::from(score);
            pairs += 1;
        }
    }
    if pairs == 0 {
        (0.0, 0.0)
    } else {
        (min_cosine, (sum / pairs as f64) as f32)
    }
}

fn consistent_dims(existing: &BTreeMap<String, ExistingEmbedding>) -> Option<usize> {
    let mut dims = existing
        .values()
        .filter(|row| decode_f32_le(&row.blob, row.dims).is_ok())
        .map(|row| row.dims);
    let first = dims.next()?;
    if dims.all(|value| value == first) {
        Some(first)
    } else {
        None
    }
}

fn load_embed_inputs(conn: &Connection) -> Result<Vec<EmbedInput>> {
    if !table_exists(conn, "capsules")? {
        return Ok(Vec::new());
    }
    let has_sessions = table_exists(conn, "sessions")?;
    let has_overrides = has_sessions && table_exists(conn, "session_overrides")?;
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
    let custom_expr = if has_overrides {
        "o.custom_title"
    } else {
        "NULL"
    };
    let title_expr = if has_sessions { "s.title" } else { "NULL" };
    let sql = format!(
        "SELECT c.source_id, {custom_expr}, {title_expr}, COALESCE(c.search_text, ''), COALESCE(c.capsule_fingerprint, '')
         FROM capsules AS c
         {session_join}
         {override_join}
         ORDER BY c.source_id"
    );
    let mut statement = conn.prepare(&sql).map_err(storage)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let mut inputs = Vec::with_capacity(rows.len());
    for (source_id, custom, title, search_text, capsule_fp) in rows {
        let display = resolve_display_title(custom.as_deref(), title.as_deref().unwrap_or(""));
        let text = document_embed_text(&display, &search_text);
        let fingerprint = embed_fingerprint(&capsule_fp, &text);
        inputs.push(EmbedInput {
            source_id,
            text,
            fingerprint,
        });
    }
    Ok(inputs)
}

fn load_existing_embeddings(
    conn: &Connection,
    model: &str,
) -> Result<BTreeMap<String, ExistingEmbedding>> {
    if !table_exists(conn, "capsule_embeddings")? {
        return Ok(BTreeMap::new());
    }
    let mut statement = conn
        .prepare(
            "SELECT source_id, dims, capsule_fingerprint, vec
             FROM capsule_embeddings
             WHERE model = ?1",
        )
        .map_err(storage)?;
    let rows = statement
        .query_map([model], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Vec<u8>>(3)?,
            ))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let mut map = BTreeMap::new();
    for (source_id, dims, fingerprint, blob) in rows {
        let dims = usize::try_from(dims).unwrap_or(0);
        map.insert(
            source_id,
            ExistingEmbedding {
                dims,
                fingerprint,
                blob,
            },
        );
    }
    Ok(map)
}

fn load_aligned_embeddings(conn: &Connection, model: &str) -> Result<Vec<AlignedEmbedding>> {
    if !table_exists(conn, "capsule_embeddings")? || !table_exists(conn, "capsules")? {
        return Ok(Vec::new());
    }
    let expected_dims = known_model_dims(model);
    let has_sessions = table_exists(conn, "sessions")?;
    let has_overrides = has_sessions && table_exists(conn, "session_overrides")?;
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
    let custom_expr = if has_overrides {
        "o.custom_title"
    } else {
        "NULL"
    };
    let title_expr = if has_sessions { "s.title" } else { "NULL" };
    let updated_expr = if has_sessions {
        "COALESCE(s.updated_at, '')"
    } else {
        "''"
    };
    let sql = format!(
        "SELECT e.source_id,
                e.dims,
                e.capsule_fingerprint,
                e.vec,
                {custom_expr},
                {title_expr},
                COALESCE(c.search_text, ''),
                COALESCE(c.capsule_fingerprint, ''),
                {updated_expr}
         FROM capsule_embeddings AS e
         JOIN capsules AS c ON c.source_id = e.source_id
         {session_join}
         {override_join}
         WHERE e.model = ?1
         ORDER BY e.source_id"
    );
    let mut statement = conn.prepare(&sql).map_err(storage)?;
    let rows = statement
        .query_map([model], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Vec<u8>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
            ))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let mut aligned = Vec::new();
    for (source_id, dims, stored_fp, blob, custom, title, search_text, capsule_fp, updated_at) in
        rows
    {
        let display = resolve_display_title(custom.as_deref(), title.as_deref().unwrap_or(""));
        let embed_text = document_embed_text(&display, &search_text);
        let current_fp = embed_fingerprint(&capsule_fp, &embed_text);
        if stored_fp != current_fp {
            continue;
        }
        let Ok(dims) = usize::try_from(dims) else {
            continue;
        };
        if dims == 0 {
            continue;
        }
        if let Some(expected) = expected_dims {
            if dims != expected {
                continue;
            }
        }
        let Ok(values) = decode_f32_le(&blob, dims) else {
            continue;
        };
        aligned.push(AlignedEmbedding {
            source_id,
            updated_at,
            unit: l2_normalize(&values),
        });
    }
    Ok(aligned)
}

fn load_room_members(conn: &Connection) -> Result<BTreeMap<String, Vec<String>>> {
    if !table_exists(conn, "room_members")? {
        return Ok(BTreeMap::new());
    }
    let mut statement = conn
        .prepare(
            "SELECT room_name, source_id
             FROM room_members
             ORDER BY room_name, source_id",
        )
        .map_err(storage)?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(storage)?;
    let mut rooms: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (room, source_id) in rows {
        rooms.entry(room).or_default().push(source_id);
    }
    Ok(rooms)
}

fn hydrate_recalls(conn: &Connection, ids: &[String]) -> Result<Vec<IndexRecall>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let has_overrides = table_exists(conn, "session_overrides")?;
    let title_sql = if has_overrides {
        "COALESCE(NULLIF(o.custom_title, ''), NULLIF(s.title, ''), '')"
    } else {
        "COALESCE(NULLIF(s.title, ''), '')"
    };
    let override_join = if has_overrides {
        "LEFT JOIN session_overrides AS o ON o.source_id = s.source_id AND o.project_key = s.project_key"
    } else {
        ""
    };
    let sql = format!(
        "SELECT COALESCE(s.session_handle, ''),
                s.adapter,
                {title_sql},
                COALESCE(c.search_text, ''),
                s.source_id
         FROM sessions AS s
         JOIN capsules AS c ON c.source_id = s.source_id
         {override_join}
         WHERE s.source_id = ?1"
    );
    let mut statement = conn.prepare(&sql).map_err(storage)?;
    let has_tags = table_exists(conn, "session_tags")?;
    let mut found = Vec::with_capacity(ids.len());
    for source_id in ids {
        let row = statement
            .query_row([source_id], |record| {
                Ok(IndexRecall {
                    handle: record.get(0)?,
                    harness: record.get(1)?,
                    title: record.get(2)?,
                    summary: record.get(3)?,
                    directory: String::new(),
                    source_id: record.get(4)?,
                })
            })
            .optional()
            .map_err(storage)?;
        if let Some(mut hit) = row {
            if has_tags {
                let tag: Option<String> = conn
                    .query_row(
                        "SELECT tag FROM session_tags WHERE source_id = ?1 ORDER BY tag LIMIT 1",
                        [source_id],
                        |record| record.get(0),
                    )
                    .optional()
                    .map_err(storage)?;
                if let Some(tag) = tag {
                    hit.directory = tag;
                }
            }
            found.push(hit);
        }
    }
    Ok(found)
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    Ok(found.is_some())
}

fn dot(left: &[f32], right: &[f32]) -> f32 {
    let mut acc = 0.0f32;
    let width = left.len().min(right.len());
    for index in 0..width {
        acc += left[index] * right[index];
    }
    acc
}

fn l2_normalize(values: &[f32]) -> Vec<f32> {
    let mut norm_sq = 0.0f32;
    for value in values {
        norm_sq += value * value;
    }
    if norm_sq == 0.0 {
        return values.to_vec();
    }
    let scale = 1.0 / norm_sq.sqrt();
    values.iter().map(|value| value * scale).collect()
}

fn mean_unit(vectors: &[&[f32]]) -> Option<Vec<f32>> {
    let dims = vectors.first()?.len();
    if dims == 0 || vectors.iter().any(|vector| vector.len() != dims) {
        return None;
    }
    let mut acc = vec![0.0f32; dims];
    for vector in vectors {
        for (slot, value) in acc.iter_mut().zip(vector.iter()) {
            *slot += *value;
        }
    }
    let scale = 1.0 / vectors.len() as f32;
    for value in &mut acc {
        *value *= scale;
    }
    Some(l2_normalize(&acc))
}

fn cosine_unit(left: &[f32], right: &[f32]) -> f32 {
    if left.len() != right.len() {
        return 0.0;
    }
    dot(left, right)
}

fn embeddings_required() -> TangError {
    TangError::new(
        "embeddings-required",
        "No current embeddings for this model. Run tang index --embed. Hybrid recall does not fall back to FTS.",
    )
}

fn endpoint_refused() -> TangError {
    TangError::new(
        "embed-endpoint-refused",
        "Refusing embed endpoint. Only loopback http://127.0.0.1, http://localhost, and http://[::1] (optional port) are allowed.",
    )
}

fn embed_unavailable(message: impl Into<String>) -> TangError {
    TangError::new("embed-unavailable", message.into())
}

fn json_embedding(value: &Value) -> Result<Vec<f32>> {
    let Some(items) = value.as_array() else {
        return Err(TangError::new(
            "invalid-embedding",
            "Embedding value was not an array.",
        ));
    };
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        let Some(number) = item.as_f64() else {
            return Err(TangError::new(
                "invalid-embedding",
                "Embedding value was not a number.",
            ));
        };
        values.push(number as f32);
    }
    Ok(values)
}

fn http_post(
    endpoint: &EmbedEndpoint,
    path: &str,
    body: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>> {
    let mut stream = TcpStream::connect_timeout(&endpoint.addr, timeout).map_err(|error| {
        embed_unavailable(format!(
            "Could not connect to Ollama at {}: {error}",
            endpoint.origin
        ))
    })?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|error| embed_unavailable(format!("Could not set read timeout: {error}")))?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|error| embed_unavailable(format!("Could not set write timeout: {error}")))?;
    let header = format!(
        "POST {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: tang\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        endpoint.host_header,
        body.len()
    );
    stream.write_all(header.as_bytes()).map_err(|error| {
        embed_unavailable(format!(
            "Could not write to Ollama at {}: {error}",
            endpoint.origin
        ))
    })?;
    stream.write_all(body).map_err(|error| {
        embed_unavailable(format!(
            "Could not write to Ollama at {}: {error}",
            endpoint.origin
        ))
    })?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let read = stream.read(&mut buf).map_err(|error| {
            embed_unavailable(format!(
                "Could not read from Ollama at {}: {error}",
                endpoint.origin
            ))
        })?;
        if read == 0 {
            break;
        }
        if raw.len().saturating_add(read) > MAX_HTTP_RESPONSE {
            return Err(embed_unavailable(format!(
                "Ollama response from {} exceeded {MAX_HTTP_RESPONSE} bytes.",
                endpoint.origin
            )));
        }
        raw.extend_from_slice(&buf[..read]);
    }
    let (status, payload) = split_http_response(&raw)?;
    if status != 200 {
        let snippet = String::from_utf8_lossy(&payload);
        let snippet = snippet.chars().take(240).collect::<String>();
        return Err(embed_unavailable(format!(
            "Ollama at {} returned HTTP {status}: {snippet}",
            endpoint.origin
        )));
    }
    Ok(payload)
}

fn split_http_response(raw: &[u8]) -> Result<(u16, Vec<u8>)> {
    let split_at = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| embed_unavailable("Ollama returned a truncated HTTP response."))?;
    let head = std::str::from_utf8(&raw[..split_at])
        .map_err(|_| embed_unavailable("Ollama returned a non-UTF8 HTTP header."))?;
    let rest = &raw[split_at + 4..];
    let status_line = head.lines().next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| embed_unavailable("Ollama returned no HTTP status."))?;
    let mut chunked = false;
    let mut content_length = None;
    for line in head.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        } else if name.eq_ignore_ascii_case("content-length") {
            content_length = value.trim().parse::<usize>().ok();
        }
    }
    let body = if chunked {
        decode_chunked(rest)?
    } else if let Some(length) = content_length {
        if rest.len() < length {
            return Err(embed_unavailable(
                "Ollama response ended before Content-Length.",
            ));
        }
        rest[..length].to_vec()
    } else {
        rest.to_vec()
    };
    Ok((status, body))
}

fn decode_chunked(mut body: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = body
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or_else(|| embed_unavailable("Truncated chunked Ollama response."))?;
        let line = std::str::from_utf8(&body[..line_end])
            .map_err(|_| embed_unavailable("Invalid chunk size in Ollama response."))?;
        let size_hex = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| embed_unavailable("Invalid chunk size in Ollama response."))?;
        body = &body[line_end + 2..];
        if size == 0 {
            break;
        }
        let end = size
            .checked_add(2)
            .ok_or_else(|| embed_unavailable("Invalid chunk size in Ollama response."))?;
        if body.len() < end {
            return Err(embed_unavailable("Truncated chunked Ollama response."));
        }
        out.extend_from_slice(&body[..size]);
        if &body[size..end] != b"\r\n" {
            return Err(embed_unavailable("Malformed chunked Ollama response."));
        }
        body = &body[end..];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_endpoint_policy() {
        let allowed = [
            "http://127.0.0.1:11434",
            "http://127.0.0.1",
            "http://127.0.0.1:11434/",
            "http://localhost",
            "http://localhost:11434",
            "http://LocalHost:11434",
            "http://[::1]",
            "http://[::1]:11434",
            "http://[::1]:11434/",
        ];
        for raw in allowed {
            let parsed = parse_loopback_endpoint(raw).unwrap_or_else(|error| {
                panic!(
                    "{raw} should be accepted, got {} {}",
                    error.code, error.message
                )
            });
            assert!(
                parsed.addr.ip().is_loopback(),
                "{raw} connected to {}",
                parsed.addr
            );
        }
        assert_eq!(
            parse_loopback_endpoint("http://127.0.0.1:11434")
                .unwrap()
                .addr
                .port(),
            11434
        );
        assert_eq!(
            parse_loopback_endpoint("http://localhost:11434")
                .unwrap()
                .addr
                .ip(),
            std::net::IpAddr::V4(Ipv4Addr::LOCALHOST)
        );

        let refused = [
            "https://127.0.0.1:11434",
            "http://127.0.0.2:11434",
            "http://0.0.0.0:11434",
            "http://169.254.169.254",
            "http://192.168.1.1",
            "http://example.com",
            "http://localhost.localdomain",
            "http://127.0.0.1.nip.io",
            "http://user:pass@127.0.0.1:11434",
            "http://127.0.0.1:11434/api",
            "http://127.0.0.1:11434?x=1",
            "http://[fe80::1]:11434",
            "http://[::1%25lo0]:11434",
            "ftp://127.0.0.1",
            "",
            "http://127.0.0.1:0",
            "http://127.0.0.1:",
        ];
        for raw in refused {
            let error = parse_loopback_endpoint(raw).expect_err(raw);
            assert_eq!(error.code, "embed-endpoint-refused", "{raw}");
            assert!(
                !error.message.contains("user:pass"),
                "refused endpoint error must not echo credentials: {}",
                error.message
            );
        }
    }

    #[test]
    fn decode_chunked_handles_huge_chunk_size_without_overflow() {
        for payload in [
            b"ffffffffffffffff\r\n".as_slice(),
            b"fffffffffffffffe\r\n".as_slice(),
        ] {
            let error = decode_chunked(payload).unwrap_err();
            assert_eq!(error.code, "embed-unavailable");
        }
        assert_eq!(
            decode_chunked(b"5\r\nhello\r\n0\r\n\r\n").unwrap(),
            b"hello"
        );
    }

    #[test]
    fn rejects_empty_and_non_finite_vectors() {
        assert_eq!(encode_f32_le(&[]).unwrap_err().code, "invalid-embedding");
        assert_eq!(
            encode_f32_le(&[f32::NAN]).unwrap_err().code,
            "invalid-embedding"
        );
        assert_eq!(
            encode_f32_le(&[1.0, f32::INFINITY]).unwrap_err().code,
            "invalid-embedding"
        );
        let bytes = encode_f32_le(&[0.5, -1.25]).unwrap();
        assert_eq!(bytes.len(), 8);
        let decoded = decode_f32_le(&bytes, 2).unwrap();
        assert_eq!(decoded[0].to_bits(), 0.5f32.to_bits());
        assert_eq!(decoded[1].to_bits(), (-1.25f32).to_bits());
        assert_eq!(
            decode_f32_le(&bytes, 3).unwrap_err().code,
            "invalid-embedding"
        );
        let mut nan_bits = bytes.clone();
        nan_bits[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(
            decode_f32_le(&nan_bits, 2).unwrap_err().code,
            "invalid-embedding"
        );
    }
}
