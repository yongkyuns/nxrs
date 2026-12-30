# README, public API contracts, and documentation drift

Use this reference for the root or component README, API documentation, and
reviewing changed public behavior. Apply the main skill's evidence requirements.

## README: the shortest useful route into the project

Read the current README, target audience, and linked source before editing.
The root README introduces NXRS as an independent, general-purpose Rust
firmware development environment. Name the underlying OS when explaining
the relevant target integration. A component README introduces the component's
responsibility and how its caller uses it; it need not restate the entire framework.

- Establish what the project/component is, who benefits, and current scope.
  Describe what works with concrete capabilities rather than feature-count or
  performance adjectives. Preserve the experimental status where applicable.
- Provide the smallest maintained, runnable path and expected outcome. At the
  root, retain the independent host Rust application as the first success; link
  to the separate NuttX build and target prerequisites.
- Prefer one useful architecture figure or short code sample over an exhaustive
  feature list. Link detailed commands, support tables, benchmarks, and behavior
  to their owning guides. Preserve approved media, useful badges and links.
- Make the next action obvious: learn, configure, inspect API, or troubleshoot.
  A component README should show dependency/configuration selection, ownership
  and a minimal usage pattern where those are needed.
- Verify claims, code and links in the proposed revision. Never claim a release,
  board, provider, feature or device capability from an unmerged proposal,
  dry-run, mock implementation or historical README.

## Public API: document the contract at its owner

Review the public exports, types, trait implementations, feature/profile
conditions and their caller tests. Use Rustdoc on the owning crate; the website
catalog is a curated navigation layer, not a second copy of signatures.

Document what the caller cannot safely infer from the signature:

| Contract | Details when relevant |
| --- | --- |
| Input/output | Units, ranges, defaults, invariant, meaning and ordering |
| Ownership | Resource/session lifetime, aliasing, single owner, cancellation, teardown |
| Timing | Blocking vs nonblocking, wait/deadline semantics, priority/context constraints |
| Resource use | Allocation phase, bounded buffers/queues, overload/loss, stack or footprint evidence |
| Failure | Typed errors, unavailable capability, partial startup, recovery, panics and unsafe preconditions |
| Availability | Feature/profile and target requirements; unsupported paths and qualification level |

Do not invent numeric bounds, deterministic behavior, ISR safety or thread safety.
Show the normal caller path and a representative error or recovery example when
useful. Prefer checked Rustdoc examples for small public APIs and the existing
runnable examples for larger recipes. Avoid ignoring a test merely to make a
snippet pass. A host doctest can verify a portable API, not target timing or
physical hardware. State relevant feature flags and target qualification gaps.

For CLI flags and profile fields, derive the exact names, defaults, validation,
and effects from the owning parser/schema and tests. Keep generated API artifacts
in sync using [verification](verification.md).

## Review for drift

1. Scope to the requested change or exact PR base/head. Identify user-visible
   behavior changes: APIs/exports, configuration, CLI, ownership, resource or
   failure behavior, platform admission, performance claims, and examples.
2. Search changed symbols, old/new names, commands, example files and affected
   terms in root/component READMEs, website guides/catalog, doc comments, and
   architecture or qualification docs. Include links and heading fragments.
3. Classify each affected surface: current, stale, missing, generated, or
   intentionally historical. Update the owning source and link to it; regenerate
   its dependent output. Do not rewrite historical experiment data or create
   duplicate architecture authorities. Remove obsolete claims when appropriate.
4. Verify the reader's task and affected public contracts with the applicable
   existing checks. See [verification](verification.md). Rendered visual changes
   need actual inspection; changed firmware behavior needs its owning evidence.
5. Report material findings by file/line, reader impact, source evidence, and
   focused correction. Separate a factual defect from a style suggestion or
   unqualified claim. If a check cannot run, say why and leave it open.

For a site-wide audit, first map the tutorial path, task guide entry points,
reference navigation, and explanatory pages; inspect a newcomer route and a
returning-user lookup. Use [natural writing](natural-writing.md) and
[website design](website-design.md) for the editorial and UX passes. Do not
generate filler pages or add new quality gates without an observed need.
