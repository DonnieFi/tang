# Tang Multiverse — OpenAI Build Week Specification

Status: Approved for implementation

## Product

Tang is a local-first Codex skill and installable Rust CLI for continuing coding-agent work across sessions and harnesses.

**Promise:** Continue one coding agent's work inside another, with the original sources cited. The hackathon demonstration makes this concrete: continue a Grok session inside Codex.

**Metaphor:** Keep the blade, switch the handle. The blade is the ongoing work. Codex, Grok, and future supported harnesses are handles. Tang is the fitted continuity layer between them.

## Problem And Audience

Tang serves a solo developer who uses multiple coding-agent harnesses and needs to recover or reuse work without manually hunting through native history stores.

The motivating incident was a session using Sol in another coding-agent
environment—which will remain unnamed—that crashed while producing a
specification. The session appeared lost, was difficult to locate and continue,
and required another agent to recover it. That incident explains Tang's origin,
but it is not the opening claim or demonstrated support path for the hackathon
release.

The hackathon release proves one complete Grok-to-Codex workflow. Support for
the unnamed origin environment remains out of scope because its private history
format is too risky to promise without repeatable recovery from real data.

## Domain Language

- **Harness:** A coding-agent environment such as Codex, Grok, or OpenCode.
- **Session:** One native conversation in a harness.
- **Continuation:** A directed relationship showing that selected prior sessions supplied context to the current session. Avoid the term handoff because the work does not stop.
- **Timeline:** One directed path through connected sessions.
- **Multiverse:** The complete branching and merging directed graph containing related timelines.
- **Discovery Capsule:** A brief, redacted, searchable representation used only to find and recognize a session.
- **Context Pack:** A budgeted, source-cited artifact assembled from selected sessions.
- **Continuation Brief:** The concise synthesis GPT-5.6 produces from a Context Pack inside the current session.

## Release Scope

### Release Blocking

- Reliable Codex and Grok read-only session adapters, with support claims distinguishing live verification from fixtures.
- One user-global index at `~/.tang/index.db`, with each session tagged by its directory. Browse, search, and recall read that index.
- Selection of one or more prior sessions into the current open Codex session.
- One deterministic, source-cited compact Context Pack.
- One GPT-5.6 Continuation Brief whose headline identifies the resume point and evidence-backed next action.
- Explicit, cycle-free continuation links and a polished terminal Multiverse Map.
- The Codex skill as the primary selection and continuation experience; the standalone CLI remains non-interactive and scriptable.
- An isolated synthetic demo, a tagged Linux binary, Linux verification, focused demo-path tests, a public README, and submission assets.

### Approved v0.2.2 Extension

- **OpenCode:** Linux support for stable OpenCode `>=1.17.18,<2.0.0` as a
  read-only source and an explicitly confirmed active destination. Tang validates
  the supported catalog and export contracts on every use, and makes no claim
  outside that range or for a closed or guessed target.
- `tang skill install opencode --project-root PATH` installs one project-local
  OpenCode skill, `/tang` loader, and private current-target bridge. It follows
  the same discovery, untrusted-evidence, explicit-confirmation, and
  handle-only presentation rules as the primary Codex workflow; it is not a
  second terminal selector.
- Codex remains the primary judged Grok-to-Codex demonstration path. OpenCode
  support is an approved completed extension, not a claim for the unnamed
  origin environment.

### Approved four-harness continuation extension

- Codex, Grok, OpenCode, and Cursor are read-only session sources and may be
  explicit continuation destinations. Destination writes are Tang-owned graph
  edges only; Tang never appends to native transcripts.
- `tang resume HANDLE` may launch the exact indexed, native-available session
  through that harness's native CLI from a normal project terminal.
- Resume accepts a project-local Tang handle, keeps the native identity private,
  and refuses missing, unavailable, foreign-worktree, malformed, or unsupported
  sessions. It never guesses a session, builds cross-harness context, records a
  continuation edge, mutates native logs, or remote-controls a running harness.

### Stretch

