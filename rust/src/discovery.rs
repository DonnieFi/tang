//! Current-project browse and full-text search.

use crate::error::{storage, Result, TangError};
use crate::index_store::{capsules_fts_schema, CapsulesFtsSchema};
use rusqlite::{Connection, OptionalExtension};

/// Weighted BM25 expression for the 6-column `capsules_fts` table:
/// (source_id=0.0, project_key=0.0, title=5.0, labels=3.0, project=2.0, search_text=1.0).
pub const CAPSULES_FTS_BM25_EXPR: &str = "bm25(capsules_fts, 0.0, 0.0, 5.0, 3.0, 2.0, 1.0)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortMode {
    #[default]
    Relevance,
    Recent,
}

impl SortMode {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "relevance" => Ok(Self::Relevance),
            "recent" => Ok(Self::Recent),
            _ => Err(TangError::new(
                "invalid-sort",
                "Sort mode must be relevance or recent.",
            )),
        }
    }

    pub fn parse_opt(raw: Option<&str>) -> Result<Self> {
        match raw {
            Some(value) => Self::parse(value),
            None => Ok(Self::Relevance),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiscoveryQuery<'a> {
    pub text: Option<&'a str>,
    pub harness: Option<&'a str>,
    pub directory: Option<&'a str>,
    pub model: Option<&'a str>,
    pub url: Option<&'a str>,
    pub include_unavailable: bool,
    pub limit: i64,
    pub sort: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveryRow {
    pub source_id: String,
    pub handle: String,
    pub harness: String,
    pub title: String,
    pub health: String,
    pub updated_at: String,
    pub native_available: bool,
    pub snippet: Option<String>,
    pub directory: String,
}

pub fn browse(
    db: &Connection,
    project_key: Option<&str>,
    query: &DiscoveryQuery<'_>,
) -> Result<Vec<DiscoveryRow>> {
    validate_limit(query.limit)?;
    let _ = SortMode::parse_opt(query.sort)?;
    let overrides = table_exists(db, "session_overrides")?;
    let has_metadata = table_exists(db, "session_metadata")?;
    let title_sql = title_expr(overrides);
    let join_sql = override_join(overrides);
    let filters = extra_filters(query, has_metadata);
    let (scope, scope_params) = project_scope(project_key);
    let sql = format!(
        "SELECT s.source_id,
                COALESCE(s.session_handle, ''),
                s.adapter,
                {title_sql},
                s.health,
                s.updated_at,
                s.native_available,
                c.content_json
         FROM sessions AS s
         JOIN capsules AS c ON c.source_id = s.source_id
         {join_sql}
         WHERE {scope}{filters}
         ORDER BY s.updated_at DESC, s.source_id
         LIMIT ?"
    );
    let mut params = scope_params;
    push_filters(&mut params, query, has_metadata);
    params.push(query.limit.to_string());
    let mut rows = query_rows(db, &sql, &params, SnippetSource::Content)?;
    attach_directories(db, &mut rows)?;
    Ok(rows)
}

pub fn search_project(
    db: &Connection,
    project_key: Option<&str>,
    query: &DiscoveryQuery<'_>,
) -> Result<Vec<DiscoveryRow>> {
    validate_limit(query.limit)?;
    let sort = SortMode::parse_opt(query.sort)?;
    let Some(text) = query.text.map(str::trim).filter(|value| !value.is_empty()) else {
        if model_param(query.model).is_some() || url_param(query.url).is_some() {
            return browse(db, project_key, query);
        }
        return Err(TangError::new(
            "empty-query",
            "Search query must not be empty.",
        ));
    };
    let schema = match capsules_fts_schema(db)? {
        CapsulesFtsSchema::Missing => {
            crate::index_store::ensure_project_search(db)?;
            CapsulesFtsSchema::MultiColumn
        }
        other => other,
    };
    let (snippet_col, score_expr) = match schema {
        CapsulesFtsSchema::MultiColumn => (5, CAPSULES_FTS_BM25_EXPR),
        CapsulesFtsSchema::Legacy | CapsulesFtsSchema::Missing => (2, "bm25(capsules_fts)"),
    };
    let order_by = match sort {
        SortMode::Relevance => format!("{score_expr} ASC, s.updated_at DESC, s.source_id ASC"),
        SortMode::Recent => format!("s.updated_at DESC, {score_expr} ASC, s.source_id ASC"),
    };
    let overrides = table_exists(db, "session_overrides")?;
    let has_metadata = table_exists(db, "session_metadata")?;
    let title_sql = title_expr(overrides);
    let join_sql = override_join(overrides);
    let filters = extra_filters(query, has_metadata);
    let (scope, scope_params) = project_scope(project_key);
    let sql = format!(
        "SELECT s.source_id,
                COALESCE(s.session_handle, ''),
                s.adapter,
                {title_sql},
                s.health,
                s.updated_at,
                s.native_available,
                snippet(capsules_fts, {snippet_col}, '[', ']', ' … ', 18)
         FROM capsules_fts
         JOIN sessions AS s ON s.source_id = capsules_fts.source_id
         JOIN capsules AS c ON c.source_id = s.source_id
         {join_sql}
         WHERE capsules_fts MATCH ?
           AND {scope}
           AND capsules_fts.project_key = s.project_key{filters}
         ORDER BY {order_by}
         LIMIT ?"
    );
    let fts_query = normalize_fts_query(text);
    let mut params = vec![fts_query];
    params.extend(scope_params);
    push_filters(&mut params, query, has_metadata);
    params.push(query.limit.to_string());
    let mut rows = query_rows(db, &sql, &params, SnippetSource::Column).map_err(map_search)?;
    attach_directories(db, &mut rows)?;
    Ok(rows)
}

fn validate_limit(limit: i64) -> Result<()> {
    if !(1..=100).contains(&limit) {
        return Err(TangError::new(
            "invalid-limit",
            "Discovery limit must be between 1 and 100.",
        ));
    }
    Ok(())
}

fn title_expr(overrides: bool) -> &'static str {
    if overrides {
        "COALESCE(NULLIF(o.custom_title, ''), NULLIF(s.title, ''), '')"
    } else {
        "COALESCE(NULLIF(s.title, ''), '')"
    }
}

fn override_join(overrides: bool) -> &'static str {
    if overrides {
        "LEFT JOIN session_overrides AS o
            ON o.source_id = s.source_id AND o.project_key = s.project_key"
    } else {
        ""
    }
}

