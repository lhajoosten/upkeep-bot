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

An ordinary update uses a title such as `chore(deps): Update widget from 1.0.0 to 1.1.0`. A named group uses `chore(deps): Update dependency group tools`. The prefix changes to `fix(deps)` if at least one member matches a rescan check by package, lockfile, baseline and target, with cleared IDs and no overlap between cleared and remaining IDs.

The Markdown body lists each declaration separately, including its ecosystem, manifest, group, lockfile, version transition, update category and edit scope. Each entry suggests a review focus based on the category. For example, a major change prompts the reviewer to check API compatibility and migration steps. An advisory rationale appears only on matching entries. A link to upstream release notes requires explicit HTTPS metadata without credentials, query or fragment. Otherwise the entry displays “Release notes unavailable”.

Rendering runs offline. The preparation section reports the patch digest match and base revision. It calls out absent scan evidence. The preview does not run CI, resolve packages, fetch links or independently repeat a scan. If the receipt has [advisory evidence](advisories.md), Upkeep appends the reported cleared and remaining IDs, scanner details and unresolved findings even with a custom template. Older receipts may omit the complete findings inventory.

## Large Azure groups

Use `azure-preview` to see the exact Azure description. When the default group body exceeds 4,000 UTF-16 units, Azure groups entries by ecosystem, manifest, lockfile, declaration group and edit scope. Each package keeps its baseline, target and category. The renderer reserves space for the patch digest and advisory evidence before adding complete release links. It reports links omitted for length separately from unavailable links. The [advisory findings limit](advisories.md) still applies.

Use `render-pr` to inspect the full list of available release links offline. If the compact description still exceeds the Azure limit, reduce the update group or supply a shorter template. Azure rejects oversized custom descriptions before contacting the service.

## Custom templates and retries

Pass `--template .upkeep/pr-template.json` to use a versioned template. The title accepts `{{summary}}` without a default prefix. The body accepts `{{updates}}` and `{{validation}}`. Unknown placeholders, empty fields and multiline titles fail the preview. Templates perform literal substitution in one pass.

Keep the CLI image digest and template with each trusted preparation run. When retrying an existing PR, use the same release and template to reproduce its original review text. Updated defaults or changed placeholder output can cause providers that verify exact PR content to stop for manual review. Inspect the existing PR before attempting another publication.

```json
{
  "title": "deps - {{summary}}",
  "body": "## Dependency changes\n\n{{updates}}\n\n## Verification\n\n{{validation}}"
}
```
