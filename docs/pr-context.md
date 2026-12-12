# Preview dependency PR content

Capture the validation report from a trusted preparation run and keep it with the generated patch. The report records the base revision, resolver image, patch SHA-256 and selected updates. Keep both files outside the checkout.

```sh
upkeep prepare --path . --plan /tmp/plan.json --update-group tools \
  --resolver-image "$RESOLVER_IMAGE_ID" --resolver-cache "$OFFLINE_CACHE" \
  --output /tmp/tools.patch --report > /tmp/tools-prepared.json

upkeep render-pr --report /tmp/tools-prepared.json --patch /tmp/tools.patch
```

The preview writes a JSON object with a title and Markdown body. It compares the patch to the digest in the supplied preparation report. The report and patch must come from the same trusted run. A digest detects accidental mismatches and cannot establish who generated a report.

## Default review text

An ordinary update uses a title such as `chore(deps): Update widget from 1.0.0 to 1.1.0`. A named group uses `chore(deps): Update 2 packages in tools`. The count includes each distinct ecosystem and package name once, even when the same package appears in multiple projects. The prefix changes to `fix(deps)` if at least one member matches a rescan check by package, lockfile, baseline and target, with cleared IDs and no overlap between cleared and remaining IDs.

The Markdown body lists each declaration separately, including its ecosystem, manifest, group, lockfile, version transition, update category and edit scope. Each entry suggests a review focus based on the category. For example, a major change prompts the reviewer to check API compatibility and migration steps. An advisory rationale appears only on matching entries. A link to upstream release notes requires explicit HTTPS metadata without credentials, query or fragment. When a preparation report contains no link, the entry says so. A link may be absent upstream or filtered during planning or preparation. A supplied link that fails validation is labeled separately and its contents stay hidden. Upkeep never infers whether a project publishes release notes from a missing link.

Rendering runs offline. The preparation section reports the patch digest match and base revision. It calls out absent scan evidence. The preview does not run CI, resolve packages, fetch links or independently repeat a scan. If the receipt has [advisory evidence](advisories.md), Upkeep appends the reported cleared and remaining IDs, scanner details and unresolved findings even with a custom template. Older receipts may omit the complete findings inventory.

## Match public npm releases offline

For public npm updates, collect evidence on a trusted runner. Choose approved public repositories and changelog paths explicitly. Never build this list from a checkout, package metadata or private feed. Collection reads no project configuration, manifests or registry credentials. Neither planning nor rendering sends requests to GitHub for these links.

```sh
evidence=$(mktemp -d)
upkeep collect-releases --repository npm/node-semver \
  --changelog npm/node-semver/CHANGELOG.md > "$evidence/releases.json"
upkeep plan --github-releases "$evidence/releases.json" --format json > "$evidence/plan.json"
```

Repeat either option for up to 64 sources. For trusted runners with TLS inspection, pass `--ca-bundle /absolute/path/to/runner.pem` to replace the bundled roots for this collection only. The file must be a regular PEM certificate bundle outside the target checkout (1 MiB maximum). Keep proxy settings under operator control. The anonymous GitHub API client uses TLS, disables redirects, reads at most 2 MiB per response, and allows ten seconds per request within a two-minute collection budget. Each repository requests its first 100 releases. For a changelog the collector first finds the last commit affecting that path, then reads the raw file at that exact commit. No embedded link is fetched. Approved paths use ASCII letters, numbers, underscores, dots and hyphens, with no relative path segments. Choose `CHANGELOG.md`, `HISTORY.md`, `History.md` or `changelog.md` at the upstream root or in the npm repository directory. Repeat `--changelog` for alternative names when needed.

HTTP 403, 429, a Retry-After header or an exhausted GitHub quota stops further requests. A partial collection exits 4 and still writes valid JSON. Inspect `rate_limited` and `unavailable`. Wait for the upstream quota to reset before resuming. Pass the previous file with `--cache` and repeat the same approved options to request only missing sources. Write to a **different file** to avoid shell truncation. Cached sources have no automatic expiration. Omit the cache to refresh. Keep the original with its plan outside the target checkout.