fn project_scope(project_key: Option<&str>) -> (String, Vec<String>) {
    match project_key.map(str::trim).filter(|value| !value.is_empty()) {
        Some(key) => ("s.project_key = ?".to_string(), vec![key.to_string()]),
        None => ("1 = 1".to_string(), Vec::new()),
    }
}

fn extra_filters(query: &DiscoveryQuery<'_>, has_metadata: bool) -> String {
    let mut sql = String::new();
    if !query.include_unavailable {
        sql.push_str(" AND s.native_available != 0");
    }
    if harness_param(query.harness).is_some() {
        sql.push_str(" AND LOWER(s.adapter) = LOWER(?)");
    }
    if directory_param(query.directory).is_some() {
        sql.push_str(
            " AND EXISTS (
                SELECT 1 FROM session_tags AS t
                WHERE t.source_id = s.source_id AND instr(t.tag, ?) > 0
            )",
        );
    }
    append_metadata_filter_sql(&mut sql, query.model, query.url, has_metadata);
    sql
}

fn push_filters(params: &mut Vec<String>, query: &DiscoveryQuery<'_>, has_metadata: bool) {
    if let Some(harness) = harness_param(query.harness) {
        params.push(harness);
    }
    if let Some(directory) = directory_param(query.directory) {
        params.push(directory);
    }
    if has_metadata {
        if let Some(model) = model_param(query.model) {
            params.push(model);
        }
        if let Some(url) = url_param(query.url) {
            params.push(url);
        }
    }
}

fn append_metadata_filter_sql(
    sql: &mut String,
    model: Option<&str>,
    url: Option<&str>,
    has_metadata: bool,
) {
    if model_param(model).is_some() {
        if has_metadata {
            sql.push_str(
                " AND EXISTS (
                    SELECT 1 FROM session_metadata AS m
                    WHERE m.source_id = s.source_id
                      AND EXISTS (
                          SELECT 1 FROM json_each(
                              CASE WHEN json_valid(m.models_json) THEN m.models_json ELSE '[]' END
                          )
                          WHERE typeof(value) = 'text' AND instr(lower(value), lower(?)) > 0
                      )
                )",
            );
        } else {
            sql.push_str(" AND 0 = 1");
        }
    }
    if url_param(url).is_some() {
        if has_metadata {
            sql.push_str(
                " AND EXISTS (
                    SELECT 1 FROM session_metadata AS m
                    WHERE m.source_id = s.source_id
                      AND EXISTS (
                          SELECT 1 FROM json_each(
                              CASE WHEN json_valid(m.urls_json) THEN m.urls_json ELSE '[]' END
                          )
                          WHERE typeof(value) = 'text' AND instr(lower(value), lower(?)) > 0
                      )
                )",
            );
        } else {
            sql.push_str(" AND 0 = 1");
        }
    }
}

