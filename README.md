# Tang

<table>
<tr>
<td width="68%" valign="top">

**Keep the blade, switch the handle.**

**Local cross-harness memory for coding agents, with the original sources cited.**

Tang is a single local Rust CLI that indexes your coding-agent history into one SQLite database (`~/.tang/index.db`) so you can search past work in milliseconds, group cross-project topics into Rooms, track a Markdown wiki for staleness, and hand off work across tools—without ever modifying native logs.

Supported readers: **Codex**, **Grok**, **OpenCode**, **Cursor**, **Claude Code**, **Antigravity**, and **OpenClaw**. Default recall is indexed text recall (SQLite FTS5, with a legacy SQLite fallback for pre-FTS indexes)—no daemon, no network, no API keys, no Ollama contact.

</td>
<td width="32%" align="right" valign="top">
<img src="docs/assets/tang-mascot-concept.png" width="280" alt="Tang samurai holding the blade as the work changes handles">
</td>
</tr>
</table>

## Local Memory Across Harnesses

Coding-agent context gets scattered fast: an experiment starts in Codex, continues in Grok, and gets scripted in OpenCode across three different repos. Tang keeps one local, redacted memory layer across all of them:

1. **Deterministic indexing & recreation metadata (`tang index --all`).** Scans every detected local harness store into `~/.tang/index.db`, strips leading host wrappers so titles and snippets show your real prompts, redacts secrets and home paths, extracts recreation metadata (`session_metadata`: models, effort, git branch/commit, sanitized URLs, attachments, tokens/cost where logged), auto-enrolls user turns tagged `#prompt` or `#benchmark-prompt` into the `prompts` / `benchmark-prompts` Rooms, and fingerprints each <= 8 KiB capsule.
2. **Millisecond FTS5 recall (`tang recall`, `tang search`).** Weighted multi-column BM25 (`title > labels/rooms > project > body`) over `porter unicode61` with automatic quoting for hyphenated queries, `--model SUBSTR` / `--url SUBSTR` recreation filters, and `--sort recent` when you want the latest decision first. Never opens native logs, never contacts Ollama.
3. **Cross-project Rooms & Recreation Cards (`tang room`, `tang recipe`).** Many-to-many topic bundles keyed by immutable `source_id` across repos and harnesses without inventing continuation edges, plus copy-ready `tang recipe` Recreation Cards and prompt-only bundle exports (`tang export bundle --prompts-only` / `--first-prompt`).
4. **Compiled wiki continuity (`tang wiki`, optional).** Point Tang at any Markdown, Obsidian, or OpenClaw wiki folder (`~/.tang/config.toml`), export redacted source bundles (`tang export bundle`), generate deterministic zero-LLM draft scaffolds with a Recreation Summary table (`tang wiki draft`), and run pure-Rust staleness sync and linting (`tang wiki sync`, `tang wiki queue`, `tang wiki lint`). `tang wiki sync` never edits your Markdown.
5. **Opt-in local hybrid recall (`tang index --embed`, `--hybrid`, optional).** Store `nomic-embed-text` vectors from loopback Ollama only (`http://127.0.0.1:11434`) in `capsule_embeddings` to catch paraphrases that pure keyword search misses, or run bounded read-only `tang room --suggest` against Room centroids.

See [`docs/walkthrough.md`](docs/walkthrough.md) for a full end-to-end walkthrough (indexing, weighted recall, Rooms, wiki draft/lint, and FTS5 vs. `--hybrid`).

```bash
# 1. Index all detected local harness stores into ~/.tang/index.db
tang index --all

# 2. Pure-FTS5 recall (~3-5 ms, no daemon, no network)
tang recall "edo"
tang recall "edo" --sort recent

# 3. Group related sessions across repos and harnesses into a Room
tang room add edo tools/O3 cinema/G35 workspace/C222
tang room show edo

# 4. Extract a copy-ready Recreation Card, prompt-only bundle, or wiki draft scaffold
tang recipe edo
tang export bundle edo --prompts-only --out /tmp/edo-prompts.md
tang wiki init --standalone --dir ~/notes/wiki
tang wiki draft edo --title "Edo Canal Short" --out ~/notes/wiki/edo-draft.md
tang wiki sync && tang wiki lint

# 5. Optional: local loopback Ollama embeddings for paraphrase recall
tang index --embed
tang recall "animated samurai swordfight cherry blossom clip" --hybrid
```

