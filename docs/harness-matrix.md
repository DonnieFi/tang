# Harness capability matrix

What the Rust CLI in `rust/` does on Linux. There is no separate tagged-binary release claim. macOS and Windows are unsupported.

Legend: **yes** · **no**

| Capability | Codex | Grok | OpenCode | Cursor | Claude | Antigravity | OpenClaw |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Read-only index | yes | yes | yes | yes | yes | yes | yes |
| Incremental checkpoint | yes | yes | yes | yes | yes | yes | yes |
| Capsule and project FTS | yes | yes | yes | yes | yes | yes | yes |
| Context reread of a regular file | yes | yes | yes | yes | yes | yes | yes |
| Link as source or destination | yes | yes | yes | yes | yes | yes | yes |
| `tang resume` launches the harness | yes | yes | yes | yes | yes | yes | no |
| `tang skill install` | yes | no | yes | no | yes | no | no |
| Current-target lookup | yes | no | yes | no | no | no | no |
| Writes native logs | no | no | no | no | no | no | no |

`tang index` scans a harness only when its `--*-home` flag is set, except Codex, which is the default when no harness flag is set. `tang index --all` reads each detected local store. The scan reads that harness store into `~/.tang/index.db`, not only the working directory. It does not open `PROJECT/.tang/tang.db`. A session from another directory is kept and tagged with that directory. A second run from another directory updates the same file. Symlinked logs are skipped. An unchanged fingerprint is not parsed again. A fresh database is `user_version` 10 (`INDEX_SCHEMA_VERSION`). FTS5 is `porter unicode61`.

**Notes:**

- **Codex.** `--current --current-native-id` resolves a Codex `native_id` for the current project key in `~/.tang/index.db` and uses that session as the link target. Resume runs `codex resume`.
- **Grok.** Resume needs the recorded project directory and runs `grok --resume`. There is no current-target bridge.
- **OpenCode.** The home flag is an export directory or a database file. The reader accepts v1 and v2 JSON exports and `opencode.db` (including `session_v2` when that table is present). Identity is the SHA-256 of the `opencode` executable plus the XDG data home. Resume runs `opencode --session`. Skill install copies the skill and the `/tang` tools.
- **Cursor.** Sidecar `createdAtMs` and `updatedAtMs` are read when present. Resume runs `agent --resume`. There is no skill install.
- **Claude.** A transcript with no `cwd` is indexed when it sits under the project slug directory. Resume runs `claude --resume`.
- **Antigravity.** A symlinked `history.jsonl` is skipped with a warning. Resume runs `agy --conversation`.
- **OpenClaw.** Every `agents/*/agent/openclaw-agent.sqlite` is indexed. Identity is the SHA-256 of `home:agent_id`, so two agents do not share a namespace. Transcript rows whose `event_json` is NULL are not read; a row without an inline payload cannot contribute a visible turn. Context reread opens that database read-only and keeps only the selected session. Resume is unsupported.

Grok Bot is not a reader.
