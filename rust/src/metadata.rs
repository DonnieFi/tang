//! Deterministic recreation-metadata extraction shared across all Tang index adapters.
//!
//! All extractors operate strictly on visible turns and never open native logs
//! or contact external services. Sensitive query parameters and credentials are
//! stripped/redacted before persistence into `session_metadata`.

use crate::envelope::strip_leading_host_envelopes;
use crate::redact::{redact, ContentKind};
use regex::Regex;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::OnceLock;

pub const MAX_FIRST_PROMPT_BYTES: usize = 2_048;
pub const MAX_URLS: usize = 64;
pub const MAX_ATTACHMENTS: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenUsage {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl TokenUsage {
    pub fn is_zero(&self) -> bool {
        self.input == 0
            && self.output == 0
            && self.reasoning == 0
            && self.cache_read == 0
            && self.cache_write == 0
    }

    pub fn add_assign(&mut self, other: &Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
    }

    pub fn to_json(&self) -> Value {
        json!({
            "input": self.input,
            "output": self.output,
            "reasoning": self.reasoning,
            "cache": {
                "read": self.cache_read,
                "write": self.cache_write,
            }
        })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        let has_any = obj.contains_key("input")
            || obj.contains_key("output")
            || obj.contains_key("reasoning")
            || obj.contains_key("cache")
            || obj.contains_key("input_tokens")
            || obj.contains_key("output_tokens");
        if !has_any {
            return None;
        }
        let input = obj
            .get("input")
            .or_else(|| obj.get("input_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let output = obj
            .get("output")
            .or_else(|| obj.get("output_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let reasoning = obj
            .get("reasoning")
            .or_else(|| obj.get("reasoning_tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let (cache_read, cache_write) = match obj.get("cache") {
            Some(Value::Object(cache)) => (
                cache.get("read").and_then(Value::as_u64).unwrap_or(0),
                cache.get("write").and_then(Value::as_u64).unwrap_or(0),
            ),
            Some(Value::Number(num)) => (num.as_u64().unwrap_or(0), 0),
            _ => (
                obj.get("cache_read_input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
                obj.get("cache_creation_input_tokens")
                    .and_then(Value::as_u64)
                    .unwrap_or(0),
            ),
        };
        Some(Self {
            input,
            output,
            reasoning,
            cache_read,
            cache_write,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionMetadata {
    pub models: Vec<String>,
    pub providers: Vec<String>,
    pub reasoning_effort: Option<String>,
    pub harness_version: Option<String>,
    pub git_branch: Option<String>,
    pub git_commit: Option<String>,
    pub first_prompt: Option<String>,
    pub urls: Vec<String>,
    pub attachments: Vec<String>,
    pub tokens: Option<TokenUsage>,
    pub cost_usd: Option<f64>,
    pub auto_rooms: Vec<String>,
}

impl SessionMetadata {
    pub fn add_model(&mut self, value: &str) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            self.models.push(trimmed.to_string());
        }
    }

    pub fn add_provider(&mut self, value: &str) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            self.providers.push(trimmed.to_string());
        }
    }

    pub fn set_reasoning_effort(&mut self, value: &str) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            self.reasoning_effort = Some(trimmed.to_string());
        }
    }

    pub fn set_harness_version(&mut self, value: &str) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            self.harness_version = Some(trimmed.to_string());
        }
    }

    pub fn set_git_branch(&mut self, value: &str) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            self.git_branch = Some(trimmed.to_string());
        }
    }

    pub fn set_git_commit(&mut self, value: &str) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            self.git_commit = Some(trimmed.to_string());
        }
    }

    /// Deduplicate, sort, redact, and enforce caps across all fields.
    pub fn normalize(&mut self) {
        self.models = dedup_sorted_redacted(&self.models, None);
        self.providers = dedup_sorted_redacted(&self.providers, None);
        self.urls = dedup_sorted_scrubbed_urls(&self.urls, Some(MAX_URLS));
        self.attachments = dedup_sorted_redacted(&self.attachments, Some(MAX_ATTACHMENTS));
        self.auto_rooms = dedup_sorted_plain(&self.auto_rooms, None);
        self.reasoning_effort = clean_opt(&self.reasoning_effort);
        self.harness_version = clean_opt(&self.harness_version);
        self.git_branch = clean_opt(&self.git_branch);
        self.git_commit = clean_opt(&self.git_commit);
        if let Some(prompt) = &self.first_prompt {
            let scrubbed = scrub_urls_in_text(prompt);
            let redacted = redact(&scrubbed, ContentKind::VisibleText);
            let trimmed = redacted.trim();
            if trimmed.is_empty() {
                self.first_prompt = None;
            } else {
                self.first_prompt = Some(bound_bytes(trimmed, MAX_FIRST_PROMPT_BYTES));
            }
        }
        if let Some(cost) = self.cost_usd {
            if !cost.is_finite() {
                self.cost_usd = None;
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
            && self.providers.is_empty()
            && self.reasoning_effort.is_none()
            && self.harness_version.is_none()
            && self.git_branch.is_none()
            && self.git_commit.is_none()
            && self.first_prompt.is_none()
            && self.urls.is_empty()
            && self.attachments.is_empty()
            && self.tokens.is_none()
            && self.cost_usd.is_none()
    }

    pub fn to_json(&self) -> Value {
        json!({
            "attachments": self.attachments,
            "cost_usd": self.cost_usd,
            "first_prompt": self.first_prompt,
            "git_branch": self.git_branch,
            "git_commit": self.git_commit,
            "harness_version": self.harness_version,
            "models": self.models,
            "providers": self.providers,
            "reasoning_effort": self.reasoning_effort,
            "tokens": self.tokens.as_ref().map(TokenUsage::to_json),
            "urls": self.urls,
        })
    }
}

/// Format recorded token usage as a concise, deterministic human-readable summary.
pub fn format_token_usage(usage: &TokenUsage) -> String {
    let mut parts = vec![
        format!("in {}", usage.input),
        format!("out {}", usage.output),
    ];
    if usage.reasoning > 0 {
        parts.push(format!("reasoning {}", usage.reasoning));
    }
    if usage.cache_read > 0 || usage.cache_write > 0 {
        parts.push(format!(
            "cache r:{} w:{}",
            usage.cache_read, usage.cache_write
        ));
    }
    parts.join(" / ")
}

/// Format recorded USD cost cleanly (e.g. `$0.0142`, `$1.25`).
pub fn format_cost_usd(cost: f64) -> String {
    if !cost.is_finite() {
        return "$0.00".to_string();
    }
    let raw = format!("{cost:.4}");
    let trimmed = if let Some((whole, frac)) = raw.split_once('.') {
        let mut kept = frac.trim_end_matches('0');
        if kept.len() < 2 {
            kept = &frac[..2];
        }
        format!("{whole}.{kept}")
    } else {
        raw
    };
    format!("${trimmed}")
}

fn clean_opt(value: &Option<String>) -> Option<String> {
    let raw = value.as_deref()?.trim();
    if raw.is_empty() {
        return None;
    }
    let scrubbed = scrub_urls_in_text(raw);
    let redacted = redact(&scrubbed, ContentKind::DisplayMetadata);
    let trimmed = redacted.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn dedup_sorted_redacted(items: &[String], cap: Option<usize>) -> Vec<String> {
    let mut set = BTreeSet::new();
    for item in items {
        let scrubbed = scrub_urls_in_text(item.trim());
        let redacted = redact(&scrubbed, ContentKind::DisplayMetadata);
        let trimmed = redacted.trim();
        if !trimmed.is_empty() {
            set.insert(trimmed.to_string());
        }
    }
    match cap {
        Some(limit) => set.into_iter().take(limit).collect(),
        None => set.into_iter().collect(),
    }
}

fn dedup_sorted_scrubbed_urls(items: &[String], cap: Option<usize>) -> Vec<String> {
    let mut set = BTreeSet::new();
    for item in items {
        if let Some(clean) = scrub_url(item) {
            set.insert(clean);
        }
    }
    match cap {
        Some(limit) => set.into_iter().take(limit).collect(),
        None => set.into_iter().collect(),
    }
}

fn dedup_sorted_plain(items: &[String], cap: Option<usize>) -> Vec<String> {
    let mut set = BTreeSet::new();
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() {
            set.insert(trimmed.to_string());
        }
    }
    match cap {
        Some(limit) => set.into_iter().take(limit).collect(),
        None => set.into_iter().collect(),
    }
}

/// Truncate `text` to at most `max_bytes` bytes on a valid UTF-8 character boundary.
pub fn bound_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].trim_end().to_string()
}

