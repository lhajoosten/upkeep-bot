# Preview one CI dependency pin

Run `upkeep workflow-pins` in a consumer checkout. It inventories remote reusable workflows referenced by GitHub job-level `uses` in top-level `.github/workflows/*.yml` and `*.yaml` files. Step actions and shell commands are outside this inventory. Repeat `--azure` for each Azure pipeline file to include.

```sh
upkeep workflow-pins --path . --azure examples/azure-pipelines/monitor.yml
```

The report shows each input SHA-256, source host, repository, upstream YAML path, line and full commit. An Azure pipeline may use a GitHub template. For Azure resources, the repository alias must identify a single literal template path through `extends`, stages, jobs, steps or variables. Discovery inspects nested collections, including deployment strategies. Conditional mapping keys such as `${{ if ... }}` or `${{ each ... }}`, dynamic template insertions, local includes, unsupported template contexts and unresolved aliases leave the inventory incomplete and block previews. Supported resource types are `github` with `owner/repo` and `git` with `Project/Repo`. Only same-organization Azure Repos resources are supported. Any `endpoint` on a `type: git` resource blocks previews, even when empty or computed, because a service connection can select another organization. GitHub resources may specify a service connection. The command does not expand templates or evaluate expressions.

Floating pins, local calls and unsupported references produce a partial report with exit 4. Malformed YAML, duplicate keys, aliases with ambiguous edit locations, unsafe paths and unreadable files prevent an edit. The parser limits depth, events and aliases. Discovery inspects up to 1,024 GitHub workflow directory entries, 128 input files, 1 MiB per file, 8 MiB total and 256 references per file. Use portable paths made of letters, digits, dots, underscores and hyphens. Symlinked files and subdirectories are unsupported.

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

The preview contains one zero-based byte offset, the exact old and new strings, and the SHA-256 of the resulting YAML. It replaces only the full commit and an optional matching adjacent `# v1.2.3` annotation. A stale version annotation stops planning. Other comments, quotes and line endings remain intact. The report excludes unrelated YAML text. No file is written, workflow executed or PR created. Delivery, maintenance of existing PRs and multiple-reference upgrades remain outside this command.
