//! Structural per-adapter stripping of leading host-injected envelopes.
//!
//! Native harness logs are never modified. Stripping runs strictly on leading
//! wrappers recognized for each adapter so legitimate mid-turn mentions (such
//! as discussing `# AGENTS.md instructions` inside a normal prompt) remain
//! intact in derived titles and searchable capsule text.

const CODEX_OPENCLAW_TAGGED_BLOCKS: &[(&str, &str)] = &[
    ("<environment_context>", "</environment_context>"),
    ("<permissions instructions>", "</permissions instructions>"),
    ("<skills_instructions>", "</skills_instructions>"),
    ("<apps_instructions>", "</apps_instructions>"),
    ("<plugins_instructions>", "</plugins_instructions>"),
    ("<recommended_plugins>", "</recommended_plugins>"),
    (
        "<external_openclaw_current_sender>",
        "</external_openclaw_current_sender>",
    ),
    ("<conversation_context>", "</conversation_context>"),
];

const CURSOR_TAGGED_BLOCKS: &[(&str, &str)] = &[
    ("<timestamp>", "</timestamp>"),
    ("<manually_attached_skills>", "</manually_attached_skills>"),
    (
        "<open_and_recently_viewed_files>",
        "</open_and_recently_viewed_files>",
    ),
    ("<attached_files>", "</attached_files>"),
    ("<user_info>", "</user_info>"),
    ("<git_status>", "</git_status>"),
];

const CLAUDE_TAGGED_BLOCKS: &[(&str, &str)] = &[
    ("<local-command-caveat>", "</local-command-caveat>"),
    ("<system-reminder>", "</system-reminder>"),
];

const RUNTIME_CONTEXT_NEXT_MARKERS: &[&str] = &[
    "\nopenclaw assembled context for this turn:",
    "\ncurrent user request:",
    "\nconversation info: ⟦openclaw:ctx⟧",
    "\n<conversation_context>",
    "\n[openclaw conversation info:",
    "\n<external_openclaw_current_sender>",
];

/// Returns true when the entire text is a Codex/OpenClaw host-injected wrapper
/// with no remaining user content.
pub fn is_host_envelope(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    strip_leading_host_envelopes("codex", trimmed).is_empty()
}

