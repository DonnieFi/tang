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
        self.urls = dedup_sorted_plain(&self.urls, Some(MAX_URLS));
        self.attachments = dedup_sorted_redacted(&self.attachments, Some(MAX_ATTACHMENTS));
        self.auto_rooms = dedup_sorted_plain(&self.auto_rooms, None);
        self.reasoning_effort = clean_opt(&self.reasoning_effort);
        self.harness_version = clean_opt(&self.harness_version);
        self.git_branch = clean_opt(&self.git_branch);
        self.git_commit = clean_opt(&self.git_commit);
        if let Some(prompt) = &self.first_prompt {
            let trimmed = prompt.trim();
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
    let redacted = redact(raw, ContentKind::DisplayMetadata);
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
        let redacted = redact(item.trim(), ContentKind::DisplayMetadata);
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
        let redacted = redact(&cleaned, ContentKind::VisibleText);
        let trimmed = redacted.trim();
        if !trimmed.is_empty() {
            return Some(bound_bytes(trimmed, MAX_FIRST_PROMPT_BYTES));
        }
    }
    None
}

/// Extract the first non-empty user prompt after stripping recognized leading
/// host envelopes (Codex/OpenClaw, Cursor, Claude) and applying redaction,
/// bounded to 2048 bytes (UTF-8 char-boundary safe).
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
        let redacted = redact(&current, ContentKind::VisibleText);
        let trimmed = redacted.trim();
        if !trimmed.is_empty() {
            return Some(bound_bytes(trimmed, MAX_FIRST_PROMPT_BYTES));
        }
    }
    None
}

/// Extract `http://` and `https://` URLs from visible turns, strip trailing
/// punctuation, remove sensitive query parameters, redact any remaining
/// credentials/tokens, deduplicate sorted, and cap at 64 URLs.
pub fn extract_sanitized_urls(turns: &[(String, String)]) -> Vec<String> {
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    let re = URL_RE.get_or_init(|| Regex::new(r#"(?i)https?://[^\s<>'"`]+"#).expect("url regex"));
    let mut urls = BTreeSet::new();
    for (_, text) in turns {
        for mat in re.find_iter(text) {
            if let Some(clean) = sanitize_url(mat.as_str()) {
                urls.insert(clean);
            }
        }
    }
    urls.into_iter().take(MAX_URLS).collect()
}

fn sanitize_url(raw: &str) -> Option<String> {
    let trimmed = strip_trailing_url_punctuation(raw);
    let after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .or_else(|| {
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("https://") {
                Some(&trimmed["https://".len()..])
            } else if lower.starts_with("http://") {
                Some(&trimmed["http://".len()..])
            } else {
                None
            }
        })?;
    let host_part = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if host_part.is_empty() || !host_part.chars().any(char::is_alphanumeric) {
        return None;
    }

    let (before_frag, fragment) = match trimmed.find('#') {
        Some(idx) => (&trimmed[..idx], Some(&trimmed[idx..])),
        None => (trimmed, None),
    };
    let sanitized = match before_frag.find('?') {
        Some(q_idx) => {
            let base = &before_frag[..q_idx];
            let query = &before_frag[q_idx + 1..];
            let kept: Vec<&str> = query
                .split('&')
                .filter(|pair| !pair.is_empty())
                .filter(|pair| {
                    let key = pair.split('=').next().unwrap_or("").trim();
                    !is_sensitive_query_param(key)
                })
                .collect();
            let mut out = String::from(base);
            if !kept.is_empty() {
                out.push('?');
                out.push_str(&kept.join("&"));
            }
            if let Some(frag) = fragment {
                out.push_str(frag);
            }
            out
        }
        None => trimmed.to_string(),
    };
    let redacted = redact(&sanitized, ContentKind::DisplayMetadata);
    let final_url = redacted.trim();
    if final_url.is_empty() {
        None
    } else {
        Some(final_url.to_string())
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

fn is_sensitive_query_param(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "token"
            | "key"
            | "api_key"
            | "apikey"
            | "secret"
            | "sig"
            | "signature"
            | "auth"
            | "password"
            | "passwd"
            | "openclaw_portal"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "auth_token"
            | "client_secret"
            | "session"
            | "code"
            | "x-amz-signature"
            | "x-amz-security-token"
            | "x-amz-credential"
    ) {
        return true;
    }
    lower.ends_with("_token")
        || lower.ends_with("_secret")
        || lower.ends_with("_password")
        || lower.ends_with("_passwd")
        || lower.ends_with("_api_key")
        || lower.ends_with("_apikey")
}

/// Extract `[media attached: ...]` and `@path/to/file.<ext>` attachment
/// references from visible turns (redacted via `crate::redact::redact`),
/// deduplicated sorted, capped at 32.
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
                let redacted = redact(inner.as_str().trim(), ContentKind::DisplayMetadata);
                let trimmed = redacted.trim();
                if !trimmed.is_empty() {
                    found.insert(trimmed.to_string());
                }
            }
        }
        for caps in at_file_re.captures_iter(text) {
            if let Some(path) = caps.name("path") {
                let redacted = redact(path.as_str().trim(), ContentKind::DisplayMetadata);
                let trimmed = redacted.trim();
                if !trimmed.is_empty() {
                    found.insert(trimmed.to_string());
                }
            }
        }
    }
    found.into_iter().take(MAX_ATTACHMENTS).collect()
}