```sh
upkeep collect-releases --repository npm/node-semver \
  --cache "$evidence/releases.json" --offline > "$evidence/filtered.json"
```

Offline collection never requests missing sources. It can also import a legacy array of GitHub Releases records, up to 100 per approved repository. Empty pages cannot be identified in a legacy array. Use the resulting snapshot or a legacy array with `plan` or `monitor` via `--github-releases`. The 8 MiB file limit applies. For fully offline planning supply recorded registry metadata via `--stdin` as well. Private feeds never match this evidence.

A registry-supplied valid changelog URL takes precedence. Otherwise the target version must identify the approved GitHub repository through HTTPS, Git-prefixed HTTPS or the exact legacy metadata spelling `git://github.com/owner/repo.git`. That last form identifies a repository only. Upkeep never opens a Git transport.

The matcher prefers a single published stable tag such as `1.2.3`, `v1.2.3` or `package@1.2.3`. With no matching release, it tries one exact heading in `CHANGELOG.md`, then one unambiguous alternative file. Only package-qualified tags and headings qualify for repository members and the file must match the declared directory. Ambiguous results remain empty by default.

Headings may use one to three hashes or a Setext underline. Examples include `## [1.2.3] - 2026-01-31`, `1.2.3 / 2026-01-31` with an underline, and `### v1.2.3 (January 31, 2026)`. Linked headings must name a canonical release or compare URL in the approved repository ending in the exact version. Duplicate headings, arbitrary Markdown links and prose do not qualify. Upkeep constructs a commit-pinned file URL with a numeric line anchor from the observed heading. Version 1 snapshots can include a `lines` array of one-based positions alongside `entries`. Upgrade readers before collecting new snapshots. Old snapshots without positions retain whole-file links.

Collection stores up to 512 qualifying headings per file. It counts rejected published tags and unsupported numeric headings per source in `rejected`. These counts describe the source records, separately from absent metadata or links omitted for PR length.

A match establishes a reference within trusted evidence. It does not authenticate the snapshot, establish package ownership, check the entire Markdown grammar or guarantee that release text is present.

### Optional Foundry link selection

