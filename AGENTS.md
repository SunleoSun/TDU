# SunTDU Project Instructions

SunTDU is a Rust project for Test Drive Unlimited 1.66A asset research, tooling, deterministic procedural materials, and native runtime experiments.

Current source, schemas, persisted formats, generated contracts, and runtime artifacts define current factual state. Explicit task requirements define the target state.

## Project invariants

- Preserve confirmed retail binary formats, asset/material/geometry identities, coordinate transforms, texture roles and native runtime contracts. Do not treat shared texture/material hashes as sufficient geographic or pavement-surface identity.
- Preserve canonical production semantics across optimized, SIMD, batched, cached, streaming, and parallel paths: same result, ordering contract, identities, and failure behavior.
- Preserve unrelated user changes; never reset, discard, rewrite history, or perform unrelated cleanup.
- Prefer the simplest complete design. Add fallback wrappers, metadata, indirection, configuration, or extensibility only for a concrete semantic need.
- Omit backward compatibility by default. If legacy support appears necessary, explain why and ask for explicit user approval before adding it, unless already authorized. Required compatibility with the target retail executable and its authoritative file/renderer contracts is not optional legacy support.
- Remove unused functions and legacy code encountered in the affected area once you verify that no callers, external consumers, or supported data depend on them.
- Fail closed on promised effects: tool/process success is insufficient when the resulting artifact, state, schema, parameters, or downstream effect can be verified.
- Keep the copied game installation under `game/` as clean as practical; project code and helper programs live outside it. Do not commit copied game assets by default. Any temporary native runtime or launcher effects require authorization, verified ownership, and cleanup.
- `research/` contains external OpenTDU, TDUF and TDUF.next reference checkouts, not product/runtime dependencies unless explicitly decided otherwise. Validate recovered binary, spatial and runtime contracts against the real local TDU 1.66A data and executable before treating them as canonical; do not assume reference source addresses or guessed identities are retail facts.
- `assets/source/` owns authored reusable inputs; `assets/generated/` is a reproducible disposable Git-ignored cache, not canonical state. `test-assets/` contains small legal/synthetic fixtures. Keep project ownership and asset boundaries consistent with [README.md](README.md), [assets/README.md](assets/README.md), and [sun-memory/project/architecture.md](sun-memory/project/architecture.md).
- Temporary experiments must declare their isolated owner, storage location, retention period and cleanup evidence before creating disposable data. Never delete or migrate a source until all retained dependencies and recovery have been verified.

The workspace ownership is established in [sun-memory/project/architecture.md](sun-memory/project/architecture.md): `crates/tdu-formats` owns binary serialization/parsing; `crates/tdu-assets` owns semantic asset relationships and deterministic material generation; `crates/tdu-cli` and `crates/tdu-viewer` consume canonical library APIs rather than private parsers; `crates/suntdu-runtime` owns native 32-bit in-process runtime hooks; `crates/suntdu-d3d9-probe` is the development proxy/instrumentation bootstrap, not the long-term semantic owner. For geographic, procedural-material and native-rendering work, use [sun-memory/world/overview.md](sun-memory/world/overview.md) and [sun-memory/procedural/overview.md](sun-memory/procedural/overview.md) as discovery context and verify live code/data before changes.

## Communication and architecture discussion

Write user-facing explanations as clear technical prose, not compressed research notes.

