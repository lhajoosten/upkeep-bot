# V1 qualification record

**Keep dependency publication off by default.** The 1.0.0-rc.4 candidate is for isolated testing only. The stable V1 prerequisites below still apply. The candidate includes [independent Source app identity verification](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/318).

### RC4 delivery checks

[RC4](https://source.tanstack.com/@lhajoosten/upkeep-bot/releases/tag/v1.0.0-rc.4) and its [GitHub mirror](https://github.com/lhajoosten/upkeep-bot/releases/tag/v1.0.0-rc.4) point to `a43b8c638b30c6c79ff23595d48ed885f14e4ba6`. The pulled Linux amd64 image passed the container checks and reproduced the approved npm-major preview offline. The live tests below used the candidate or RC3.

The [combined candidate](https://source.tanstack.com/@lhajoosten/upkeep-bot/commit/daa3014250cbd71697dc6a605015ae80555f0a35) recovered an Azure draft after an interrupted readback, refreshed the same PR and confirmed an unchanged replay. The Source app created an independently approved npm major draft that changed only the manifest and lockfile. Its empty check list establishes no CI result. Source still lacks atomic same-PR refresh.

RC3 separately verified GitHub same-PR refresh and stale-base refusal, [npm lockfile creation and replay](https://github.com/lhajoosten/upkeep-bot/actions/runs/53185152203), and Azure pnpm catalog, grouped and lockfile-only draft reuse. These private tests did not merge dependency PRs.

### RC3 security updates

RC3 created a draft for each of three security fixes on each private test repository. Source used the local CLI with an app installation. [GitHub Actions](https://github.com/lhajoosten/upkeep-bot/actions/runs/53069822664) and Azure Pipelines used protected bot identities. Replaying all nine proposals returned the original drafts. No dependency PR was merged.

| Registry | Frozen update | Finding in the preparation receipt | Also cleared on rescan |
| --- | --- | --- | --- |
| npm | Transitive `lodash` 4.17.23 → 4.18.1 | CVE-2026-2950 | CVE-2026-4800 |
| PyPI | `idna` 3.6 → 3.15 via uv | CVE-2026-45409 | CVE-2024-3651 |
| crates.io | Direct `regex` 1.5.4 → 1.5.5 | CVE-2022-24713 | — |

The local preparation step used seeded resolvers and offline Trivy 0.76.2 scans before and after each patch. Each provider received the same patch bytes for a given update. The hosted workflows rebuilt the [reviewed source](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/325) and checked the executable SHA-256 against the Linux amd64 release build before using credentials. The published image contains the same executable. The scanner and resolvers run separately.

These checks cover creation and reuse. Source requires the default branch and lacks atomic same-PR refresh. See the RC4 delivery checks above for separate refresh evidence.

### Earlier RC2 checks

RC1 retained an edited Azure title but incorrectly accepted the draft on replay. The RC2 Azure canary rejected mismatched expected titles and verified the original npm and uv drafts. It also created and replayed a pnpm catalog update and a Cargo pin. Source reused an npm draft and refused a moved uv head. GitHub reused both drafts.

### Historical pre-RC baseline

The tested Linux code was `93a1e461509fdb0f52c850ab3c93e67b9b48baf9` on the stack above [provider PR #316](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/316). That checkout reported 0.13.1. Record the commit and binary hash, since the version alone cannot distinguish it from the [released image](container-evidence.md). The local release executable SHA-256 was `4ac63464033b3ea3b040e24cdf986901904e8fcaf42a2a53b41224a15d6c43d7`. Rebuild and qualify the actual merged tree before adoption.

## Consumer rehearsal

1. Start with the [manual scan integrations](../README.md#copy-a-report-only-integration). The RC3 quickstart, both YAML shell steps, Kubernetes container arguments and local Source scan returned equivalent JSON on the same npm and uv fixture. The Source plan parsed locally. These example checks used no hosted runner or cluster.
2. On the candidate run `bash scripts/verify-local.sh` and the [README offline plan](../README.md#try-a-complete-plan-offline) with `target/release/upkeep` and `--format json`. The old and new binaries selected widget 1.2.4 with matching plan SHA-256 `56999ffcefa4ad0eadae524cf74047beee9af4deaaed45232f6d8b24d9cdc806`. The scheduler and CLI must move together for workspace selection. Keep existing configuration and schema versions. Review partial diagnostics, new evidence failures and installation allowlists before opting in.
3. Pause schedules and writers before migration. Save immutable reports, patches, target configuration, review IDs, refs, approval records, pending GitHub intents, Azure v3 ledger and Source claims. Reconcile against live history before allowing another operation. Rehearse missing, malformed, changed and repeated receipts with the CLI and loopback suite. Never clear uncertain ownership or re-create an orphaned branch.
4. To roll back, remove publication authorization first. Restore the previous pinned scheduler and binary together in report-only mode. Replay the same catalog and compare results. Keep new-format records for manual reconciliation if the older reader cannot account for them. Never migrate the retired Source pilot flag to draft approval. A live rollback with pending writes remains untested.

## Provider evidence and release gates

The table records the pre-RC baseline. The checks above cover a subset of these release gates.

| Provider | Local evidence | Missing or unsupported |
| --- | --- | --- |
| Source | [Operator contract](source-delivery.md), temporary Git concurrent claims, one ambiguous POST, exact replay, missing grant and changed protection. The success/replay fixture scripts 11 REST requests including one POST, excluding token exchange and Git. Authenticated read-only Source inspection confirmed cursor traversal, rule and check fields and completed #312 metadata. | No approved app target. No hosted offline scan, protected npm/uv preparation or authenticated run/artifact handoff on this revision. Create uses branch names with no atomic SHA condition. Same-draft replacement is unsupported. |
| GitHub | [App and state](github-delivery.md), exact repository and filtered pages, candidate-specific refs, pending intent recovery and reviewed-tree sync in local fixtures. | No live app permissions, concurrency, completed merge or check evidence. Non-force ref updates enforce fast-forward only. Changed candidates require an explicit recovery decision. |
| Azure | [Federated operator path](azure-delivery.md), conditional ref results, iteration checks, receipt refresh, stale slots, capacity and coordination loopbacks. | No live service connection or hosted pipeline. Provider consistency, denied grants and same-ID refresh need current real proof. |

For **each** forge independently, obtain separate owner authorization on a disposable target. Record the exact CLI, workflow revision, run and attempt, repository identity, protected base, resolver, plan/report/patch hashes, request counts, PR ID, before and after refs, latest checks and a redacted evidence URL. Require report-only zero writes, approved npm and uv patches with frozen verification, one bot draft, no-write replay, contested-writer recovery, changed base, safe same-ID refresh, denial, human edits and terminal readback from existing history. Never merge as part of qualification. Treat unavailable primitives as scope decisions. Do not infer a green check from an observed draft. Track each remaining gate separately.

## Local workload evidence

Run the [npm sweep](npm-scale.md) and [Python sweep](operational-readiness.md#reproducing-the-workload-checks) with the same locked release executable. All 16 npm and 12 Python reports were byte-identical across three fresh processes per case. Mixed-policy median wall time and maximum RSS include process startup. Hashes below are SHA-256 prefixes. The earlier 5,000-dependency observations of 151 ms and 257 ms came from a different environment. They are not thresholds.

| Ecosystem | Dependencies | Grouped / independent / skipped | ms | KiB | Hash prefix |
| --- | ---: | --- | ---: | ---: | --- |
| npm | 100 | 89 / 10 / 1 | 3.8 | 10736 | 88a64ead2ecf |
| npm | 1000 | 899 / 100 / 1 | 19.9 | 13700 | 912f6ed439d2 |
| npm | 5000 | 4499 / 500 / 1 | 95.1 | 30604 | 4da20b1f1256 |
| npm | 10000 | 8999 / 1000 / 1 | 192.7 | 51836 | e72e7b42d873 |
| python | 100 | 25 / 75 / 0 | 4.8 | 11360 | a387672c4a77 |
| python | 1000 | 250 / 750 / 0 | 35.2 | 20944 | 9c5212e52558 |
| python | 5000 | 1250 / 3750 / 0 | 185.6 | 45912 | e364fcdb2e80 |
| python | 9995 | 2498 / 7497 / 0 | 352.7 | 81544 | 6d2faa49a330 |

At exactly 10,000 declarations a subsequent lockfile formerly triggered a false discovery overflow. The regression covers that order and an actual 10,001st record. No limit changed.

- [pnpm](pnpm.md#reproduce-the-offline-rehearsal) inventoried four manifests and six declarations. The isolated pnpm 12.29.0 / Node 26.15.0 image `sha256:64cc12a3d84b40978cf8a13014ce012fb69be4dbe23425c40c4fd071e37559d4` passed frozen installs, runtime imports and repeated Azure loopback drafts for semver 7.7.2, picocolors 1.1.1 and ms 2.1.3 after checkpointing the seed. No live delivery.
- [Cargo](cargo.md) inventoried seven workspace manifests and 21 declarations. An isolated fixture at `f349a4f5ae11e4ac005f121fd06127e0835ceb95` used the local Cargo 1.100.0 image `sha256:1e626a07e55b67d7fe19de7a590519e0cf4b75cf3788b058fa75cf4d599d9b5a` and a credential-free registry seed for itoa 1.0.14 and 1.0.19. Exact-pin preparation took 0.72 and 0.52 seconds in successive fresh containers with a populated seed. Report and patch bytes matched. Patch SHA-256 `2554d2a4e42b0eb83354962ce602573a68a62e8bf6536a6c0056fce9ead7a8c3` applied to both files and passed locked offline fetch. No cold registry build or live delivery was measured.

Maintain the existing GitLab, pin, Dockerfile, private-feed and optional review interfaces. Their hosted behavior, new container provenance, Windows/macOS, measured branch coverage and real cold/warm production costs remain unverified. Keep Lint Gate v0.11.0 and its independently pinned image and executable unchanged. V1 also requires reviewed adoption of a released Rolling Release V2 and explicit approval of the major policy and migration. This evidence does not authorize a stable release.
