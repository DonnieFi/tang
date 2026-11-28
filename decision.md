# Decision Log

Material decisions are recorded here, newest last. Routine implementation choices and transient debugging stay out. Format per `AGENTS.md`.

Serves = which of the four equally-weighted judging criteria the decision advances:
Technological Implementation · Design · Potential Impact · Quality of Idea.

---

## 2026-07-14T20:24:40Z · project · Adopt AGENTS.md execution contract
- Context: Multi-epic, agent-driven hackathon build needs consistent, low-token operating rules.
- Options: (a) ad-hoc per-session prompts; (b) a committed AGENTS.md + decision.md contract.
- Decision: (b) — create a tracked `AGENTS.md` and `decision.md` contract with branch-per-epic delivery, autonomous child work, evidence-based escalation, and human-gated epic promotion. Serves: Technological Implementation, Design.
- By: agent

## 2026-07-14T20:24:40Z · project · Separate epic review from promotion
- Context: Each Beads close-gate child includes verification, a branch milestone, promotion to `main`, and closure. The execution contract must provide a real human review point without leaving the Beads acceptance criteria incomplete.
- Options: (a) let the agent complete the entire gate before review; (b) halt before the milestone commit; (c) verify and commit on the epic branch, keep the gate open for human review, then promote and close only after approval.
- Decision: (c) — it preserves a reviewable, tested commit while keeping promotion and epic transition human-controlled. Serves: Technological Implementation, Design.
- By: agent, implementing the human-gated policy established in `AGENTS.md`

## 2026-07-14T20:31:41Z · project · Tell the many-to-many continuity story
- Context: A single Grok-to-Codex recovery sounds like a one-off importer. Tang's atomic action selects many sources into one confirmed current target; repeating it across later targets creates a many-to-many session DAG with branches and merges. The release still has only Codex as a target harness.
- Options: (a) describe only one Grok-to-Codex hop; (b) claim unsupported bidirectional target integration; (c) lead with the many-to-many session graph produced by repeated multi-source continuation into Codex, while stating symmetrical handle-to-handle continuity as product direction.
- Decision: (c) — make the many-to-many Multiverse the product model without overstating v0.1 target-harness support. Serves: Potential Impact, Quality of Idea, Design.
- By: human (product direction) and agent (support-boundary wording)

## 2026-07-14T20:36:17Z · project · Profile Sol effort per Bead
- Context: Tang's Beads range from mechanical packaging to ambiguous adapter research, adversarial privacy work, graph algorithms, visual polish, and compound release gates. One default reasoning level would either waste time or underthink high-risk work.
- Options: (a) use one Sol setting everywhere; (b) assign profiles to all Beads once, before implementation evidence exists; (c) require a recorded model, effort, execution mode, and rationale when each Bead is reviewed before claim.
- Decision: (c) — default to Sol/medium and single-agent execution, escalate effort for demonstrated complexity, and reserve Ultra for genuinely separable workstreams. Serves: Technological Implementation, Design.
- By: human (requirement) and agent (profile rubric based on current Codex guidance)

## 2026-07-14T22:24:51Z · tang-xqa.3 · Proceed with the documented local Grok session store
- Context: The release-blocking feasibility gate had to prove that representative real Grok data exposes stable identity, project association, timestamps, and visible user/agent turns without committing private transcript content. Grok Build 0.2.99 (stable, build `b1b49ccb71`) documents and live-populates `$GROK_HOME/sessions/<percent-encoded-cwd>/<uuidv7>/summary.json` plus authoritative ACP `updates.jsonl`. A schema-only read of one representative real session found one consistent session ID across 955 timestamped updates, including 35 visible user text chunks and 55 visible agent text chunks; metadata supplied RFC 3339 timestamps, model/format fields, and Git-root association.
- Options: (a) proceed against the documented local store; (b) narrow the release to explicit Markdown exports; (c) stop the Grok support claim.
- Decision: (a) — proceed with a read-only adapter for the documented local session store, live-claim Grok Build 0.2.99 on Linux, derive a sanitized fixture from that verified shape, and describe other versions as fixture-verified unless separately live-tested. No private transcript text or source locator is recorded in repository evidence. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, under the approved time-boxed feasibility gate

## 2026-07-14T23:02:22Z · tang-xqa.7 · Correct the Epic 1 execution-thread evidence
- Context: The scaffold bead predesignated Codex thread `019f6149-7a69-7351-8c02-101b4288b429` as the intended majority-core thread, but the implementation and gate review actually continued in thread `019f62b2-5a7d-75c3-922d-969b182ec9a2`. Release evidence must distinguish intent and provenance from the thread that performed the recorded work.
- Options: (a) retain the predesignated thread as the majority-core claim; (b) report both without qualification; (c) preserve the earlier thread as baseline/handoff provenance and record the later thread as the actual Epic 1 implementation and review thread.
- Decision: (c) — use `019f62b2-5a7d-75c3-922d-969b182ec9a2` for Epic 1 implementation/review evidence and retain `019f6149-7a69-7351-8c02-101b4288b429` only as the predesignated baseline/handoff thread. Serves: Technological Implementation, Design.
- By: agent, correcting evidence against the observed execution history

## 2026-07-14T23:09:28Z · tang-xqa.6 · Promote the reviewed Epic 1 milestone
- Context: Human review approved the hardened Epic 1 branch milestone for promotion after all privacy and resilience findings were resolved and the renewed gate evidence passed.
- Options: (a) fast-forward the reviewed milestone into `main`; (b) create a merge commit; (c) defer promotion.
- Decision: (a) — fast-forward `epic/01-grok-feasibility` milestone `ef574770b24f417a92976b83ed9d17ad4b735e8a` into `main`, producing promotion SHA `ef574770b24f417a92976b83ed9d17ad4b735e8a`. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (promotion approval) and agent (verified fast-forward execution)

## 2026-07-14T23:16:58Z · tang-oda.2 · Keep Codex native-log identity distinct from thread linkage
- Context: Across 23 live Codex 0.144.4 logs, each metadata `id` matched the UUID in its native filename, while nine valid logs carried a different `session_id` used for thread or parent linkage. Treating `session_id` as the native record identity would collapse or reject independently stored histories.
- Options: (a) require both fields to equal the filename UUID; (b) key records by `session_id`; (c) key records by the filename and matching metadata `id`, retaining `session_id` as non-identity native linkage.
- Decision: (c) — use the one-file/one-`id` UUID as the stable Codex adapter identity and do not reinterpret native `session_id` linkage as record identity. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, based on privacy-safe structural inspection of representative live data

## 2026-07-14T23:19:26Z · tang-oda.5 · Treat recency as ranking, not target proof
- Context: Several Codex sessions can be active or recently updated in one project, including delegated and remote work. Modification recency produces a useful deterministic order but does not prove which session the user intends as the continuation target.
- Options: (a) automatically choose the most recent eligible session; (b) resolve only a host-supplied native ID or the sole eligible session and otherwise require an explicit choice; (c) refuse all automatic resolution.
- Decision: (b) — use recency only to rank confirmation candidates; resolve automatically only from unique native evidence or a single eligible current-project session. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, applying the approved ambiguity-refusal requirement

## 2026-07-14T23:22:54Z · tang-oda.6 · Bound the Codex adapter support claim
- Context: Epic 2 verified the adapter end to end against 23 local Codex CLI 0.144.4 logs on Linux and repeated the representative shape through a fully synthetic fixture. No live evidence was collected for other Codex versions or operating systems.
- Options: (a) claim generic Codex compatibility; (b) claim live verification only for Codex CLI 0.144.4 on Linux and describe the fixture provenance precisely; (c) avoid a Codex support claim.
- Decision: (b) — live-claim Codex CLI 0.144.4 on Linux, use the synthetic corpus as repeatable shape evidence, and require separate live verification before extending the version claim. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, under the approved evidence-based adapter support policy

## 2026-07-14T23:54:46Z · tang-oda.7 · Make native project hints cross one trusted resolution seam
- Context: The adapter correctly exposed native `cwd` hints and target resolution correctly consumed project keys, but a caller could previously attach an unrelated caller-supplied `ProjectIdentity` to a source. Ambient `GIT_*` variables could also redirect Git discovery away from the hinted directory.
- Options: (a) leave composition to each index/link caller; (b) validate caller-supplied identities; (c) make candidate construction resolve the source hint internally, provide one active-project discovery helper with path-safe warnings, and isolate the Git subprocess environment.
- Decision: (c) — all production candidate discovery crosses the same native-hint-to-project-identity seam, ignores ambient Git repository overrides, and refuses unavailable resolution rather than guessing. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, resolving manual gate findings before Epic 3 consumes project identity

## 2026-07-14T23:58:02Z · tang-oda.6 · Promote the reviewed Epic 2 milestone
- Context: Human review approved the renewed Epic 2 adapter milestone after project-resolution integration and environment-isolation findings were resolved with 102 passing tests on both supported Python baselines.
- Options: (a) fast-forward the reviewed milestone into `main`; (b) create a merge commit; (c) defer promotion.
- Decision: (a) — fast-forward `epic/02-codex-adapter` milestone `a30866cd03958f395e3537d41dfa1b0d8e73c966` into `main`, producing promotion SHA `a30866cd03958f395e3537d41dfa1b0d8e73c966`. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (promotion approval) and agent (verified fast-forward execution)

## 2026-07-15T00:24:25Z · tang-d6f.11 · Infer deletions only from healthy complete scans
- Context: Incremental adapter checkpoints must remove derived state when a native session is deleted, but unreadable directories, malformed records, or truncated logs can make an existing session temporarily unseen. Treating absence during a degraded scan as deletion would destroy the last-known-good capsule and FTS record.
- Options: (a) infer deletion whenever a checkpointed identity is unseen; (b) never infer native deletion; (c) emit removals only after a warning-free complete scan and retain all prior fingerprints during partial scans.
- Decision: (c) — synchronize deletions promptly when the native inventory is authoritative while making degraded scans non-destructive and retryable. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, implementing the Epic 3 indexing privacy and resilience contract

## 2026-07-15T00:31:00Z · tang-d6f.7 · Scope incremental checkpoints by project
- Context: Gate review found that one store-global adapter checkpoint lets indexing project A suppress unchanged native sessions when the user later runs Tang from project B. The approved design keeps a global derived database but requires each index operation to discover the resolved current project independently.
- Options: (a) retain one checkpoint per native store; (b) force every index operation to rescan without checkpoints; (c) key checkpoint persistence by adapter, store namespace, and resolved project while keeping the adapter cursor opaque.
- Decision: (c) — preserve incremental scans within each project without allowing one project's indexing history to hide another project's eligible sessions; discard pre-release unscoped cursors during migration so the first scoped run performs a safe full scan. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, resolving an Epic 3 close-gate integration finding

## 2026-07-15T00:34:36Z · tang-d6f.7 · Advance past attempted eligible sources
- Context: A current-project source with a valid identity and project hint but no readable visible turns prevented its adapter checkpoint from advancing, forcing every later index run to rescan and reprocess the entire native store. The adapter fingerprint already changes when native content changes.
- Options: (a) block the whole checkpoint until every eligible source indexes; (b) add a persistent retry queue and backoff schema; (c) warn and advance after a positively project-resolved attempt, retrying automatically when the native fingerprint changes.
- Decision: (c) — contain one poison record without adding premature retry infrastructure, while preserving automatic recovery on native change and continuing to block advancement when project identity itself is unresolved. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, resolving manual Epic 3 review warning 1

