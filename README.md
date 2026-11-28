# Tang

<table>
<tr>
<td width="68%" valign="top">

**Keep the blade, switch the handle.**

**Continue one coding agent's work inside another, with the original sources cited.**

Tang is a local Rust CLI. It indexes coding-agent sessions, searches them, and records only the continuations you confirm. The Multiverse Map is that confirmed graph.

Supported readers: Codex, Grok, OpenCode, Cursor, Claude Code, Antigravity, and OpenClaw. Native logs stay read-only. Tang keeps a local memory of those sessions in `~/.tang/index.db` — search, confirmed joins, optional Rooms, and an optional compiled wiki — without writing native logs.

</td>
<td width="32%" align="right" valign="top">
<img src="docs/assets/tang-mascot-concept.png" width="280" alt="Tang samurai holding the blade as the work changes handles">
</td>
</tr>
</table>

## The Multiverse Map

Every edge is a continuation you confirmed. Several sources can merge into one session, and that session can later branch. Tang does not invent the relationships.

```text
  A grok ─────────────┐                       ┌─▶ D codex
                      │                       │
                      ├─▶ C codex ────────────┤
                      │                       │
  B codex ────────────┘                       └─▶ E codex ────────────┐
                                                                      │
  F grok ─────────────────────────────────────────────────────────────┼─▶ ★G codex
                                                                      │
  ×U grok ────────────────────────────────────────────────────────────┘
```

`U` is present in the graph and unavailable as a native source, so it cannot start a new edge. `G` is the active handle.

![The isolated tang demo: research and review merge into a plan, the plan branches, and testing plus an unavailable source merge into active session G.](docs/assets/tang-multiverse-demo.svg)

That card is the real `tang demo --svg --width 120` output. Regenerate it from a checkout with:

```bash
cargo run --manifest-path rust/Cargo.toml -- demo --svg --width 120 \
  --output docs/assets/tang-multiverse-demo.svg
```

Per-harness capabilities are listed in [`docs/harness-matrix.md`](docs/harness-matrix.md).

## Build

```bash
cargo build --manifest-path rust/Cargo.toml --release
./rust/target/release/tang --help
cargo test --manifest-path rust/Cargo.toml
```

Linux is the tested platform. This tree makes no macOS or Windows claim.

## Commands

| Command | What it does |
|---|---|
| `tang index` | Read each configured harness store into `~/.tang/index.db`. A session from another directory is kept and tagged with that directory |
| `tang browse` / `tang cards` | List project sessions. `--cards` prints cards. Filters: `--harness`, `--health`, `--since`, `--until`, `--include-unavailable` |
| `tang search QUERY` | Search the global index. `--directory` filters the redacted directory tag. Does not open native logs |
| `tang catalog sync` | Copy redacted capsules into the global catalog |
| `tang recall [QUERY]` | Search the global index. `--label` and `--category` still read the catalog copy |
| `tang label add\|remove HANDLE LABEL` | Attach or remove an operator tag |
| `tang context HANDLE...` | Reread the selected native sources, redact them, and cite the pack. A missing or symlinked source keeps the stored capsule |
| `tang context all --for HANDLE` | Pack the confirmed predecessors of a session |
| `tang join` / `tang link` | Record a same-project continuation. `--into HANDLE` or `--current --current-native-id ID` |
| `tang title HANDLE TITLE` | Set a custom title. `--clear` restores the previous one |
| `tang graph [HANDLE]` | Render the Multiverse Map. `tang map` is the same command |
| `tang demo` | Print an isolated map. It does not create a database or read native logs |
| `tang resume HANDLE` | Launch the native harness for a project handle |
| `tang doctor` | Check that SQLite and FTS5 are usable |
| `tang continuity` | Show the git branch and indexed session count |
| `tang skill install codex\|claude\|opencode` | Copy the bundled skill into a home you pass with `--cwd` |
| `tang stats` | Count sessions, harnesses, categories, labels, edges, and components |
| `tang purge --all --yes` | Delete this project's derived rows. Native logs stay |