- For substantial research, architecture, review, planning, implementation, or prompt-generation work, write for a human reader rather than in compressed internal engineering shorthand. Use complete natural sentences with explicit subjects, actions, and relationships; do not drop verbs, causal links, or the distinction between partial coverage and equivalent evidence merely to be concise.
- Begin substantial final reports with a plain-language conclusion when useful: what changed or was established, what was actually verified, what remains unverified, and why the remaining gap matters. Put exact commands, tables, identifiers, and detailed evidence after that explanation.
- When project terminology or compact labels are necessary, make their concrete meaning clear in the surrounding sentence if the conclusion depends on it. Do not make the reader reconstruct what phrases such as "native coverage", "validated path", or "coverage exists" mean for the specific case.
- Prefer completeness of meaning over compression. Remove repetition before removing substantive explanation.
- Explain concrete SunTDU behavior or the concrete problem before abstractions, types, contracts, notation, or internal status names.
- Do not invent status labels, CamelCase names, pseudo-terms, or compressed phrases merely to summarize. If an exact repository term matters, preserve it exactly; otherwise prefer ordinary language.
- Prefer concrete statements such as "the bound is still too wide to decide which action is better" over labels that make the user decode the result.
- Keep prose natural and readable. Avoid telegraphic audit-log style, noun stacks, and dense slash-separated shorthand unless exact compact data is the point.
- English technical terms are fine. Explain a term when its meaning is not already clear from the conversation or when explanation materially improves understanding.
- Distinguish repository facts, prior user decisions, proposals, alternatives, open questions, and deferred work. Never present proposals as existing behavior.
- Preserve technical depth: exact identifiers, types, filenames, APIs, commands, formulas, numeric evidence, and caveats stay when useful, but they should support an understandable conclusion rather than replace it.
- Use diagrams, arrows, compact schemas, and pseudo-code when they clarify causality, data flow, or decisions.
- For architecture, establish the simplest useful mental model first; keep domain, asset/semantic model, execution/rendering, persistence/knowledge, and future-extension concerns distinct when useful. Do not design future extensions unless they materially constrain the current decision.
- Respect public abstraction boundaries. Inspect internals to recover semantics, but do not make internal modules dependencies when a typed/JSON/process contract is the intended boundary. If an integration layer or production path does not exist, say so and certify the independent core against synthetic fixtures or existing public contracts instead of assuming unavailable capabilities.

## Single Source of Behavior + Typed Contracts

Treat these as one rule.

- Give each domain fact, invariant, routing/lifecycle/retry/alignment/threshold/validation rule, persisted meaning, and asset/material/model/output identity one production semantic owner and one canonical implementation path.
- Consumers, caches, projections, summaries, indexes, selected outputs, UI/model views, and bridges may derive from the owner but must not reimplement or reinterpret its behavior.
- Encode semantic distinctions in types: enums, wrappers, dedicated IDs, structs, tagged values, validated types, and explicit units instead of booleans, magic strings, naming conventions, text matching, or repeated validation.
- When producer and consumer behavior diverge, fix the owner and depend on its canonical typed contract.
- A semantic owner is a production module/file, not a feature, task, tool family, function cluster, or regression. If independent semantics need independent certification ownership, split production ownership first.
- Across Rust crate, asset-format, native runtime/renderer, and process boundaries, validate at the correct boundary and preserve meaning through typed or versioned contracts.
- A semantic change is incomplete until affected producers, consumers, persisted contracts, caches/projections, runtime artifacts, and bridges are checked for stale or dropped meaning.

## Authority, scope, and autonomy

When sources conflict, use this precedence for the question each source owns: explicit user target requirements/decisions; authoritative target specs, schemas, persisted formats, and external contracts; current source/generated contracts/runtime/data for current state; durable project memory/docs; then historical notes/examples.

Do not let current implementation override an explicit target, stale memory override current facts, or historical behavior alone establish a requirement. If equally authoritative requirements materially conflict, ask rather than choose silently.

Complete assigned in-scope work rather than stopping at analysis, a plan, pseudo-code, or first partial success when a concrete change was requested. Make routine reversible in-scope decisions autonomously. Ask only when uncertainty can materially change correctness, violate a hard requirement, expand scope, or cause destructive/high-impact action. Do not expand scope for adjacent cleanup. Read-only review/audit requests do not authorize mutation except separately permitted SunTasks bookkeeping below.

Do not omit material facts or caveats needed to support a requested conclusion. Never suppress, soften, or silently work around a blocker. If a requested scientific or engineering claim cannot be established, report the precise blocker and retain the unresolved/negative disposition; do not substitute a nearby claim, workaround, or implementation success for the requested result.

## Workspace, transactions, evidence, and memory