/// Extract the first non-empty user prompt after stripping leading host
/// envelopes for `adapter` and applying redaction, bounded to 2048 bytes
/// (UTF-8 char-boundary safe).
pub fn extract_first_prompt_for_adapter(
    adapter: &str,
    turns: &[(String, String)],
) -> Option<String> {
    for (role, text) in turns {
        if role != "user" {
            continue;
        }
        let cleaned = strip_leading_host_envelopes(adapter, text);
        let scrubbed = scrub_urls_in_text(&cleaned);
        let redacted = redact(&scrubbed, ContentKind::VisibleText);
        let trimmed = redacted.trim();
        if !trimmed.is_empty() {
            return Some(bound_bytes(trimmed, MAX_FIRST_PROMPT_BYTES));
        }
    }
    None
}

/// Extract the first non-empty user prompt after stripping recognized leading
/// host envelopes (Codex/OpenClaw, Cursor, Claude) and applying URL scrubbing
/// and redaction, bounded to 2048 bytes (UTF-8 char-boundary safe).
pub fn extract_first_prompt(turns: &[(String, String)]) -> Option<String> {
    for (role, text) in turns {
        if role != "user" {
            continue;
        }
        let mut current = text.clone();
        loop {
            let next = strip_leading_host_envelopes(
                "claude",
                &strip_leading_host_envelopes(
                    "cursor",
                    &strip_leading_host_envelopes("codex", &current),
                ),
            );
            if next == current {
                break;
            }
            current = next;
        }
        let scrubbed = scrub_urls_in_text(&current);
        let redacted = redact(&scrubbed, ContentKind::VisibleText);
        let trimmed = redacted.trim();
        if !trimmed.is_empty() {
            return Some(bound_bytes(trimmed, MAX_FIRST_PROMPT_BYTES));
        }
    }
    None
}