## 2026-07-15T00:34:36Z · tang-d6f.7 · Make degraded indexing observable by exit status
- Context: `tang index` exposed partial status in text and JSON but always exited successfully, forcing automation to parse output to distinguish a complete scan from degraded evidence.
- Options: (a) always exit 0; (b) exit 1 for partial results and 0 for complete results; (c) make every warning a fatal exit 2 error.
- Decision: (b) — preserve useful partial output while giving scripts a standard, low-cost degraded-state signal; usage and hard failures retain distinct error behavior. Serves: Technological Implementation, Design.
- By: agent, applying manual Epic 3 review warning 5 as release polish

## 2026-07-15T00:47:37Z · tang-d6f.7 · Promote the renewed Epic 3 milestone
- Context: Human review approved Epic 3 promotion after checkpoint-liveness, allocation-fairness, index-exit, and documentation remediation; milestone `9afb4b0` predated those fixes, so the renewed tested branch tip was the only valid promotion candidate.
- Options: (a) promote stale milestone `9afb4b0`; (b) fast-forward the renewed milestone; (c) create an unnecessary merge commit.
- Decision: (b) — fast-forward `epic/03-discovery-context` milestone `8b265b8814ff522e8967e4866f88a7891655d2de` into `main`, producing promotion SHA `8b265b8814ff522e8967e4866f88a7891655d2de`. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (promotion approval) and agent (renewed verification and fast-forward execution)

## 2026-07-15T00:58:41Z · tang-7lx.6 · Package one canonical skill tree as wheel data
- Context: Epic 4 gate review proved the source-tree installer but found that a clean wheel omitted `skills/tang`, making the documented installed `tang skill install codex` command fail. The repository-level skill path must also remain directly compatible with skill-only installers.
- Options: (a) defer bundled installation to the release epic; (b) duplicate the skill under the Python package; (c) keep `skills/tang` canonical and install those files into a stable wheel data path resolved by the CLI.
- Decision: (c) — ship one source of truth through setuptools data files and resolve it from the active Python environment, preserving both CLI-installed and skill-only distribution paths without content drift. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, resolving an Epic 4 close-gate clean-wheel finding

## 2026-07-15T01:08:13Z · tang-7lx.6 · Keep doctor observational before first index
- Context: Manual review found that doctor used the normal database bootstrap, so a readiness check created the default data directory and database before the user indexed anything. Existing databases still need a schema/readability check that cooperates with WAL users.
- Options: (a) document doctor as a bootstrap command; (b) report missing storage without creating it, inspect closed databases through an immutable read-only snapshot, and use SQLite's read-only WAL path when an active WAL exists; (c) stop checking database readiness.
- Decision: (b) — keep first-run diagnostics observational while retaining actionable database, schema, FTS5, and concurrent-WAL readiness signals. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, resolving manual Epic 4 review warnings 2 and 3

## 2026-07-15T01:13:13Z · tang-7lx.6 · Promote the renewed Epic 4 milestone
- Context: Human review approved Epic 4 after citation-shape, observational-doctor, and empty-adapter remediation; milestone `c9f3727` predates those fixes.
- Options: (a) promote stale milestone `c9f3727`; (b) fast-forward the renewed milestone; (c) create an unnecessary merge commit.
- Decision: (b) — fast-forward `epic/04-codex-skill` milestone `e1f6a1674f24207f076ce0ab6eb2773496654b0a` into `main`, producing promotion SHA `e1f6a1674f24207f076ce0ab6eb2773496654b0a`. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (promotion approval) and agent (verified fast-forward execution)

## 2026-07-15T01:15:32Z · tang-0dh.1 · Retain graph-referenced session tombstones
- Context: Native history can disappear after a confirmed continuation edge is recorded. Cascading edge deletion would rewrite history, while retaining the searchable capsule would falsely imply the native source remains rereadable.
- Options: (a) cascade-delete edges with sessions; (b) block native-deletion synchronization; (c) remove capsule/search data but retain the minimal session row with `native_available = 0` while any edge references it.
- Decision: (c) — preserve honest confirmed topology and stable identities without presenting unavailable native content as discoverable or rereadable. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, implementing Epic 5 graph persistence

## 2026-07-15T01:42:05Z · tang-0dh.7 · Make wide Multiverse output timeline-first
- Context: Manual gate review found that a deterministic edge list exposed the correct many-to-many graph but underused the already-computed Timelines and read more like diagnostics than the release-blocking hero map.
- Options: (a) retain the edge list at every width; (b) add a separate inferred spatial layout; (c) render confirmed root-to-leaf Timeline lanes with merge/branch annotations at wide Unicode widths while retaining the exact edge list for narrow and ASCII output.
- Decision: (c) — make the judged surface visibly communicate branching and merging without inventing layout edges or weakening accessible fallbacks. Serves: Design, Technological Implementation, Quality of Idea.
- By: agent, resolving manual Epic 5 review warnings 1 and 2

## 2026-07-15T01:42:05Z · tang-0dh.7 · Preserve tombstones but refuse new dead-session links
- Context: Minimal unavailable session rows preserve already-confirmed graph history, but accepting new continuation edges from or into those tombstones would imply that missing native evidence can still participate in a fresh handoff.
- Options: (a) allow new links because the identity remains known; (b) reject only unavailable targets; (c) reject unavailable sources and targets while retaining all previously confirmed edges.
- Decision: (c) — keep historical topology honest and make every new continuation depend on native sessions that remain available at confirmation time. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, resolving manual Epic 5 review warning 3

## 2026-07-15T01:46:21Z · tang-0dh.7 · Promote the renewed Epic 5 milestone
- Context: Human review approved Epic 5 after timeline-lane presentation, unavailable-session link refusal, safe database-parent permissions, and explicit-graph scan remediation; milestone `f695b5e` predates those fixes.
- Options: (a) promote stale milestone `f695b5e`; (b) fast-forward the renewed milestone; (c) create an unnecessary merge commit.
- Decision: (b) — push `epic/05-multiverse-map` milestone `cba690190ab428ab209acd6facd3636746d17d20` and fast-forward it into `main`, producing promotion SHA `cba690190ab428ab209acd6facd3636746d17d20`. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (promotion approval) and agent (renewed verification and fast-forward execution)

## 2026-07-15T11:27:45Z · tang-2be.12 · Freeze structure and fix release footguns only
- Context: Pre-release review identified optimization-sensitive asserts, duplicated canonical identity and RFC 3339 logic, and several broad module refactors while the readiness review made clean install, demo, README, and submission evidence the deadline-critical path.
- Options: (a) restructure the CLI, adapters, and indexer before release; (b) defer every quality finding; (c) fix bounded correctness seams now and defer structural refactors until after v0.1.0.
- Decision: (c) — replace production asserts with explicit invariant failures, centralize identity parsing and timestamp formatting, reject tombstoned context reads early, and leave CLI/adapter decomposition, static-tooling expansion, and graph scaling for post-release work. Serves: Technological Implementation, Design, Quality of Idea.
- By: agent, applying human-requested review feedback under the approved readiness priorities

## 2026-07-15T18:56:43Z · tang-2mr · Schedule evidence-backed architectural hardening after release and OpenCode work
- Context: The architecture review identified real seams with duplicate current-target orchestration, a raw continuation-write bypass, duplicated Context Pack and adapter cursor bookkeeping, and storage-detail leaks; Epic 6 is still release-critical and Epic 7 is already the approved next work.
- Options: (a) refactor immediately during release closeout; (b) leave the findings undocumented; (c) create a dependency-ordered post-Epic-7 hardening epic with compatibility gates and a manual close gate.
- Decision: (c) — schedule Epic 8 on `epic/08-architecture-hardening`, blocked by Epic 7, with focused children that preserve approved public behavior while deepening evidenced internal modules. Serves: Technological Implementation, Design, Quality of Idea.
- By: human (requested the epic) and agent (translated the reviewed findings into scoped Beads)

## 2026-07-16T10:16:55Z · tang-2be.14 · Storage authority pending approved-spec decision
- Context: External-host testing split one project between a project database and an ephemeral `/tmp` database. Tang spec §Storage currently mandates one global platform-native database, while the functional-testing direction requests the database stay in the project folder. SQLite WAL requires its sidecars beside the chosen database; XDG distinguishes durable user state from rebuildable cache; comparable local tooling also uses project-local incremental state.
- Options: (a) retain global authoritative storage and eliminate only the unsafe fallback; (b) change the approved contract so `PROJECT/.tang/tang.db` is authoritative; (c) add a hybrid global catalog/cache now.
- Decision: deferred pending explicit human selection under the request to ask before a research-backed spec change; no storage-contract implementation has started. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, following the execution contract and human-requested functional-testing process

## 2026-07-16T10:16:55Z · tang-2be.14 · Make project-local storage authoritative
- Context: The human approved the project-folder storage contract after reviewing the global-state, project-local-state, and SQLite WAL tradeoffs.
- Options: (a) retain a global authoritative database; (b) make `PROJECT/.tang/tang.db` authoritative with explicit overrides; (c) introduce a hybrid global catalog/cache before release.
- Decision: (b) — normal Tang operations share the canonical project-local database; `--database` remains explicit and `tang demo`/isolated tests remain temporary. Defer global cache or cross-project discovery to a separately reviewed backlog item. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (explicit approval) and agent (implementation plan)

## 2026-07-16T10:46:38Z · tang-2be.16 · Optimize project-local refresh, not global state
- Context: A synthetic 256-session, 33.7 MiB corpus showed unchanged refresh spending roughly half its time on redundant structured parsing after complete-content fingerprints had already established the session was unchanged; graph loading also issued one capsule-title lookup per node. Comparative research found project-local incremental caches in Ruff and mypy, global rebuildable artifact caches in uv, and Cargo's deliberate global-download/project-output split.
- Options: (a) add a global Tang catalog/cache or shared adapter checkpoints; (b) retain project-local authority and remove measured duplicate parsing plus graph title N+1 queries; (c) leave the bottlenecks for post-release work.
- Decision: (b) — retain complete SHA-256 validation, skip only a previously validated unchanged source's second structured parse, revalidate legacy checkpoints once, and batch graph titles in one bounded project query. Reject a global accelerator for v0.1 because it adds privacy, purge, move, worktree, and cross-project correctness risk without a measured release-path benefit. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, based on benchmark and source-linked comparative research; human approval remains required for any future global catalog/cache or cross-project behavior.

## 2026-07-16T11:02:00Z · tang-2be.17 · Scope index degradation to eligible project evidence
- Context: Native adapter stores can contain malformed legacy sessions from unrelated projects. Treating every store-wide warning as an active-project failure made a complete current-project refresh exit partial and obscured the result, while suppressing those warnings would hide useful safety evidence.
- Options: (a) retain partial status for every adapter warning; (b) discard foreign warnings; (c) surface only proven-foreign warnings as explicitly scoped diagnostics and preserve partial status for current, unresolved, identityless, and ambiguous warnings.
- Decision: (c) — classify warnings conservatively from a resolved foreign source record or a private resolvable foreign project hint; JSON and stderr make the distinction explicit, and duplicate identities remain project-impacting because their scope is ambiguous. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, based on RFC 4918's per-resource outcome principle and focused cross-adapter regression review.

