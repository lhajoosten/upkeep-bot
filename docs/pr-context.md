# Preview dependency PR content

Capture the validation report from a trusted preparation run and keep it with the generated patch. The report records the base revision, resolver image, patch SHA-256 and selected updates. Keep both files outside the checkout.

```sh
upkeep prepare --path . --plan /tmp/plan.json --update-group tools \
  --resolver-image "$RESOLVER_IMAGE_ID" --resolver-cache "$OFFLINE_CACHE" \
  --output /tmp/tools.patch --report > /tmp/tools-prepared.json

upkeep render-pr --report /tmp/tools-prepared.json --patch /tmp/tools.patch
```

The preview writes a JSON object with a title and Markdown body. It compares the patch to the digest in the supplied preparation report. The report and patch must come from the same trusted run. A digest detects accidental mismatches and cannot establish who generated a report.

Reviewers see each package, version transition, declaration group, manifest, lockfile, edit scope and policy category. An explicit HTTPS changelog or release-notes link in registry metadata can accompany the update. Missing evidence renders as “Release notes unavailable”. Rendering works offline.

Pass `--template .upkeep/pr-template.json` to use a versioned template. The title accepts `{{summary}}`. The body accepts `{{updates}}` and `{{validation}}`. Unknown placeholders, empty fields and multiline titles fail the preview. Templates perform literal substitution in one pass.

```json
{
  "title": "deps - {{summary}}",
  "body": "## Dependency changes\n\n{{updates}}\n\n## Verification\n\n{{validation}}"
}
```
