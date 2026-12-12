# GitLab.com delivery

GitLab.com delivery supports offline preview, read-only inspection, and explicit create-only draft merge request publication.

Store an operator-reviewed target descriptor, for example `.upkeep/gitlab.json`:

```json
{"project_id":123,"project_path":"group/subgroup/project","bot_id":456,"branch":"main"}
```

`project_id` and `bot_id` are the numeric project and expected merge request author IDs. The project path is case-sensitive. Use trusted preparation artifacts and a checkout containing the recorded base commit:

```sh
upkeep gitlab-preview --target .upkeep/gitlab.json --report prepared.json --patch update.patch
```

The command checks base blobs, applies the patch to an isolated temporary Git index, and compares the result with the report before any remote request. It rejects file additions, deletions, renames, and mode changes. It does not modify the checkout or independently resolve dependency versions. The candidate-specific source branch incorporates the target, logical update, base commit, and patch digest.

Add `--inspect` and supply `UPKEEP_GITLAB_TOKEN` with read access to inspect GitLab.com. The adapter uses the fixed HTTPS GitLab.com API, disables redirects and proxies, bounds request time and response size, and rejects paginated results. It verifies the exact numeric project ID and path, target base head, branch names, source and target project IDs, merge request author and head, then rechecks the merge request and both branches. Forked or conflicting merge requests and moving refs fail closed. GitLab's [branch](https://docs.gitlab.com/api/branches/) and [merge request](https://docs.gitlab.com/api/merge_requests/) endpoints provide these observations.

Inspection does not prove source branch ownership or patch contents and cannot authorize publication. Changes may occur after inspection. `--replay-port` uses a credential-free loopback fixture and is not a production authorization mechanism. No GitLab writes are made by this command.


## Publishing a draft

Publication defaults to report-only. To opt in for npm updates, add `"rollout":{"mode":"publish","ecosystems":["npm"]}` to the target descriptor. Optional `groups` restrict publication to matching named update groups, and every member of a group must match the ecosystem scope. Unsupported `max_active_prs` is rejected, including zero. Changing rollout settings does not change the candidate source branch.

A trusted Unix runner can invoke `upkeep gitlab-publish` with the same target, report, patch, and checkout arguments. Deferred candidates do not publish. Supply a project access token in `UPKEEP_GITLAB_TOKEN`; the runner must ensure that token is scoped to the intended project and has the necessary repository and API permissions. The runner must also set `UPKEEP_GITLAB_PROJECT_ID` and `UPKEEP_GITLAB_TOKEN_PROJECT_ID` to the target numeric project ID, `UPKEEP_GITLAB_TARGET_REF` to the full base ref (for example `refs/heads/main`), `UPKEEP_GITLAB_BOT_ID` to the expected author ID, and `UPKEEP_GITLAB_TOKEN_KIND` to `project`. These variables are runner attestations, not proof that GitLab issued a project-scoped token. The API confirms the authenticated user and project identities.

Publication fetches the target branch shallowly from fixed GitLab.com HTTPS into a temporary repository, verifies its exact base commit, and constructs one deterministic commit with the verified file content and original modes. Git runs without inherited configuration, hooks, proxies, prompts, or redirects; the token is passed through a private askpass environment, not command arguments or URLs. Git HTTP aborts after 15 seconds of low transfer speed; each Git subprocess has a 30-second deadline and a 1 MiB output limit. Timeout cleanup uses a Unix process group and `/bin/kill`. The API has a separate 15-second request deadline.

The source branch is created with an explicit empty Git lease. Only the positive new-branch result permits creation of a draft merge request. In default one-step mode, an occupied source without an independently verified draft is an error, including when its commit happens to match. Existing merge requests must match the bot, project, base, source, title, description, draft state and exact deterministic commit; closed and merged requests are not reopened. The base and source are rechecked. This is create-only: no existing branch is updated and no merge request is modified.

A network error can leave an orphaned source branch or an ambiguous merge request. A retry can recognize an independently verified existing draft, but it will fail closed on an orphan. Investigate and clean up such state through the project's normal reviewed process before retrying. There is no automatic deletion or forced update. Changes between checks remain possible; failure after branch creation can leave the source branch behind.

`--replay-port` and `--replay-git` together use credential-free loopback HTTP and a local Git repository for tests; they are not production authorization mechanisms. No live GitLab writes are made during replay.

For a recoverable handoff between branch creation and submission, use [two-step publication](branch-recovery.md) with a protected runner receipt.

Use [prior publication evidence](branch-recovery.md#carry-a-previous-review-across-changed-candidates) with `--prior-publication` to defer changed candidates while a bot draft is open and honor closure of the same proposed versions after rebasing.