## 2026-07-16T11:15:17Z · tang-2be.13 · Keep selection human-readable without adding a second interactive UI
- Context: Host testing showed opaque canonical IDs and absent Codex titles made browse unusable, but the approved product has one interactive workflow—the Codex skill—and the standalone CLI must remain scriptable and non-interactive.
- Options: (a) add an interactive terminal selector or short-ID aliases; (b) continue exposing canonical IDs in human output; (c) use redacted non-empty display names and deterministic five-choice pages, retaining canonical IDs only in JSON/private skill maps.
- Decision: (c) — derive a title, first visible user goal, or neutral fallback at the capsule/result seam; hide UUID-shaped handles on discovery displays; page explicit choices; and refuse stale or out-of-range numbers while JSON remains automation-compatible. Serves: Design, Technological Implementation, Potential Impact.
- By: agent, applying external-host evidence and W3C clear-label/instruction guidance; no spec change required.

## 2026-07-16T11:19:19Z · tang-2be.18 · Recover `connect` intent without a second command contract
- Context: External-host testing showed users naturally try `tang connect`, but the approved command and safety model are `tang link` with explicit target confirmation, idempotent storage, and graph follow-up.
- Options: (a) make `connect` a permanent alias; (b) leave the generic unknown-command error; (c) return an exact actionable `connect` recovery message while documenting one canonical `link` workflow.
- Decision: (c) — retain one public continuation verb and provide a direct route to `tang link --help` before any database or edge action. Serves: Design, Technological Implementation, Quality of Idea.
- By: agent, based on Python 3.11 compatibility, established CLI suggestion patterns, and the external-host finding.

## 2026-07-16T11:40:01Z · tang-2be.20 · Use stored project-local ordinal session handles
- Context: Numbered browse pages hid UUIDs but could not be passed to `context`, `link`, or `graph`; requiring JSON to recover the canonical identity made the human CLI unusable for continuation. The human required very short identifiers containing only letters and digits.
- Options: (a) accept page-local numbers that become stale when results change; (b) expose a shortened UUID/hash; (c) persist simple harness-qualified project ordinals such as `C1` and `G1` while retaining canonical identities internally.
- Decision: (c) — allocate handles transactionally in the authoritative project database, accept them case-insensitively at CLI session boundaries, show them on human browse/link/graph surfaces, migrate existing sessions, and preserve exact canonical IDs in JSON, citations, and graph storage. `purge --all` intentionally resets handles with all other derived data. Serves: Design, Technological Implementation, Potential Impact.
- By: human (handle simplicity requirements) and agent (storage/resolution design and implementation)

## 2026-07-16T12:00:07Z · tang-2be.21 · Make the isolated demo exercise production continuation policy
- Context: Release review found that the demo mis-bound health as a positional title, inserted fixture edges beneath continuation validation, and narrated recovered sources separately from the Multiverse extension.
- Options: (a) fix only the positional argument; (b) retain a privileged raw fixture importer; (c) map the real synthetic search selections into the fixture DAG and seed every confirmed edge through `ContinuationService` before extending it with short handles.
- Decision: (c) — the filmed story now recovers Grok and Codex evidence, uses those exact sessions as the graph roots, preserves fixture health with keyword construction, and demonstrates the same project, availability, identity, and cycle policy as normal links. Serves: Technological Implementation, Design, Quality of Idea.
- By: agent, applying human-requested release review feedback

## 2026-07-16T12:06:20Z · tang-2be.4 · Ship one version-coupled Codex skill installer
- Context: The approved specification carried an unreviewed optional `npx skills` path that installs only instructions, adds a third-party installer, and can drift from the required Tang CLI version.
- Options: (a) retain and promote both installers; (b) document `npx` as an unsupported alternative; (c) remove it and support only the skill bundled with the verified wheel through `tang skill install codex`.
- Decision: (c) — keep installation short, deterministic, and version-coupled to the CLI artifact judges actually test. Serves: Design, Technological Implementation, Quality of Idea.
- By: human (explicit approval to remove `npx`) and agent (documentation/spec implementation)

## 2026-07-16T12:20:32Z · tang-2be.22 · Add an original woven network to the hero map
- Context: The verified Timeline lanes were accurate but repeated complete paths; human visual review requested a git-graph-like network with actual connected lines, informed by the general branching-strand language of multiverse imagery.
- Options: (a) retain lanes only; (b) replace them with a franchise-inspired illustration; (c) add a Tang-owned deterministic layered rail map above the lanes while preserving narrow and ASCII fallbacks.
- Decision: (c) — wide Unicode output now makes merges and branches spatially immediate through left-to-right rails, junctions, unavailable-source marks, and the active handle; it copies no Marvel artwork, names, logos, palette, or proprietary styling. Serves: Design, Technological Implementation, Quality of Idea.
- By: human (requested the network direction) and agent (original terminal layout and accessibility boundaries)

## 2026-07-16T17:40:24Z · tang-09a · Start OpenCode engineering beside external release smoke
- Context: The reviewed Epic 6 implementation is promoted on private `main`, while its final clean-host smoke is being performed independently later; a developer with live OpenCode access is available to validate the next adapter.
- Options: (a) keep all OpenCode work blocked until the external smoke and Epic 6 closure; (b) start OpenCode from the unreviewed release branch; (c) begin Epic 7 from promoted `main` while keeping the external smoke release-blocking for Epic 6 and submission work.
- Decision: (c) — isolate the independent validation lane without delaying evidence-first OpenCode integration or weakening either epic's close gate. Serves: Technological Implementation, Potential Impact, Quality of Idea.
- By: human (explicit sequencing approval) and agent (dependency and branch execution)

## 2026-07-16T18:04:09Z · tang-09a.1 · Make live-provider evidence a permanent OpenCode support gate
- Context: The first feasibility probe globally truncated sessions before project filtering, lacked a whole-run deadline, exposed a stable full-export correlator, and could accept an expected provider found in a different session; the human clarified that Epic 7 is full product integration executed early, not a tester-specific experiment.
- Options: (a) retain the lightweight friend-host probe and qualify its limitations; (b) inspect private OpenCode storage for faster project lookup; (c) harden the supported CLI/tool contract and treat external OpenAI and xAI runs as formal acceptance evidence for the permanent adapter.
- Decision: (c) — enumerate the supported catalog before canonical project filtering, cap only exports while preserving the exact current session, enforce per-command and overall deadlines, emit only allow-listed failures, remove export hashes, and require provider plus visible user/assistant evidence from the exact current tool-context session. Private OpenCode databases remain out of scope. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (permanent-integration clarification and feedback approval) and agent (privacy/performance contract implementation)

## 2026-07-16T19:02:02Z · tang-09a.1 · Pin exact invocation evidence and qualify the OpenCode catalog
- Context: Review of the hardened probe and pinned OpenCode `1.17.20` source showed that a semantic-looking but unsupported version/platform could pass, session-wide provider unions could misattribute a mixed-provider run, arbitrary metadata labels could escape the privacy envelope, and the CLI catalog is project-scoped but limited to the latest 100 root sessions.
- Options: (a) accept the report as best-effort and rely on tester narrative; (b) parse OpenCode's private database for complete enumeration; (c) bind acceptance to the exact tool-context message, pin version/platform, use fixed metadata classifications, and expose the supported CLI boundary while requiring a bounded supported server-catalog design in the production adapter.
- Decision: (c) — live evidence now fails closed unless OpenCode `1.17.20` on Linux `x86_64` exports the exact invoking assistant message with the expected fixed provider class; poisoned metadata is never echoed, malformed time/text evidence cannot pass, cancellation terminates the probe, and latest-100-root saturation is reported as incomplete. The adapter must validate the supported directory-filtered server surface and return partial at its explicit bound rather than claiming unlimited discovery. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (requested review remediation) and agent (pinned-contract verification and implementation)

## 2026-07-16T19:21:46Z · tang-09a.1 · Filter OpenCode project identities to the active directory
- Context: The first live functional run showed that OpenCode's project identity can return root sessions from sibling clones or worktrees, making an otherwise valid canonical-directory session report fail merely because foreign-directory entries were present.
- Options: (a) reject every shared OpenCode project identity; (b) accept and export sibling-directory sessions; (c) exclude foreign-directory entries, report that filtering occurred, and retain the conservative latest-100 saturation failure because upstream truncation could still hide active-directory sessions.
- Decision: (c) — keep Tang's project isolation at the canonical directory seam while accurately representing OpenCode's broader project grouping and preserving a fail-visible incomplete boundary. Serves: Technological Implementation, Design, Potential Impact.
- By: human (live functional evidence) and agent (contract correction)

## 2026-07-16T19:29:53Z · tang-09a.1 · Keep OpenCode transcript support provider-agnostic
- Context: Live tool execution matched the exact current session and invoking assistant message but OpenCode exposed the selected model through a provider alias outside the probe's fixed OpenAI/xAI classes. The human clarified that Tang must read supported OpenCode transcripts regardless of model or provider.
- Options: (a) expand model/provider aliases and continue gating readability on them; (b) infer the model vendor from display names; (c) require exact session/message/assistant identity while treating fixed provider classes as non-gating diagnostics and retaining OpenAI/xAI runs only as representative coverage.
- Decision: (c) — remove the expected-provider argument and pass condition; do not limit the permanent adapter by provider or model. Exact invoking-message identity remains mandatory, arbitrary provider metadata remains non-echoing, and separate OpenAI/xAI live runs document breadth without defining eligibility. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (explicit provider-agnostic requirement) and agent (contract implementation)

## 2026-07-16T19:50:42Z · tang-09a.3 · Bind OpenCode targets to exact fresh host evidence
- Context: OpenCode supplies an exact current session ID and project paths through custom-tool context, but those values alone cannot prove that Tang's indexed record still represents the native session; selecting the newest record would violate the ambiguity rule.
- Options: (a) reuse Codex's unique-or-recent candidate behavior; (b) accept an exact session ID without checking index freshness; (c) validate directory, worktree, and adapter-observed project identity together, require the observed fingerprint to match the indexed record, and leave the exact match confirmation-required until the user confirms it.
- Decision: (c) — place raw host metadata and fresh adapter evidence behind one path-safe target interface; refuse malformed, foreign, absent, ambiguous, selected-source, unavailable, and stale cases with fixed codes, and never infer an OpenCode destination from recency, provider, or model. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, applying the approved Epic 7 acceptance criteria and live host-contract evidence

## 2026-07-16T20:06:51Z · tang-09a.2 · Enumerate OpenCode through a bounded authenticated server
- Context: OpenCode's CLI session list is root-only and capped by service defaults, while pinned `1.17.20` exposes a supported directory-filtered `/session` endpoint that includes child sessions. Reading the private OpenCode database would violate the approved adapter seam.
- Options: (a) support only the latest root sessions; (b) parse the private database for complete discovery; (c) briefly start the documented localhost server, query the exact directory without the roots filter at a `500 + 1` bound, and continue to use the proven export command for selected reads.
- Decision: (c) — use a random per-run Basic Auth credential, bypass proxies, reject redirects, stop the server after the bounded query, and report saturation as partial. Updated-millisecond fingerprints make unchanged scans cheap and retry poison exports only after native change; deterministic visible turns use created milliseconds plus message ID. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, based on pinned OpenCode `v1.17.20` source (`4473fc3c`) and privacy-safe live adapter evidence

## 2026-07-16T20:15:58Z · tang-09a.4 · Make OpenCode first-class without degrading absent installs
- Context: Registering OpenCode unconditionally would make every existing Codex/Grok index partial on hosts where the post-release harness is not installed, while omitting it from doctor would hide whether the new integration is usable.
- Options: (a) require all three harnesses for every command; (b) require an OpenCode-only mode flag; (c) use one stable adapter factory that adds OpenCode to index/context when discovered or explicitly configured, while doctor always instantiates its readiness check.
- Decision: (c) — preserve default Codex/Grok behavior on absent installs; accept `--opencode-executable` and `TANG_OPENCODE_EXECUTABLE`; expose `--harness opencode`; and have doctor report distinct missing, empty, ready, or degraded state without creating Tang storage. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, applying Epic 7's permanent-integration scope and backward-compatibility acceptance criteria

