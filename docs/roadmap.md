# Roadmap

1. Local read-only discovery (implemented): configuration, Python manifests, and TypeScript/npm manifests. Human/JSON reports and explicit incomplete status.
2. Read-only registry inspection: isolated PyPI/npm adapters, response/time limits, release timestamps, ecosystem-specific versions, and minimum release age. Use recorded HTTP fixtures.
3. Planning: constraint/group policies, prerelease handling, and explicit ecosystem-aware update categories. Emit reviewable plans.
4. Editing and validation: minimal manifest changes, deliberate lockfile strategy, isolated validation with explicit trust/resource policies, rollback.
5. Azure DevOps automation: scoped credentials, dry runs, deterministic branch/PR identities, idempotent reconciliation, Azure Pipelines examples.
6. Security and PR context: advisory prioritization, remediation evidence, release-note/changelog links.
7. Production hardening: approvals/merge policies, rate limits/retries, concurrency, scale tests, recovery documentation, and cross-platform CI.
8. Additional Git platforms: shared interfaces derived from working adapters.

The first milestone is complete. Registry inspection has started with an offline npm metadata decoder. HTTP fetching, PyPI decoding, and minimum release age are pending.