Per-harness capabilities are listed in [`docs/harness-matrix.md`](docs/harness-matrix.md).

## Build

```bash
cargo build --manifest-path rust/Cargo.toml --release
./rust/target/release/tang --help
cargo test --manifest-path rust/Cargo.toml
```

Linux is the tested platform. This tree makes no macOS or Windows claim. Crate/CLI version stays `tang 2.0.0`; "Tang 2.1" and "Tang 2.2" name these local-memory and reproducibility increments in prose, not new semvers.

## Commands

### Memory & Recall

| Command | What it does |
|---|---|
| `tang index [--all] [--embed]` | Read configured (or all detected) harness stores into `~/.tang/index.db`. Optional `--embed` writes loopback Ollama `nomic-embed-text` vectors without scanning native logs when passed alone |
| `tang recall [QUERY] [--model SUBSTR] [--url SUBSTR] [--sort recent] [--hybrid]` | Search the global index with weighted FTS5 and optional recreation metadata filters (`--model`, `--url`). Optional `--hybrid` fuses FTS5 with local cosine similarity (RRF; errors if vectors are missing). `--label` and `--category` read `~/.tang/catalog.db` |
| `tang search [QUERY] [--model SUBSTR] [--url SUBSTR] [--sort relevance\|recent]` | Search the global index with snippets and `--harness` / `--model` / `--url` / `--health` filters. Does not open native logs |
| `tang browse` / `tang cards` | List indexed sessions or print session cards |
| `tang title HANDLE TITLE` | Set a custom title (`--clear` restores the previous one) |
| `tang catalog sync` | Copy redacted capsules into `~/.tang/catalog.db` for `--label` / `--category` recall and cross-directory `tang join` |
| `tang label add\|remove HANDLE LABEL` | Attach or remove an operator tag in the catalog |

### Rooms & Compiled Wiki (Optional)

| Command | What it does |
|---|---|
| `tang room add\|remove\|list\|show` | Manage many-to-many cross-project topic Rooms keyed by `source_id`. User turns tagged `#prompt` or `#benchmark-prompt` auto-enroll into `prompts` / `benchmark-prompts` on index. Never creates continuation edges |
| `tang room --suggest [--limit N] [--min-cosine F] [--max-clusters N]` | Read-only bounded centroid alignment, drift flags, and greedy all-pairs-threshold emerging clusters over local embeddings (every added member meets `>= cluster_min_cosine` against all existing members to prevent transitive chaining; defaults: `--limit 10`, `--min-cosine 0.72`, `--max-clusters 10`) |
| `tang export bundle (ROOM \| --sources ...) [--prompts-only] [--first-prompt] [--out PATH] [--force]` | Emit a deterministic, redacted Markdown source bundle with Recreation Metadata. `--prompts-only` strips assistant chatter; `--first-prompt` implies `--prompts-only` and keeps only the opening prompt per source. `--out` refuses symlinks (including symlinked ancestors) and refuses to overwrite existing files unless `--force` is passed |
| `tang recipe (ROOM \| --sources TARGET... \| TARGET...) [--out PATH] [--force] [--json]` | Emit copy-ready Markdown Recreation Cards (or `schema_version: 1` JSON) with models, git state, verbatim redacted opening prompt + `#prompt`/`#benchmark-prompt` turns, attachments, sanitized URLs, and tokens/cost. A single positional matching an existing Room resolves to that Room first (`--sources` forces session-handle resolution); `--out` refuses symlinks and requires `--force` to overwrite |
| `tang wiki init` | Configure a portable Markdown wiki directory (`karpathy` or `obsidian` mode) in `~/.tang/config.toml` |
| `tang wiki draft (ROOM \| --sources ...)` | Emit a deterministic `status: draft` Markdown scaffold with verified `tang_sources` fingerprints (zero LLM prose) |
| `tang wiki sync` / `tang wiki queue` | Strictly read-only scan of wiki frontmatter into `wiki_refs`; list stale and unwikified sessions |
| `tang wiki lint` | Pure-Rust, zero-LLM checks for broken `[[wikilinks]]`, invalid frontmatter, dead sources, stale fingerprints, and orphans |