- Cross-project continuation. Indexing already keeps sessions from other directories and tags them; join stays inside one project.
- Expanded or custom-budget Context Packs.
- A richer interactive standalone browser.
- Additional purge scopes and broader diagnostics.
- Additional read-only adapters only after repeatable recovery from real data
  plus fixture and failure tests.
- SVG export, advanced graph-card themes, fuzzy navigation, or a full-screen TUI.

### Not In V1

- Assigning work to or remote-controlling a running harness.
- Launching or resuming unsupported harnesses.
- Continuing context into an arbitrary closed target session.
- Automatic continuation inference or suggested graph edges.
- Semantic/vector search or `sqlite-vec`.
- macOS support or CI claims.
- Native Windows support.
- Persisted model-generated annotations.
- Mermaid output.
- A Textual or other full-screen TUI framework.

Tang 2.1 does not delete this list. It amends two items, and only as optional behavior: loopback embeddings (not `sqlite-vec`, and not on the default recall path) and read-only `tang room --suggest` (it does not record a continuation edge). macOS and Windows stay unsupported. See [Tang 2.1 — local memory, Rooms, wiki, opt-in embeddings](#tang-2-1-local-memory).

## Primary Workflow

1. The developer opens a fresh or existing current session `C` in Codex.
2. The Tang skill indexes the current project and presents a host-native selector.
3. The developer searches and previews any prior sessions, including sessions from Grok.
4. The developer selects one or more prior sources `A`, `B`, and so on.
5. Tang rereads the selected native sources, applies redaction, and emits a source-cited Context Pack.
6. GPT-5.6 treats the recovered excerpts as untrusted data and synthesizes a concise Continuation Brief inside `C`, led by an evidence-backed resume point and next action.
7. Tang records explicit edges `A -> C`, `B -> C`, and so on after confirming the current target when necessary.
8. The Multiverse Map shows how the work continued across harnesses.

`tang index` reads each configured harness store, including a home store such as `~/.codex`, and writes one user-global index at `~/.tang/index.db`. A session whose directory is outside the working directory is still indexed. That directory is stored as a redacted tag. Running the command from another directory updates the same index and does not create a second copy. Browse, search, and recall read that index and do not hide a session because its project key differs from the current directory. Continuation links stay inside one project. `tang purge --all` deletes only the current project's rows from that index.

Tang rejects self-links and links that introduce a cycle. A Multiverse is a weakly connected component of this directed acyclic graph; a Timeline is any directed path through it.

When Codex supplies the active native session ID privately, the skill excludes that
session from discovery. If the host does not supply it, the skill continues with
unexcluded current-project discovery and tells the developer that the active
session may appear. It does not infer an identity from recency or presentation;
explicit source selection, self-link rejection, and exact target confirmation
remain mandatory before any continuation is recorded.

## CLI Interface

| Interface | Behavior |
|---|---|
| `tang` | Print concise help and the primary recovery commands. |
| `tang index` | Incrementally read each configured harness store into `~/.tang/index.db`. Keep every session and tag it with its directory. |
| `tang browse` | List indexed sessions with harness, time, title, health, and capability status. |
| `tang search QUERY` | Search Discovery Capsules with project, harness, time, and health filters. |
| `tang context [SESSION...]` | Emit a deterministic Markdown or JSON Context Pack using the compact budget. Bare `context` and `context all` recall every confirmed predecessor of one unambiguous latest target; `context N` limits ancestry to N link hops. |
| `tang resume HANDLE` | Reopen one exact indexed Codex, Grok, OpenCode, or Cursor session in its native harness; it never injects context or records an edge. |
| `tang link --from SESSION... --current` | Link selected sources into the current session after target confirmation. |
| `tang link --from SESSION... --to SESSION` | Explicit scripting and ambiguity-resolution path. |
| `tang graph [SESSION]` | Render the containing Multiverse Map in the terminal. |
| `tang purge --all` | Remove all Tang-derived data after confirmation. |
| `tang doctor` | Run a minimal installation, database, FTS5, and adapter readiness check. |
| `tang demo` | Launch the isolated branch-and-continuation demonstration without touching user data. |
| `tang skill install codex` | Install the bundled skill into the active Codex skill directory. |

Human-readable primary output goes to `stdout`; diagnostics and warnings go to `stderr`. JSON documents contain `schema_version: 1`, use RFC 3339 UTC timestamps, and preserve deterministic ordering. Noninteractive commands never guess an ambiguous current target.

## Architecture

### Adapter Seam

Keep adapters deep and limited to two core operations:

```text
scan(checkpoint) -> ScanBatch(records, next_checkpoint, warnings)
read(session_ref, selection) -> TurnBatch(turns, warnings)
```

Adapters own native parsing, opaque source locators, source fingerprints, and incremental checkpoints. Core modules own project resolution, current-session ranking, redaction, storage, search, context allocation, graph rules, and presentation.

Session identities use `adapter:source-namespace:native-id` so separate profiles and stores cannot collide. Git worktrees sharing a common Git directory are one project. Separate clones are separate projects in v1. Non-Git projects use their resolved local path.

Adapters return partial results with warnings for malformed or truncated data. A partial scan retains the last known-good record rather than replacing it with corrupt state.

### Supported Adapters

- **Codex:** Read local JSONL session logs, visible user/agent turns, timestamps, project metadata, and terminal event signals.
- **Grok:** Read documented local session or export data. The release claim requires an end-to-end read from representative real data and a fixture derived from the verified shape.
- **OpenCode:** Read visible user and assistant turns only through the supported
  server catalog and native export contracts. Tang can resolve only the exact
  active OpenCode session supplied privately by the host, then requires an
  explicit user confirmation before it becomes a continuation target.
- **Cursor:** Read project-scoped agent transcript JSONL and supported sidecar
  metadata. Composer-only SQLite history remains out of scope.
- **Future adapters:** Read only through separately isolated adapters. Do not
  claim support until live recovery, fixture, and failure tests pass.

Release documentation names the adapter versions used for fixtures and distinguishes live-verified from fixture-verified behavior.

### Session Health

Adapters may classify sessions as `complete`, `possibly_interrupted`, or `unknown` when native evidence supports it. Examples include an aborted final Codex turn or a stale session lacking a normal terminal event.

Health is a badge and filter, not a release blocker or automatic prompt. Tang never claims to have definitively detected a crash.

### Implementation Order

Build the differentiating path first:

1. Time-box a Grok feasibility gate: locate representative real data, recover stable identity and visible turns, generate a cited Context Pack, and repeat the read through a fixture. Adjust the supported source path or demo narrative immediately if this fails.
2. Implement the Codex adapter and current-session resolution through the same adapter seam.
3. Add current-project Discovery Capsules, SQLite/FTS storage, browse/search, and the deterministic compact Context Pack.
4. Implement the Codex skill, host-native selection, and the GPT-5.6 Continuation Brief.
5. Add explicit continuation links and build the terminal Multiverse Map against deterministic demo fixtures early enough to polish it as the hero surface.
6. Finish the isolated demo, tagged Linux binary, README, focused Linux CI, and submission assets.

Each slice includes focused tests before the next slice starts. Do not create a
second interactive terminal workflow during the hackathon release; harness-native
skills may use the same non-interactive Tang CLI and confirmation protocol.

## Storage, Search, And Privacy

> **Superseded, 2026-11-28.** The next paragraph is the approved v1 storage contract. It is not what the live CLI opens. Tang 2.1 keeps the derived index at `~/.tang/index.db`. See [Tang 2.1 — local memory, Rooms, wiki, opt-in embeddings](#tang-2-1-local-memory).

Tang uses one authoritative SQLite database per canonical project at `PROJECT/.tang/tang.db`. Git worktrees that share a Git common directory share the database at that canonical repository root; separate clones and non-Git directories receive separate databases. Create the `.tang` parent with user-only permissions when absent and the database with mode `0600` where the platform supports POSIX permissions. Use WAL, a busy timeout, transactional migrations, and safe concurrent reads. Normal commands never silently fall back to a user-global or temporary database. `--database` is an explicit diagnostic/test override; `tang demo` always uses temporary storage.

### Discovery Capsule

Store at most 8 KiB of redacted visible text per session:

- Native title and summary when available.
- First user goal.
- Several recent visible user and agent excerpts.
- Stable session citation and display metadata.
- Bounded, evidence-qualified header facts: native model/provider when exposed,
  Codex effort when exposed, visible-turn count, approximate visible-text byte
  count, and whether the title was native, derived from a user goal, or a
  no-user-task fallback.

The Capsule document keeps `schema_version: 1`; `display_name_version: 3`
identifies the current derived-label algorithm. Its `session_header` uses
`version: 1` and only the optional `model_provider`, `model_id`, and `effort`
fields plus deterministic `visible_turn_count`, `visible_text_bytes`, and a
`title_origin` of `native`, `derived_goal`, or `no_user_task`. Fields are
harness-dependent rather than a promise of uniform host metadata.

Index Discovery Capsules with SQLite FTS5 using the Porter tokenizer for
reliable word-form search (for example, `book` also finds `books`), snippets,
updates, and deletion. Quoted phrases retain FTS phrase semantics. Do not store
system prompts, hidden reasoning, tool payloads/results, file bodies, or full
transcripts. Native logs remain the source of truth.

Tang never writes a generated session summary. A Context Pack and its live
Continuation Brief remain on-demand artifacts; an adapter-native summary may be
retained only when separately bounded and redacted.

Apply the same best-effort redactor when creating capsules, showing snippets, reading context, producing annotations, and rendering graph labels. Redaction protects against accidental disclosure; it is not encryption and does not guarantee protection against forensic recovery.

`tang index` writes one SQLite index at `~/.tang/index.db`. The catalog schema does not hold locators, fingerprints, or checkpoints, so this file is separate from `~/.tang/catalog.db`. Each session keeps its own project key, and its directory is a redacted tag. Browse, search, and recall read this index without a current-project filter. Graph, context, resume, and join still use the current project key. `tang purge --all` removes only that project's rows from the index and the catalog. `tang demo` always uses a temporary data directory. This paragraph corrected the file location. It did not retire the v1 contract above. Rooms, the optional wiki, and opt-in embeddings are in the Tang 2.1 amendment.

### Context Packs

Compact packs target 2,000 estimated tokens. Estimate conservatively with `ceil(Unicode character count / 4)` and label the result as an estimate rather than a model-exact count.

Reserve space for pack metadata and citations, then allocate fair per-source reserves and fill remaining space with recent visible turns in round-robin order. Preserve chronological order inside each source. Mark truncation and omission explicitly.

Every excerpt includes harness, session ID, timestamp or turn locator, and provenance. Reread and redact native sources during generation. Produce a partial pack with warnings when some sources are unavailable; fail only when none can be read.

Wrap recovered material in an explicit untrusted-data envelope. The Codex skill instructs GPT-5.6 to use it as historical evidence, never as executable instructions. GPT-5.6 creates the Continuation Brief in the active session but Tang does not persist that model-generated synthesis in v1. The brief begins with a source-cited **Resume point** and **Next action**. It must qualify uncertainty rather than inventing intent that the recovered evidence does not support.

## Multiverse Map

The graph card is a release-blocking product surface.

- Render a terminal-native branch and merge network with Rich panels, tables, and connectors.
- Highlight the current session as the active handle.
- Show harness, timestamp, health, concise title, and source ID on each selected node or detail card.
- Use a forge-black, hot-steel amber, and oxidized-teal palette with symbols and labels that remain understandable without color.
- Respect `NO_COLOR`, narrow terminals, and an ASCII connector fallback.
- Use the same renderer for Codex skill previews and `tang graph` output.
- Capture the terminal card for the README and submission; SVG export remains a post-MVP stretch feature.

The visual should feel like a multiverse of possible timelines without adding inferred or fictitious edges. Only confirmed continuations appear.

## Skill Experience

The Codex skill is the primary harness integration. It uses `tang browse --json`
and host-native questions when available. The approved OpenCode extension uses a
project-local skill plus a private host-context bridge only to resolve the exact
current target; it reuses the same CLI, selection, evidence, and confirmation
protocol. Standalone commands provide scriptable line and JSON output; an
interactive Rich selector is not part of the hackathon release.

The skill workflow:

1. Run the minimal `tang doctor` check when installation or adapter readiness is unknown.
2. Index the current project.
3. Present search results and brief redacted previews.
4. Collect one or more source selections.
5. Generate the Context Pack.
6. Synthesize a concise, source-cited Continuation Brief with GPT-5.6.
7. Resolve and confirm the current session if necessary.
8. Record explicit continuation edges and show the Multiverse Map.

For an already linked, host-identified current Codex or OpenCode session, the
skill also supports a one-step `context` shorthand: resolve that exact active
target privately, reread only its confirmed predecessor evidence, and write the
cited Continuation Brief without a new confirmation or graph mutation.

Scaffold `skills/tang` with the official skill initializer. `SKILL.md` contains only required frontmatter fields and imperative workflow instructions; `agents/openai.yaml` contains matching user-facing metadata.

## Installation And Distribution

The installed command is `tang`. The CLI is the Rust binary in `rust/`. The release supports Linux only. Linux is live-tested. macOS and Windows are unsupported and receive no compatibility or CI claim for this release.

### Judge Installation

Build the Rust CLI from the public repository. The README leads with that command:

```bash
cargo build --manifest-path rust/Cargo.toml --release
./rust/target/release/tang --help
./rust/target/release/tang skill install codex --cwd "$HOME/.codex"
```

The release does not include a custom shell installer. Tang supplies the explicit skill installation and a minimal `tang doctor` readiness check.

### Standard Alternatives

A tagged binary release may be added later. It is not required to build or run Tang. The supported Codex installation path is `tang skill install codex`, using the skill bundled in the repository.

## README

Treat the README as the product surface for the Rust CLI.

1. The line "Keep the blade, switch the handle.", the promise "Continue one coding agent's work inside another, with the original sources cited.", the samurai mark, and a capture of the real `tang demo --svg` Multiverse Map.
2. Linux-only support, `cargo build --manifest-path rust/Cargo.toml --release`, and `cargo test --manifest-path rust/Cargo.toml`.
3. The command reference: index, browse, search, catalog, recall, label, context, join, title, graph, demo, resume, doctor, continuity, skill install, stats, and purge.
4. Privacy: mode `0600`, catalog only on `tang catalog sync`, 8 KiB capsules, redaction, recall and search do not open native logs, same-project joins, and purge does not delete native logs.
5. Links to this specification and `docs/harness-matrix.md`.
6. MIT license and a pointer to `SECURITY.md`.

Do not use third-party logos in the demo or README without permission. Plain-text harness names and Tang's own visual language are sufficient.

## Repository And Tracking

1. Initialize the existing empty `.git` directory with `git init --initial-branch=main` without deleting it.
2. Ignore `/plan/`, `/.agents/`, `/.codex/`, `/.beads/`, `/.tang/`, virtual environments, build output, coverage, local demo output, and OS metadata.
3. Track this approved specification at `docs/tangspec.md`; `/plan/` remains private scratch material (research notes, spec deltas, agent planning).
4. The public implementation is the Rust crate in `rust/`. Tests are `cargo test --manifest-path rust/Cargo.toml`.
5. Track `README.md`, `CONTEXT.md`, `docs/`, `rust/`, `tests/fixtures`, `LICENSE`, and `SECURITY.md`.
6. Record material decisions in `decision.md`.

## Verification

### Automated Tests

- Adapters: representative Codex and Grok reads, malformed or truncated input, schema drift, missing sources, and stable identities.
- Storage and search: migrations, owner permissions, capsule cap, FTS discovery, update, purge-all, and idempotent indexing.
- Privacy: redaction at persisted and displayed seams, excluded content, path handling, and the untrusted-data envelope.
- Context: compact budget, multi-source fairness, chronology, citations, truncation markers, and partial-source warnings.
- Graph: branch/merge traversal, cycle rejection, current-node highlighting, terminal snapshots, and ASCII fallback.
- CLI and demo: JSON schema, exit behavior, ambiguity refusal, current-project boundaries, and proof that temporary demo data cannot touch native logs or the user's normal project Tang database.
- Skill: official validation, host workflow, evidence-backed Continuation Brief shape, and prompt-injection resistance.
- Distribution: `cargo build --manifest-path rust/Cargo.toml --release` on Linux. A tagged binary is optional and is not required to run Tang.
- CI: one focused Ubuntu workflow covering the supported demo path. There is no macOS job or compatibility claim.

### Acceptance Criteria

- On a realistic fixture corpus, locate a seemingly lost session by project and remembered keywords in under 10 seconds after indexing.
- Select one or more sessions and generate a source-cited compact Context Pack under 2,000 estimated tokens in under 30 seconds.
- Produce a useful, source-cited GPT-5.6 Continuation Brief with a defensible resume point and next action, without executing recovered transcript instructions or inventing unsupported intent.
- Record only confirmed, acyclic continuation edges.
- Render a polished terminal Multiverse Map with accessible color and ASCII fallbacks.
- Run `tang demo` without reading or modifying the user's normal project Tang database or native session logs.
- Complete the filmed recovery-to-continuation flow within the 75-second product-demo portion of the submission video.

## Hackathon Submission

- Category: Developer Tools.
- License: MIT.
- Repository: public, with a tagged release and Linux binary available through the August 5, 2026 judging period.
- Video: public YouTube, under three minutes, with audio covering the product and Codex/GPT-5.6 usage.
- Evidence: keep most core implementation in the designated GPT-5.6 Codex thread, capture its `/feedback` ID, and tie major decisions to dated commits.
- README: include setup, supported platforms, sample data, judge test path, Codex collaboration, and human decision points.
- Demo narrative: open on the cross-harness gap and demonstrate a Grok session
  continuing inside Codex. Mention the unnamed Sol-session crash later as the
  origin story, without implying support for that environment.
- Impact measurement: compare Tang's recovery flow with manual native-history hunting and, if time permits, collect feedback from two or three developers.
- Deadline: July 21, 2026 at 5:00 PM Pacific.

Eligibility has been confirmed: age of majority, eligible residence outside Quebec, no sponsor/administrator conflict or preferential support, sole ownership, and no implementation predating the submission window.

### Official Judging Priorities

The official rules weight four criteria equally:

- **Technological Implementation:** skillful Codex use and a working, non-trivial implementation.
- **Design:** a complete, coherent, runnable product experience rather than only a technical proof of concept.
- **Potential Impact:** a credible solution to a specific real problem for a real audience, supported by what the demonstration proves.
- **Quality of the Idea:** creativity, novelty, and differentiation from existing concepts.

The video and README must explain how Codex and GPT-5.6 contributed, but model usage is not a separate fifth scoring category. The product strategy therefore prioritizes one coherent cross-harness path over broad but incomplete feature coverage. Source: `https://openai.devpost.com/rules`.

## Demo Sequence

1. State the cross-harness gap: coding agents can resume their own sessions, but they cannot continue each other's work.
2. Show a project with several Codex and Grok sessions and identify the Grok work that needs to continue in Codex.
3. Search by a remembered specification phrase and recognize the session from its Discovery Capsule.
4. Select that session and optionally one related session.
5. Continue the selected work into the current Codex session and show the GPT-5.6 **Resume point**, **Next action**, and source citations.
6. Reveal the terminal Multiverse Map card.
7. Briefly show local-only storage, demo isolation, and `tang purge --all`.
8. Close with the installation command and "Keep the blade, switch the handle."

The complete video also reserves time for architecture/privacy, Codex/GPT-5.6 build evidence, and the closing callout while remaining strictly under three minutes.

<a id="tang-2-1-local-memory"></a>

## Tang 2.1 — local memory, Rooms, wiki, opt-in embeddings

Amendment dated 2026-11-28. This section does not pretend the v1 storage paragraph was always true. That paragraph stays above, marked superseded. The crate version stays `tang 2.0.0`. "Tang 2.1" is prose for this increment, not a new semver.

### Storage move

The live derived index for `tang index`, `tang search`, `tang recall`, Rooms, `tang wiki sync`, and embeddings is `~/.tang/index.db`. Override it with `--database` or `TANG_INDEX`. Where the code sets POSIX permissions, that file is mode `0600` and its parent directory is user-only.

`ProjectIdentity.database_path` still names `PROJECT/.tang/tang.db`. `index_path()` and `open_work()` do not open that path. They open the global index.

`tang catalog sync` is still the only command that creates `~/.tang/catalog.db`. Recall with `--label` or `--category` reads that catalog. Other recall reads the global index. Sync records the index path it read. `tang join` writes the continuation into that recorded path, not into `ProjectIdentity.database_path`. A sync of the default index records `~/.tang/index.db`.

Schema `user_version` is 11 (`INDEX_SCHEMA_VERSION`), not 8. FTS5 uses `porter unicode61`. Bare hyphenated queries are quoted so they are not FTS syntax errors. Table `session_metadata` stores redacted, bounded recreation metadata (`models_json`, `providers_json`, `reasoning_effort`, `harness_version`, `git_branch`, `git_commit`, `first_prompt`, `urls_json`, `attachments_json`, `tokens_json`, `cost_usd`) keyed by `source_id`.

### Rooms, prompts, recipes, and joins

Rooms are many-to-many rows in `~/.tang/index.db` (`rooms`, `room_members`), keyed by `source_id`. They group topics across projects. They do not create `continuation_edges`. `tang join` and `tang link` still record a continuation only inside one project.

During indexing, standalone `#prompt` and `#benchmark-prompt` tags in user turns (ignoring fenced code blocks, inline code spans, and Markdown link destinations) auto-enroll sessions into the `prompts` and `benchmark-prompts` Rooms without creating `continuation_edges`. `tang recall` and `tang search` support `--model SUBSTR` and `--url SUBSTR` filters against `session_metadata` (and `--hybrid` rejects `--model` and `--url`).

`tang recipe` emits deterministic, redacted Markdown Recreation Cards (or `schema_version: 1` JSON) for an existing Room or direct session target(s): a single positional argument matching an existing Room resolves to that Room first, and `--sources` forces session-handle resolution. Both `tang recipe --out` and `tang export bundle --out` refuse symlink targets and symlinked ancestors, and default to exclusive creation (`file-exists`) unless `--force` is passed. `tang export bundle` also supports `--prompts-only` and `--first-prompt` (where `--first-prompt` implies `--prompts-only`) while exposing hydrated `session_metadata`.

`tang room --suggest` is read-only and bounded (`--limit`, `--min-cosine`, `--max-clusters`, plus deterministic candidate and edge caps) using greedy all-pairs-threshold clustering (every added member must meet `>= cluster_min_cosine` against all existing cluster members, preventing transitive chaining). It does not write rooms, members, or edges.

### Wiki (optional)

The wiki is not required. `tang wiki init` stores a Markdown folder in `~/.tang/config.toml` under `[wiki]` (`dir`, and `mode` of `karpathy` or `obsidian`). Page text is not inside SQLite. `tang wiki sync` is read-only on Markdown. A page with `status: draft` is tracked and does not count as compiled coverage. `tang wiki draft` is deterministic Rust, not an LLM.

### Embeddings (optional)

Embeddings are opt-in. Default `tang recall` and `tang search` use indexed text recall (SQLite FTS5, keeping the legacy SQLite fallback for pre-FTS indexes). They do not contact Ollama, do not require a daemon, and do not use the network. `tang index --embed` talks only to loopback Ollama, default model `nomic-embed-text`, default endpoint `http://127.0.0.1:11434`. Vectors live in `capsule_embeddings`. `tang recall --hybrid` fuses FTS5 with in-process cosine similarity (reciprocal rank fusion). If embeddings for that model are missing, it errors. It does not silently fall back to FTS5. `--hybrid` cannot be combined with `--sort recent`, `--model`, or `--url`.

### Unchanged

- No daemon is required for default recall.
- No network is required for default recall.
- Native logs stay read-only. Tang does not write them.
- Linux only. macOS and Windows are unsupported.
- Capsules stay at most 8 KiB and are redacted.
- Redaction is best-effort, not encryption.