## 2026-07-16T20:27:22Z · tang-09a.5 · Keep continuation policy harness-based
- Context: The pre-Epic 7 continuation service rejected every non-Codex destination even after OpenCode could prove an exact, fresh, explicitly confirmed active target.
- Options: (a) retain Codex-only targets; (b) infer support from any indexed adapter; (c) declare the fixed destination policy `{codex, opencode}` and keep sources adapter-neutral.
- Decision: (c) — authorization remains at the ContinuationService seam; OpenCode target proof remains in its host-context resolver; unsupported targets refuse before mutation. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, under the human-approved Epic 7 scope

## 2026-07-16T22:30:00Z · tang-09a.6 · Install one project-local OpenCode workflow
- Context: OpenCode can discover Agent Skills and `/` commands from a project, but exact destination proof requires private host context that must not be copied into prompts or exposed as a native session ID.
- Options: (a) require users to copy native IDs into the generic CLI; (b) create a separate interactive OpenCode selector; (c) install one Tang Agent Skill with a thin `/tang` loader and private custom-tool bridge that converts exact host context into a safe project-local handle.
- Decision: (c) — keep one workflow, reuse Tang's deterministic JSON CLI and explicit confirmation policy, preserve unrelated OpenCode configuration, and package all version-coupled assets with the wheel. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, applying the human-approved permanent OpenCode integration scope

## 2026-07-16T23:14:36Z · tang-09a.9 · Partition OpenCode checkpoints by physical worktree
- Context: Linked Git worktrees intentionally share one Tang project identity and database, while OpenCode's supported catalog query is scoped to one exact physical directory; sharing one adapter namespace let a refresh in one worktree report another worktree's sessions as removed.
- Options: (a) broaden every OpenCode scan across sibling worktrees; (b) include the physical directory in the public session namespace, changing stable identities and duplicating existing rows; (c) retain the native-store namespace and version the opaque adapter checkpoint so fingerprints and removals are partitioned by a one-way canonical-directory digest.
- Decision: (c) — keep discovery exact-directory and private, preserve stable session identities plus the shared project graph/database, and discard legacy unscoped cursors for one safe removal-free full scan. The change remains behind the adapter interface and requires no storage migration. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, applying the approved worktree-isolation acceptance criteria

## 2026-07-17T00:32:33Z · tang-09a.7 · Capture non-trivial OpenCode exports through a private transient
- Context: A live OpenCode `1.17.20` recovery run showed that non-trivial `opencode export` output is truncated nondeterministically when stdout is a pipe even though the command exits zero; regular-file stdout produced complete valid JSON for the same authorized session. The human explicitly preferred local usability over an unnecessarily strict memory-only boundary.
- Options: (a) keep treating affected sessions as unreadable; (b) persist raw exports in the project; (c) capture stdout in a bounded, user-only anonymous temporary file, parse it locally, close it immediately, and continue persisting only redacted Tang data.
- Decision: (c) — work around the pinned upstream pipe-flush bug without writing raw transcripts into the project or Tang database; cap transient output at 8 MiB and preserve fail-closed validation. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (explicit local-privacy tradeoff approval) and agent (live diagnosis and bounded implementation)

## 2026-07-17T00:51:02Z · tang-09a.7 · Refresh exact active-target metadata at the host bridge
- Context: Live graph and link preparation repeatedly returned `stale-index` because the active OpenCode session's documented updated fingerprint advances during the recovery conversation after the initial index. The host bridge already performs an exact-ID, exact-project fresh native scan before target resolution.
- Options: (a) require users to race a manual re-index before every target operation; (b) ignore fingerprint drift; (c) update only the already-indexed exact target's derived identity metadata from the fresh host observation, then retain the resolver's strict equality and explicit-confirmation checks.
- Decision: (c) — eliminate the unavoidable active-session race without creating unindexed targets, rereading transcript content, guessing identity, or weakening link approval. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, based on repeated human live-test evidence and the approved exact-host target policy

## 2026-07-17T01:08:31Z · tang-09a.8 · Promote reviewed Epic 7 OpenCode integration
- Context: The dated Epic 7 milestone passed the manual gate with pinned live OpenCode source/destination evidence, dual-Python and focused suites, clean-wheel installation, green CI, and an explicit human promotion approval.
- Options: (a) retain the reviewed milestone only on the epic branch; (b) fast-forward the reviewed branch into main; (c) create an unnecessary merge commit over a linear branch.
- Decision: (b) — push milestone `4e039ff0fb0708010edcfa42e34bcf4faa6a23a7` and fast-forward `main` from `7a26cb084faf5f40465615ffc0112104fccb71e6` to the same reviewed SHA. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (explicit promotion approval) and agent (gate execution)

## 2026-07-17T01:28:12Z · tang-a9z · Version the completed OpenCode product as v0.2.0
- Context: The private v0.1.0 milestone predates the completed, live-verified OpenCode source and destination integration; publishing another 0.1.0 wheel would make materially different products indistinguishable.
- Options: (a) retain 0.1.0; (b) use a patch version; (c) assign v0.2.0 and present the earlier v0.1.0 behavior only as history.
- Decision: (c) — OpenCode is a backward-compatible new capability, so a semantic-versioning minor bump accurately distinguishes its package, wheel, installation contract, and README story. The supporting samurai asset is a clean derivative with all product names and third-party marks removed. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (version and README direction) and agent (release-contract implementation)

## 2026-07-17T21:30:21Z · tang-xp5 · Bound OpenCode compatibility by contract generation
- Context: Kiritsuke ran Tang v0.2.0 with OpenCode 1.17.18, but the production adapter rejected it solely because Epic 7 had used an exact 1.17.20 evidence pin; the adapter already validates catalog/export shapes and safety boundaries at runtime.
- Options: (a) retain exact 1.17.20; (b) remove version checks; (c) accept stable versions `>=1.17.18,<2.0.0` while retaining strict runtime schema, identity, project, size, and timeout validation.
- Decision: (c) — a bounded floor unblocks compatible installs without admitting known-older contracts or an unknown future major; the privacy-safe evidence probe remains exactly pinned to 1.17.20 so its historical claim stays reproducible. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (relax compatibility) and agent (bounded fail-closed policy)

## 2026-07-17T21:30:21Z · tang-gwb · Make OpenCode directory authoritative for target projects
- Context: Kiritsuke returned `host-project-mismatch` for a valid current session because Tang required OpenCode's current project `directory` and its broader `worktree` root to independently produce the same Tang project key; that is false for legitimate nested non-Git projects.
- Options: (a) remove project validation; (b) keep exact equality; (c) require the freshly observed session to match authoritative `directory`, while accepting `worktree` only as an ancestor or a path sharing the same Git project identity.
- Decision: (c) — preserve exact native ID and project isolation while matching OpenCode's documented distinction between a session directory and worktree root; foreign siblings and clones remain rejected. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, based on human Kiritsuke evidence and the installed OpenCode 1.17.20 ToolContext contract

## 2026-07-17T21:36:52Z · tang-gxy · Persist redacted session titles independently of capsules
- Context: Newly joined OpenCode targets could be valid indexed graph nodes without a Discovery Capsule, but Tang stored titles only inside capsules, so the Multiverse displayed `(untitled)` even when the native catalog supplied a useful title.
- Options: (a) keep the untitled fallback; (b) create synthetic title-only capsules; (c) add a bounded title column to session metadata, redact it at persistence, preserve it across temporarily titleless refreshes, and use it only as the graph fallback when no capsule title exists.
- Decision: (c) — keep capsules truthful while giving every adapter-neutral graph node its available display metadata; apply the shared 256-character persistence redaction and retain graph-seam redaction as defense in depth. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, based on human Kiritsuke UX evidence and Tang's approved privacy seams

## 2026-07-17T21:41:09Z · tang-bp0 · Ship Kiritsuke refinements as v0.2.1
- Context: Kiritsuke already has v0.2.0 installed, so rebuilding the OpenCode compatibility, project-resolution, and title fixes under the same version would make installation and troubleshooting ambiguous.
- Options: (a) overwrite v0.2.0; (b) assign v0.2.1; (c) defer packaging until a larger release.
- Decision: (b) — issue the backward-compatible fixes as v0.2.1, update current package and installation contracts while retaining historical v0.2.0 evidence, and verify the exact wheel through clean functional acceptance. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: agent, applying semantic patch-versioning to the human-approved refinements

## 2026-07-17T21:54:35Z · tang-412 · Resolve Codex targets from the project index
- Context: `tang link --current` and implicit `tang graph` reparsed and rehashed the complete native Codex store even though the recovery workflow already indexes the project and may supply an exact host native ID.
- Options: (a) retain full rescans; (b) pass a checkpoint that would omit unchanged candidate records; (c) resolve only available Codex candidates from the authoritative project index and require a fresh index when the host ID is absent there.
- Decision: (c) — remove native rescans from the reveal path without guessing or weakening exact-ID and ambiguity rules; return a specific `index-required` refusal when host evidence is not indexed. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, based on verified review evidence and the approved index-first skill workflow

## 2026-07-17T21:54:35Z · tang-412 · Bound graph work and scope deletion uncertainty
- Context: recursive cycle/timeline traversal could crash on long DAGs or expand exponentially, while any unrelated adapter warning prevented native deletion detection indefinitely.
- Options: (a) retain conservative but unbounded behavior; (b) weaken deletion safety globally; (c) use iterative cycle detection, cap deterministic rendered timelines at 256 with an explicit omission label, protect warning-identified sources, and suppress removals only when store enumeration itself is incomplete.
- Decision: (c) — bound judge-facing graph work while preserving every confirmed edge and keep last-known-good records only where a warning could actually conceal that identity or subtree. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, based on adversarial long-chain, dense-DAG, malformed-source, and symlink tests

## 2026-07-17T21:54:35Z · tang-412 · Distinguish the reviewed patch as v0.2.2
- Context: a v0.2.1 wheel had already been built before the additional correctness and performance review fixes, so rebuilding different bytes under v0.2.1 would make host testing ambiguous.
- Options: (a) replace v0.2.1 in place; (b) issue v0.2.2; (c) defer the fixes.
- Decision: (b) — version the cumulative pre-submission refinement patch as v0.2.2 while retaining v0.2.1 as historical evidence. Serves: Technological Implementation, Quality of Idea.
- By: agent, applying immutable artifact and semantic patch-versioning discipline

## 2026-07-17T22:03:38Z · tang-369 · Make human discovery scan-friendly
- Context: functional CLI testing found the pipe-delimited human browse output difficult to scan and select from, while the first Rich table draft became too tall when full snippets wrapped.
- Options: (a) retain delimiter lines; (b) render full snippets in a tall table; (c) show a responsive table with selection number, simple handle, bounded session name, compact capability labels, harness, seconds-level UTC, and health while retaining full snippets in JSON.
- Decision: (c) — keep five-result paging compact and readable at wide and narrow widths without altering the deterministic JSON/skill contract. Serves: Design, Potential Impact, Technological Implementation.
- By: human (requested a CLI table) and agent (responsive compact presentation)