/// Scan user turns (ignoring Markdown fenced code blocks ```...``` / ~~~...~~~)
/// for standalone hashtag tokens `#prompt` or `#benchmark-prompt` (case-insensitive).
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
        let mut active_fence: Option<(char, usize)> = None;
        for line in text.lines() {
            let trimmed_start = line.trim_start();
            if let Some((fence_ch, fence_len)) = active_fence {
                if is_closing_fence(trimmed_start, fence_ch, fence_len) {
                    active_fence = None;
                }
                continue;
            }
            if let Some(opened) = opening_fence(trimmed_start) {
                active_fence = Some(opened);
                continue;
            }
            scan_line_for_prompt_hashtags(line, &mut rooms);
        }
    }
    rooms.into_iter().collect()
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

fn scan_line_for_prompt_hashtags(line: &str, rooms: &mut BTreeSet<String>) {
    let lower = line.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let prev_ok = if i == 0 {
                true
            } else {
                line[..i].chars().next_back().is_some_and(is_hashtag_prefix)
            };
            if prev_ok {
                let rest = &lower[i + 1..];
                if let Some(after) = rest.strip_prefix("benchmark-prompt") {
                    if is_hashtag_boundary_after(after) {
                        rooms.insert("benchmark-prompts".to_string());
                        rooms.insert("prompts".to_string());
                    }
                } else if let Some(after) = rest.strip_prefix("prompt") {
                    if is_hashtag_boundary_after(after) {
                        rooms.insert("prompts".to_string());
                    }
                }
            }
        }
        i += 1;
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
        extract_sanitized_urls, TokenUsage, MAX_ATTACHMENTS, MAX_FIRST_PROMPT_BYTES, MAX_URLS,
    };

    fn turn(role: &str, text: &str) -> (String, String) {
        (role.to_string(), text.to_string())
    }

    #[test]
    fn first_prompt_strips_envelopes_redacts_and_bounds_utf8_bytes() {
        let turns = vec![
            turn("agent", "ignored assistant greeting"),
            turn(
                "user",
                "<environment_context><cwd>/work</cwd></environment_context>",
            ),
            turn(
                "user",
                "<user_query>Analyze API_KEY=supersecretvalue in /home/alice/repo</user_query>",
            ),
        ];
        assert_eq!(
            extract_first_prompt(&turns).as_deref(),
            Some("Analyze API_KEY=[REDACTED:credential] in ~/repo")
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
    fn sanitized_urls_strip_sensitive_params_and_punctuation_and_cap_64() {
        let turns = vec![
            turn(
                "user",
                "See (https://github.com/org/repo/pull/42), https://huggingface.co/models/gpt-6.1-terra. Also https://example.com/app?token=secret123&tab=2 and https://portal.lan/?openclaw_portal=abc999&view=home and https://example.com/cb?code=oauth&sig=deadbeef&state=ok",
            ),
            turn(
                "agent",
                "Docs: https://en.wikipedia.org/wiki/Rust_(programming_language). Auth https://alice:hunter2@example.com/git?api_key=sk-1234567890abcdef123456",
            ),
        ];
        let urls = extract_sanitized_urls(&turns);
        assert_eq!(
            urls,
            vec![
                "https://alice:[REDACTED:password]@example.com/git",
                "https://en.wikipedia.org/wiki/Rust_(programming_language)",
                "https://example.com/app?tab=2",
                "https://example.com/cb?state=ok",
                "https://github.com/org/repo/pull/42",
                "https://huggingface.co/models/gpt-6.1-terra",
                "https://portal.lan/?view=home",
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
    fn attachments_extract_media_and_at_paths_redacted_and_capped() {
        let turns = vec![
            turn(
                "user",
                "[media attached: /home/red/.openclaw/media/pic.png (image/png)] Review @docs/spec.md, (@/home/red/shots/ui.webp), and email alice@example.txt",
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
                "~/.openclaw/media/pic.png (image/png)",
                "~/shots/ui.webp",
            ]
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
    fn auto_prompt_rooms_respect_boundaries_and_ignore_code_fences_and_urls() {
        let ignored = vec![
            turn(
                "user",
                "Check https://x.com/#prompt and #prompting and #prompt-v2 and #prompt_1 and foo#prompt.\n```markdown\n#prompt\n#benchmark-prompt\n```\n~~~\n#prompt\n~~~",
            ),
            turn("agent", "Assistant mentioning #prompt and #benchmark-prompt"),
        ];
        assert!(extract_auto_prompt_rooms(&ignored).is_empty());

        let simple = vec![turn("user", "Save this template (#PROMPT) for reuse.")];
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
