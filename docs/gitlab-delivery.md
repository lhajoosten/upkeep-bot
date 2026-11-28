# GitLab.com delivery preview

GitLab.com delivery supports offline preview and read-only inspection. Publication is not implemented.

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