## 2026-07-17T22:51:23Z · tang-2be.24 · Reconcile the approved v0.2.2 OpenCode extension
- Context: The human approved and promoted OpenCode source/destination support, but the original v0.1 specification still listed it as stretch scope while the shipped README and wheel documented it as supported.
- Options: (a) leave the source-of-truth contradiction; (b) rewrite the original Grok-to-Codex demonstration narrative; (c) retain Codex as the primary judged path and record a concise approved v0.2.2 extension with bounded OpenCode Linux support and the same privacy/confirmation protocol.
- Decision: (c) — reconcile the approved extension without broadening Cursor or arbitrary-target claims. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (explicit approval to implement review items) and agent (documentation reconciliation)

## 2026-07-17T22:54:48Z · tang-2be.24 · Issue the cumulative safety and capture polish as v0.2.3
- Context: v0.2.2 already names an immutable reviewed wheel, while this approved pass changes CLI JSON, optional readiness semantics, graph capture controls, native deletion behavior, and bundled documentation.
- Options: (a) rebuild v0.2.2 with different contents; (b) defer this pass; (c) issue a patch-level v0.2.3 candidate.
- Decision: (c) — keep every wheel and functional-test report unambiguous while delivering backward-compatible polish through a distinct artifact. Serves: Technological Implementation, Design, Quality of Idea.
- By: human (approved the complete refinement pass) and agent (semantic versioning and release-contract update)

## 2026-07-17T23:10:25Z · tang-2be.25 · Issue demo-retention polish as v0.2.4
- Context: v0.2.3 was already built and clean-wheel validated before the human-approved fix to partial OpenCode catalog deletion and final discovery/capture polish.
- Options: (a) rebuild v0.2.3 with different contents; (b) omit the fixes; (c) issue v0.2.4.
- Decision: (c) — preserve immutable artifact evidence and make the reviewed demo build uniquely installable. Serves: Technological Implementation, Design, Quality of Idea.
- By: human (approved all review refinements and promotion) and agent (artifact versioning)

## 2026-07-18T00:55:35Z · tang-2be.26 · Backfill safe display titles as v0.2.5
- Context: live graph review showed Codex sessions without native titles as `(untitled)`, while their existing redacted Discovery Capsules already contained recognizable display names; raw `unknown` also read as a defect rather than qualified uncertainty.
- Options: (a) leave graph labels empty; (b) reread every native transcript to generate labels; (c) reuse the bounded, redacted stored Capsule display name and expose `unverified` only in human presentation.
- Decision: (c) — make graph labels useful immediately, persist titleless-record backfills during normal incremental index without native rereads, and retain the stable JSON `unknown` enum. Serves: Design, Potential Impact, Technological Implementation.
- By: human (requested title creation and clearer uncertainty) and agent (privacy-preserving implementation)

## 2026-07-18T01:14:55Z · tang-2be.29 · Show the supported OpenCode destination in the isolated demo
- Context: the shipped OpenCode source/destination workflow was present in the wheel and README but absent from the judge-facing Multiverse capture; the approved demonstration still requires a focused Grok-to-Codex recovery story and temporary data only.
- Options: (a) leave OpenCode invisible in the demo; (b) run a live OpenCode server from `tang demo`; (c) retain the copied Grok/Codex recovery corpus and finish its deterministic graph with a synthetic, explicitly confirmed OpenCode target.
- Decision: (c) — make the supported destination visually concrete without reading ambient OpenCode data, adding a second interactive workflow, or weakening the focused recovery narrative. README installation copy names Codex, OpenCode, Grok's read-only role, and the direct CLI path. Serves: Design, Potential Impact, Technological Implementation, Quality of Idea.
- By: human (requested README/demo polish and all-host installation clarity) and agent (bounded isolation-preserving implementation)

## 2026-07-18T01:14:55Z · tang-2be.30 · Let bare graph use the latest confirmed target
- Context: plain-terminal `tang graph` lacks private host-session evidence and previously refused whenever more than one Codex candidate was indexed, even immediately after an explicit `tang link` supplied one durable target.
- Options: (a) retain the refusal; (b) choose the newest native session; (c) focus only the unique target of the latest explicit confirmation, refuse tied targets, and leave its active marker off.
- Decision: (c) — turn an already-confirmed graph target into a useful CLI default without guessing native recency or claiming host-current state. The behavioral change follows the built v0.2.6 candidate, so issue an immutable v0.2.7 candidate. Serves: Design, Potential Impact, Technological Implementation.
- By: human (requested useful CLI graph detection) and agent (confirmation-preserving implementation)

## 2026-07-18T14:30:10Z · tang-2be.31 · Hold adapter-neutral resume pending contract approval
- Context: Existing context and link commands implement deterministic source selection, redaction, and confirmed targets, but a new cross-harness resume surface could either reuse them or introduce a generalized host bridge.
- Options: (a) make resume a context-only convenience; (b) orchestrate the existing context-plus-confirmed-link flow; (c) add a generalized host bridge.
- Decision: defer selection until human review approves semantics — the choice changes CLI and skill contracts, target authority, privacy boundaries, error behavior, and test scope. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human direction (adapter-neutral feature required; semantics deferred) and agent (stuck-protocol evidence review)

## 2026-07-18T14:45:00Z · tang-2be.10 · Bind the independent-host smoke to the current private candidate
- Context: The original v0.1.0 smoke wording no longer validates the reviewed v0.2.7 product, which adds OpenCode integration, project-local storage, handle-based discovery, and the current demo path.
- Options: (a) test the historic v0.1.0 tag; (b) wait for a public release; (c) securely transfer the exact private v0.2.7 candidate wheel and record its commit and SHA-256 before publication.
- Decision: (c) — validates the actual submission candidate without changing repository visibility; Codex and OpenCode installations are tested where available, while Grok remains a read-only CLI source. Serves: Technological Implementation, Design, Potential Impact, Quality of Idea.
- By: human (private until submission and requested current smoke) and agent (release-evidence retargeting)

## 2026-07-18T15:18:02Z · tang-2be.31 · Resume exact native sessions through Tang handles
- Context: A CLI-confirmed continuation can identify a friendly target such as C5, but Codex and OpenCode accept only native session IDs for their own resume commands; forcing the user back through a title/time picker breaks the handle promise.
- Options: (a) keep link as provenance only and require native pickers; (b) add a Codex-only shortcut; (c) add one adapter-aware `tang resume HANDLE` launcher for the verified Codex and OpenCode native contracts.
- Decision: (c) — resolve only a current-project, native-available handle, keep its native ID private, dispatch to the owning CLI, and never infer context or edges. Grok remains unsupported as a destination. The new public command supersedes the unpublished v0.2.7 candidate, so issue v0.2.8. Serves: Design, Potential Impact, Technological Implementation.
- By: human (required Tang-wide resume before publish) and agent (bounded cross-harness launch contract)

## 2026-07-18T15:30:20Z · tang-m0l · Keep public history; harden the current release surface
- Context: The repository became public before the final tag, so tracked files, history, artifacts, and GitHub metadata needed review for secrets, private paths, stale private-release claims, and avoidable attribution to an unrelated product.
- Options: (a) rewrite public history broadly; (b) preserve auditable history and remediate only current public/package surfaces; (c) make no changes before submission.
- Decision: (b) — retain the intentional `red@deba.lan` commit attribution and synthetic test canaries, add a security-reporting policy, remove stale private-repository language and the named origin product from the approved spec, and verify that wheel/sdist contents exclude local agent state and real session data. Repository description, topics, and the first tagged release remain explicit publication actions. Serves: Design, Technological Implementation, Quality of Idea.
- By: human (public release and attribution policy) and agent (hygiene audit and bounded remediation)

## 2026-07-18T22:24:35Z · tang-tjx · Retain bounded session headers, not generated summaries
- Context: Recovery decisions benefit from knowing model, Codex effort, session size, and title provenance, but persistent model synthesis or opaque native metadata would weaken Tang's privacy and cross-harness honesty.
- Options: (a) retain only titles and timestamps; (b) persist arbitrary native metadata or a Tang-generated summary; (c) retain a fixed allowlist of evidence-qualified header facts inside the existing bounded Capsule.
- Decision: (c) — store optional model/provider, Codex effort, visible-turn count, visible-text byte estimate, and title origin; omit incomparable agent/mode and client-version fields, arbitrary blobs, and generated summaries. Serves: Design, Potential Impact, Technological Implementation.
- By: human (requested header information) and agent (privacy-preserving cross-harness contract)

## 2026-07-18T22:45:00Z · tang-het · Recall confirmed predecessor evidence without synthesizing it
- Context: `tang resume HANDLE` reopens a native session but intentionally cannot inject predecessor text; users need a low-friction way to reread the exact evidence behind confirmed continuation edges from a plain terminal or a harness skill.
- Options: (a) reopen a session and rely on native history alone; (b) generate and persist a rolling summary; (c) traverse only explicit, project-scoped confirmed predecessor edges and build an on-demand cited Context Pack.
- Decision: (c) — bare `tang context` and `context all` use the unique latest confirmed target, `context N` bounds ancestry by hops, and an exact host current ID takes precedence when supplied. Ties refuse and explicit source selection remains unchanged. Serves: Design, Potential Impact, Technological Implementation.
- By: human (required joined-session recall) and agent (provenance-preserving implementation)

## 2026-07-19T00:10:00Z · tang-2be.32 · Publish the post-recall candidate as v0.2.9
- Context: v0.2.8 introduced native resume, while the next reviewed commit adds bounded persisted headers, derived-label refresh, and confirmed-predecessor Context Pack recall; reusing an already reviewed immutable artifact name would misstate its contents.
- Options: (a) call the newer source v0.2.8; (b) defer all release-copy alignment until a tag; (c) advance the unreleased candidate to v0.2.9 and require a new wheel, checksum, and separate-host smoke before tagging.
- Decision: (c) — make the artifact boundary honest for reviewers and judges without publishing or claiming external-host evidence early. Serves: Technological Implementation, Design, Quality of Idea.
- By: agent (release-contract consistency under the approved no-publish-yet gate)

## 2026-07-19T00:30:00Z · tang-2be.35 · Degrade unavailable Codex host identity without blocking recovery
- Context: Some Codex hosts do not expose the active native session ID to the Tang skill. The former exact-exclusion fallback then refused browse and search whenever several eligible Codex sessions were indexed, preventing ordinary recovery.
- Options: (a) keep the block; (b) infer the active session from recency or presentation; (c) continue unexcluded, disclose that the active session may appear, and preserve explicit selection plus link-time safeguards.
- Decision: (c) — a usable recovery path is preferable to a false identity claim. Tang does not identify or silently exclude a result without host evidence; self-link rejection and exact-target confirmation remain required. Serves: Design, Potential Impact, Technological Implementation.
- By: human (explicit approval) and agent (bounded skill/spec implementation)

## 2026-07-19T00:45:00Z · tang-2be.36 · Stem ordinary discovery search word forms
- Context: Functional testing showed `tang search book` missed an otherwise relevant capsule containing `books`, making ordinary recall depend on exact inflection.
- Options: (a) retain literal token matching; (b) add ad-hoc suffix expansion in the CLI; (c) rebuild the derived FTS5 index with SQLite's Porter tokenizer.
- Decision: (c) — database-level stemming covers singular/plural word forms consistently for CLI, skills, and JSON while preserving project filters, deterministic order, and phrase queries. The migration rebuilds only derived FTS rows from persisted Capsules. Serves: Design, Potential Impact, Technological Implementation.
- By: human (functional-test finding) and agent (bounded search implementation)