When multiple verified candidates remain for a missing public npm link, trusted runners can opt in during `plan` or `monitor`. Use a protected Foundry resource and deployment with JSON output and low reasoning effort. Inference may incur charges. Use an identity with inference access and the [runner trust settings](#restricted-runners).

```sh
set +x
token=$(az account get-access-token --resource https://cognitiveservices.azure.com/ --query accessToken -o tsv)
UPKEEP_FOUNDRY_TOKEN="$token" upkeep plan --format json \
  --github-releases "$evidence/releases.json" --ai-release-links \
  --foundry-resource "$FOUNDRY_RESOURCE" --foundry-deployment "$FOUNDRY_DEPLOYMENT" \
  > "$evidence/plan.json"
unset token
```

At most one request covers up to 16 distinct package and target pairs. Upkeep skips private feeds, policy skips, existing links and updates with fewer than two verified choices. No eligible gaps means no request. The model sees only ordered groups of link categories and flags for package qualification, version prefix and line anchors. It receives no names, versions, URLs, paths or source text. It can select a position in each group or abstain. Rust validates all positions before applying any selection and supplies the URLs locally. Missing credentials, an unavailable service or an invalid answer leave deterministic links intact. Save and reuse the resulting plan for retries. Omit the three Foundry options for offline matching.

## Large Azure groups

Use `azure-preview` to see the exact Azure description. When the default group body exceeds 4,000 UTF-16 units, Azure groups entries by ecosystem, manifest, lockfile, declaration group and edit scope. Each package keeps its baseline and target. A shared update category appears once in the group heading. Mixed categories stay on each row. When shortening “Release notes” to “Notes” makes every link fit, the renderer uses the shorter label. The renderer reserves space for the patch digest and advisory evidence before adding complete release links. It counts updates with no supplied link, rejected links and links omitted for length separately. If 28 of 30 updates have no link in the report, only the two supplied links can appear, regardless of available space. The [advisory findings limit](advisories.md) still applies.

Use `render-pr` to inspect the full list of available release links offline. If the compact description still exceeds the Azure limit, reduce the update group or supply a shorter template. Azure rejects oversized custom descriptions before contacting the service.

## Custom templates and retries

Pass `--template .upkeep/pr-template.json` to use a versioned template. The title accepts `{{summary}}` without a default prefix. For a named group this remains `Update dependency group tools`, without a package count. The body accepts `{{updates}}` and `{{validation}}`. Unknown placeholders, empty fields and multiline titles fail the preview. Templates perform literal substitution in one pass.

Keep the CLI image digest and template with each trusted preparation run. When retrying an existing PR, use the same release and template to reproduce its original review text. Updated defaults or changed placeholder output can cause providers that verify exact PR content to stop for manual review. Inspect the existing PR before attempting another publication.

```json
{
  "title": "deps - {{summary}}",
  "body": "## Dependency changes\n\n{{updates}}\n\n## Verification\n\n{{validation}}"
}
```

## Optional Foundry review question

Rust generates the title, dependency table, release links and security evidence offline. To append one suggested regression test question, use a separate trusted job with an Azure OpenAI deployment in Microsoft Foundry. Inference can incur charges. The identity needs inference access such as Cognitive Services OpenAI User on the selected resource. Keep the resource and deployment names in protected settings. Never take them from a pull request.

With a signed-in Azure CLI or a federated Azure CLI task, disable shell tracing and run the following in a private artifact directory outside the checkout. The report and patch must come from the same trusted preparation run.

```sh
set -eu
set +x
umask 077
token=$(az account get-access-token --resource https://cognitiveservices.azure.com/ --query accessToken -o tsv)
UPKEEP_FOUNDRY_TOKEN="$token" upkeep suggest-pr \
  --resource "$FOUNDRY_RESOURCE" --deployment "$FOUNDRY_DEPLOYMENT" \
  --effort low --report prepared.json --patch update.patch > review.json
unset token
upkeep render-pr --report prepared.json --patch update.patch --review-note review.json
```

Use the bare Azure resource name and the deployment name. The client calls the Azure OpenAI v1 chat completions endpoint with a 20-second timeout, no redirects and a 768-token completion budget. The default effort is `low`. Other accepted values are `minimal`, `medium`, `high` and `xhigh`. Check model support before use.

Only aggregate counts of updates, major/minor/patch changes, lockfile-only edits and a scan-presence flag enter the prompt. No package names, source files, paths or findings are sent. If the token is absent, inference fails or output fails validation, the question is null and rendering retains its defaults. The shell example stops if Azure CLI sign-in fails. Omit the note to proceed offline.

Review the question for relevance and accuracy. The text filter limits syntax and cannot verify meaning. Retain the approved note with the patch and reuse the exact same file for retries. Pass `--review-note review.json` to individual preview and publish commands. A mismatched digest fails validation. An oversized Azure description drops the optional question first. Fixed batch runs do not consume notes.

### Restricted runners

The Foundry client uses the runner's standard HTTPS proxy settings. Only use proxy settings controlled by the operator. On runners with TLS inspection, set `UPKEEP_FOUNDRY_CA_BUNDLE` to an absolute path to a trusted regular PEM file outside the checkout (maximum 1 MiB). This replaces the bundled trust roots for Foundry requests only. Keep TLS verification enabled and never accept a repository-supplied certificate. Leave the variable unset for the built-in public roots.

If the question is null, check stderr. A transport failure points to connectivity, proxy settings or TLS trust. For HTTP 401 check the Entra token audience and expiry. For HTTP 403 check the permitted network and inference role. For HTTP 429 check deployment capacity. The CLI omits response bodies and credentials from these diagnostics. Keep using the original review text when a suggestion is unavailable.