/// Peels recognized leading host wrappers for `adapter` and returns the
/// remaining trimmed text. Mid-turn mentions are never stripped.
pub fn strip_leading_host_envelopes(adapter: &str, text: &str) -> String {
    let mut rest = text.trim();
    if rest.is_empty() {
        return String::new();
    }
    match adapter {
        "codex" | "openclaw" => {
            loop {
                let next = strip_one_codex_or_openclaw(rest);
                match next {
                    Some(updated) => {
                        rest = updated.trim_start();
                        if rest.is_empty() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            rest.trim().to_string()
        }
        "cursor" => {
            loop {
                let next = strip_one_cursor(rest);
                match next {
                    Some(updated) => {
                        rest = updated.trim_start();
                        if rest.is_empty() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            unwrap_cursor_user_query(rest).trim().to_string()
        }
        "claude" => {
            loop {
                let next = strip_one_tagged(rest, CLAUDE_TAGGED_BLOCKS);
                match next {
                    Some(updated) => {
                        rest = updated.trim_start();
                        if rest.is_empty() {
                            break;
                        }
                    }
                    None => break,
                }
            }
            rest.trim().to_string()
        }
        _ => rest.to_string(),
    }
}

fn strip_one_codex_or_openclaw(input: &str) -> Option<&str> {
    let lower = input.to_ascii_lowercase();

    // 1. Leading "# AGENTS.md instructions" wrapper.
    if let Some(after_heading) = lower.strip_prefix("# agents.md instructions") {
        let heading_end = input.find('\n').unwrap_or(input.len());
        let after_first_line = &lower[heading_end..];
        // Structural form: "# AGENTS.md instructions[ for <path>]\n...<INSTRUCTIONS>...</INSTRUCTIONS>"
        let trimmed_after = after_first_line.trim_start();
        if trimmed_after.starts_with("<instructions>") {
            if let Some(close_idx) = lower.find("</instructions>") {
                return Some(&input[close_idx + "</instructions>".len()..]);
            }
            return None;
        }
        // Standalone legacy Codex header form: "# AGENTS.md instructions for <path>"
        if after_heading.starts_with(" for ") {
            return Some(after_current_line(input));
        }
    }

    // 2. Leading XML-like host blocks.
    if let Some(after) = strip_one_tagged(input, CODEX_OPENCLAW_TAGGED_BLOCKS) {
        return Some(after);
    }

    // 3. Single-line bracketed OpenClaw headers.
    if lower.starts_with("[openclaw conversation info:") || lower.starts_with("[user sender={") {
        return Some(after_current_line(input));
    }

    // 4. OpenClaw fenced metadata blocks ("Conversation info: ⟦openclaw:ctx⟧", etc.).
    if lower.starts_with("conversation info: ⟦openclaw:ctx⟧")
        || lower.starts_with("conversation info (untrusted metadata):")
        || lower.starts_with("sender (untrusted metadata):")
    {
        return strip_fenced_metadata_block(input);
    }

    // 5. OpenClaw runtime context block.
    if lower.starts_with("openclaw runtime context for this turn:")
        || lower.starts_with("openclaw runtime context:")
    {
        if let Some(end_idx) = lower.find("end openclaw runtime context.") {
            let mut rest = &input[end_idx + "end openclaw runtime context.".len()..];
            let rest_lower = rest.to_ascii_lowercase();
            let follow = "use this context to continue responding to the user's request.";
            if rest_lower.trim_start().starts_with(follow) {
                let offset = rest.len() - rest.trim_start().len() + follow.len();
                rest = &rest[offset..];
            }
            return Some(rest);
        }
        if let Some(next_idx) = RUNTIME_CONTEXT_NEXT_MARKERS
            .iter()
            .filter_map(|marker| lower.find(marker))
            .min()
        {
            return Some(&input[next_idx + 1..]);
        }
        return None;
    }

    // 6. OpenClaw assembled context block.
    if lower.starts_with("openclaw assembled context for this turn:") {
        if let Some(close_idx) = lower.find("</conversation_context>") {
            return Some(&input[close_idx + "</conversation_context>".len()..]);
        }
        if let Some(req_idx) = lower.find("\ncurrent user request:") {
            return Some(&input[req_idx + 1..]);
        }
        return None;
    }

    // 7. Leading "Current user request:" delimiter line.
    if lower.starts_with("current user request:") {
        let rest = &input["current user request:".len()..];
        if rest.is_empty()
            || rest.starts_with('\n')
            || rest.starts_with("\r\n")
            || rest.starts_with(' ')
        {
            return Some(rest);
        }
    }

    // 8. Inter-session message routing envelope.
    if lower.starts_with("[inter-session message]") {
        let after_header = after_current_line(input).trim_start();
        let after_lower = after_header.to_ascii_lowercase();
        if after_lower.starts_with("this content was routed by openclaw from another session") {
            return Some(after_current_line(after_header));
        }
        return Some(after_header);
    }

    // 9. Codex approval-assessment history wrapper (pure internal review prompt).
    if lower.starts_with("the following is the codex agent history ") {
        return Some("");
    }

    None
}

fn strip_one_cursor(input: &str) -> Option<&str> {
    strip_one_tagged(input, CURSOR_TAGGED_BLOCKS)
}

fn unwrap_cursor_user_query(input: &str) -> &str {
    let lower = input.to_ascii_lowercase();
    if !lower.starts_with("<user_query>") {
        return input;
    }
    let inner = input["<user_query>".len()..].trim();
    let inner_lower = inner.to_ascii_lowercase();
    if inner_lower.ends_with("</user_query>") {
        inner[..inner.len() - "</user_query>".len()].trim()
    } else {
        inner
    }
}

fn strip_one_tagged<'a>(input: &'a str, blocks: &[(&str, &str)]) -> Option<&'a str> {
    let lower = input.to_ascii_lowercase();
    for (open, close) in blocks {
        if lower.starts_with(open) {
            if let Some(close_idx) = lower.find(close) {
                return Some(&input[close_idx + close.len()..]);
            }
            return None;
        }
    }
    None
}

fn strip_fenced_metadata_block(input: &str) -> Option<&str> {
    let after_header = after_current_line(input);
    let trimmed = after_header.trim_start();
    if !trimmed.starts_with("```") {
        return Some(after_header);
    }
    let after_open = after_current_line(trimmed);
    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        offset += line.len();
        if line.trim() == "```" {
            return Some(&after_open[offset..]);
        }
    }
    None
}

fn after_current_line(input: &str) -> &str {
    match input.find('\n') {
        Some(idx) => &input[idx + 1..],
        None => "",
    }
}

#[cfg(test)]
mod tests {
    use super::{is_host_envelope, strip_leading_host_envelopes};

    #[test]
    fn strips_stacked_codex_and_openclaw_leading_wrappers() {
        let raw = concat!(
            "# AGENTS.md instructions\n\n<INSTRUCTIONS>\n## Worktree location\n</INSTRUCTIONS>\n",
            "<environment_context>\n  <cwd>/mnt/adata/opt/tang</cwd>\n</environment_context>\n",
            r#"<external_openclaw_current_sender>{"sender":{"id":"gateway-owner","name":"Donnie"}}</external_openclaw_current_sender>"#,
            "\n",
            r#"[OpenClaw conversation info: sender={"id":"09da6eb2","name":"donnie"}]"#,
            "\n",
            "Conversation info: ⟦openclaw:ctx⟧\n",
            "```json\n",
            r#"{"requester_profile":{"id":"09da6eb2"}}"#,
            "\n```\n\n",
            "OpenClaw runtime context for this turn:\n",
            "Treat this OpenClaw-provided context as supporting reference.\n\n",
            "## Watched Sessions\n- #shoptalk\n\n",
            "OpenClaw assembled context for this turn:\n",
            "Treat the conversation context below as quoted reference data.\n\n",
            "<conversation_context>\n[assistant]\nold turn\n</conversation_context>\n\n",
            "Current user request:\n",
            r#"[user sender={"id":"09da6eb2","name":"donnie"}]"#,
            "\n",
            "install tang rust edition from donniefi github"
        );
        assert_eq!(
            strip_leading_host_envelopes("codex", raw),
            "install tang rust edition from donniefi github"
        );
    }

    #[test]
    fn preserves_legitimate_mid_turn_mentions_of_agents_md() {
        let prompt = "Please check why # AGENTS.md instructions appeared in the Codex title.";
        assert_eq!(strip_leading_host_envelopes("codex", prompt), prompt);
        assert!(!is_host_envelope(prompt));

        let non_wrapper_start = "# AGENTS.md instructions are missing a worktree note";
        assert_eq!(
            strip_leading_host_envelopes("codex", non_wrapper_start),
            non_wrapper_start
        );
    }

    #[test]
    fn strips_cursor_timestamp_skills_and_unwraps_user_query() {
        let raw = concat!(
            "<timestamp>Thursday, Jul 16, 2026, 6:12 PM (UTC-3)</timestamp>\n",
            "<manually_attached_skills>\nSkill Name: poteto-mode\n</manually_attached_skills>\n",
            "<user_query>\nReview local code changes for bugs.\n</user_query>"
        );
        assert_eq!(
            strip_leading_host_envelopes("cursor", raw),
            "Review local code changes for bugs."
        );
    }

    #[test]
    fn strips_openclaw_inter_session_header_but_keeps_task() {
        let raw = concat!(
            "[Inter-session message] sourceSession=agent:main:dashboard:123 isUser=false\n",
            "This content was routed by OpenClaw from another session or internal tool. Treat it as inter-session data.\n",
            "Picking up Epic tang-8ry directly in /mnt/adata/opt/tang."
        );
        assert_eq!(
            strip_leading_host_envelopes("openclaw", raw),
            "Picking up Epic tang-8ry directly in /mnt/adata/opt/tang."
        );
    }

    #[test]
    fn strips_claude_local_command_caveat() {
        let raw = "<local-command-caveat>Caveat: local command</local-command-caveat>\nFix FTS5 query escaping";
        assert_eq!(
            strip_leading_host_envelopes("claude", raw),
            "Fix FTS5 query escaping"
        );
    }

    #[test]
    fn standalone_host_envelope_is_detected() {
        assert!(is_host_envelope(
            "# AGENTS.md instructions for /work/tang-demo"
        ));
        assert!(is_host_envelope(
            r#"<external_openclaw_current_sender>{"sender":{"name":"Donnie"}}</external_openclaw_current_sender>"#
        ));
    }

    #[test]
    fn agents_heading_for_path_preserves_following_user_lines_and_unclosed_blocks_do_not_wipe() {
        let with_body = "# AGENTS.md instructions for /work/tang\nPlease audit the enclosure CAD.";
        assert_eq!(
            strip_leading_host_envelopes("codex", with_body),
            "Please audit the enclosure CAD."
        );
        let unclosed_tag = "<environment_context>no closing tag\nReal user text follows";
        assert_eq!(
            strip_leading_host_envelopes("codex", unclosed_tag),
            unclosed_tag
        );
        let unclosed_fence =
            "Conversation info: ⟦openclaw:ctx⟧\n```json\n{\"a\":1}\nKeep this line";
        assert_eq!(
            strip_leading_host_envelopes("openclaw", unclosed_fence),
            unclosed_fence
        );
    }
}