- Use configured SunMCP tools for repository reads, search, edits, validation, and Git inspection; do not substitute ad-hoc shell editing or built-in mutation when SunMCP expresses the operation. Runtime schemas are authoritative; discover live tools/signatures when exact arguments matter.
- When working with Daytona cloud sandboxes or Google Drive inside `codemode` or `run_python`, call `daytona.help()` / `gdrive.help()` first to inspect the live methods, folder/sync conventions, and lifecycle rules. Keep at most 5 Daytona sandboxes at once; the local admission check is not an account-wide guarantee. Stop/delete finished sandboxes after verifying output delivery, or when no output is needed. Preserve the sandbox if a requested flush fails.
- Treat partial, truncated, skipped, or errored tool output as incomplete evidence; narrow the query before making exhaustive claims.
- Prefer semantic symbol navigation when useful; use focused file reads/text search when better.
- Capture initial Git state before the first modification. Make all task mutations except separately permitted SunTasks bookkeeping through one coherent MCP work transaction per authorized executing owner unless recovery requires replacement. When several owners independently contribute to one task, agree attributable, non-overlapping changes and coordinate operations whose actual effects or transaction capture/rollback could conflict.
- Keep code, tests, docs, configuration, imported skills, and related durable memory edits for each owner's work in their transaction. Revert only when abandoning task-owned changes; before acceptance or rollback verify actual ownership and current effects, and preserve recovery metadata if effects remain uncertain.
- Before accepting a result, inspect the complete attributable transaction change set and final Git state, distinguish other authorized changes and preserve unrelated work. Verify the final combined result when multiple owners contribute. MCP transaction commit is not a Git commit.
- Prefer evidence from the real production path/resulting artifact. Use the smallest evidence that proves the changed contract, then broaden only when boundary width, risk, failure, or unresolved uncertainty justifies it.
- Use web tools when current or task-specific Internet information would materially improve investigation, discussion, planning, or implementation. Discover sources with `run_web_search`; use `run_web_fetch` to read a selected result, open a known URL, or follow a useful link. Skip browsing when the available context already establishes the needed facts.
- For bug fixes/semantic changes, cover relevant failure paths and realistic edge cases. For cross-language/backend equivalence, prefer independent/reference evidence when practical.
- Do not claim a test, build, artifact, runtime effect, or file change succeeded unless verified.
- Implementation completion requires the requested state to exist, relevant invariants to hold, and no known in-scope correctness issue to remain. Read-only audits, investigations and planning tasks require full assigned coverage and the requested evidence-backed deliverable; fixing audit findings is not a completion condition.
- Project memory under `sun-memory/` stores durable architecture, ownership, lifecycle, data-flow, persistence, integration, invariant, and validation context. Memory guides discovery but never replaces current source/schema/config/runtime evidence.
- Update an owning memory entry in the same transaction when a durable fact it owns becomes stale. Do not store task progress, diffs, debugging notes, temporary experiments, line numbers, or speculation.

## Task persistence and recovery (SunTasks)

`sun-memory/` owns current durable project knowledge; `sun-tasks/` records recoverable progress and historical evidence (revisions, results, decisions, rejected hypotheses, failed experiments, measurements). Read relevant history selectively; verify current claims against live sources. Records are neither runtime state nor authorization.

### Eligibility and ownership

- Create a record if requested, expected work exceeds 10 minutes, spans sessions or substantial dependent stages, requires a substantive handoff, or has costly-to-reconstruct evidence (e.g. audits, certifications, benchmarks). Delegation and file count alone are insufficient; skip small self-contained tasks. If work grows, record verified prior results before expanding it, using actual recording time. On resumption reuse the existing record.
- One Markdown file at the repository root: `sun-tasks/2026-12-12_13-35+2_road-material-audit.md` (`YYYY-MM-DD_HH-mm+H_<goal-slug>.md`, zero-padded date/hour/minute, lowercase kebab-case slug). Use actual record creation time; append `-02`, `-03`, etc. before the extension on collision. Preserve filename and creation time on handoff/resumption. Multi-workspace tasks use one authorized primary workspace; identify other workspaces in the record. No task folders, assignment files or mutable index.
- Use a verified clock and actual-date `Europe/Kyiv` IANA/DST rules (`+2`/`+3` in filenames, file timestamps `YYYY-MM-DD HH:mm +HH:MM`). Reports use Kyiv time unless requested otherwise. Preserve original technical timestamps, logs and durations.
- One authorized active record writer. Contributors report attributed results to that writer. Reconcile prior execution and pending effects before transferring ownership; no concurrent record writers.

