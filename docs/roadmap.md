# Roadmap

Upkeep discovers dependencies, checks eligible releases and proposes verified changes for review. Keep local discovery offline and read-only. Treat repository scripts as untrusted.

## V1 status

Use the [qualification record](v1-qualification.md) for current adoption decisions. Keep delivery report-only. M0 freezes existing consumer contracts. M1 covers discovery, selection and immutable preparation. M2 shares replay tests. M3 qualifies each provider against its own authorization and concurrency model. M4 checks migration and samples. Major release approval remains separate.

## Historical v0.7.0 baseline

[Version 0.7.0](https://github.com/lhajoosten/upkeep-bot/releases/tag/v0.7.0) was evaluated for controlled adoption using [report-only monitoring](monitoring.md), review a prepared patch and its evidence, then authorize draft publication for one repository. Keep merging under human review.

- [Azure delivery](azure-delivery.md) supports repeat publication and guarded replacement. An unchanged replay can return the existing draft. Replacing a changed group requires retained evidence and matching review text.
- [pnpm preparation](pnpm.md) supports workspace declarations and catalogs. [Release matching](pr-context.md) can use approved upstream snapshots. Foundry selection is optional.
- [Advisory verification](advisories.md) covers direct npm and Python updates and a restricted class of transitive npm leaves. [Dockerfile remediation](dockerfile.md) consumes evidence from trusted builds and requires an explicit policy for residual findings.
- [CI pin discovery](workflow-pins.md) provides an offline preview. A preview grants no permission to update a workflow.

See [operational readiness](operational-readiness.md) for what has been exercised on hosted agents and where integration evidence is still missing.

## Historical v0.8.0 goals

The [milestone](https://github.com/lhajoosten/upkeep-bot/milestone/2) tracks acceptance and blockers. The following are verification goals for the next release.

| Area | Evidence required |
| --- | --- |
| [Azure recovery](https://github.com/lhajoosten/upkeep-bot/issues/33) and [group changes](https://github.com/lhajoosten/upkeep-bot/issues/24) | Add and remove members while preserving the original draft ID. Reject a stale head or manual edit, recover an interrupted update and check CI for the new iteration. |
| [Transitive remediation](https://github.com/lhajoosten/upkeep-bot/issues/25) | On a hosted runner, prove the affected dependency path, update only the lockfile, rescan, and replay delivery. Show that ambiguous and unresolved cases cannot claim a fix. |
| [Consumer pipelines](https://github.com/lhajoosten/upkeep-bot/issues/27) | Retrieve a pinned template and private image with scoped credentials. Verify the scheduled run, artifact identity, capacity reservation and delivery handoff without compiling Upkeep in consumer jobs. |
| [Private feeds](https://github.com/lhajoosten/upkeep-bot/issues/30) | Verify single-index private wheel groups against Azure Artifacts and document unsupported graph forms. Reject stale or misrouted evidence and prevent public fallback and credential leakage. |
| [Provider recovery](https://github.com/lhajoosten/upkeep-bot/issues/28) | Exercise grouped changes, closure suppression, manual edits and recovery after partial writes on authorized GitHub and GitLab targets. |
| [CI pin delivery](https://github.com/lhajoosten/upkeep-bot/issues/43) | Deliver one approved pin with a verified repository, commit and tree. Test missing authorization, concurrent changes and retry behavior on each supported provider. |

[Teams and Slack notifications](https://github.com/lhajoosten/upkeep-bot/issues/26) remain outside this milestone.
