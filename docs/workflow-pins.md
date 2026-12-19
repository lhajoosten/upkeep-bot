# Preview and publish CI dependency pins

Run `upkeep workflow-pins` in a consumer checkout. It inventories remote reusable workflows referenced by GitHub job-level `uses` in top-level `.github/workflows/*.yml` and `*.yaml` files. Step actions and shell commands are outside this inventory. Repeat `--azure` for each Azure pipeline file to include.

```sh
upkeep workflow-pins --path . --azure examples/azure-pipelines/monitor.yml
```

The report shows each input SHA-256, source host, repository, upstream YAML path, line and full commit. An Azure pipeline may use a GitHub template. For Azure resources, the repository alias must identify a single literal template path through `extends`, stages, jobs, steps or variables. Discovery inspects nested collections, including deployment strategies. Conditional mapping keys such as `${{ if ... }}` or `${{ each ... }}`, dynamic template insertions, local includes, unsupported template contexts and unresolved aliases leave the inventory incomplete and block previews. Supported resource types are `github` with `owner/repo` and `git` with `Project/Repo`. Only same-organization Azure Repos resources are supported. Any `endpoint` on a `type: git` resource blocks previews, even when empty or computed, because a service connection can select another organization. GitHub resources may specify a service connection. The command does not expand templates or evaluate expressions.

Floating pins and unsupported references produce a partial report with exit 4. A literal GitHub same-repository reusable call to an existing regular workflow file is reported as `local`, bound to the consumer revision, with no external version or publication candidate. Missing, unsafe or ambiguous local calls remain partial. Malformed YAML, duplicate keys, aliases with ambiguous edit locations, unsafe paths and unreadable files prevent an edit. The parser limits depth, events and aliases. Discovery inspects up to 1,024 GitHub workflow directory entries, 128 input files, 1 MiB per file, 8 MiB total and 256 references per file. Use portable paths made of letters, digits, dots, underscores and hyphens. Symlinked files and subdirectories are unsupported.

## Supply reviewed evidence

Use an isolated, trusted runner at the current default-branch commit. Confirm the consumer identity independently. Allowlist the source repository and upstream file. From trusted release records, verify the current version and commit. Require an immutable, published stable GitHub release or a reviewed Azure release manifest. Resolve the release to a commit and verify that it contains the intended upstream file. Hash that file at this commit and the unmodified consumer YAML at the reviewed base. Keep this evidence outside the checkout in a regular JSON file up to 64 KiB.

The following example illustrates the schema. The hashes are placeholders. Use the actual runner-verified evidence for a preview.

```json
{
  "schema_version": 1,
  "repository": "org/consumer",
  "base_revision": "1111111111111111111111111111111111111111",
  "file": ".github/workflows/release.yml",
  "input_sha256": "2222222222222222222222222222222222222222222222222222222222222222",
  "source": {
    "host": "github",
    "repository": "org/tool",
    "path": ".github/workflows/build.yml"
  },
  "current_commit": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
  "current_version": "1.2.3",
  "target_commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "target_version": "1.2.4",
  "target_file_sha256": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
  "release": {
    "kind": "github",
    "immutable": true,
    "draft": false,
    "prerelease": false,
    "tree": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
    "tag_name": "v1.2.4",
    "resolved_commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "html_url": "https://github.com/org/tool/releases/tag/v1.2.4"
  },
  "repository_approval": {
    "repository_url": "https://github.com/org/tool",
    "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "tree": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
    "approved": true
  }
}
```

For Azure Repos use `"host": "azure_repos"`, the project/repository name and the exact template path from inventory. Supply the reviewed manifest digest and verified release fields in `release`.

```json
{
  "kind": "azure_manifest",
  "organization": "company",
  "reviewed": true,
  "tree": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
  "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "version": "1.2.4",
  "manifest_sha256": "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"
}
```

### Full repository approval