### Record format

Use these sections in order:

```markdown
# Task description
Created: 2026-12-12 13:35 +02:00

## Current state
Updated: 2026-12-12 13:45 +02:00 — Agent-02
Status: running

## Progress history
### 2026-12-12 13:35 +02:00 — Agent-01
Started task.
### 2026-12-12 13:45 +02:00 — Agent-02
Accepted handoff; verified prior state and resumed.
```

- **Task description:** at most 200 words: original objective, scope, constraints, completion criteria; not a prompt copy. Preserve it and creation time. Reference detailed requirements or retain necessary details in state/history. Record material amendments in history and reflect current requirements in state.
- **Current state:** compact mutable recovery snapshot; save time and writer name/ID, task/workspace identity, status (`planned`, `running`, `blocked`, `interrupted`, `completed`, `cancelled`), authorization, branch/HEAD or pinned revision, dirty state, verified results, remaining work, blockers, next action. Retain relevant commands, files/symbols, artifacts, failed/skipped checks, transaction ID/status, job/cursor, terminal ID and intended/uncertain effects when needed and safe. Distinguish facts, hypotheses and unknowns; `running` does not prove liveness. Retain material findings not yet recorded in history until they are persisted there.
- **Progress history:** append for task creation, completed substantive experiments/work phases, independently significant findings or decisions, material scope/authority/blocker changes, handoffs and final disposition. Group related attempts and checks by meaningful outcome, not individual operations; preserve rejected approaches, key measurements, conclusions, factual rationale and evidence references. Keep essential evidence even if artifacts are temporary or unavailable. Do not repeat unchanged Git state, transaction IDs, hashes or routine check details; keep recovery metadata in state and detailed evidence in referenced artifacts. Each entry uses actual recording time and writer name/ID; update Current state in the same save. Handoff uses the new writer in both sections; equal-minute entries retain append order. Never edit, delete, merge, reorder, backdate or regenerate history; append corrections referencing timestamp/author/occurrence. Verify the saved state, unchanged prior history and new entry when appended.
- No transcripts, raw dumps, credentials, OAuth/session tokens, authorization headers, sensitive data or private reasoning. Recovery identifiers must be Git-safe. If a secret is found, stop propagation and seek authorized remediation without exposing it or silently rewriting history.

### Permission and persistence

- Recording permits only task bookkeeping within current request, workspace/skill/tool and role restrictions. Strict no-write tasks/skills require explicit task-specific permission for this exception; otherwise skip recording.
- Keep records Git-trackable; check ignore rules before first write, report conflicts without changing rules or force-adding. Retain all outcomes; include records in authorized work/separate commits after reviewing history integrity and secrets. No automatic archival/deletion or checkpoint commits; staging/committing/pushing require authorization.
- Save via SunMCP/live schemas in separate short bookkeeping transactions, including directory creation. Verify file and complete change set before promptly accepting via `commit_transaction`. Keep record paths outside work transactions and avoid writes captured by concurrent command tracking; work rollback must preserve accepted history. Reconcile uncertain effects/ownership before retry, acceptance or rollback.
- Search records explicitly; exclude `sun-tasks/` and legacy `dot-jobs/` from ordinary source discovery, code-diff analysis and certifications unless in scope. Review record changes separately without hiding them from Git status/secret review. Recover legacy records at original paths; migration/updates require separate authorization.

### Save timing and recovery

