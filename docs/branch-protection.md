# GitHub branch protection

Upkeep maintains branch protection for the repositories that consume its release and automation workflows. GitHub does not provide a native default-branch protection rule for personal accounts, so this repository stores the reviewed policy in [`scripts/branch_protection.json`](../scripts/branch_protection.json) and applies it with [`scripts/branch_protection.py`](../scripts/branch_protection.py).

## Preview and apply

Use a GitHub CLI session with administrator access to every target repository. The default command only reads settings and prints the full request bodies:

```sh
python3 scripts/branch_protection.py
```

Review the complete output before applying it:

```sh
python3 scripts/branch_protection.py --apply
```

The tool preflights every repository before the first write, preserves the live required check names and exact app IDs, turns on up-to-date checks when checks exist, and carries forward stricter review requirements and existing branch restrictions. GitHub GET identity objects are converted to PUT names (`login` for users and `slug` for teams/apps) in push restrictions, dismissal restrictions and bypass allowances. Link fields are dropped; invalid or unsupported identity data stops the run before any writes. It retains branch creation, linear-history, lock, fork-sync and repository restrictions; GitHub's separate required-signatures setting is not changed. It also sets `delete_branch_on_merge: true` using a narrow repository PATCH and verifies the readback. It then reads each updated protection back and compares the owned fields. If a write fails midway, earlier repositories may already be updated; rerun the dry run to inspect current state before retrying.

The policy targets immutable releases for all seven repositories. `--apply` enables this setting together with branch protection and auto-delete-on-merge. Enabling it affects future releases only; already-published releases remain as they are. Current readback:

| Repository | Immutable releases |
| --- | --- |
| `lint-gate` | Enabled |
| `review-bot` | Enabled |
| `rolling-release` (alias `release-log`) | Enabled |
| `kube-lab` | Enabled |
| `upkeep-bot` | Enabled |
| `lucjoosten.nl` | Enabled |
| `release-log-sandbox` | Enabled |

The canonical `rolling-release` name and the `release-log` rename redirect resolve to stable repository ID `1449550207`. The settings were applied and verified for all seven repositories: immutable releases are enabled, and auto-delete-on-merge is enabled.

The reviewed upkeep-bot publisher path calls Release Log's reusable writer with `write: true`; the pinned writer creates a draft, uploads its asset, then publishes. Its tests cover that order and draft-preserving retries. Upkeep-bot's container release workflow publishes GHCR images and does not attach assets to GitHub Releases. Publishers managed by this policy must stage all assets on a draft and publish only after uploads complete. GitHub recommends this order and documents that immutable-release enforcement only applies to future releases: [GitHub API](https://docs.github.com/en/rest/repos/repos), [release immutability behavior](https://docs.github.com/en/code-security/how-tos/secure-your-supply-chain/establish-provenance-and-integrity/prevent-release-changes), [release management](https://docs.github.com/en/repositories/releasing-projects-on-github/managing-releases-in-a-repository).

The policy requires pull requests, zero approvals unless a repository already requires more, conversation resolution, admin enforcement, and blocks force pushes and branch deletion. Existing check requirements remain authoritative for protected branches. The `rolling-release` repository accepts `release-log` as its explicit alias; the tool validates both against the same repository ID before using the canonical slug.

## Add a repository

For an immediate one-repository preview, pass an explicit owner/name and each required check with its GitHub App ID:

```sh
python3 scripts/branch_protection.py \
  --repo lhajoosten/new-repository \
  --check 'quality=15368' \
  --check 'tests=15368'
```

After reviewing the printed request, apply branch protection, auto-delete-on-merge, and immutable releases to that new repository with:

```sh
python3 scripts/branch_protection.py \
  --repo lhajoosten/new-repository \
  --check 'quality=15368' \
  --check 'tests=15368' \
  --apply
```

For a repository with no CI checks yet, state that explicitly:

```sh
python3 scripts/branch_protection.py --repo lhajoosten/new-repository --no-checks
```

For a repository with no CI checks, append `--apply` after reviewing its preview to apply PR protection, auto-delete-on-merge, and immutable releases.

To make a repository part of the recurring shared policy, add its canonical `repository` name and `checks` array to `scripts/branch_protection.json`. Add `aliases` only for known GitHub rename redirects; the tool checks that each configured name resolves to the same repository ID. Check contexts and app IDs must come from the repository's required-status-check configuration, not merely from check runs observed on a commit.

The one-repository CLI applies immutable releases with `--apply`; there is no separate readiness flag. Every publisher operated under this policy must create draft releases, upload all assets while draft, then publish, and must not edit published assets or move/delete their tags. GitHub immutable-release enforcement applies only to future releases, not those already published.

## Tests

Run the offline policy and mocked `--apply` readback tests with:

```sh
python3 -B -m unittest discover -s scripts -p 'test_branch_protection.py'
```

The offline tests simulate GitHub's wrapped boolean fields and resource links, preserve existing user/team/app restrictions, verify the narrow auto-delete PATCH, and exercise immutable-release application and readback for explicit repositories. They do not write to GitHub.