Every preview requires explicit approval of the complete target repository tree. The inventory reports `requires_repository_approval: true` without requiring evidence. A GitHub reusable workflow can invoke same-repository actions or use `job.workflow_sha` to check out scripts. An Azure template can check out its repository alias and execute other files. Those files may change while the workflow or template digest remains identical. This requirement applies to GitHub jobs and Azure pipelines on both supported hosts, including callers without a visible checkout.

Have the trusted runner resolve the exact target commit in the approved repository and record its full Git root tree object ID in `release.tree` for either release kind. In an independently verified clone, `git rev-parse "$target_commit^{tree}"` prints this ID. Require a separate review of the complete repository state at that revision, including scripts, nested templates and code reached with privileged credentials. Only after approval, include the top-level `repository_approval` object in the trusted evidence. For an Azure Repos source use the following format. Keep this approval under the runner's control. Never generate approval automatically by copying release fields.

```json
{
  "repository_url": "https://dev.azure.com/company/Project/_git/tool",
  "commit": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
  "tree": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
  "approved": true
}
```

For GitHub sources use the exact canonical URL such as `https://github.com/org/tool`. The repository URL, target commit and 40-character Git tree ID must match the source and release evidence. Missing, denied or mismatched approval stops the preview with exit 4. Every successful preview reports `approved_tree`. Regenerate older file-only evidence with a verified release tree and explicit approval before requesting a preview.

### Run the dry run

```sh
upkeep workflow-pins --path . --repository org/consumer \
  --evidence /trusted/pin-evidence.json
```

For Azure templates include the same `--azure` options as discovery. Upkeep requires an exact match to the checkout HEAD, file digest, current commit and one upstream reference in the selected file. It checks the provider-specific release fields and requires a newer stable semantic version. The runner is responsible for authenticating the evidence and ensuring the checkout matches the intended remote repository and branch. This offline command cannot independently validate signatures, provider claims or remote state.

The preview contains one zero-based byte offset, the exact old and new strings, and the SHA-256 of the resulting YAML. It replaces only the full commit and an optional matching adjacent `# v1.2.3` annotation. A stale version annotation stops planning. Other comments, quotes and line endings remain intact. The report excludes unrelated YAML text. Without `--publish-github`, the command writes no files, executes no workflows and makes no network requests.

## Group multiple GitHub workflow calls

For consumers referencing several reusable workflows in one upstream repository at the same release, supply a version 2 evidence document outside the checkout. Each `members` entry contains a version 1 `evidence` object as above, an explicit `call_count` for the consumer file and upstream workflow path, and the trusted UTF-8 `current_workflow` and `target_workflow` contents fetched at their exact released commits. The runner must verify both source blobs before constructing the evidence. The target contents must also match `target_file_sha256`. The group evidence limit is 2 MiB.

Every member must share the same consumer revision, upstream repository, current and target releases, and approved target tree. Every GitHub reusable call from that upstream in the consumer inventory must be mapped, including repeated calls in one file. Mixed releases, extra or missing calls, duplicate mappings and changed `workflow_call` interfaces stop the whole group. The conservative interface comparison includes inputs, secrets, outputs and their declarations. Changes to these declarations require manual compatibility review.

A group preview lists the byte-exact edits in `members` and the resulting file SHA-256 values in `files`. `result_sha256` hashes the compact JSON object of those path-to-digest entries in sorted path order. Edits are applied from the last offset in each file to the first, preserving original offsets. The existing authorization schema binds the complete evidence and result digests. The writer verifies every original remote blob and the complete final tree, then creates one commit, one reserved ref and one draft for the entire group. The single-pin evidence, preview, branch key and receipt identity remain compatible. Existing proposals from the same upstream release share that identity and must be reconciled or reviewed before another proposal can be created.

## Authorize a GitHub draft

This opt-in path supports a GitHub consumer repository containing a reusable workflow or an explicitly selected Azure pipeline. The upstream release may come from either supported source host. For a same-organization Azure resource, the runner must verify that the pipeline runs in the approved Azure organization. Publishing to Azure Repos remains unsupported. Grouped publication supports GitHub reusable workflow calls.