## 2026-07-19T01:15:00Z · tang-2be.38 · Discover the standard OpenCode user-local installation
- Context: Live video-lab testing found OpenCode 1.18.3 at `~/.opencode/bin/opencode`, but that directory was not on `PATH`; Tang consequently omitted all completed OpenCode sessions despite a compatible adapter.
- Options: (a) require a PATH edit or per-command flag; (b) search arbitrary filesystem locations; (c) add only OpenCode's documented user-local executable after explicit configuration and PATH lookup.
- Decision: (c) — make ordinary OpenCode installs work while retaining explicit/environment and PATH precedence, deterministic discovery, and the existing adapter validation. Serves: Potential Impact, Design, Technological Implementation.
- By: human (functional-test evidence) and agent (bounded platform integration)

## 2026-07-19T01:35:00Z · tang-2be.39 · Relabel verbose Codex prompts from stored task evidence
- Context: Codex exposes no native session title. Live lab cards shared a long setup prefix, so the existing first-96-character derived label made three distinct tasks indistinguishable; raw Tang invocations were equally opaque.
- Options: (a) leave generic labels; (b) generate model summaries; (c) select an existing imperative task sentence from the already-redacted Capsule and map Tang commands to fixed workflow labels.
- Decision: (c) — improve recognition without storing synthesis, rereading unchanged native transcripts, or retaining new metadata. Capsule display-name version 3 refreshes compatible existing labels from stored evidence during normal index. Serves: Design, Potential Impact, Technological Implementation.
- By: human (functional-test evidence) and agent (privacy-preserving title heuristic)

## 2026-07-19T02:15:00Z · tang-2be.41 · Make label refresh observable without rewriting native evidence
- Context: Release review found documentation lag on label version and stemming, native multi-sentence titles could be shortened by a derived-label helper, and an index could update labels while reporting no visible work.
- Options: (a) leave refresh implicit and accept title mutation; (b) count label changes as indexed native sessions; (c) preserve native titles verbatim, refresh Capsules before title backfill, and expose a separate `refreshed` count.
- Decision: (c) — accurately represents label-only derived-data maintenance without claiming a native reread or synthesizing new content. Serves: Design, Technological Implementation, Quality of Idea.
- By: agent (review remediation under approved release-polish scope)

## 2026-07-19T15:00:00Z · tang-2be.42 · Make predecessor recall a one-step host action
- Context: Functional filming found that `/tang` merely loaded instructions, then required a second natural-language request to fetch O7's already confirmed predecessor pack and a third request to use it.
- Options: (a) retain the multi-turn instructional flow; (b) have a shorthand guess historical sources; (c) make `context` shorthand call a private exact-host target bridge and retrieve only explicit confirmed predecessors.
- Decision: (c) — OpenCode receives an argument-aware `/tang context` command plus a private orchestration tool; Codex receives matching shortcut instructions. It fails closed when the active host target is not exact and never creates or changes edges. Serves: Design, Potential Impact, Technological Implementation.
- By: human (functional-test finding and requested fix) and agent (bounded host integration)

## 2026-07-19T15:05:00Z · tang-2be.42 · Include one-step recall in the approved v0.2.9 release
- Context: The one-step host recall tool changes the unreleased v0.2.9 candidate's installed OpenCode assets before any v0.2.9 tag or public artifact exists.
- Options: (a) advance an unreleased candidate to v0.2.10; (b) retain v0.2.9 and rebuild the final artifact from the reviewed release commit.
- Decision: (b) — the human explicitly selected v0.2.9 as the release name; rebuild and publish only the matching final reviewed artifact. Serves: Quality of Idea, Technological Implementation.
- By: human (release naming authority)

## 2026-07-20T00:00:00Z · release · Publish the reviewed v0.2.9 Linux artifact
- Context: The human authorized the public release after the final docs, one-step predecessor recall, reproducible-build, and isolated clean-wheel acceptance checks completed.
- Options: (a) leave the version as a local candidate; (b) publish a different untested rebuild; (c) tag the reviewed main commit and attach the matching wheel and source archive.
- Decision: (c) — publish only the deterministic artifacts validated from the final public documentation: wheel SHA-256 `7e9722ccf7cabdc581bf0c81c450f51fc2931e194b40481ff1db6cdb5f8abc44`; source archive SHA-256 `3d83e4ab9e356b6536f632f1f7cc75527681ace880286219b06d12277f627194`. Serves: Quality of Idea, Technological Implementation, Potential Impact.
- By: human (release authority) and agent (release validation)

## 2026-07-21T01:20:00Z · tang-sis.18 · Native write and import policy for beta parity work
- Context: Epic 10 adds Grok/Cursor destination and import beads; the spec forbids silent native mutation but had no standalone policy doc for reviewers.
- Options: (a) change tangspec immediately; (b) document policy in docs/ and link from the harness matrix pending spec amendment; (c) allow transcript writes for parity.
- Decision: (b) — `docs/native-write-policy.md` states read-only adapters, `.tang`-only derived writes, and host-chat import only; Grok/Cursor destinations remain blocked in release claims until spec amendment and live proof. Serves: Design, Potential Impact, Quality of Idea.
- By: agent (Epic 10 beta branch); spec amendment remains human-gated per bead acceptance.

## 2026-07-21T01:55:00Z · tang-xzo · Deterministic constraint_signals for multi-source packs
- Context: Build Week feedback asked whether Tang may collapse disagreeing recovered constraints; multi-source allocation already kept all sources but had no machine-readable conflict hint.
- Options: (a) model-inferred merge in core; (b) source/excerpt-only disclosure via skill; (c) add deterministic `first_user_goal_mismatch` signals plus policy doc without persisting resolutions.
- Decision: (c) — `docs/conflicting-source-constraints.md`, Context Pack `constraint_signals`, skill requirement to ask the user before acting; signals and conflict warning count toward the token budget and do not alone mark the pack `partial`. Serves: Design, Potential Impact, Quality of Idea.
- By: agent

## 2026-07-21T01:55:00Z · tang-7ql · Doctor quick observational mode
- Context: Full doctor hashes every native log and may start OpenCode catalog; skill often only needs path sanity.
- Options: (a) make full scan default only on index; (b) add `--quick` presence checks with `present` status; (c) skip doctor entirely.
- Decision: (b) — `tang doctor --quick`, JSON `mode`, `docs/doctor-performance.md`; full path unchanged. Serves: Technological Implementation, Design.
- By: agent

## 2026-07-21T01:55:00Z · tang-9nb · Cross-project discovery research
- Context: Post-release need for explicit opt-in foreign session browse without global FTS.
- Options: (a) implement registry now; (b) research doc and spec delta for human review; (c) global capsule DB.
- Decision: (b) — `plan/research/cross-project-discovery-opt-in.md` recommends project registry (design C) and defers code until spec approval. Serves: Design, Potential Impact.
- By: agent

## 2026-07-21T01:55:00Z · tang-c4v · Multiverse material projection
- Context: GraphService inlined repository graph_sessions and capsule title parsing.
- Options: (a) split TangRepository wholesale; (b) `load_multiverse_material()` seam keeping redaction in GraphService; (c) defer.
- Decision: (b) — `src/tang/multiverse_material.py`; GraphService consumes typed nodes/edges. Serves: Technological Implementation, Design.
- By: agent

## 2026-07-21T13:30:00Z · epic/10-beta-release · Post-review hardening (Cursor scan, pack status, repository seam)
- Context: Branch review flagged UnboundLocalError risk in Cursor scan warnings, unclear checkpoint retention on read failures, private SQL in `insert_continuation`, and fragile pack `status` string equality.
- Options: (a) leave behavior undocumented; (b) tighten scan warning codes, public repository insert API, allowlisted non-degrading pack warnings, CLI/tests for `--cursor-home`; (c) revert conflict-complete semantics.
- Decision: (b) — `session-checkpoint-retained` vs enumerate-skipped warnings, `TangRepository.insert_continuation_if_absent`, `NON_DEGRADING_PACK_WARNINGS`, skill note that `complete` packs may still require conflict disclosure; README beta callout de-branchified. Serves: Technological Implementation, Design.
- By: agent

## 2026-07-22T00:00:00Z · v0.3.0 · Promote four-harness continuity
- Context: The hackathon submission is closed, Epic 10 already provides read-only Codex, Grok, OpenCode, and Cursor adapters plus explicit Tang-owned link destinations, and the human requested a v0.3.0 release in which all four can be read, linked, and resumed with Tang. Installed Grok Build 0.2.106 and Cursor Agent 2026.07.17 expose exact native `--resume` contracts; local stores use UUID session identities. Native transcript mutation remains forbidden.
- Options: (a) publish only the existing beta read/link work and keep resume limited to Codex/OpenCode; (b) describe manual context handoff as resume; (c) add guarded native launch adapters for Grok and Cursor, preserve `.tang`-only graph writes, and publish one precise four-harness capability matrix.
- Decision: (c) — `tang resume` validates the exact indexed UUID and recorded worktree before invoking Grok with `--cwd … --resume …` or Cursor Agent with `--workspace … --resume …`. All four harnesses are read-only evidence sources and explicit graph destinations; no command appends recovered content to native history. Codex/OpenCode alone retain private active-target bridges, while Grok/Cursor use explicit handles and manual cited Context Pack handoff.
- Verification: Ruff clean; 433 tests passed on Python 3.11.11 and 3.12.8; two v0.3.0 builds were byte-identical. Final wheel SHA-256: `b4f62396a1162fb9227b0c1bc34f8786657c8d902818b18f3bb4ca6e48342dec`; final source archive SHA-256: `8d61409e0f56da415d46b94a86e62a8e2bb4da8b334d395f7ce1d5d363cb943d`. Isolated clean-wheel functional acceptance passed on Linux with both Python versions.
- By: human (explicit v0.3.0 release and four-source parity authority) and agent (bounded native-launch, documentation, and verification implementation)

## 2026-07-23T19:35:00Z · tang-wxa · Post-hackathon harness expansion without spec gate
- Context: Epic 11 added Claude Code and Antigravity adapters after v0.3.0 shipped; bead `tang-wxa.2` still framed a human-gated tangspec amendment as blocking implementation.
- Options: (a) halt until full tangspec rewrite and approval; (b) ship adapters with harness-matrix + registry truth and amend tangspec incrementally when convenient; (c) bundle with global-discovery v0.4 spec delta.
- Decision: (b) — post-hackathon Tang continues on `epic/11-claude-antigravity` with matrix/registry/docs as product truth; `release_claim_linux` stays false for new harnesses until live smoke pins. Global discovery v0.4 remains a separate track. Serves: Potential Impact, Technological Implementation.
- By: human (direction to continue past hackathon gate) and agent

## 2026-07-23T19:50:00Z · tang-wxa · Research under gitignored plan/
- Context: Feasibility notes and draft spec deltas (`docs/research/`, `docs/spec-deltas/`) were tracked or sitting untracked in `docs/` while `/plan/` was already gitignored scratch space.
- Options: (a) keep research in tracked `docs/research/`; (b) move to `plan/research/` and `plan/spec-deltas/` with a tracked pointer README; (c) delete research from repo entirely.
- Decision: (b) — private planning material lives under `/plan/`; tracked tree keeps `docs/research/README.md` and approved spec in `docs/tangspec.md`. Serves: Design, Quality of Idea.
- By: human and agent

## 2026-07-28T00:00:00Z · tang-6wm · Index-time git_branch for Option B cards
- Context: Session cards need per-session branch without becoming a multiverse surface or probing git per session at render time.
- Options: (a) omit branch entirely; (b) render-time `git rev-parse` per session cwd; (c) index native evidence only (Codex `session_meta.payload.git.branch`, Claude JSONL `gitBranch`), omit segment when absent; grid header shows project basename + current HEAD once.
- Decision: (c) Option B + branch — cards stay a compact discovery scan; topology stays on `tang graph`. Existing DBs need re-index (or purge+index) before branch appears. Serves: Design, Technological Implementation.
- By: human (2026-07-24 design choice in session-cards-design.html) and agent (implementation on epic/12-session-cards)