/// Explicit allowlist of non-sensitive navigation query keys retained by
/// [`scrub_url`]. Every other query parameter (including percent-encoded or
/// unknown secret keys) is dropped unconditionally.
const ALLOWED_URL_QUERY_KEYS: &[&str] = &[
    "v", "t", "tab", "page", "p", "q", "sort", "lang", "ref", "branch", "file", "path", "line",
];

fn url_regex() -> &'static Regex {
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    URL_RE.get_or_init(|| Regex::new(r#"(?i)https?://[^\s<>'"`]+"#).expect("url regex"))
}

/// Parse and scrub a single `http://` or `https://` URL:
///
/// - Always drops `userinfo@` (both `user:pass@` and token-only `token@`).
/// - Always drops `#fragment` (prevents opaque `#access_token=...` / `#state=...` leaks).
/// - For `?query`, keeps ONLY the explicit small allowlist of non-sensitive
///   navigation keys (`v`, `t`, `tab`, `page`, `p`, `q`, `sort`, `lang`,
///   `ref`, `branch`, `file`, `path`, `line`) after percent-decoding the key
///   name (case-insensitive) and drops all other query parameters.
/// - Applies [`crate::redact::redact`] to the reconstructed URL.
pub fn scrub_url(raw: &str) -> Option<String> {
    let trimmed = strip_trailing_url_punctuation(raw.trim());
    let (scheme, rest) = split_http_scheme(trimmed)?;

    // Always drop #fragment.
    let before_frag = match rest.find('#') {
        Some(idx) => &rest[..idx],
        None => rest,
    };

    // Split ?query from authority + path.
    let (authority_and_path, query_opt) = match before_frag.find('?') {
        Some(idx) => (&before_frag[..idx], Some(&before_frag[idx + 1..])),
        None => (before_frag, None),
    };

    // Split authority and path.
    let (authority, path) = match authority_and_path.find('/') {
        Some(idx) => (&authority_and_path[..idx], &authority_and_path[idx..]),
        None => (authority_and_path, ""),
    };

    // Always drop userinfo@ (both user:pass@ and token-only token@).
    let host_port = match authority.rsplit_once('@') {
        Some((_, hp)) => hp,
        None => authority,
    };
    if !is_valid_host_port(host_port) {
        return None;
    }

    let mut rebuilt = String::with_capacity(trimmed.len());
    rebuilt.push_str(scheme);
    rebuilt.push_str(host_port);
    rebuilt.push_str(path);

    if let Some(query) = query_opt {
        let kept: Vec<&str> = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .filter(|pair| {
                let raw_key = pair.split('=').next().unwrap_or("");
                let decoded_key = percent_decode(raw_key);
                let key_lower = decoded_key.trim().to_ascii_lowercase();
                ALLOWED_URL_QUERY_KEYS.contains(&key_lower.as_str())
            })
            .collect();
        if !kept.is_empty() {
            rebuilt.push('?');
            rebuilt.push_str(&kept.join("&"));
        }
    }

    let redacted = redact(&rebuilt, ContentKind::DisplayMetadata);
    let final_url = redacted.trim();
    if final_url.is_empty() {
        None
    } else {
        Some(final_url.to_string())
    }
}

/// Scrub every `http://` / `https://` URL embedded in arbitrary text using
/// [`scrub_url`], preserving surrounding prose and trailing punctuation.
pub fn scrub_urls_in_text(text: &str) -> String {
    url_regex()
        .replace_all(text, |caps: &regex::Captures<'_>| {
            let matched = caps.get(0).map(|m| m.as_str()).unwrap_or("");
            let core = strip_trailing_url_punctuation(matched);
            let suffix = &matched[core.len()..];
            match scrub_url(core) {
                Some(clean) => format!("{clean}{suffix}"),
                None => matched.to_string(),
            }
        })
        .into_owned()
}

