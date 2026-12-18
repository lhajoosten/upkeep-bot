# Centralized GitHub scheduling

The [Upkeep scheduler](../.github/workflows/upkeep-scheduler.yml) runs weekly on Monday at 05:23 UTC and can also be started manually. Its first rollout is report-only. It uses the approved, digest-pinned release image and runs only on protected `main` in the provider repository.

Register a private GitHub App under the account that owns the consumer repositories. The App needs metadata read, contents write and pull requests write for eventual draft delivery. Workflow updates also require workflows write. Disable webhooks when the App only runs scheduled checks. Install it on the active repositories you intend to maintain.

Store the App's private key as the `UPKEEP_PRIVATE_KEY` Actions repository secret in the provider repository. Existing installations may reuse the `UPKEEP_BOT_PRIVATE_KEY` secret. Set its numeric App ID as the `UPKEEP_APP_ID` repository variable. Grant the App access to a new consumer through its installation settings and reconcile rulesets before enabling publication.

## Repository protection

Use the [branch ruleset reconciliation tool](../scripts/github_rulesets.py) with an authenticated maintainer CLI session to preview the policy:

```sh
python3 scripts/github_rulesets.py --owner lhajoosten --app-id APP_ID
```

Use the reviewed numeric App ID from GitHub App settings and confirm its installation on the active repositories before applying. The tool discovers active owned repositories, requires an active squash-only ruleset on `main` with no bypass, and adds conversation resolution and any missing deletion or non-fast-forward protection to that existing ruleset. It preserves required checks, review settings, and other rulesets. It creates Upkeep rulesets to restrict creation and updates of the entire `upkeep/` namespace to the App, enforce non-force-push history independently of the App's bypass, and prevent deletion of the exact `upkeep/state` receipt branch. Deletion remains available for regular post-merge candidate cleanup. Existing Upkeep rulesets that differ from the expected policy require operator review.

Review the output, then append `--apply` to apply and verify the changes. The script preflights all repositories before writing and compares a repository's live rulesets again before its first mutation. A partial failure leaves earlier successful changes applied. Rerun the preview before retrying.

## Report-only execution

The scheduler enumerates the App installation's repositories with a metadata-only token. It skips archived repositories. For each active consumer, it requests a fresh Contents-read token scoped to only that repository, verifies the scope, checks out `main`, and revokes the token before running Upkeep. The App private key is absent from subprocess environments.

Upkeep performs offline scan, inventory and reusable workflow pin discovery for all enrolled consumers. It also runs dedicated pnpm inventory for tracked root and nested workspace definitions outside configured discovery exclusions, reporting a repository as partial if any workspace has incomplete coverage. Public repositories additionally run online dependency monitoring. Private repositories need operator-reviewed feed routing before online monitoring is enabled. Exit code 4 contributes to the partial-coverage count. All consumer check results, Git diagnostics and registry diagnostics are suppressed. The public workflow log contains only aggregate counts, and the scheduler uploads no consumer artifacts. To inspect an individual repository's detailed report, use the local commands in [inspection](inspection.md) and [monitoring](monitoring.md).

The report-only scheduler has no publication code. Preparation needs an approved resolver image and credential-free offline cache. Workflow pin publication requires explicit approval of the upstream repository tree. The native GitHub publisher supports protected publication receipt storage on the consumer's `upkeep/state` branch with `--persist-state`. Before enabling automatic drafts, implement the scheduled producer and private resolver cache retrieval, verify a hosted replay, and opt each intended target into publication. See [GitHub delivery](github-delivery.md), [workflow pin approvals](workflow-pins.md) and [branch recovery](branch-recovery.md).
