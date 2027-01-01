# Match a Trivy scan to dependency inventory

> **Release candidate:** [v1.0.0-rc.3](https://source.tanstack.com/@lhajoosten/upkeep-bot/releases/tag/v1.0.0-rc.3) adds [conservative direct Cargo advisory preparation](https://source.tanstack.com/@lhajoosten/upkeep-bot/blob/7db9b39b01453677a1a8e50d06e57285b3551fb2/docs/cargo.md#direct-cargo-advisory-preparation-in-the-rc3-candidate). The following stable documentation describes npm and uv. See the [RC3 qualification and exact pinned image](../README.md#rc3-security-qualification) before trying the new candidate.

Run Trivy from the repository root using your approved scanner and database. This example was exercised with Trivy 0.76.2 and an existing vulnerability database. The shell runs Upkeep only if the scan succeeds.

```sh
trivy fs --skip-db-update --offline-scan --disable-telemetry --skip-version-check \
  --scanners vuln --list-all-pkgs --format json --output /tmp/upkeep-trivy.json . &&
upkeep advisories --path . --report /tmp/upkeep-trivy.json
```

Using a cached database keeps this example offline. Its update time determines the advisories available for detection. Keep the scanner configuration, database timestamp and scan exit status with the original report.

The command reads a schema 2 filesystem or repository report of at most 16 MiB. Trivy can label a local filesystem scan of a Git checkout as a repository report. Upkeep matches its contents to the local inventory. It joins each npm or uv result to its repository-relative lockfile, package name and installed version. Results identify uniquely matched direct and transitive installations. Multiple installed copies matching a finding produce an ambiguous result. Python names and versions use Python packaging rules.

JSON includes the scanner version when supplied, a SHA-256 digest of the input report, and digests of the local manifests and lockfiles. Findings are ordered by severity. Each includes the advisory ID, installation location when known, and the scanner's reported fix versions. The `fix_evidence` field distinguishes reported versions, no reported fix and incomplete evidence. An unrecognized fix leaves the finding visible, retains any parseable versions and marks the import incomplete.

Exit 0 means the import matched all supported lockfile targets, found each inventoried package/version in the scanner's package lists, and matched every imported finding to one installation. It also applies when findings exist. Missing targets, incomplete inventory or ambiguous matches produce partial JSON and exit 4. Scanner matching issues appear in `diagnostics`. The `discovery_diagnostics` and `inventory_diagnostics` arrays identify affected local paths and explain manifest and lockfile problems. Invalid reports fail before a summary is emitted. Coverage describes the supplied report and current inventory. Scanner freshness, filters and successful scan execution are properties of the producing job. The same verification gates apply to direct changes and supported npm transitive fixes.

## Plan registry-backed candidates

```sh
upkeep plan --path . --trivy-report /tmp/upkeep-trivy.json --format json
```

The planner checks scan coverage against the same inventory used for resolution. If coverage is incomplete, it emits the diagnostics, leaves the candidate list empty and exits 4. For each supported installation, it looks up explicitly reported fix versions in the registry and applies the ordinary constraint, release-age, prerelease and update policies. Use `--stdin` for a recorded registry catalog. Unaffected packages need no registry lookup.

Each candidate identifies its exact registry release spelling and the advisory IDs that named it as a fix. Multiple possible targets in the same update category remain visible. Candidates permitted for proposal appear first, ranked by counts of critical, high, medium, low and unknown findings, in that order. The plan retains the complete imported assessment, including transitive findings and advisories without fixes, for manual triage. A scanner fix list can contain several release lines. The planner requires an explicitly listed release and verifies the selected update during preparation.

Use a repository package exception to defer a specific advisory until an optional expiry instant. The finding remains in the assessment with its reason and status. Reproduce the decision with the same `--as-of` timestamp on both commands. [Package exception configuration](configuration.md#package-exceptions)

## Resolve an npm transitive advisory

For a v3 `package-lock.json` with at most 256 installed records, the planner can select a hoisted leaf with a single incoming dependency edge from a direct parent. The child must occur exactly once, have no children and satisfy the parent's original npm range before and after the change. The declaration group `transitive:parent-name` identifies that parent. The manifest path identifies the owning project. Only `package-lock.json` changes.

For example, if `parser` depends on `decoder` through `^1.0.0`, a finding on the hoisted `decoder@1.0.0` may select `1.0.1` when Trivy explicitly reports it fixed. Use `--group transitive:parser --package decoder --target 1.0.1` with the owning manifest. Normal update policy, minimum age and advisory deferrals apply to the child. Multiple parents, nested copies, pins, workspaces, overrides and graphs outside the [verified npm subset](preparation.md) stay in the assessment for manual review.

Use a registry-backed plan for preparation. Recorded stdin metadata and configured update groups yield report-only transitive candidates. The host checks approved feed routes and refetches publication metadata for the graph, including public packages. The selected publication must still match its planned digest. The host verifies the original graph and seeds only the child's version, tarball URL and SHA-512 integrity in an isolated lockfile. Offline npm may reuse lock metadata without inspecting a new package. Upkeep therefore rejects installation hooks, binaries, engine or platform requirements, license changes and other unsupported version-specific metadata on either publication. Offline npm must then accept that exact graph. An unexpected change or missing evidence stops preparation before delivery. The scanner then checks both snapshots as described below.

### Rehearse a transitive fix with Trivy

Use an isolated test repository. The fixture intentionally starts at a vulnerable version. From the Upkeep source tree, generate three files under a new directory.

```sh
work=$(mktemp -d)
python3 -B scripts/rehearse_transitive_npm.py fixture "$work/hosted"
```

The only direct dependency is `lodash-deep@2.0.0`, which accepts `lodash >=3.7.0`. The v3 lockfile resolves that child at `4.17.23`. The policy permits `4.18.1` and skips `4.18.0`. The fixture uses recorded publication fields from [lodash](https://registry.npmjs.org/lodash) and [lodash-deep](https://registry.npmjs.org/lodash-deep), including the exact tarball URLs, SHA-512 integrity values and release times. It contains no package archives.

For Azure Pipelines, put the generated files in the root of a disposable fixture repository. Add that repository's own `.upkeep/azure.json` descriptor. Run the [scheduled producer](../examples/azure-pipelines/prepare-entrypoint.sh) with advisory mode enabled, a creation budget of one and trusted pinned images. The hosted case uses the public npm registry. Verify one draft changes only `package-lock.json`. Replay the same artifact and check that the draft ID and head stay unchanged.

For local verification use the same scanner and npm resolver image IDs described below. Start with a new output directory. This command uses loopback registry recordings, offline Docker containers and a local Azure preview. It never publishes.

```sh
python3 -B scripts/rehearse_transitive_npm.py replay "$work/replay" \
  --cli target/release/upkeep --scanner-image "$SCANNER_IMAGE_ID" \
  --resolver-image "$RESOLVER_IMAGE_ID"
```

The check compares `before.json`, `monitor.json`, the preparation receipt under `artifact/`, `preview.json` and an independent `after.json` scan of the applied patch. Expect both packages in both scans. With Trivy 0.77.0 and database schema 2 updated 2026-12-12 07:06 UTC, the baseline reports CVE-2026-4800 fixed in 4.18.0 and CVE-2026-2950 fixed in 4.18.1. The receipt claims only the exact 4.18.1 fix. Both findings disappear on rescan. A changed advisory set fails the rehearsal. Retain the scanner image digest with the evidence and investigate any database changes before updating expectations.

## Verify a proposed remediation

An advisory plan requires a trusted local scanner image in addition to the resolver image. Supply its immutable Docker image ID. The scanner image contains the Trivy executable at `/usr/local/bin/trivy` and its readable vulnerability database and metadata at `/cache/db`. Build or refresh that image in your trusted tooling environment. The image ID identifies both the scanner and the database used for this preparation.

```sh
upkeep prepare --path . --plan /tmp/plan.json \
  --manifest npm/package.json --group dependencies --package lodash --target 4.17.21 \
  --resolver-image "$RESOLVER_IMAGE_ID" --resolver-cache "$OFFLINE_CACHE" \
  --scanner-image "$SCANNER_IMAGE_ID" --delivery-report \
  --output /tmp/update.patch > /tmp/prepared.json
```

Use `upkeep advisory-scan --path . --scanner-image "$SCANNER_IMAGE_ID" --output /tmp/trivy.json` to run the same offline scanner on a bounded copy of the inventory inputs; the output must be a new file outside the checkout. The scanner includes development dependencies. Pass this report to `monitor --trivy-report` or `plan --trivy-report` for coverage validation.

Upkeep mounts the selected projects' original and resolved manifests and lockfiles read-only in two network-disabled scanner containers. Each run must report complete package coverage. The baseline scan must identify every selected advisory and name the chosen version as a fix. The resolved scan must clear those advisories for the package in the selected lockfile. A failed scan, stale claim or persistent finding fails preparation before it publishes the patch.

The preparation receipt records the scanner image ID, the planning and verification report digests, the cleared IDs and any remaining IDs for each selected package and lockfile, plus every unresolved post-scan finding with its package, version, lockfile, location, advisory and severity. PR descriptions show the total and up to 20 findings; the full inventory remains in the receipt. Azure descriptions include as many complete finding rows as fit within the provider limit and report the omitted count. Older receipts do not contain this inventory and are labeled accordingly. Both the default and customized PR descriptions include this evidence. The ordinary Azure preview and publish commands consume the verified receipt and patch. Verification covers the selected projects and the pinned scanner database.
