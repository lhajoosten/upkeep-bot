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

The tool preflights every repository before the first write, preserves the live required check names and exact app IDs, turns on up-to-date checks when checks exist, and carries forward stricter review requirements and existing branch restrictions. It retains branch creation, linear-history, lock, fork-sync and repository restrictions; GitHub's separate required-signatures setting is not changed. It then reads each updated protection back and compares the owned fields. If a write fails midway, earlier repositories may already be updated; rerun the dry run to inspect current state before retrying.

The policy requires pull requests, zero approvals unless a repository already requires more, conversation resolution, admin enforcement, and blocks force pushes and branch deletion. Existing check requirements remain authoritative for protected branches. The `release-log` repository is recorded by its planned canonical name `rolling-release`, with `release-log` as the accepted alias during and after rename. The rename is a separate operation and is not performed by this tool.

## Add a repository

For an immediate one-repository preview, pass an explicit owner/name and each required check with its GitHub App ID:

```sh
python3 scripts/branch_protection.py \
  --repo lhajoosten/new-repository \
  --check 'quality=15368' \
  --check 'tests=15368'
```

For a repository with no CI checks yet, state that explicitly:

```sh
python3 scripts/branch_protection.py --repo lhajoosten/new-repository --no-checks
```

To make a repository part of the recurring shared policy, add its canonical `repository` name and `checks` array to `scripts/branch_protection.json`. Add `aliases` only for known GitHub rename redirects; the tool checks that each configured name resolves to the same repository ID. Check contexts and app IDs must come from the repository's required-status-check configuration, not merely from check runs observed on a commit.

## Tests

Run the offline policy and mocked `--apply` readback tests with:

```sh
python3 -B -m unittest discover -s scripts -p 'test_branch_protection.py'
```

The apply test simulates GitHub's wrapped boolean fields and resource links and verifies that user, team and app restrictions survive the PUT and readback. It does not write to GitHub.