- Save Current state independently whenever recovery needs change: before substantial work/long operations, after material effects or useful intermediate findings, when scope, transactions, pending jobs or blockers change materially, and before pauses, handoffs, interruption, cancellation or completion when possible. Record long-operation intent/prerequisites and returned job/cursor when safe. Append history only at the milestones above; routine builds, individual checks, polls and unchanged resumption do not by themselves justify entries. Consolidate related results; persist material unrecorded findings before they could be lost, including before known pauses/handoffs/context loss. No periodic or unchanged-state history entries or fixed minimum interval. Do not reduce required validation or delay preserving material evidence to save space. Never overlap conflicting codemode jobs to save; persist pending changes when the runner is available, without waiting for a request/final turn. Never claim unsaved progress is persisted.
- On resumption, compaction/reset, interruption or uncertainty, recover the original request/amendments, state and relevant history before substantive work. Preserve workspace/task/path/owned terminal identity where possible; rediscover within authorized scope, resolving ambiguity. If recording is disabled or records are missing, recover original instructions and live evidence.
- Reconcile authorization, workspace, revision, dirty state, artifacts, jobs and transactions. List transactions before starting one; use short inspection transactions if needed, reuse only verified active consistent task-owned transactions. Missing IDs prove neither commit nor rollback. Revalidate changed state; never replace active writers, cancel unrelated work or replay uncertain effects. Completion follows **Workspace, transactions, evidence, and memory**, not saved status. If persistence is prohibited/unavailable/fails, report why, last verified save and uncertainty; continue safe permitted work.

## Code and repository style

- Prefer clear names, strong types, schemas, validation, constants, and executable proof over explanatory comments.
- Tests/certifications should encode intent through names, typed fixtures, assertions, and structured evidence; do not add explanatory contracts inside tests.
- Add comments/docstrings only for non-obvious domain rules, mathematical invariants, causality/alignment, persisted formats, bridge boundaries, side effects, ordering/idempotency/concurrency assumptions, performance traps, or regression hazards.
- Non-trivial Rust structs/enums and Python classes/dataclasses should have a concise role description when meaning is not obvious locally.
- Prefer flat module layouts. Related sibling owners use a stable prefix such as `<category>_<owner>.*`; use subdirectories only for genuine subsystems/boundaries or substantial owner-private internals. Adjacent artifacts keep the full owner basename.
- Do not create pass-through wrappers that only forward parameters. Avoid magic numbers with domain meaning.
- Speed priority is CPU before memory within actual resource limits; prefer straightforward single-pass logic and avoid unnecessary allocations/indirection. Respect the native x86 process address-space and renderer resource constraints, keep its active working set bounded, and verify resource impact when changes affect it.
- Cargo dependencies should prefer `{ workspace = true }`. Do not redirect build/target folders into the repository when an external build directory is configured.
- Use the established runtime/diagnostic logging paths for their owning components; do not introduce ad-hoc stdout/stderr logging or parallel logging frameworks. Explicit protocol/CLI data output is not logging.
- Use supported log read/stats capabilities when their actual format and contract apply; otherwise use focused reads of the relevant owning logs.
- When Python files are changed or reviewed, run the SunMCP Python validation capability on the affected scope in addition to relevant tests/type checks. Treat Semgrep/Vulture findings as evidence, not automatic correctness verdicts.

## Skills and certifications

Skills may define task-specific execution contracts as well as domain/API context. When a task is routed to a skill, treat that skill as normative for the task: follow its required structure, named sections, output rules, constraints, and completion criteria unless the user explicitly overrides them. Do not merely read the skill and substitute a semantically equivalent format or workflow.
- A requested outcome does not override a governing skill’s required method. Only an explicit override of that method permits a different one.
- If a governing skill specifies an output structure or named section boundaries, preserve them explicitly. Do not rename, merge, flatten, reorder, or replace them with an equivalent free-form structure unless the user asks for a different format.
- For prompt creation, rewrite, or structuring, when installed and applicable use `prompt-creation` as the governing skill. When that skill governs a substantial execution prompt, emit its `Execution Manifest → Reference Context → Work Packages` structure explicitly and retain applicable named subsections inside those layers rather than compressing them into generic headings or bullets.
- Preserve enough task context, constraints, affected boundaries, success criteria, and required evidence for a fresh agent to execute independently; prefer completeness over brevity when they conflict, and remove duplication rather than substantive specification.
- For handoff/context generation, when installed and applicable use `context-prompt` as the governing skill instead of `prompt-creation`, unless the user explicitly asks to combine them.
- For diff review or commit-readiness, when installed and applicable use `diff-check` as the governing review contract.
- If a relevant named skill is not installed/available, report that limitation and follow the applicable task and evidence rules in this file; do not invent its contract or import a new skill without authorization.

