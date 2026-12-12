# Reviewing runtime image updates

Use `upkeep dockerfile-edit` when you know the exact installed pin and have approved a replacement. The command reads at most 1 MiB of UTF-8 from stdin and writes the edited Dockerfile to stdout. Exit 5 means there was no unambiguous supported edit or an I/O failure. Write to a new file to avoid truncating the input.

```bash
upkeep dockerfile-edit --from "$old_image" --to "$new_image" < Dockerfile > Dockerfile.next
```

Both image references need a tag and lowercase SHA-256 digest in the same repository. Look up both digests in the trusted registry and select the intended platform. Check that the selected stage feeds the deployed image. Updating the builder alone may leave the runtime unchanged.

For an explicit package override, supply the whole assignment. This example uses a Debian OpenSSL override from an isolated test.

```bash
upkeep dockerfile-edit --from 'OPENSSL_VERSION=3.0.17-1~deb12u2' \
  --to 'OPENSSL_VERSION=3.0.22-1~deb12u2' < Dockerfile > Dockerfile.next
```

The editor accepts a unique literal FROM or image ARG used in a FROM, and constrained package pins or version arguments in simple package installation instructions. For an image ARG edit, only one FROM image may contain a variable and it must be a direct reference. Complex shell expressions, multiline package instructions and heredocs are unsupported. It does not choose versions, establish that a pin is newer, check registry provenance, execute build steps, regenerate artifacts, scan images or publish PRs.

## Release checks

1. Identify whether the affected library comes from the base image, an explicit installation or a copied artifact. Check vendor security fixes against the distribution, architecture and installed build. An upstream version alone can miss distribution backports.
2. Build only an approved Dockerfile in an isolated disposable runner. Keep secrets and the host Docker socket away from untrusted builds. Verify downloaded package hashes before installation.
3. Scan the before and after **final images** with the same scanner and database snapshot. Compare package, location and advisory identity. Record remaining and new findings, including the base OS. A scanner match alone cannot prove application reachability.
4. For nginx, check `nginx -t`, an HTTP response and graceful shutdown as the runtime user. Run application tests with the same overrides as deployment. An external build argument can supersede an ARG default.
5. Review the diff, evidence, platform and immutable image digest before promotion. Retain the previous digest for rollback.

## Prepare a runtime draft for Azure Repos

Use a native CLI and Git on a trusted Linux runner. This path supports the root `Dockerfile`, a single explicit edit, `linux/amd64`, and full Trivy schema 2 container image reports with one OS package result. Multiple package architectures, extra language results, and scanner summary exports are unsupported. The operator owns the builds, registry verification, scanner and database provenance, smoke tests and risk decision. Upkeep never runs Docker or repository commands in this flow.

