# Upkeep agent instructions

## Task lifecycle

- One session owns one coherent task/branch/PR lifecycle. Discuss tangents separately; record a handoff for unrelated implementation.
- Inspect repository state, user changes, affected code, and tests before editing. Preserve unrelated work.
- After three attempts at the same failure without new evidence, summarize the diagnosis and request direction.
- Subagents are opt-in, bounded, and have isolated write ownership. Model handoffs require fresh sessions; independent reviews use independent contexts.
- Respect authorization for destructive actions, force pushes, merges, releases, and deployments. Never silently modify global agent policy.

## Architecture

- Read `docs/architecture.md` when changing crate responsibilities and relevant `docs/decisions/` records before reversing a decision.
- `upkeep-core` owns domain types and contains no I/O. Keep filesystem, CLI, platform, registry, and network operations outside it.
- `upkeep-config` owns schema/defaults/validation; `upkeep-managers` owns bounded manifest discovery and ecosystem parsing; `upkeep-cli` composes them and owns output/exit codes.
- Add concrete functions before speculative traits. Keep future Azure DevOps, registry, and security adapters separate from the domain.
- Support Python and TypeScript/npm. Python versions follow PEP 440; npm ranges use npm semantics. Preserve original requirements, groups, markers, and source paths.

## Guided development

- Implement in small observable increments. Explain significant Rust concepts and trade-offs using the actual code; provide a few focused examples/exercises without requiring exercises before continuing authorized work.
- Read `docs/rust-learning.md` when extending encountered Rust concepts and `docs/engineering-standards.md` when changing lint, testing, dependency policy, or tooling expectations.
- Keep this file the central behavior contract, architecture documentation the record of actual design, and tooling the source of automated verification.

## Implementation and security

- Discovery is read-only and offline. Treat repository contents as untrusted; execute no scripts and preserve capability-scoped lookups and resource limits.
- Unsupported/dynamic declarations produce diagnostics and incomplete status. Preserve deterministic sorting and keep JSON stdout separate from logs.
- Keep credentials and raw URL-bearing parse failures out of logs/errors. Never persist secrets or personal data as memory.
- Use stable Rust, explicit errors, documented public APIs, and no unsafe code. Avoid fallible production `unwrap`/`expect`.
- Verify maintained dependency versions, compatibility, and concrete purpose. Commit lockfile changes. Consult Context7 for version-specific library questions and CodeGraph for code relationships when useful.

## Validation and docs

- Test observable behavior at public crate and CLI interfaces, using temporary directories and realistic fixtures. Reproduce bugs with failing tests where practical.
- Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace --all-features`, and `cargo build --workspace --release`. Run `cargo deny --locked check` for dependency policy as well. Report only actual results and explicit blockers.
- Update README/configuration documentation when behavior changes. Record durable choices as concise ADRs in `docs/decisions/`; distinguish implemented capabilities from roadmap items.
- Use the relevant available workflow skill selectively for debugging, reviews, PR writing, documentation routing, or handoffs; load only the needed references.

## Pull Requests

Follow the repository's pull request template.

- Use Conventional Commits syntax for pull request titles.
- Explain the motivation and intended outcome.
- Describe significant behavioural and architectural changes.
- Avoid restating the Git diff or listing every modified file.
- Report verification commands and their actual results.
- Disclose failed checks, unverified behaviour and known limitations.
- Explicitly identify breaking changes and migration requirements.
- Never mark checklist items as completed without supporting evidence.
- Do not claim successful verification based on assumptions.
- Keep descriptions concise, factual and free of promotional language.
- Exclude unrelated implementation details and conversational commentary.

### Example PR titles

- feat(skills): introduce autonomous delivery skill
- fix(install): prevent overwriting existing configuration
- refactor(validation): simplify skill discovery
- test(architecture): enforce module boundaries
- docs(contributing): establish engineering conventions
- chore(deps): update development dependencies
- perf(discovery): reduce redundant filesystem traversal