Review the offline preview and the upstream repository tree before granting the writer access. In a separate runner-controlled directory outside the checkout, create a regular authorization file of at most 64 KiB. Replace both hashes below with the exact `preview.evidence_sha256` and `preview.result_sha256` from the reviewed run. Even a formatting change to the evidence file requires new authorization.

```json
{
  "target": {
    "owner": "org",
    "repository": "consumer",
    "repository_id": 7,
    "app_id": 13,
    "bot_id": 11,
    "branch": "main",
    "rollout": { "mode": "publish" }
  },
  "evidence_sha256": "3333333333333333333333333333333333333333333333333333333333333333",
  "result_sha256": "4444444444444444444444444444444444444444444444444444444444444444"
}
```

Omit `rollout` or switch its mode to `report_only` to pause. Package-specific group or ecosystem scopes exclude workflow pins. The report then contains `observation.outcome` set to `deferred` with a reason, without contacting GitHub. GitHub capacity limits remain unsupported.

Use a protected runner with the [GitHub App installation settings](github-delivery.md) for the consumer repository. Set `UPKEEP_GITHUB_REPOSITORY_ID`, `UPKEEP_GITHUB_TARGET_REF`, `UPKEEP_GITHUB_APP_ID` and `UPKEEP_GITHUB_BOT_ID` independently from trusted runner settings. Inject a single-repository installation token as `UPKEEP_GITHUB_TOKEN` with Contents and Pull requests write permissions. Changes under `.github/workflows` also require Workflows write permission. Keep the token out of the checkout and untrusted jobs. Evaluate branch-triggered jobs and secrets before publishing. Creating a branch or draft may start consumer CI.

```sh
upkeep workflow-pins --path . --repository org/consumer \
  --evidence /trusted/pin-evidence.json \
  --publish-github /trusted/pin-authorization.json
```

Repeat any `--azure` arguments from the preview. The writer recomputes the edit and verifies both digests, repository identity, token scope, current default branch, base commit and all original remote Git blobs before writing. It verifies the complete resulting tree and single-parent commit. It never pushes to the default branch, changes an existing ref or merges a PR. The draft includes the release link, old and new commits, approved tree and review digests.

The branch key uses the source repository URL and current pinned commit within the consumer. Competing proposed upgrades from that same pin share a create-only ref even if the base changes. The writer checks all PR states for that ref. An identical active draft returns `existing`. A lost creation response can return `reconciled` after verification. An intentional closure, human edit, occupied branch, stale input or ambiguous state stops delivery. Inspect the branch and PR before retrying. Different starting pins have separate identities. Automatic refresh and replacement of a dismissed proposal are unsupported.

For scheduled GitHub publication, add `--persist-state` to store the pending intent and verified review on the protected consumer `upkeep/state` branch. See [durable publication state](github-delivery.md#durable-publication-state) for required rules, recovery and the mutually exclusive manual receipt flags.

Store the successful JSON output outside the checkout in a protected runner directory. On subsequent runs pass `--prior-publication /trusted/previous.json` for the same tool and consumer. This lets the writer check the recorded PR number and exact source head even after a ref disappears. A dismissed draft can then return `deferred` with reason `closed_review` instead of a conflict. Preserve the previous record if a run fails or has no `observation.review`.

For resumable publication on Unix, first append `--stage-branch /trusted/fresh-receipt.json`. After a `staged` outcome, repeat with `--resume-branch /trusted/fresh-receipt.json` instead. Keep the receipt and its adjacent claim file together in a protected directory outside the checkout. The writer verifies the exact staged head before claiming the receipt for one PR submission. An orphaned branch without a durable receipt requires manual investigation. GitHub cannot atomically combine ref checks and PR submission. Always review the final diff and run consumer checks. Use `--replay-port` only with a trusted loopback test fixture. It sends file contents without credentials.