## 2026-07-29T01:18:16Z · tang-6wm.11 · Bounded, redacted cards presentation
- Context: Review found that the cards view fetched all sessions before applying its visual limit and displayed live Git metadata outside Tang's display redaction seam; `--json` also silently discarded cards presentation flags.
- Options: (a) preserve permissive behavior; (b) define a cards-specific JSON schema; (c) bound the existing browse query, redact live header metadata, reject the undefined JSON/cards combination, and extend the existing STEEL/TEAL palette into brief rows.
- Decision: (c) — cards remain a human terminal presentation, use the existing deterministic browse JSON when requested separately, and never place live branch/project metadata on screen before redaction. Serves: Quality of Idea, Design, Technological Implementation.
- By: human (requested fixes and colour) and agent (bounded implementation decision)

## 2026-07-29T01:41:06Z · tang-6wm.12 · Per-harness cards colour
- Context: The cards' capability line needed concise wording to keep the resume action visible at minimum width, and the human requested visually distinct harnesses.
- Options: (a) retain verbose neutral labels; (b) colour full cards but leave brief rows neutral; (c) use compact capability labels and one stable ANSI colour per supported harness in the shared card theme.
- Decision: (c) — `reread · turns · resume` remains readable at the 38-column minimum; Codex, Grok, OpenCode, Cursor, Claude, and Antigravity each receive a distinct colour in headers and brief rows, with colour-off/ASCII output unchanged. Serves: Design, Quality of Idea.
- By: human (requested harness distinction) and agent (palette implementation)

## 2026-08-03T21:58:11Z · tang-6wm.14 · Option A card hierarchy and owned metadata
- Context: Human visual review found the cards information-rich but difficult to scan because teal was repeated across identity, branch, title, and capabilities; the review requested explicit turns, custom titles, current Git status, and main/subagent role when available.
- Options: (a) scan-first cards with full harness names, explicit `N turns`, neutral title/context, one identity accent, and one current Git header; (b) dense metadata-first cards with more facts in the header. For titles: overwrite native title or keep a separate user-owned override. For Git: probe every historical session or summarize only the current worktree.
- Decision: (a) — keep full harness names, color only harness identity plus semantic health/action states, render `N turns`, persist custom titles in `session_overrides`, show evidence-qualified `main agent`/`subagent`, and summarize current Git status once in the project header. Native titles remain intact; historical sessions are never live-probed. Serves: Design, Technological Implementation, Quality of Idea.
- By: human (Option A and requested metadata) and agent (implementation seam and independent UX review)

## 2026-08-04T00:24:18Z · tang-6wm.15 · High-contrast harness palette
- Context: The first restrained palette still made green compete with other identity colors and made completion/action states too prominent during visual review.
- Options: Keep the current palette; use a brighter, distinct non-green identity palette; add more color to every metadata field.
- Decision: Use cyan, amber, violet, blue, rose, and coral for harness identity, with a quiet ice-blue for completion/actions while leaving layout and data unchanged — serves: Design, Quality of Idea.
- By: human direction, implemented by agent

## 2026-08-04T00:33:27Z · tang-6wm.16 · Outline and turn-count hierarchy
- Context: The harness palette was less noisy but the card frame still lacked a deliberate visual role, while turn counts were too easy to miss during scanning.
- Options: Add more colored metadata; tint each border by harness; use one restrained frame color and one shared turn-count accent.
- Decision: Use a slate outline for structure and a warm-gold accent for visible turn counts in grid and brief modes; keep all other metadata treatment unchanged — serves: Design, Quality of Idea.
- By: human direction, implemented by agent

