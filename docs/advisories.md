# Match a Trivy scan to dependency inventory

Run Trivy from the repository root using your approved scanner and database. This example was exercised with Trivy 0.76.2 and an existing vulnerability database. The shell runs Upkeep only if the scan succeeds.

```sh
trivy fs --skip-db-update --offline-scan --disable-telemetry --skip-version-check \
  --scanners vuln --list-all-pkgs --format json --output /tmp/upkeep-trivy.json . &&
upkeep advisories --path . --report /tmp/upkeep-trivy.json
```

Using a cached database keeps this example offline. Its update time determines the advisories available for detection. Keep the scanner configuration, database timestamp and scan exit status with the original report.

The command reads a schema 2 filesystem or repository report of at most 16 MiB. Trivy can label a local filesystem scan of a Git checkout as a repository report. Upkeep matches its contents to the local inventory. It joins each npm or uv result to its repository-relative lockfile, package name and installed version. Results identify uniquely matched direct and transitive installations. Multiple installed copies matching a finding produce an ambiguous result. Python names and versions use Python packaging rules.

JSON includes the scanner version when supplied, a SHA-256 digest of the input report, and digests of the local manifests and lockfiles. Findings are ordered by severity. Each includes the advisory ID, installation location when known, and the scanner's reported fix versions. The `fix_evidence` field distinguishes reported versions, no reported fix and incomplete evidence. An unrecognized fix leaves the finding visible, retains any parseable versions and marks the import incomplete.

Exit 0 means the import matched all supported lockfile targets, found each inventoried package/version in the scanner's package lists, and matched every imported finding to one installation. It also applies when findings exist. Missing targets, incomplete inventory or ambiguous matches produce partial JSON and exit 4. Scanner matching issues appear in `diagnostics`. The `discovery_diagnostics` and `inventory_diagnostics` arrays identify affected local paths and explain manifest and lockfile problems. Invalid reports fail before a summary is emitted. Coverage describes the supplied report and current inventory. Scanner freshness, filters and successful scan execution are properties of the producing job. Post-update rescanning and automated remediation delivery are tracked in issue #25.

## Plan registry-backed candidates

```sh
upkeep plan --path . --trivy-report /tmp/upkeep-trivy.json --format json
```

The planner checks scan coverage against the same inventory used for resolution. If coverage is incomplete, it emits the diagnostics, leaves the candidate list empty and exits 4. For each uniquely matched direct installation, it looks up explicitly reported fix versions in the registry and applies the ordinary constraint, release-age, prerelease and update policies. Use `--stdin` for a recorded registry catalog. Unaffected packages need no registry lookup.

Each candidate identifies its exact registry release spelling and the advisory IDs that named it as a fix. Multiple possible targets in the same update category remain visible. Candidates permitted for proposal appear first, ranked by counts of critical, high, medium, low and unknown findings, in that order. The plan retains the complete imported assessment, including transitive findings and advisories without fixes, for manual triage. A scanner fix list can contain several release lines. The planner requires an explicitly listed release and leaves verification of the selected update to the resolver and a fresh scan.

Use a repository package exception to defer a specific advisory until an optional expiry instant. The finding remains in the assessment with its reason and status. Reproduce the decision with the same `--as-of` timestamp on both commands. [Package exception configuration](configuration.md#package-exceptions)
