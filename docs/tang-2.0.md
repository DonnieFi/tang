# Tang 2.0

Status: the November 2026 2.0 plan, kept, plus a current-state correction dated 2026-11-28. The Tang 2.1 amendment is in [`tangspec.md`](tangspec.md). Donnie Fiander reviews and merges. Privacy and redaction rules in the spec still apply.

The July 2026 hackathon deadline has passed. This plan is Donnie's November 2026 direction: a lightweight Rust CLI for searching, labeling, summarizing, categorizing, and recalling sessions.

## Current technology

Corrected 2026-11-28. This section describes the binary you run. It is not the historical plan below.

Tang 2.0 is the Rust binary in `rust/` (crate `tang 2.0.0`). Tests are `cargo test --manifest-path rust/Cargo.toml`. There is no server, no web UI, and no database process. Tang 2.1 is the name of this increment in prose. It is not a new semver.

The live derived index is `~/.tang/index.db` (mode `0600` where the code sets POSIX permissions, WAL, busy timeout). Override it with `--database` or `TANG_INDEX`. `ProjectIdentity.database_path` still names `PROJECT/.tang/tang.db`, but `index_path()` and `open_work()` open the global index. `tang join` opens the path `tang catalog sync` recorded.

Search is SQLite FTS5 (`porter unicode61`) over a redacted Discovery Capsule of at most 8 KiB. Schema `user_version` is 10. Readers for Codex, Grok, OpenCode, Cursor, Claude Code, Antigravity, and OpenClaw read native logs and write only that derived index. `tang demo` is in memory and does not touch a user's real Tang database or native logs.