`--json` prints `schema_version: 1` where a command has a machine-readable form. `--ascii` forces ASCII connectors on the map and cards.

```bash
tang index --codex-home ~/.codex --grok-home ~/.grok
tang catalog sync
tang recall "cache boundary"
tang label add C2 release
tang join --from C1 --from G1 --into C2
tang graph
tang demo --ascii
```

A harness is scanned only when its home flag is set, except Codex, which is the default when you pass no harness flag. `tang index --all` reads each detected local store.

## Memory

The map is still only the continuations you confirm. Tang 2.1, in prose, adds local memory beside that graph: fast recall, optional Rooms, and an optional compiled wiki. The crate stays `tang 2.0.0`. None of this is required for ordinary search or for a confirmed join, and default recall needs no daemon and no network.

The live store is `~/.tang/index.db`. Override it with `--database PATH` or `TANG_INDEX`. `ProjectIdentity` still names `PROJECT/.tang/tang.db`. The CLI does not open that file. `index_path()` and `open_work()` open the global index.

`tang index --all` fills the index from each detected harness store. `tang index --embed` is optional. It stores `nomic-embed-text` vectors from loopback Ollama only (default `http://127.0.0.1:11434`) in `capsule_embeddings`. Passed alone, `--embed` does not scan native logs.

`tang recall` and `tang search` stay on FTS5 (`porter unicode61`) and never contact Ollama. A bare hyphenated query is quoted so it is not an FTS syntax error. `tang recall --sort recent` orders by time. `tang recall --hybrid` fuses FTS5 with in-process cosine similarity and ranks by reciprocal rank fusion. It cannot be combined with `--sort recent`, `--label`, `--category`, or `--harness`. If embeddings for the model are missing, it errors and does not fall back to FTS5.

`tang room add`, `tang room remove`, `tang room list`, and `tang room show` group topics across projects. Membership is many-to-many on `source_id` in `rooms` and `room_members`. A Room does not create a continuation edge. `tang join` is still same-project only. `tang room --suggest` only reads room centroids and does not write.

`tang export bundle` writes a redacted Markdown bundle for a Room or for `--sources`. The wiki is optional. `tang wiki init` chooses a Markdown folder and stores it in `~/.tang/config.toml` under `[wiki]` (`dir`, `mode` `karpathy` or `obsidian`). Those pages are not inside SQLite. `tang wiki sync` is read-only on the Markdown. `tang wiki queue` and `tang wiki lint` do not modify it either. `tang wiki draft` is deterministic Rust, not a model. A page with `status: draft` does not count as compiled coverage.

`--label` and `--category` on `tang recall` still read `~/.tang/catalog.db`. That file is created only by `tang catalog sync`. `tang join` writes into the database path that sync recorded, which is the global index unless you overrode it.

## Session cards

`tang cards` and `tang browse --cards` print one card per indexed session: handle, harness, health, time, and title.

![Human-approved Tang session cards showing harness identity, health, and the session title.](docs/assets/tang-session-cards.png)

## Privacy

- The index at `~/.tang/index.db` is created mode `0600`, and its parent is user-only, where the code sets POSIX permissions. The catalog at `~/.tang/catalog.db` is created only by `tang catalog sync`.
- Capsules hold at most 8 KiB of redacted visible text.
- Secrets, tokens, and home paths are redacted before they are stored or shown.
- `tang recall` and `tang search` read derived databases, not native logs.
- Joins that would cross projects are refused.
- `tang purge` does not delete native logs.

The v1 specification remains [`docs/tangspec.md`](docs/tangspec.md), with a Tang 2.1 amendment. The 2.0 plan is [`docs/tang-2.0.md`](docs/tang-2.0.md). This increment is not a new semver.

## License

[MIT](LICENSE). Report security issues privately using [SECURITY.md](SECURITY.md). Do not attach native transcripts or credentials.

**Keep the blade, switch the handle.**