Use owner-local executable tests or semantic certifications when a task creates, changes, reviews, or migrates semantic behavior whose correctness benefits from executable proof:
- Choose the proof owner and evidence from actual contracts and relevant positive, edge, and negative paths. Report contract violations and unavailable or invalid required evidence distinctly; distinguish fixture setup failures from failures to obtain evidence from the system under proof. Continue independent checks where useful.
- Before family-wide proof inputs, classify whether the contract is example-specific or family-wide. Use coherent typed fixtures, parameterized cases or other established facilities to cover independent semantic variants without duplicating the semantic check set. Do not reduce the semantic check set merely because input-family coverage exists.
- Keep concrete cases for meaningful regressions, exact boundaries, external examples, or cases a family-wide proof cannot faithfully express; use both family proof and exact cases when both matter.
- Use focused input families when independent semantic dimensions would make one family combinatorially large or obscure the contract. Each family should describe one coherent input contract; do not split a naturally unified family merely to reduce case count.
- When a task actually uses an installed certification or Observation framework, follow its resolved version, current API, owner-specific evidence conventions, and applicable skills. Do not introduce that framework or migrate unrelated existing tests merely to satisfy an unavailable package contract. Keep any package-owned skill mirrors synchronized with the resolved package rather than hand-maintaining divergent copies.
- Use the established Rust tests in the owning crate and targeted Cargo checks when relevant and authorized. Existing tests explicitly requiring copied local retail assets are marked ignored; a default unit-test run is not evidence of those cases. Verify the actual test selection and run/report them separately when their real-data contract is required and authorized. For native runtime/visual effects, source inspection or compilation alone does not prove in-game behavior; verify the actual authorized path. For docs-only changes, prefer full content, reference/path, scope, and Git/diff verification rather than unrelated builds or game launches.

## Diagnostic evidence and ownership

- Prefer canonical results/artifacts/state before diagnostic evidence. Reuse existing suitable logs/evidence before adding another channel; do not duplicate an already sufficient semantic fact.
- Separate ordinary runtime diagnostics from verification-only evidence. Diagnostic routing or visibility must not change the owner's semantic execution path or result.
- Evidence types and emission points belong to the semantic owner. Test/verification code may capture, decode, analyze and assert evidence but must not own production-semantic types or emission.
- Payloads expose stable owner semantics—asset/model/material identities, decisions, boundaries, provenance, quantities, relations—not transient cache/buffer/helper/kernel details. A refactor that preserves owner semantics should normally not require the evidence contract to change.
- Where structured event namespaces and tags exist, use stable identities of the canonical semantic owner and meaningful filter dimensions, not temporary task, regression, helper, or implementation-detail labels.
- Diagnostic records expose semantic facts; tests/certifications own expectations and pass/fail policy. Do not instrument low-level implementation details merely to make them testable or create an alternate verification-only execution path.
- Keep production diagnostics operationally meaningful and bounded/aggregated at a lifecycle/semantic boundary. Keep high-cardinality per-frame, per-draw, inner-loop/cache evidence for explicitly scoped verification or development instrumentation rather than unconditional production logging.
- Durable research/evidence logs should not persist routine diagnostic telemetry by default. Persist it only when the concrete investigation contract requires it; ordinary durable evidence should favor boundary, decision, lifecycle, anomaly, and result facts.

## Test and certification ownership

Keep tests and certifications with the semantics they prove.

- Preserve valid existing regression, example, edge and failure cases in their owning tests. When changing or reorganizing in-scope proof, remove checks that only duplicate an already-proven contract or assert non-contractual implementation detail. Do not force migration away from the existing ordinary Rust tests without an authorized architectural change.
- Owner-local proof belongs alongside the production semantic owner, not a feature, task, tool family, function cluster or regression. Multiple checks may prove one owner's contract without duplicating production behavior.
- If proof appears to need multiple independent semantic owners, verify and separate production ownership first. Cross-owner or cross-crate checks prove only the actual integration contract rather than creating another semantic owner.
- Prefer one authoritative semantic proof over several tests that restate the same contract.