### Continuity, Handoff & Maintenance

| Command | What it does |
|---|---|
| `tang context HANDLE...` / `tang context all --for HANDLE` | Reread selected native sources (or confirmed predecessors), strip envelopes, redact, and cite the pack |
| `tang join` / `tang link` | Record an explicit same-project continuation (`--into HANDLE` or `--current --current-native-id ID`) |
| `tang graph [HANDLE]` / `tang map` | Render confirmed continuations for the current project |
| `tang resume HANDLE` | Launch the native harness for a project handle |
| `tang demo` | Render an isolated in-memory graph without touching any database or native logs |
| `tang doctor` / `tang continuity` / `tang stats` | Verify SQLite/FTS5 readiness, git branch + session counts, and catalog totals |
| `tang skill install codex\|claude\|opencode` | Copy the bundled agent skill into a target home |
| `tang purge --all --yes` | Delete the current project's derived rows. Native logs stay untouched |

`--json` prints `schema_version: 1` where a command has a machine-readable form. Override the index path with `--database PATH` or `TANG_INDEX`.

## Confirmed Handoffs & Session Cards

Rooms group related topics across projects; **confirmed continuations** stay strictly per-project and explicit. When you finish a session in one harness and explicitly continue it in another via `tang join`, Tang records only the edges you confirm—it never invents lineage.

![The isolated tang demo: research and review merge into a plan, the plan branches, and testing plus an unavailable source merge into active session G.](docs/assets/tang-multiverse-demo.svg)

That Multiverse card is live `tang demo --svg --width 120` output (regenerate with `cargo run --manifest-path rust/Cargo.toml -- demo --svg --width 120 --output docs/assets/tang-multiverse-demo.svg`). For quick visual scanning of sessions, `tang cards` renders one card per indexed session:

![Human-approved Tang session cards showing harness identity, health, and the session title.](docs/assets/tang-session-cards.png)

## Privacy & Architecture

- **One derived index:** `~/.tang/index.db` (mode `0600`, user-only parent directory where POSIX permissions apply; schema `user_version` 11 with `session_metadata`). `~/.tang/catalog.db` is created only by `tang catalog sync`.
- **Native logs stay read-only:** Tang never writes to harness transcripts; `tang purge` deletes derived rows only.
- **Bounded & redacted:** Capsules hold at most 8 KiB of visible text with leading host wrappers stripped and secrets, tokens, and home paths redacted before storage or export.
- **Zero-daemon default recall:** `tang recall` and `tang search` use indexed text recall (SQLite FTS5, keeping the legacy SQLite fallback for pre-FTS indexes) and never contact Ollama or the network. Opt-in embeddings (`tang index --embed`, `tang recall --hybrid`) refuse non-loopback endpoints.
- **Deterministic overnight pipeline:** `tang index --all && tang wiki sync && tang wiki lint` runs in pure Rust with zero LLM calls; synthesis happens only when you ask.

Specifications and design history:
- Walkthrough: [`docs/walkthrough.md`](docs/walkthrough.md)
- Harness capabilities: [`docs/harness-matrix.md`](docs/harness-matrix.md)
- Specification (with Tang 2.1 amendment): [`docs/tangspec.md`](docs/tangspec.md)
- Historical 2.0 plan & 2.1 summary: [`docs/tang-2.0.md`](docs/tang-2.0.md)
- Decision log: [`decision.md`](decision.md)

## License

[MIT](LICENSE). Report security issues privately using [SECURITY.md](SECURITY.md). Do not attach native transcripts or credentials.

**Keep the blade, switch the handle.**