/// Extract `http://` and `https://` URLs from visible turns using [`scrub_url`],
/// deduplicate sorted, and cap at 64 URLs.
pub fn extract_sanitized_urls(turns: &[(String, String)]) -> Vec<String> {
    let re = url_regex();
    let mut urls = BTreeSet::new();
    for (_, text) in turns {
        for mat in re.find_iter(text) {
            if let Some(clean) = scrub_url(mat.as_str()) {
                urls.insert(clean);
            }
        }
    }
    urls.into_iter().take(MAX_URLS).collect()
}

fn split_http_scheme(url: &str) -> Option<(&'static str, &str)> {
    if url.len() >= 8 && url[..8].eq_ignore_ascii_case("https://") {
        Some(("https://", &url[8..]))
    } else if url.len() >= 7 && url[..7].eq_ignore_ascii_case("http://") {
        Some(("http://", &url[7..]))
    } else {
        None
    }
}

fn is_valid_host_port(host_port: &str) -> bool {
    if host_port.is_empty()
        || host_port
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return false;
    }
    if let Some(rest) = host_port.strip_prefix('[') {
        let Some((addr, after_bracket)) = rest.split_once(']') else {
            return false;
        };
        if addr.is_empty() || !addr.chars().all(|ch| ch.is_ascii_hexdigit() || ch == ':') {
            return false;
        }
        return after_bracket.is_empty()
            || after_bracket.strip_prefix(':').is_some_and(|port| {
                !port.is_empty() && port.chars().all(|ch| ch.is_ascii_digit())
            });
    }
    let (host, port_opt) = match host_port.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (host_port, None),
    };
    if host.is_empty() || !host.chars().any(char::is_alphanumeric) {
        return false;
    }
    if let Some(port) = port_opt {
        if port.is_empty() || !port.chars().all(|ch| ch.is_ascii_digit()) {
            return false;
        }
    }
    true
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_value(bytes[i + 1]), hex_value(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn strip_trailing_url_punctuation(mut url: &str) -> &str {
    while let Some(last) = url.chars().last() {
        let should_strip = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '"' | '\'' | '`' | '>' => true,
            ')' => url.matches(')').count() > url.matches('(').count(),
            ']' => url.matches(']').count() > url.matches('[').count(),
            '}' => url.matches('}').count() > url.matches('{').count(),
            _ => false,
        };
        if should_strip {
            url = &url[..url.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    url
}

/// Extract `[media attached: ...]` and `@path/to/file.<ext>` attachment
/// references from visible turns (scrubbed via [`scrub_urls_in_text`] and
/// redacted via `crate::redact::redact`), deduplicated sorted, capped at 32.
pub fn extract_attachments(turns: &[(String, String)]) -> Vec<String> {
    static MEDIA_RE: OnceLock<Regex> = OnceLock::new();
    static AT_FILE_RE: OnceLock<Regex> = OnceLock::new();
    let media_re = MEDIA_RE.get_or_init(|| {
        Regex::new(r"(?i)\[media attached:\s*([^\]\r\n]+)\]").expect("media attached regex")
    });
    let at_file_re = AT_FILE_RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:^|[\s(\[{"'])@(?P<path>[^\s)\]}"',;]+?\.(?:png|jpe?g|webp|mp4|json|md|csv|txt))\b"#,
        )
        .expect("at-file regex")
    });
    let mut found = BTreeSet::new();
    for (_, text) in turns {
        for caps in media_re.captures_iter(text) {
            if let Some(inner) = caps.get(1) {
                let scrubbed = scrub_urls_in_text(inner.as_str().trim());
                let redacted = redact(&scrubbed, ContentKind::DisplayMetadata);
                let trimmed = redacted.trim();
                if !trimmed.is_empty() {
                    found.insert(trimmed.to_string());
                }
            }
        }
        for caps in at_file_re.captures_iter(text) {
            if let Some(path) = caps.name("path") {
                let scrubbed = scrub_urls_in_text(path.as_str().trim());
                let redacted = redact(&scrubbed, ContentKind::DisplayMetadata);
                let trimmed = redacted.trim();
                if !trimmed.is_empty() {
                    found.insert(trimmed.to_string());
                }
            }
        }
    }
    found.into_iter().take(MAX_ATTACHMENTS).collect()
}

/// Scan user turns—ignoring fenced code blocks (including 4+ backticks or
/// `~~~`/`~~~~`), inline Markdown code spans (`` `...` ``), and Markdown link
/// destinations (`[text](url#prompt)`)—for standalone hashtag tokens `#prompt`
/// or `#benchmark-prompt` (case-insensitive).
///
/// Maps:
/// - `#prompt` -> `prompts`
/// - `#benchmark-prompt` -> `benchmark-prompts` AND `prompts`
pub fn extract_auto_prompt_rooms(turns: &[(String, String)]) -> Vec<String> {
    let mut rooms = BTreeSet::new();
    for (role, text) in turns {
        if role != "user" {
            continue;
        }
        let non_fenced = strip_fenced_code_blocks(text);
        scan_markdown_for_prompt_hashtags(&non_fenced, &mut rooms);
    }
    rooms.into_iter().collect()
}

fn strip_fenced_code_blocks(text: &str) -> String {
    let mut kept = Vec::new();
    let mut active_fence: Option<(char, usize)> = None;
    for line in text.lines() {
        let trimmed_start = line.trim_start();
        if let Some((fence_ch, fence_len)) = active_fence {
            if is_closing_fence(trimmed_start, fence_ch, fence_len) {
                active_fence = None;
            }
            kept.push("");
            continue;
        }
        if let Some(opened) = opening_fence(trimmed_start) {
            active_fence = Some(opened);
            kept.push("");
            continue;
        }
        kept.push(line);
    }
    kept.join("\n")
}

fn opening_fence(trimmed_start: &str) -> Option<(char, usize)> {
    let first = trimmed_start.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed_start.chars().take_while(|&ch| ch == first).count();
    if count < 3 {
        return None;
    }
    // CommonMark: backtick info strings cannot contain backticks.
    if first == '`' && trimmed_start[count..].contains('`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(trimmed_start: &str, fence_ch: char, min_len: usize) -> bool {
    let count = trimmed_start
        .chars()
        .take_while(|&ch| ch == fence_ch)
        .count();
    count >= min_len && trimmed_start[count..].trim().is_empty()
}

fn scan_markdown_for_prompt_hashtags(text: &str, rooms: &mut BTreeSet<String>) {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // 1. Skip Markdown inline code spans (`...`, ``...``, etc.) per CommonMark.
        if bytes[i] == b'`' && !is_backslash_escaped(bytes, i) {
            let mut ticks = 0usize;
            while i + ticks < bytes.len() && bytes[i + ticks] == b'`' {
                ticks += 1;
            }
            if let Some(close_end) = find_closing_code_span(bytes, i + ticks, ticks) {
                i = close_end;
                continue;
            }
            i += ticks;
            continue;
        }

        // 2. Skip Markdown link / image destinations: `[text](destination)`.
        if bytes[i] == b']'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'('
            && !is_backslash_escaped(bytes, i)
        {
            if let Some(dest_end) = find_markdown_link_dest_end(bytes, i + 1) {
                i = dest_end;
                continue;
            }
        }

        // 3. Detect standalone #prompt / #benchmark-prompt tokens.
        if bytes[i] == b'#' {
            let prev_ok = if i == 0 {
                true
            } else {
                text[..i].chars().next_back().is_some_and(is_hashtag_prefix)
            };
            if prev_ok {
                let rest = &text[i + 1..];
                if let Some(after) = strip_ascii_prefix_ignore_case(rest, "benchmark-prompt") {
                    if is_hashtag_boundary_after(after) {
                        rooms.insert("benchmark-prompts".to_string());
                        rooms.insert("prompts".to_string());
                    }
                } else if let Some(after) = strip_ascii_prefix_ignore_case(rest, "prompt") {
                    if is_hashtag_boundary_after(after) {
                        rooms.insert("prompts".to_string());
                    }
                }
            }
        }
        i += 1;
    }
}

fn is_backslash_escaped(bytes: &[u8], idx: usize) -> bool {
    let mut slashes = 0usize;
    let mut pos = idx;
    while pos > 0 && bytes[pos - 1] == b'\\' {
        slashes += 1;
        pos -= 1;
    }
    slashes % 2 == 1
}

fn find_closing_code_span(bytes: &[u8], start: usize, ticks: usize) -> Option<usize> {
    let mut j = start;
    while j < bytes.len() {
        if bytes[j] == b'`' {
            let mut run = 0usize;
            while j + run < bytes.len() && bytes[j + run] == b'`' {
                run += 1;
            }
            if run == ticks {
                return Some(j + run);
            }
            j += run;
            continue;
        }
        j += 1;
    }
    None
}

fn find_markdown_link_dest_end(bytes: &[u8], open_paren: usize) -> Option<usize> {
    debug_assert_eq!(bytes[open_paren], b'(');
    let mut depth = 0usize;
    let mut in_angle = false;
    let mut j = open_paren;
    while j < bytes.len() {
        if bytes[j] == b'\n' && j + 1 < bytes.len() && bytes[j + 1] == b'\n' {
            return None;
        }
        if bytes[j] == b'\\' && j + 1 < bytes.len() {
            j += 2;
            continue;
        }
        match bytes[j] {
            b'<' if depth == 1 => in_angle = true,
            b'>' if in_angle => in_angle = false,
            b'(' if !in_angle => depth += 1,
            b')' if !in_angle => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn strip_ascii_prefix_ignore_case<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    if input.len() >= prefix.len()
        && input.is_char_boundary(prefix.len())
        && input[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        Some(&input[prefix.len()..])
    } else {
        None
    }
}

fn is_hashtag_prefix(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '(' | '[' | '{' | '"' | '\'' | '<' | '\u{00ab}' | '\u{201c}' | '\u{2018}'
        )
}

fn is_hashtag_boundary_after(after: &str) -> bool {
    match after.chars().next() {
        None => true,
        Some(ch) => ch.is_whitespace() || (!ch.is_alphanumeric() && ch != '-' && ch != '_'),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        bound_bytes, extract_attachments, extract_auto_prompt_rooms, extract_first_prompt,
        extract_sanitized_urls, scrub_url, scrub_urls_in_text, SessionMetadata, TokenUsage,
        MAX_ATTACHMENTS, MAX_FIRST_PROMPT_BYTES, MAX_URLS,
    };

    fn turn(role: &str, text: &str) -> (String, String) {
        (role.to_string(), text.to_string())
    }

    #[test]
    fn first_prompt_strips_envelopes_redacts_scrubs_urls_and_bounds_utf8_bytes() {
        let turns = vec![
            turn("agent", "ignored assistant greeting"),
            turn(
                "user",
                "<environment_context><cwd>/work</cwd></environment_context>",
            ),
            turn(
                "user",
                "<user_query>Analyze API_KEY=supersecretvalue in /home/alice/repo using https://ghp_secret@github.com/org/repo?%74%6f%6b%65%6e=bad&tab=2#access_token=fragsecret.</user_query>",
            ),
        ];
        assert_eq!(
            extract_first_prompt(&turns).as_deref(),
            Some("Analyze API_KEY=[REDACTED:credential] in ~/repo using https://github.com/org/repo?tab=2.")
        );

        // Multi-byte UTF-8 boundary check (each 'é' is 2 bytes, '🔥' is 4 bytes).
        let long = "🔥".repeat(600);
        assert!(long.len() > MAX_FIRST_PROMPT_BYTES);
        let bounded = bound_bytes(&long, MAX_FIRST_PROMPT_BYTES);
        assert!(bounded.len() <= MAX_FIRST_PROMPT_BYTES);
        assert!(bounded.is_char_boundary(bounded.len()));
        assert_eq!(bounded.len(), 2_048);

        let odd = format!("a{}", "🔥".repeat(600));
        let bounded_odd = bound_bytes(&odd, MAX_FIRST_PROMPT_BYTES);
        assert!(bounded_odd.len() <= MAX_FIRST_PROMPT_BYTES);
        assert_eq!(bounded_odd.len(), 2_045);
    }

    #[test]
    fn scrub_url_drops_userinfo_fragments_and_non_allowlisted_or_encoded_query_keys() {
        assert_eq!(
            scrub_url("https://ghp_secret@github.com/org/repo").as_deref(),
            Some("https://github.com/org/repo")
        );
        assert_eq!(
            scrub_url("https://alice:hunter2@example.com/git?api_key=sk-1234567890abcdef123456")
                .as_deref(),
            Some("https://example.com/git")
        );
        assert_eq!(
            scrub_url("https://app.example.com/cb#access_token=secret&state=opaque").as_deref(),
            Some("https://app.example.com/cb")
        );
        assert_eq!(
            scrub_url(
                "https://example.com/watch?%74%6f%6b%65%6e=encodedsecret&to%6ben=alsosecret&custom_auth=xyz&v=abc123&t=42s&line=19#access_token=frag"
            )
            .as_deref(),
            Some("https://example.com/watch?v=abc123&t=42s&line=19")
        );
        let text = "Check (https://ghp_secret@github.com/org/repo?sig=dead&branch=main#access_token=leak), ok!";
        assert_eq!(
            scrub_urls_in_text(text),
            "Check (https://github.com/org/repo?branch=main), ok!"
        );
    }

    #[test]
    fn sanitized_urls_allowlist_query_params_drop_userinfo_fragments_and_cap_64() {
        let turns = vec![
            turn(
                "user",
                "See (https://github.com/org/repo/pull/42), https://huggingface.co/models/gpt-6.1-terra. Also https://example.com/app?token=secret123&tab=2 and https://portal.lan/?openclaw_portal=abc999&view=home and https://example.com/cb?code=oauth&sig=deadbeef&state=ok#access_token=secret",
            ),
            turn(
                "agent",
                "Docs: https://en.wikipedia.org/wiki/Rust_(programming_language). Auth https://alice:hunter2@example.com/git?api_key=sk-1234567890abcdef123456 and https://ghp_secret@github.com/org/private?%73%65%63%72%65%74=1&file=lib.rs",
            ),
        ];
        let urls = extract_sanitized_urls(&turns);
        assert_eq!(
            urls,
            vec![
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                "https://example.com/app?tab=2",
                "https://example.com/cb",
                "https://example.com/git",
                "https://github.com/org/private?file=lib.rs",
                "https://github.com/org/repo/pull/42",
                "https://huggingface.co/models/gpt-6.1-terra",
                "https://portal.lan/",
            ]
        );

        let many = (0..80)
            .map(|i| format!("https://example.com/item-{i:03}"))
            .collect::<Vec<_>>()
            .join(" ");
        let capped = extract_sanitized_urls(&[turn("user", &many)]);
        assert_eq!(capped.len(), MAX_URLS);
    }

    #[test]
    fn attachments_extract_media_and_at_paths_scrub_urls_redacted_and_capped() {
        let turns = vec![
            turn(
                "user",
                "[media attached: /home/red/.openclaw/media/pic.png (image/png)] [media attached: https://ghp_secret@cdn.example.com/shot.png?sig=secret123&page=1#access_token=frag (image/png)] Review @docs/spec.md, (@/home/red/shots/ui.webp), and email alice@example.txt",
            ),
            turn(
                "agent",
                "Loaded @data/metrics.csv and @clip/demo.mp4 and @docs/spec.md.",
            ),
        ];
        let attachments = extract_attachments(&turns);
        assert_eq!(
            attachments,
            vec![
                "clip/demo.mp4",
                "data/metrics.csv",
                "docs/spec.md",
                "https://cdn.example.com/shot.png?page=1 (image/png)",
                "~/.openclaw/media/pic.png (image/png)",
                "~/shots/ui.webp",
            ]
        );

        let mut meta = SessionMetadata {
            first_prompt: Some(
                "Fetch https://ghp_secret@github.com/org/repo?%74%6f%6b%65%6e=secret#access_token=bad"
                    .to_string(),
            ),
            urls: vec!["https://tokenonly@example.com/a?x=secret&ref=main#frag".to_string()],
            attachments: vec![
                "asset from https://user:pass@cdn.example.com/x.png?auth=secret#tok".to_string(),
            ],
            ..SessionMetadata::default()
        };
        meta.normalize();
        assert_eq!(
            meta.first_prompt.as_deref(),
            Some("Fetch https://github.com/org/repo")
        );
        assert_eq!(meta.urls, vec!["https://example.com/a?ref=main"]);
        assert_eq!(
            meta.attachments,
            vec!["asset from https://cdn.example.com/x.png"]
        );

        let many = (0..45)
            .map(|i| format!("@files/f-{i:02}.png"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            extract_attachments(&[turn("user", &many)]).len(),
            MAX_ATTACHMENTS
        );
    }

    #[test]
    fn auto_prompt_rooms_respect_boundaries_and_ignore_code_fences_inline_code_and_links() {
        let ignored = vec![
            turn(
                "user",
                concat!(
                    "Check https://x.com/#prompt and #prompting and #prompt-v2 and #prompt_1 and foo#prompt.\n",
                    "Inline code `#prompt` and ``#benchmark-prompt`` and ``` #prompt ``` stay ignored.\n",
                    "Markdown links [guide](https://example.com/doc#prompt), [jump](#benchmark-prompt), [wiki](https://en.wikipedia.org/wiki/Rust_(lang)#prompt), and [angle](<#prompt>) stay ignored.\n",
                    "```markdown\n#prompt\n#benchmark-prompt\n```\n",
                    "````markdown\n```\n#prompt\n```\n#benchmark-prompt\n````\n",
                    "~~~\n#prompt\n~~~\n",
                    "~~~~\n~~~\n#benchmark-prompt\n~~~~"
                ),
            ),
            turn("agent", "Assistant mentioning #prompt and #benchmark-prompt"),
        ];
        assert!(extract_auto_prompt_rooms(&ignored).is_empty());

        let simple = vec![turn(
            "user",
            "See [doc](#benchmark-prompt) and `#benchmark-prompt`, then save this template (#PROMPT) for reuse.",
        )];
        assert_eq!(extract_auto_prompt_rooms(&simple), vec!["prompts"]);

        let bench = vec![turn(
            "user",
            "#Benchmark-Prompt: evaluate latency on cold cache.",
        )];
        assert_eq!(
            extract_auto_prompt_rooms(&bench),
            vec!["benchmark-prompts", "prompts"]
        );
    }

    #[test]
    fn token_usage_round_trips_and_sums() {
        let a = TokenUsage::from_json(&serde_json::json!({
            "input": 100,
            "output": 40,
            "reasoning": 15,
            "cache": { "read": 20, "write": 5 }
        }))
        .unwrap();
        let b = TokenUsage::from_json(&serde_json::json!({
            "input": 50,
            "output": 10,
            "reasoning": 0,
            "cache": { "read": 5, "write": 2 }
        }))
        .unwrap();
        let mut total = a;
        total.add_assign(&b);
        assert_eq!(
            total,
            TokenUsage {
                input: 150,
                output: 50,
                reasoning: 15,
                cache_read: 25,
                cache_write: 7,
            }
        );
        assert_eq!(total.to_json()["cache"]["read"], 25);
    }
}