fn model_param(model: Option<&str>) -> Option<String> {
    model
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn url_param(url: Option<&str>) -> Option<String> {
    url.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn directory_param(directory: Option<&str>) -> Option<String> {
    directory
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn harness_param(harness: Option<&str>) -> Option<String> {
    harness
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| value.to_ascii_lowercase())
}

enum SnippetSource {
    Content,
    Column,
}

fn query_rows(
    db: &Connection,
    sql: &str,
    params: &[String],
    snippets: SnippetSource,
) -> Result<Vec<DiscoveryRow>> {
    let mut statement = db.prepare(sql).map_err(storage)?;
    let mut rows = statement
        .query(rusqlite::params_from_iter(params.iter()))
        .map_err(storage)?;
    let mut found = Vec::new();
    while let Some(row) = rows.next().map_err(storage)? {
        let snippet = match snippets {
            SnippetSource::Content => {
                let content: String = row.get(7).map_err(storage)?;
                first_user_snippet(&content)
            }
            SnippetSource::Column => {
                let snippet: Option<String> = row.get(7).map_err(storage)?;
                snippet.filter(|value| !value.trim().is_empty())
            }
        };
        found.push(DiscoveryRow {
            source_id: row.get(0).map_err(storage)?,
            handle: row.get(1).map_err(storage)?,
            harness: row.get(2).map_err(storage)?,
            title: row.get(3).map_err(storage)?,
            health: row.get(4).map_err(storage)?,
            updated_at: row.get(5).map_err(storage)?,
            native_available: row.get::<_, i64>(6).map_err(storage)? != 0,
            snippet,
            directory: String::new(),
        });
    }
    Ok(found)
}

fn first_user_snippet(content_json: &str) -> Option<String> {
    let content: serde_json::Value = serde_json::from_str(content_json).ok()?;
    let excerpts = content.get("excerpts")?.as_array()?;
    for excerpt in excerpts {
        if excerpt.get("role").and_then(serde_json::Value::as_str) != Some("user") {
            continue;
        }
        let Some(text) = excerpt.get("text").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            return Some(collapsed);
        }
    }
    None
}

fn attach_directories(db: &Connection, rows: &mut [DiscoveryRow]) -> Result<()> {
    if rows.is_empty() || !table_exists(db, "session_tags")? {
        return Ok(());
    }
    for row in rows {
        let tag: Option<String> = db
            .query_row(
                "SELECT tag FROM session_tags WHERE source_id = ?1 ORDER BY tag LIMIT 1",
                [&row.source_id],
                |record| record.get(0),
            )
            .optional()
            .map_err(storage)?;
        if let Some(tag) = tag {
            row.directory = tag;
        }
    }
    Ok(())
}

pub struct IndexRecall {
    pub handle: String,
    pub harness: String,
    pub title: String,
    pub summary: String,
    pub directory: String,
    pub source_id: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IndexRecallFilter<'a> {
    pub harness: Option<&'a str>,
    pub model: Option<&'a str>,
    pub url: Option<&'a str>,
}

pub fn recall_index(db: &Connection, text: &str, limit: i64) -> Result<Vec<IndexRecall>> {
    recall_index_sorted(db, text, limit, SortMode::Relevance)
}

pub fn recall_index_sorted(
    db: &Connection,
    text: &str,
    limit: i64,
    sort: SortMode,
) -> Result<Vec<IndexRecall>> {
    recall_index_filtered(db, Some(text), &IndexRecallFilter::default(), limit, sort)
}

pub fn recall_index_filtered(
    db: &Connection,
    text: Option<&str>,
    filter: &IndexRecallFilter<'_>,
    limit: i64,
    sort: SortMode,
) -> Result<Vec<IndexRecall>> {
    validate_limit(limit)?;
    let text = text.map(str::trim).filter(|value| !value.is_empty());
    let has_filter = harness_param(filter.harness).is_some()
        || model_param(filter.model).is_some()
        || url_param(filter.url).is_some();
    if text.is_none() && !has_filter {
        return Err(TangError::new(
            "empty-query",
            "Provide a query or a label, category, harness, model, or url filter.",
        ));
    }
    let overrides = table_exists(db, "session_overrides")?;
    let has_metadata = table_exists(db, "session_metadata")?;
    let title_sql = title_expr(overrides);
    let join_sql = override_join(overrides);

    let mut filter_sql = String::new();
    let mut filter_params: Vec<rusqlite::types::Value> = Vec::new();
    if let Some(harness) = harness_param(filter.harness) {
        filter_sql.push_str(" AND LOWER(s.adapter) = LOWER(?)");
        filter_params.push(rusqlite::types::Value::Text(harness));
    }
    append_metadata_filter_sql(&mut filter_sql, filter.model, filter.url, has_metadata);
    if has_metadata {
        if let Some(model) = model_param(filter.model) {
            filter_params.push(rusqlite::types::Value::Text(model));
        }
        if let Some(url) = url_param(filter.url) {
            filter_params.push(rusqlite::types::Value::Text(url));
        }
    }

    let mut params: Vec<rusqlite::types::Value> = Vec::new();
    let sql = if let Some(text) = text {
        let schema = capsules_fts_schema(db)?;
        match schema {
            CapsulesFtsSchema::MultiColumn | CapsulesFtsSchema::Legacy => {
                let score_expr = match schema {
                    CapsulesFtsSchema::MultiColumn => CAPSULES_FTS_BM25_EXPR,
                    CapsulesFtsSchema::Legacy | CapsulesFtsSchema::Missing => "bm25(capsules_fts)",
                };
                let order_by = match sort {
                    SortMode::Relevance => {
                        format!("{score_expr} ASC, s.updated_at DESC, s.source_id ASC")
                    }
                    SortMode::Recent => {
                        format!("s.updated_at DESC, {score_expr} ASC, s.source_id ASC")
                    }
                };
                params.push(rusqlite::types::Value::Text(normalize_fts_query(text)));
                params.extend(filter_params);
                params.push(rusqlite::types::Value::Integer(limit));
                format!(
                    "SELECT COALESCE(s.session_handle, ''),
                            s.adapter,
                            {title_sql},
                            c.search_text,
                            s.source_id
                     FROM capsules_fts
                     JOIN sessions AS s ON s.source_id = capsules_fts.source_id
                     JOIN capsules AS c ON c.source_id = s.source_id
                     {join_sql}
                     WHERE capsules_fts MATCH ?{filter_sql}
                     ORDER BY {order_by}
                     LIMIT ?"
                )
            }
            CapsulesFtsSchema::Missing => {
                params.push(rusqlite::types::Value::Text(text.to_string()));
                params.extend(filter_params);
                params.push(rusqlite::types::Value::Integer(limit));
                format!(
                    "SELECT COALESCE(s.session_handle, ''),
                            s.adapter,
                            {title_sql},
                            c.search_text,
                            s.source_id
                     FROM sessions AS s
                     JOIN capsules AS c ON c.source_id = s.source_id
                     {join_sql}
                     WHERE c.search_text LIKE '%' || ? || '%'{filter_sql}
                     ORDER BY s.updated_at DESC, s.source_id ASC
                     LIMIT ?"
                )
            }
        }
    } else {
        params.extend(filter_params);
        params.push(rusqlite::types::Value::Integer(limit));
        format!(
            "SELECT COALESCE(s.session_handle, ''),
                    s.adapter,
                    {title_sql},
                    c.search_text,
                    s.source_id
             FROM sessions AS s
             JOIN capsules AS c ON c.source_id = s.source_id
             {join_sql}
             WHERE 1 = 1{filter_sql}
             ORDER BY s.updated_at DESC, s.source_id ASC
             LIMIT ?"
        )
    };
    let mut statement = db.prepare(&sql).map_err(storage)?;
    let mut rows = statement
        .query(rusqlite::params_from_iter(params.iter()))
        .map_err(|error| map_search(storage(error)))?;
    let mut found = Vec::new();
    while let Some(row) = rows.next().map_err(|error| map_search(storage(error)))? {
        let source_id: String = row.get(4).map_err(storage)?;
        let summary: String = row.get(3).map_err(storage)?;
        found.push(IndexRecall {
            handle: row.get(0).map_err(storage)?,
            harness: row.get(1).map_err(storage)?,
            title: row.get(2).map_err(storage)?,
            summary,
            directory: String::new(),
            source_id,
        });
    }
    drop(rows);
    drop(statement);
    if table_exists(db, "session_tags")? {
        for hit in &mut found {
            let tag: Option<String> = db
                .query_row(
                    "SELECT tag FROM session_tags WHERE source_id = ?1 ORDER BY tag LIMIT 1",
                    [&hit.source_id],
                    |record| record.get(0),
                )
                .optional()
                .map_err(storage)?;
            if let Some(tag) = tag {
                hit.directory = tag;
            }
        }
    }
    Ok(found)
}

pub fn matches_metadata_filters(
    db: &Connection,
    source_id: &str,
    model: Option<&str>,
    url: Option<&str>,
) -> Result<bool> {
    let model = model_param(model);
    let url = url_param(url);
    if model.is_none() && url.is_none() {
        return Ok(true);
    }
    if !table_exists(db, "session_metadata")? {
        return Ok(false);
    }
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT models_json, urls_json FROM session_metadata WHERE source_id = ?1",
            [source_id],
            |record| Ok((record.get(0)?, record.get(1)?)),
        )
        .optional()
        .map_err(storage)?;
    let Some((models_json, urls_json)) = row else {
        return Ok(false);
    };
    if let Some(needle) = model {
        if !json_array_contains_substr(&models_json, &needle) {
            return Ok(false);
        }
    }
    if let Some(needle) = url {
        if !json_array_contains_substr(&urls_json, &needle) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn json_array_contains_substr(raw_json: &str, needle: &str) -> bool {
    let needle_lower = needle.to_lowercase();
    let Ok(items) = serde_json::from_str::<Vec<String>>(raw_json) else {
        return false;
    };
    items
        .iter()
        .any(|item| item.to_lowercase().contains(&needle_lower))
}

fn table_exists(db: &Connection, name: &str) -> Result<bool> {
    let found: Option<i64> = db
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE name = ?1",
            [name],
            |row| row.get(0),
        )
        .optional()
        .map_err(storage)?;
    Ok(found.is_some())
}

const FTS_COLUMN_SELECTORS: [&str; 4] = ["title:", "labels:", "project:", "search_text:"];

/// Quote bare tokens containing FTS5-hostile punctuation (such as hyphens in
/// `claw-nx` or slashes/dots in `v6/build.py`) while preserving explicit
/// quoted phrases, column selectors (including `title:"zero-copy"` and
/// `labels:"claw-nx"`), parentheses, boolean/NEAR operators, and prefix wildcards.
pub(crate) fn normalize_fts_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    let mut chars = raw.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        if ch.is_whitespace() {
            out.push(ch);
            continue;
        }
        if ch == '"' {
            let mut end = raw.len();
            let mut closed = false;
            for (idx, next) in chars.by_ref() {
                if next == '"' {
                    end = idx + 1;
                    closed = true;
                    break;
                }
            }
            out.push_str(&raw[start..end]);
            if !closed {
                break;
            }
            continue;
        }
        if ch == '(' || ch == ')' {
            out.push(ch);
            continue;
        }
        let mut end = start + ch.len_utf8();
        while let Some(&(idx, next)) = chars.peek() {
            if next.is_whitespace() || next == '(' || next == ')' || next == '"' {
                break;
            }
            end = idx + next.len_utf8();
            chars.next();
        }
        let token = &raw[start..end];
        if FTS_COLUMN_SELECTORS.contains(&token) && matches!(chars.peek(), Some(&(_, '"' | '('))) {
            out.push_str(token);
        } else {
            out.push_str(&normalize_fts_token(token));
        }
    }
    out
}