## 2026-08-04T00:46:44Z · tang-6wm.17 · ColorBrewer-derived harness identity palette
- Context: Several hand-tuned palettes still felt visually arbitrary and the earlier green-heavy treatment reduced scan clarity.
- Options: Keep hand-tuned colors; use ColorBrewer Dark2; use a selected subset of ColorBrewer Set3's qualitative colors.
- Decision: Use six light Set3 colors—blue, pale yellow, lavender, orange, pink, and salmon—omitting mint and gray for dark-terminal readability; keep full harness names as the non-color identity cue. Serves: Design, Quality of Idea.
- Reference: [ColorBrewer qualitative guidance](https://colorbrewer2.org/learnmore/schemes.html) and [Set3 scheme data](https://github.com/axismaps/colorbrewer/blob/master/colorbrewer_schemes.js).
- By: human direction, researched and implemented by agent

## 2026-08-04T01:06:55Z · tang-gl9 · Bounded index diagnostics for terminal output
- Context: A single index could print the same unresolved project-hint warning once per changed foreign session, obscuring the useful explanation; duplicate foreign diagnostics had the same noise pattern.
- Options: Keep every line; deduplicate silently; emit one counted info summary while retaining warning counts, status, and JSON detail.
- Decision: Emit one counted human-facing `info` summary for unresolved project hints and collapse duplicate diagnostics, while leaving indexing behavior, exit status, and machine-readable counts unchanged. Serves: Design, Quality of Idea.
- By: human direction, implemented by agent

## 2026-08-04T01:14:47Z · tang-6wm.18 · Evidence-qualified compaction marker
- Context: Cards already identified main/subagent when native metadata proved it, but Tang did not distinguish a Codex session whose native log had undergone context compaction from one with no such evidence.
- Options: Infer compaction from turn counts or timestamps; add an all-harness boolean with guessed false values; detect Codex `compacted`/`context_compacted` records and leave unsupported harnesses unknown.
- Decision: Persist an optional `compacted` marker in session headers (version 3), detect only explicit Codex markers, and show `compacted` beside the existing clean `main agent`/`subagent` label in cards, brief output, and discovery JSON. Serves: Technological Implementation, Design, Quality of Idea.
- Reference: [Codex compaction issue evidence](https://github.com/openai/codex/issues/24948) and [Codex context-compaction event evidence](https://github.com/openai/codex/issues/29426).
- By: human direction, researched and implemented by agent

## 2026-08-04T11:05:34Z · tang-6wm.19 · Semantic card color lanes
- Context: Visual review found that the card's effort badge did not communicate low-to-max escalation, structural labels competed with status colors, and agent identity was not visually separable from risk or state.
- Options: Keep the existing mixed palette; color every field more strongly; or assign separate identity, risk, status, structure, and action lanes using the reviewed reference values.
- Decision: Use the reviewed palette: exact Codex/Grok identity colors, non-risk identity colors for the remaining harnesses, a green→amber→orange→red risk ramp for evidence-backed effort tiers, green/red completion/error status, violet unverified, slate compacted, gray structural text, and uniform dim-blue actions. Tang's existing `effort` field supplies the low/medium/high/max badge; no unverified risk column is invented. Serves: Design, Technological Implementation, Quality of Idea.
- By: human direction and agent implementation

## 2026-08-04T11:32:06Z · tang-6wm.20 · README session-card evidence
- Context: Human visual approval was given for the reviewed session-card treatment, but the source reference was an HTML fragment with a large white capture margin rather than a repository-owned image.
- Options: Link the external/local HTML only; embed the untrimmed screenshot; or render the approved fragment headlessly, trim the white margin, and include the PNG in README and the source distribution manifest.
- Decision: Keep a 1152×178 cropped PNG at `docs/assets/tang-session-cards.png`, embed it beside the cards documentation, and list it in `MANIFEST.in`. The source HTML remains outside the repository. Serves: Design, Quality of Idea, Technological Implementation.
- By: human visual approval and agent implementation

## 2026-08-04T22:34:59Z · tang-6wm.9 · Epic 12 promotion
- Context: Human approved the session-card visual and directed that the reviewed Epic 12 branch be merged into `main` before pushing to GitHub.
- Decision: Preserve milestone `epic/12-session-cards` at `41e18e44a4cc3cd80a97dcf70310880073ca34c1`; update local `main` from `origin/main` and merge the milestone with merge commit `2817a5575dafee8282aa5bcee9ee421cfe7ba421`. The merge remains subject to the remote push and final human-gated epic closure.
- By: human direction and agent implementation

## 2026-11-09T21:17:13Z · project · Follow the Tang 2.0 brief over the historical epic order
- Context: Donnie directed a post-hackathon rewrite of the existing repository. The priority is searching, labeling, summarizing, categorizing, and recalling sessions, with a global database and a faster join. `AGENTS.md` still orders the July 2026 hackathon epics and forbids editing the spec to fit code.
- Options: (a) resume the old epic sequence; (b) rewrite the spec so the new work matches it; (c) implement the requested 2.0 slice, record the conflict, and leave the spec and epic state unchanged.
- Decision: (c) — `docs/tang-2.0.md` is the rewrite plan. `docs/tangspec.md` stays the approved v1 spec. No epic is closed and `main` is not merged. Privacy and redaction rules in the spec still apply. Serves: Technological Implementation, Potential Impact, Quality of Idea.
- By: human (Donnie Fiander, 2.0 direction) and agent (recorded boundary)

## 2026-11-09T21:17:13Z · project · Keep Python and SQLite for the 2.0 catalog
- Context: Recall has to be fast across projects, and labels have to give a model something stable to filter on. The current CLI is already a local Python process with one SQLite file per project and FTS5 search. A heavier search platform would add a service and a new copy of private session text.
- Options: (a) add Postgres, Elasticsearch, or a vector index; (b) replace the per-project database with one global file; (c) keep Python 3.11, stdlib SQLite, and FTS5, and add an explicit global catalog of redacted capsules beside the per-project graph.
- Decision: (c) — `tang catalog sync` writes `~/.tang/catalog.db`. Existing project commands keep their own database. Summaries are deterministic extracts of redacted capsule text, not model calls. User labels are operator tokens. `tang join` writes a continuation only when both sessions belong to the same project. Serves: Technological Implementation, Design, Potential Impact.
- By: agent, under Donnie Fiander's lightweight-rewrite direction

## 2026-11-09T21:49:37Z · project · Build the Tang 2.0 CLI in Rust
- Context: Donnie decided Tang 2.0 is Rust, not Python. The product shape in `docs/tang-2.0.md` still stands: one global FTS catalog, deterministic extracts, operator labels, closed categories, and same-project joins. The Python catalog, label, and join changes are not the path to continue.
- Options: (a) keep the 2.0 catalog in Python; (b) add a service or a vector index because the language changed; (c) replace the 2.0 CLI with one Rust binary that uses `rusqlite` and bundled FTS5, and leave the per-project graph in the existing SQLite file.
- Decision: (c) — the binary lives in `rust/`. Crates are `rusqlite` (bundled SQLite), `regex`, `serde_json`, and `sha2`. Sync reads redacted capsules from `PROJECT/.tang/tang.db` and does not open native logs. `docs/tangspec.md` is unchanged. No epic is closed and `main` is not merged. Serves: Technological Implementation, Design, Potential Impact.
- By: human (Donnie Fiander, Rust direction) and agent (crate boundary)

## 2026-11-09T22:22:10Z · project · Index Codex sessions from the Rust CLI
- Context: The Rust catalog can only recall capsules that the Python indexer has already written. The rest of the rewrite has to read native sessions itself, starting with the harness the fixture and the original demo path use.
- Options: (a) keep calling the Python indexer; (b) port every harness adapter in one change; (c) add a Codex JSONL indexer that writes the existing per-project tables and leaves the other harnesses for a later slice.
- Decision: (c) — `tang index --codex-home` reads Codex session logs, redacts visible turns, and stores them in `PROJECT/.tang/tang.db`. It skips symlinks and sessions from other projects. Grok, OpenCode, Cursor, and the other adapters are not in this slice. `docs/tangspec.md` stays unchanged. Serves: Technological Implementation, Potential Impact.
- By: agent, continuing the Rust rewrite after review of the catalog stack

## 2026-11-09T22:38:25Z · project · Port the remaining harness readers one at a time
- Context: Codex indexing is in Rust. Donnie wants every remaining session harness ported the same way, with fixture tests, without merging or reopening the closed Python catalog PRs.
- Options: (a) one pull request for every adapter; (b) leave the other harnesses on the Python adapters; (c) stack one harness reader per pull request on the Codex index branch.
- Decision: (c) — Grok, OpenCode, Cursor, Claude, Antigravity, and OpenClaw each get a reader that writes the same per-project tables, skips other projects and symlinks, redacts visible text, and does not write native logs. Serves: Technological Implementation, Potential Impact.
- By: human (Donnie Fiander, port every harness) and agent (stack order)

## 2026-11-10T01:30:00Z · project · Deprecate the Python CLI and keep the Rust project schema
- Context: A fresh Rust project database has `sessions`, `capsules`, and `continuation_edges` only. It does not create the Python tables `capsules_fts`, `adapter_checkpoints`, or `session_overrides`, and it does not set `user_version` 8, so the Python CLI cannot open it. The OpenCode namespace stays the SHA-256 of the export directory, and the OpenClaw namespace stays the SHA-256 of the home.
- Options: (a) make the Rust writer emit the Python schema and the Python identity hashes; (b) keep two supported CLIs; (c) deprecate Python and treat the Rust database as the supported store.
- Decision: (c) — Python 0.3 is deprecated. The Rust binary is the Tang 2.0 CLI, including catalog search, operator labels, same-project join, counts, and the Multiverse Map. The identity schemes above stay as they are. Serves: Technological Implementation, Design, Potential Impact.
- By: human (deprecate Python; the schema difference is acceptable) and agent (recorded boundary)

## 2026-11-10T02:10:00Z · project · Port the Python CLI surface and remove the Python package
- Context: Donnie asked for every current Python CLI command in Rust, then removal of the Python implementation so Rust is the only CLI. The Rust stack is already on main. Python pull requests #4–#6 stay closed.
- Options: (a) keep the Python package beside the new commands; (b) replace the Python CLI in place and delete the package, tests, and Python CI.
- Decision: (b) — Rust implements index, browse, cards, project search, catalog recall, labels, context, join/link including a current Codex target, title, graph, demo, resume planning, doctor, continuity, skill install, stats, and project purge. `capsules_fts` and `session_overrides` are added by the Rust writer. `adapter_checkpoints` and Python `user_version` 8 are not recreated. OpenCode and OpenClaw identity hashes stay as previously decided. Serves: Technological Implementation, Design, Potential Impact.
- By: human (Donnie Fiander, port everything and remove Python) and agent (implementation)

## 2026-11-10T02:50:00Z · project · Update legacy docs to the Rust CLI
- Context: After the Python package was removed, several docs still told agents to run the deleted scripts, pytest files, Beads epics, and Python doctor modes. Marking those pages historical left the old procedures in place.
- Options: (a) keep the Python procedures behind a historical banner; (b) restore the Python README contract into the Rust README; (c) rewrite the live docs so they describe the Rust CLI.
- Decision: (c) — `AGENTS.md`, the harness matrix, the OpenCode contract, the video runbook, refresh and doctor notes, and the compatibility list now match `rust/`. The spec README section matches that CLI. Privacy rules are unchanged. Serves: Design, Technological Implementation.
- By: human (update legacy files rather than adopt them) and agent (docs)

## 2026-11-10T03:00:00Z · project · Complete the Rust port of Python indexing behavior
- Context: The Rust CLI port is the release surface, but it still lacked the Python incremental checkpoint and the Python OpenCode/OpenClaw identity namespaces. That left the port incomplete and made a fresh Rust database diverge from the reviewed schema.
- Options: (a) keep the simplified full rescan and document the gap; (b) keep two supported CLIs; (c) finish the Rust port so it matches the Python indexing behavior, schema version, and identity hashes.
- Decision: (c) — add `adapter_checkpoints` with schema-4 fingerprint cursors, skip unchanged sources, retain last-known-good rows on invalid data, delete or tombstone missing sources, create `capsules_fts`, `session_overrides`, and `adapter_checkpoints`, set `user_version` 8, use `sha256(executable + XDG data home)` for OpenCode, and use `sha256(home:agent_id)` for OpenClaw. The Python CLI remains removed. Serves: Technological Implementation, Design, Potential Impact.
- By: human (100% Rust port direction) and agent (checkpoint and identity implementation)

## 2026-11-10T03:05:00Z · project · Put the Multiverse graphics back
- Context: The Rust README dropped the samurai mark, the session-card image, and the captured Multiverse Map. The checked-in SVG still showed the old OpenCode `O1` demo.
- Options: (a) leave the README as text only; (b) embed the stale SVG; (c) regenerate the card from the current `tang demo` and put the three assets back.
- Decision: (c) — `tang demo --svg` writes the card, and the README shows that SVG, the samurai mark, and the approved session cards. Serves: Design, Quality of Idea.
- By: human (restore the graphics) and agent (regenerated the demo card)

## 2026-11-10T18:00:00Z · project · Index the harness store and tag the directory
- Context: `tang index` skipped any session whose recorded directory did not resolve to the working directory. On a home directory that skipped every Codex session stored under `~/.codex` because those sessions belonged to other folders. The global catalog was only a second copy after that per-project filter.
- Options: (a) keep the skip and tell people to index inside each project; (b) put every session in one user-global database and drop project keys; (c) read the harness store, write the sessions into the working directory's database, and store each session's own project key plus a redacted directory tag.
- Decision: (c) — a session outside the working directory is indexed and tagged. Join still refuses a different project key. Browse, search, graph, context, resume, purge, and catalog sync still select the current project key. Serves: Potential Impact, Design, Technological Implementation.
- By: human (Donnie Fiander, indexing is global and directory is a tag) and agent (implementation)

## 2026-11-10T18:15:00Z · project · One user-global index file
- Context: Keeping foreign sessions inside whichever project database the command happened to open still created one copy per working directory. Browse and recall could not see those rows without a project filter or a catalog sync.
- Options: (a) keep a copy in each working directory; (b) store the full session rows in `~/.tang/catalog.db`; (c) store them in one SQLite file `~/.tang/index.db` because the catalog schema has no locator, fingerprint, or checkpoint tables.
- Decision: (c) — `tang index` writes only `~/.tang/index.db`. Browse, search, and text recall read that file and do not hide a session whose project key differs from the current directory. The directory tag stays redacted. Join still refuses a different project key. `tang purge --all` deletes only the current project's rows from that index and from the catalog. Graph, context, resume, title, and continuity stay on the current project key because they act on one project's handles and edges. Serves: Potential Impact, Design, Technological Implementation.
- By: human (Donnie Fiander, one global index; browse, search, and recall must show it) and agent (implementation)

## 2026-11-28T02:28:38Z · tang-8ry · Keep local memory in one index, with Rooms, wiki, and embeddings optional
- Context: Public docs still described `PROJECT/.tang/tang.db` as the live store, including the v1 storage paragraph and the 2.0 "current technology" section. The CLI already opens `~/.tang/index.db` from `index_path()` and `open_work()`. `ProjectIdentity.database_path` still names the project-local file and is not what those functions open. Tang 2.1 adds cross-project Rooms, an optional compiled wiki, and opt-in loopback embeddings. Those must not become required, must not invent continuation edges, and must not write native logs.
- Options: (a) keep documenting the project file as the live index; (b) rewrite the v1 storage paragraph so it looks as if it always named the global index; (c) mark that paragraph superseded, correct the 2.0 current-state note, keep the historical plan and earlier decision entries, and record Rooms, the wiki, and embeddings as optional.
- Decision: (c) — Tang 2.1 is prose only; the crate stays `tang 2.0.0`. The live index is `~/.tang/index.db` (`--database` or `TANG_INDEX`; schema `user_version` 10; FTS5 `porter unicode61`). `tang catalog sync` still creates `~/.tang/catalog.db` for `--label` and `--category` recall, and records the index path `tang join` later opens. Rooms are many-to-many `rooms` / `room_members` rows keyed by `source_id`. They group topics across projects and do not write `continuation_edges`. Joins stay same-project. The wiki is a Markdown folder chosen by `tang wiki init` and stored in `~/.tang/config.toml` under `[wiki]`; it is not inside SQLite; `tang wiki sync` is read-only on Markdown; `status: draft` is not compiled coverage; `tang wiki draft` is deterministic Rust. Embeddings are opt-in loopback Ollama (`nomic-embed-text`, default `http://127.0.0.1:11434`) in `capsule_embeddings`. Default recall stays FTS5 with no daemon and no network. `tang recall --hybrid` errors if vectors are missing and does not fall back. `tang room --suggest` is read-only. Capsules stay at most 8 KiB and redacted. Native logs stay read-only. Linux only. Serves: Design, Potential Impact, Technological Implementation.
- By: agent, documenting the tang-8ry local-memory increment

## 2026-11-28T13:27:42Z · tang-2.2 · Prompts, Recreation Metadata, Recipes, and Bounded Complete-Linkage Suggestions
- Context: Users need to capture and replay prompts across models and harnesses without rereading raw logs or copying assistant chatter, and `tang room --suggest` needed bounded output and protection against single-linkage cluster chaining across large indexes.
- Options: (a) parse native harness logs on demand during recall and recipe generation; (b) store unbounded raw transcript metadata and leave single-linkage clustering uncapped; (c) persist bounded, redacted recreation metadata in `session_metadata` (`user_version` 11), auto-enroll `#prompt` / `#benchmark-prompt` user turns into Rooms, add `tang recipe` plus `tang export bundle --prompts-only` / `--first-prompt` and `tang wiki draft` Recreation Summaries, and bound `tang room --suggest` with complete-linkage clustering.
- Decision: (c) — schema `user_version` advances to 11 with `session_metadata` (models, providers, reasoning effort, harness version, git branch/commit, bounded redacted opening prompt, sanitized URLs with sensitive query parameters stripped, redacted attachments, and tokens/cost where logged by the harness). Standalone `#prompt` and `#benchmark-prompt` tags in user turns (outside fenced code blocks) auto-enroll into `prompts` and `benchmark-prompts` Rooms without writing `continuation_edges`. `tang recall` and `tang search` add `--model` and `--url` filters without opening native logs. `tang export bundle` hydrates `session_metadata` and adds `--prompts-only` and `--first-prompt` (`--first-prompt` implies `--prompts-only` and falls back to `session_metadata.first_prompt`). `tang recipe` emits copy-ready Markdown Recreation Cards and `schema_version: 1` JSON with symlink refusal on `--out`, and `tang wiki draft` includes a compact `## Recreation Summary` table while remaining 100% compatible with `tang wiki sync` and `tang wiki lint`. `tang room --suggest` stays strictly read-only with bounded `--limit`, `--min-cosine`, and `--max-clusters` flags and complete-linkage clustering. Crate version stays `tang 2.0.0`; Linux only. Serves: Design, Potential Impact, Technological Implementation.
- By: agent, implementing and documenting Tang 2.2
