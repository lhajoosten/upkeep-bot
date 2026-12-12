# Roadmap

1. Local read-only discovery (implemented): configuration, Python manifests, and TypeScript/npm manifests. Human/JSON reports and explicit incomplete status.
2. Read-only registry inspection: isolated PyPI/npm adapters, response/time limits, release timestamps, ecosystem-specific versions, and minimum release age. Use recorded HTTP fixtures.
3. Planning: constraint/group policies, prerelease handling, and explicit ecosystem-aware update categories. Emit reviewable plans.
4. Editing and validation: minimal manifest changes, deliberate lockfile strategy, isolated validation with explicit trust/resource policies, rollback.
5. Azure DevOps automation: scoped credentials, dry runs, deterministic branch/PR identities, idempotent reconciliation, Azure Pipelines examples.
6. Security and PR context: advisory prioritization, remediation evidence, release-note/changelog links.
7. Production hardening: approvals/merge policies, rate limits/retries, concurrency, scale tests, recovery documentation, and cross-platform CI.
8. Additional Git platforms: shared interfaces derived from working adapters.

The first milestone is complete. The inspect command supports both registries, bounded HTTP and age evaluation. Loopback tests exercise both adapters, HTTP errors, oversized bodies and read deadlines. The workspace gates passed with the patched url dependency.

## Acceptance and execution order

| Stage | Evidence required before closing |
| --- | --- |
| Registry | Replay npm and PyPI HTTP recordings through inspection. Verify package identity, ordering, yanked files, UTC age boundaries, oversized responses and timeouts. |
| Planning | Run the CLI on mixed manifests and compare deterministic plans for groups, constraints, prereleases and update categories. |
| Editing | Apply a plan in a temporary checkout. Verify the intended diff and lockfile, and restore original bytes after failed validation. |
| Azure | Rehearse dry run, create, repeat and update against recorded API responses. Verify credential scope, one PR per identity and pipeline examples. |
| Security | Exercise affected and unaffected versions. Attach advisory, fixed-version evidence and upstream context to generated PRs. |
| Operations | Exercise throttling, concurrent runs, interrupted reconciliation, scale fixtures, approval rules and supported operating systems. Document recovery. |
| Additional platforms | Run a second Git provider through the same dry-run and reconciliation scenarios before extracting shared interfaces. |

Public registry inspection, reviewable planning, local preparation and initial Azure delivery have landed. Verified advisory preparation, package exceptions, scoped Azure publication, and completed-PR recovery have landed. Azure inspection can bind CI status observations to the current source iteration (#33). Azure publication can defer a changed candidate with evidence for the existing bot PR, and publish prepared candidates under coordinated per-target and per-run budgets (#34). The scheduled Azure producer prepares ordinary candidates and the fixed-run consumer previews its artifact on protected-main pipeline completion. The local producer also accepts unambiguous advisory plans with an explicit scanner image (#25). Safe replacement of changed candidates (#33), transitive remediation (#25), and hosted monitoring and delivery rehearsals remain open.

## GitHub issue sequence

The open specifications supply the detailed acceptance criteria for these milestones.

1. Finish public registry evidence in #19. Add inventory and coverage (#31) and explicit private-feed routing (#30) as separate increments.
2. Use the package policy in #20 and local preview contract in #29 for the first reviewable plans. Apply #32 exceptions and #24 grouping after individual candidates can be explained.
3. Implement isolated change preparation (#21) before publishing patches. Supply structured PR context (#22) and verified remediation evidence (#25).
4. Rehearse Azure delivery (#23), then scheduling (#27), reconciliation (#33), rollout controls (#34) and notifications (#26).
5. Use #28 for additional platform adapters. Deliver pinned workflow and template updates (#43) through the same discovery, planning and delivery contracts.

For #30, alias routing, Warehouse-compatible and Simple API JSON metadata inspection, and a restricted private npm preparation path are implemented. npm preparation verifies approved publication and ordinary dependency graph evidence against the offline result; optional, peer, bundled and other unsupported forms remain fail-closed. Private Python preparation supports individual and grouped updates of direct wheel pins from one Simple JSON index per virtual project. Completion still requires unsupported npm graph forms, transitive or mixed-index Python graphs, HTML-only index support where needed, and verified Azure Artifacts compatibility.