`tang index`, `tang search`, and text `tang recall` use the global index and do not hide a session because its project differs. `tang search` and text `tang recall` do not open native logs; `tang index` reads native logs unless `--embed` is passed alone. Handles such as `C1` and `G1` are still allocated per project. `tang join` refuses a source or target from another project. Optional Rooms, an optional wiki, and opt-in embeddings are under [What 2.1 added](#what-21-added). They are not required. Default recall needs no daemon and no network.

The v1 spec forbids persisted model-generated annotations. Tang still does not write a model-generated session summary. A wiki draft is deterministic Rust.

The 2.0 gap this plan was written to close was different: search was described as project-limited, and a model had to be in the right repo before a short capsule was useful. The sections below keep that plan. Do not read them as the live store.

## Stack choice

Historical plan, not the live store. From here through Privacy, this is the November 2026 2.0 plan as written, including the choice not to replace the project file in that same change. The live index later moved to `~/.tang/index.db`. See [What 2.1 added](#what-21-added).

The 2.0 CLI is one native Rust binary. Storage stays SQLite with FTS5. The crate is `rust/`. Donnie chose Rust after an earlier note in this plan said to stay on Python 3.11. The Python package has been removed.

Crates, and nothing larger:

- `rusqlite` with the bundled SQLite build, so FTS5 is in the binary and the machine does not need a system SQLite.
- `regex`, for the same ordered redaction rules the spec already requires.
- `serde_json`, to read capsule excerpts and emit recall JSON.
- `sha2`, so a project key is the same SHA-256 digest the existing CLI uses.

No Postgres, Elasticsearch, vector index, embedding pipeline, daemon, web framework, or second UI. The harness readers live in `rust/src/index_*.rs`. In this plan, `tang catalog sync` copies capsules that are already in `PROJECT/.tang/tang.db`. Recall does not open native logs.

The catalog is a redacted copy of those capsules. It is not a silent fallback for the Python `tang search`, and this plan does not replace the per-project database. Continuation edges stay in the project database that already enforces cycles, tombstones, and same-project membership.

Rejected alternatives, as of this plan:

- Continuing the 2.0 catalog in Python. Donnie decided the rewrite is Rust.
- A hosted or multi-process search platform. It would add a service to install, a network or daemon to trust, and a new place private session text could land.
- Replacing `.tang/tang.db` with only the global file in the same change as recall. That would rewrite the reviewed graph and privacy boundary together. The later move to `~/.tang/index.db` is recorded in [What 2.1 added](#what-21-added), not here.
- Calling a model to summarize during sync. Output would depend on a key, a network, and a model build, and it could not be pinned by a unit test.

Summaries in this slice are deterministic extracts of the redacted title and visible excerpts, prefixed with a closed category. User labels are short tokens the operator attaches after sync. Both are stored in the catalog and indexed so a later model can filter on them without rereading native logs.

## First slice

The slice lands as a stack of Rust changes on this plan. Each layer is usable on its own. Build and test with `cargo test --manifest-path rust/Cargo.toml`.

1. This plan and the matching `decision.md` entries.
2. Global catalog. `tang catalog sync` copies the current project's redacted capsules into `~/.tang/catalog.db`. `tang recall QUERY` searches that file with FTS5, including sessions from other projects. Recall does not open native logs.
3. Labels, categories, and summaries. Sync assigns one category from a fixed word list (`bug`, `decision`, `review`, `implementation`, `goal`, `other`) and stores the extractive summary. `tang label add|remove` attaches operator labels. `tang recall` filters on `--label`, `--category`, and `--harness`.
4. Faster join. `tang join --from HANDLE --into HANDLE` resolves catalog handles, even when the shell is not in that project, and writes one explicit continuation edge. Both sessions must belong to the same project. Cross-project edges are refused. The command does not append to native transcripts.

Catalog handles are global and are not reused after a session leaves the catalog. They can differ from the project-local handle printed by `tang browse`.

`tang purge --all` removes that project's catalog rows when the catalog file already exists. It does not create a catalog, and it does not modify native logs.

## Deliberately left out

These are the 2.0 plan's exclusions. Tang 2.1 later added opt-in embeddings and cross-project Rooms. It still does not add cross-project continuation edges, model-written summaries, or a second UI. See [What 2.1 added](#what-21-added).

- Model-written summaries and persisted Continuation Briefs.
- Semantic or vector search.
- Continuation edges that cross projects.
- A second interactive UI. The Codex skill remains the only interactive workflow; these commands are scriptable.

## Privacy

Historical plan. The live CLI does read `~/.tang/index.db` by default. The paragraph below describes the 2.0 catalog slice, not today's index.

Catalog text is redacted again at write time. Recall JSON includes handles, category, labels, summary, and the canonical source id. It does not include filesystem paths. The catalog stores the project database path only so `tang join` can open that derived database. Tests and `tang demo` keep using temporary directories. Nothing in this slice reads `~/.tang` or a project's `.tang` unless the command was pointed at it.

<a id="what-21-added"></a>

## What 2.1 added

Short correction, 2026-11-28. The plan above stays. The live CLI moved local memory forward without a new crate version.

- One index, `~/.tang/index.db`, for `tang index`, search, recall, Rooms, wiki sync, and embeddings. `--database` and `TANG_INDEX` override it. `PROJECT/.tang/tang.db` remains the name on `ProjectIdentity.database_path`. `tang join` opens the path catalog sync recorded, which is this index unless you overrode it. Schema `user_version` is 10.
- Rooms group topics across projects (`rooms`, `room_members`, keyed by `source_id`). They do not create `continuation_edges`. Joins stay inside one project. `tang room --suggest` is read-only.
- The wiki is optional. `tang wiki init` records a Markdown folder in `~/.tang/config.toml` under `[wiki]`. Pages are not inside SQLite. `tang wiki sync` is read-only on Markdown. `status: draft` is not compiled coverage. `tang wiki draft` is deterministic Rust, not an LLM.
- Embeddings are opt-in. `tang index --embed` talks only to loopback Ollama (`nomic-embed-text`, default `http://127.0.0.1:11434`) and stores vectors in `capsule_embeddings`. Default `tang recall` and `tang search` stay FTS5, with no daemon and no network. `tang recall --hybrid` errors if those vectors are missing. It does not fall back.
- Unchanged: no native writes, Linux only, redaction, capsules at most 8 KiB.

Detail is the amendment in [`tangspec.md`](tangspec.md).
