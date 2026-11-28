# Tang Walkthrough: From Scattered Sessions to Local Memory

This walkthrough follows one real-world topic—a short **Edo-period canal samurai video** worked on over several weeks across **Codex**, **Grok**, and **OpenCode** in three different directories—using every Tang 2.1 layer in order. Paths and session IDs below are sanitized; timings reflect a real 4,600-session local index on Linux.

---

## 1. Index every local harness store

```bash
tang index --all
```

Tang scans every detected harness store (Codex, Grok, OpenCode, Cursor, Claude Code, Antigravity, OpenClaw) read-only into `~/.tang/index.db`:

- Leading host wrappers (for example `<external_openclaw_current_sender>` envelopes) are stripped structurally before titles, snippets, and capsules are built.
- Secrets, bearer tokens, and home paths are redacted before storage.
- Each capsule gets a deterministic SHA-256 `capsule_fingerprint` for incremental staleness checks.
- Missing stores are skipped cleanly; a failed store never prunes previously indexed rows.

---

## 2. Fast pure-FTS5 recall (~3-5 ms, zero daemon)

```bash
tang recall "edo"
```

Weighted multi-column BM25 (`title > labels/rooms > project > body`) ranks sessions with `Edo` in the title first, while envelope stripping exposes the real prompts instead of wrapper noise:

```text
G35   grok      Beam Edo cinema hackathon win odds
O3    opencode  Edo canal short via Wan
C168  codex     i've been testing video generation using a seed photo. if i gave one to you would yo…[Truncated]
C175  codex     i've been testing video generation using a seed photo. if i gave one to you would yo…[Truncated]
G31   grok      take a look at these two videos, i want to
C222  codex     remember this prompt for dev day benchmark run - take [Image #1] and make an animate…[Truncated]
```

Need the newest discussion first instead of keyword relevance? Add `--sort recent`:

```bash
tang recall "edo" --sort recent
```

Default `tang recall` and `tang search` read SQLite FTS5 only—they never open native logs and never contact Ollama.

---

## 3. Group cross-project sessions into a Room

`tang join` is intentionally restricted to explicit same-project continuations. When a topic spans multiple repos and harnesses, group those sessions into a **Room** instead:

```bash
tang room add edo \
  --description "Edo-period canal samurai short experiments across Grok, OpenCode, and Codex" \
  cinema/G35 cinema/G31 tools/O3 workspace/C222 workspace/C168 workspace/C175

tang room list
tang room show edo
```

```text
Room: edo (6 member(s))
Wings: cinema, tools, workspace
Harnesses: codex, grok, opencode
  tools/O3        opencode  2026-11-07  Edo canal short via Wan
  cinema/G35      grok      2026-11-01  Beam Edo cinema hackathon win odds
  cinema/G31      grok      2026-10-27  take a look at these two videos, i want to
  workspace/C222  codex     2026-09-28  remember this prompt for dev day benchmark run - take [Image #1]...
  workspace/C168  codex     2026-09-26  i've been testing video generation using a seed photo...
  workspace/C175  codex     2026-09-26  i've been testing video generation using a seed photo...
```

- Membership is many-to-many in `rooms` / `room_members`, keyed by immutable `source_id`, and displayed with project-qualified handles (`<wing>/<HANDLE>`) to avoid bare-handle collisions.
- Room membership **never** creates `continuation_edges`.
- Room names are immediately indexed into `capsules_fts.labels`, boosting future keyword searches.

---

## 4. Export a redacted bundle or deterministic wiki draft

To hand a clean, redacted packet of excerpts to an agent—or start a compiled wiki article—export directly from the Room:

```bash
# Verbatim-backed, redacted Markdown bundle
tang export bundle edo --out /tmp/edo-bundle.md

# Configure your Markdown wiki directory (Obsidian, Karpathy-style, or OpenClaw wiki)
tang wiki init --standalone --dir ~/notes/wiki

# Generate a deterministic status: draft scaffold (zero LLM prose)
tang wiki draft edo --title "Edo Canal Cinema Short" --out ~/notes/wiki/edo-draft.md
```

The generated draft starts with verified frontmatter tying every cited session to its current `capsule_fingerprint`:

```yaml
---
title: "Edo Canal Cinema Short"
status: draft
room: "edo"
tang_sources:
  - source_id: "opencode:store-...:ses_..."
    handle: "tools/O3"
    compiled_fingerprint: "c2427e07122eb2c5..."
  - source_id: "grok:store-...:01a19356-..."
    handle: "cinema/G35"
    compiled_fingerprint: "2d1fce4531785ace..."
---
```

Followed by structured `## Key Decisions`, `## Open Questions / Disagreements`, and redacted `## Source Excerpts` ready for human or on-demand agent synthesis.

---

## 5. Pure-Rust overnight maintenance (zero LLM calls)

Once your wiki folder is configured, Tang tracks coverage and drift deterministically:

```bash
tang index --all && tang wiki sync && tang wiki lint
tang wiki queue --limit 10
```

- `tang wiki sync` is **strictly read-only on Markdown**—it parses `tang_sources` frontmatter into SQLite `wiki_refs` without modifying any file.
- Pages with `status: draft` are tracked separately and do **not** count as compiled coverage until you promote the single `status: draft` line to `status: compiled`.
- `tang wiki lint` checks broken `[[wikilinks]]`, malformed frontmatter, dead sources, stale `compiled_fingerprint`s, and (in `karpathy` mode) orphan pages unlinked from `index.md`—all in pure Rust in milliseconds.

---

## 6. Opt-in local embeddings & `--hybrid` paraphrase recall

If you run Ollama locally with `nomic-embed-text`, you can opt into local semantic vectors stored in `~/.tang/index.db` (`capsule_embeddings`). Non-loopback endpoints are refused by default.

```bash
# Embed cleaned capsules incrementally (subsequent runs skip unchanged capsules in <100 ms)
tang index --embed

# Pure FTS5 (no literal "edo" in query) -> 0 hits in ~4 ms
tang recall "animated samurai swordfight cherry blossom clip"

# Opt-in --hybrid (FTS5 + local cosine RRF) -> recovers C222 + O3 in ~120 ms
tang recall "animated samurai swordfight cherry blossom clip" --hybrid

# Read-only centroid alignment, drift flags, and emerging topic clusters
tang room --suggest
```

Default `tang recall` and `tang search` remain 100% pure FTS5 even after embeddings are stored—`--hybrid` is always explicit.