fn normalize_fts_token(token: &str) -> String {
    if matches!(token, "AND" | "OR" | "NOT" | "NEAR") || token.starts_with("NEAR/") {
        return token.to_string();
    }
    for column in FTS_COLUMN_SELECTORS {
        if let Some(rest) = token.strip_prefix(column) {
            if !rest.is_empty() {
                return format!("{column}{}", normalize_fts_token(rest));
            }
        }
    }
    let (base, wildcard) = match token.strip_suffix('*') {
        Some(prefix) if !prefix.is_empty() => (prefix, true),
        _ => (token, false),
    };
    let has_word_char = base.chars().any(char::is_alphanumeric);
    let needs_quote = has_word_char && base.chars().any(|c| !(c.is_alphanumeric() || c == '_'));
    if needs_quote {
        let escaped = base.replace('"', "\"\"");
        if wildcard {
            format!("\"{escaped}\"*")
        } else {
            format!("\"{escaped}\"")
        }
    } else {
        token.to_string()
    }
}

fn map_search(error: TangError) -> TangError {
    let text = error.message.to_ascii_lowercase();
    if error.code == "storage-unavailable"
        && (text.contains("fts5")
            || text.contains("no such column")
            || text.contains("unterminated string")
            || text.contains("syntax error"))
    {
        TangError::new("malformed-query", "The search query is not valid FTS5.")
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use super::{
        matches_metadata_filters, normalize_fts_query, recall_index_filtered, IndexRecallFilter,
        SortMode,
    };
    use rusqlite::Connection;

    #[test]
    fn preserves_column_selectors_with_quoted_phrases_and_groups() {
        assert_eq!(
            normalize_fts_query(r#"title:"zero-copy""#),
            r#"title:"zero-copy""#
        );
        assert_eq!(
            normalize_fts_query(r#"labels:"claw-nx" AND project:"helios-engine""#),
            r#"labels:"claw-nx" AND project:"helios-engine""#
        );
        assert_eq!(
            normalize_fts_query(r#"title:("zero-copy" OR ring)"#),
            r#"title:("zero-copy" OR ring)"#
        );
        assert_eq!(
            normalize_fts_query("title:zero-copy"),
            r#"title:"zero-copy""#
        );
        assert_eq!(
            normalize_fts_query("search_text:v6/build.py"),
            r#"search_text:"v6/build.py""#
        );
        assert_eq!(normalize_fts_query("title:zero*"), "title:zero*");
    }

    #[test]
    fn metadata_filters_match_decoded_json_elements_not_json_syntax() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE sessions (source_id TEXT PRIMARY KEY, project_key TEXT NOT NULL, adapter TEXT NOT NULL, session_handle TEXT, title TEXT, health TEXT NOT NULL DEFAULT 'complete', updated_at TEXT NOT NULL, native_available INTEGER NOT NULL DEFAULT 1);
             CREATE TABLE capsules (source_id TEXT PRIMARY KEY, project_key TEXT NOT NULL, content_json TEXT NOT NULL, search_text TEXT NOT NULL);
             CREATE TABLE session_metadata (source_id TEXT PRIMARY KEY, models_json TEXT NOT NULL, urls_json TEXT NOT NULL);
             INSERT INTO sessions VALUES ('s1', 'p1', 'codex', 'C1', 'Demo', 'complete', '2026-11-28T00:00:00Z', 1);
             INSERT INTO capsules VALUES ('s1', 'p1', '{\"excerpts\":[]}', 'demo body');
             INSERT INTO session_metadata VALUES ('s1', '[\"gpt-6.1-terra\",\"claude-4\"]', '[\"https://github.com/org/repo\",\"https://example.com/a?tab=1\"]');",
        )
        .unwrap();

        assert!(matches_metadata_filters(&conn, "s1", Some("GPT-6.1"), None).unwrap());
        assert!(matches_metadata_filters(&conn, "s1", None, Some("github.com/ORG")).unwrap());
        // JSON syntax tokens must never match decoded elements.
        assert!(!matches_metadata_filters(&conn, "s1", Some("\",\""), None).unwrap());
        assert!(!matches_metadata_filters(&conn, "s1", Some("[\""), None).unwrap());
        assert!(!matches_metadata_filters(&conn, "s1", None, Some("\",\"")).unwrap());

        let hits = recall_index_filtered(
            &conn,
            None,
            &IndexRecallFilter {
                harness: None,
                model: Some("gpt-6.1"),
                url: Some("github.com/org"),
            },
            10,
            SortMode::Recent,
        )
        .unwrap();
        assert_eq!(hits.len(), 1);

        let bad_syntax = recall_index_filtered(
            &conn,
            None,
            &IndexRecallFilter {
                harness: None,
                model: Some("\",\""),
                url: None,
            },
            10,
            SortMode::Recent,
        )
        .unwrap();
        assert!(bad_syntax.is_empty());
    }
}