For reports with `AnalyzedBy: rpm`, Upkeep verifies the [Trivy RPM inventory ID](https://github.com/aquasecurity/trivy/blob/v0.77.0/pkg/fanal/analyzer/pkg/rpm/rpm.go#L171-L177) separately from the [installed version](https://github.com/aquasecurity/trivy/blob/v0.77.0/pkg/scan/utils/utils.go#L19-L27). For example, an AlmaLinux package with ID `openssl-libs@3.5.9-1.el9_9.x86_64` and epoch 1 must match a finding with that exact `PkgID` and `InstalledVersion` equal to `1:3.5.9-1.el9_9`. The supported RPM architectures are `x86_64`, `noarch` and the empty architecture Trivy reports as `None` on records such as `gpg-pubkey`.

Build from a clean checkout of the exact approved commit, then repeat with just the reviewed patch. Select the same final stage, build arguments and platform. Keep build credentials out of both images and run each image in an isolated environment. Save each final image with `docker save` and record its image configuration digest from `docker image inspect --format '{{.Id}}'`. A registry manifest or index digest on a FROM line identifies a different artifact.

For each saved final image, use the same verified Trivy binary and preloaded immutable database. For example, from a clean operator directory free of repository configuration and ignore files, run the following for each phase. Ensure no environment option filters out findings.

```bash
for phase in before after; do
  trivy image --input "$work/$phase.tar" --cache-dir "$cache" \
    --skip-db-update --skip-java-db-update --offline-scan --scanners vuln \
    --list-all-pkgs --format json --output "$bundle/$phase.json"
done
```

Keep these JSON files and the following three operator-owned records **outside the checkout**, in a protected directory. Verify their provenance in your pipeline before invoking Upkeep. The CLI trusts the recorded build and smoke results and cannot authenticate the issuer, attest actual scanner execution or determine if the database is recent. Keep the original logs and scan reports for independent review. This [design decision](decisions/0012-runtime-receipts.md) explains the trust boundary.

### Approval and receipt fields

Replace the example placeholders in `approval.json`. All bare SHA-256 values are 64 lowercase hex characters calculated over the exact bytes. Use the full references for a FROM edit or the complete assignments for a package override.

```json
{
  "schema_version": 1,
  "base_revision": "<git rev-parse HEAD>",
  "patch_sha256": "<approved patch hash>",
  "from": "OPENSSL_VERSION=3.0.17-1~deb12u2",
  "to": "OPENSSL_VERSION=3.0.22-1~deb12u2",
  "snapshot": {
    "platform": "linux/amd64",
    "scanner_version": "0.77.0",
    "scanner_sha256": "<trivy binary hash>",
    "database_sha256": "<trivy.db hash>"
  },
  "before_image": "sha256:<original image config hash>",
  "after_image": "sha256:<candidate image config hash>",
  "targets": ["openssl:CVE-2026-31789"],
  "allow_residual": [],
  "allow_introduced": []
}
```

Choose at least one target. The key is the installed OS package name plus a colon and the exact advisory ID. Multiple packages affected by the same CVE count separately. A version change alone never clears a finding. Each target must be present before the edit and absent afterwards. Approve the **exact** residual and introduced sets for the entire OS inventory. Empty arrays disallow any finding of that kind. Review the scanner severity and context for every exception. Automatically copying results into the approval would defeat this control.

Use the same record structure for `before.receipt.json` and `after.receipt.json`. The trusted builder must independently record the actual inputs, image ID, smoke result and hashes. Set `patch_sha256` to null for the baseline and the approved patch hash for the candidate. Only set `smoke_passed` after the checks on that exact image succeed.

```json
{
  "base_revision": "<commit used by the build>",
  "patch_sha256": null,
  "dockerfile_sha256": "<Dockerfile bytes used by this build>",
  "image": "sha256:<image config hash>",
  "snapshot": {
    "platform": "linux/amd64",
    "scanner_version": "0.77.0",
    "scanner_sha256": "<trivy binary hash>",
    "database_sha256": "<trivy.db hash>"
  },
  "scan_sha256": "<hash of this image's Trivy JSON>",
  "smoke_passed": true
}
```

Each approval or receipt is limited to 256 KiB. Each image report is limited to 32 MiB, 16,384 distinct package names and 4,096 package/advisory pairs. The patch limit is 4 MiB. Keep scan data private because image metadata can include environment values.

### Replay and publish

```bash
args=(--path "$checkout" --runtime-evidence "$bundle" --patch "$bundle/update.patch")
upkeep prepare-runtime "${args[@]}" > "$bundle/prepared.json"
args+=(--report "$bundle/prepared.json" --target "$trusted_target")
upkeep azure-preview "${args[@]}"
# In a separate authorized job, with the same checkout and immutable artifacts
upkeep azure-publish "${args[@]}"
```

The preview works offline. Both commands repeat the verification, compare the exact prepared JSON bytes including its trailing newline, and check the patch against committed file contents before any Azure request. Keep the report with the scans. Drafts show category counts, a bounded sample, digests and the report hash. Templates and review notes cannot replace that evidence. Replaying a publish reconciles the existing branch and checks the full PR description. Stop and investigate a mismatch before trying again.

Use the [Azure target and runner controls](azure-delivery.md). For a runtime-only pilot set `"rollout":{"mode":"publish","ecosystems":["dockerfile"]}`. A group allowlist excludes this individual change. All root Dockerfile proposals share one branch identity for a target. This path supports individual Azure drafts only. It does not publish an image or deploy workloads.

Run `python3 -B scripts/check-runtime-drafts.py target/debug/upkeep` after a local build. The replay uses synthetic image reports and a loopback Azure service. Real image smoke checks and live provider permissions remain the operator's responsibility.
