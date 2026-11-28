# Implementation progress

For #30, inspection and monitoring replayed a public PyPI Simple API JSON recording. The private feed fixture checked authentication, normalized project paths and absent upload times. Indexed release membership reduced processing of the 40,000-file test case to about 0.3 seconds locally. Private Python preparation and a hosted Azure Artifacts rehearsal remain open.

For #30, private npm preparation now checks the original and resulting lock entries against approved publications and verifies dependency edges before emitting a patch. The Docker rehearsal exercised an offline resolver with loopback feeds, including valid npm v2 development dependencies, conflicting lock representations, wrong origins and altered graph metadata. Private Python resolution and the remaining unsupported npm lock forms are tracked in #30.

For #29, CI now includes an offline mixed nested npm/Python CLI journey on Windows and macOS alongside Linux. Repository paths in JSON use forward slashes across platforms. The Windows and macOS jobs passed on the final PR #65 head; preparation and delivery are outside this portability check.

For #33, publication defers a changed candidate with observed bot PR and source evidence, without changing the source or PR. Safe replacement still needs a reviewed protocol and remains open. For #34, the coordinated active-PR cap and fixed per-run candidate budget are implemented. Local replay verifies overlapping and repeated runs, zero-budget operation, immutable evidence snapshots, and partial results after a failed delivery.

For #33, the read-only Azure preview can report statuses tied to the observed PR source commit. Loopback replays exercised forked PRs, missing or mismatched iteration IDs, changing source heads and pagination. Changed-candidate reconciliation and live Azure verification remain open.

Issue #19 closed after PRs #46 and #47 merged. Public npm, PyPI and crates.io inspection passed CLI HTTP fixture replays, workspace gates and container CI. The final registry merge is c0478cf.

For #20 and #29, the plan command now applies repository defaults and exact package overrides to version categories and emits deterministic JSON or human output. Tests cover mixed manifests, markers, retained inputs, default major reporting, per-package skip, patch proposals alongside a major candidate, cutoff age, prerelease opt-in, group filters and incomplete baselines. Resolving lockfile baselines (#31), input-revision binding and grouped candidates remain open.

For #31, the inventory command ties root declarations to adjacent npm package-lock v2/v3 and uv.lock v1 resolutions. The npm fixture retains distinct installations of the same package. A uv 0.13.1 fixture generated from an offline wheel index resolves widget>=1,<2 to 1.2.3. The CLI tests exercise missing, conflicting, stale and symlinked inputs, ambiguous Python versions, disabled ecosystems and a mixed nested repository. Workspace ownership and unsupported lock formats produce incomplete status. Planning integration is tracked by #20 and #29.

PR #49 integrated npm and uv inventory into main. For #20 and #29, planning now uses verified lockfile baselines and distinguishes lockfile-only updates from manifest changes. Each local plan records consumed input digests and the checkout revision when available. Named group previews for #24 report overlapping rules as incomplete. Preparing and delivering a group remain separate milestones.

For #21, individual npm and Python changes passed offline resolver rehearsals for both exact pins and ranges. Each patch applied cleanly to a disposable Git clone and inventory reported the proposed version. For ranges, only package-lock.json or uv.lock changed. Both source checkouts stayed clean. An empty npm cache failed preparation without publishing a patch. Grouped preparation and automated resolver integration coverage remain open.

Grouped preparation for #21 and #24 passed a reproducible two-project uv rehearsal. The group contained two exact declarations and one range. An unavailable wheel in the second project blocked the group and preserved both checkouts. After seeding the wheel, one patch applied cleanly and all three resolved versions matched the group. Platform PR reconciliation remains open.

For #22, the public CLI rendered default and custom PR text from an actual grouped preparation report and patch. The rehearsal rejected a modified patch and an unknown template placeholder. Advisory context depends on #25 and publication depends on #23.

For #23, the Azure preview reuses verified PR rendering and binds its draft request to an explicit Azure repository, base branch and logical update identity. Remote ownership checks, branch writes, retry recovery and PR reconciliation remain open.

For #23 the locally built Upkeep image consumed repository settings and a verified delivery report without Git or Azure CLI in the container. A loopback Azure Repos rehearsal confirmed branch reservation, exact file contents, recovery after an interrupted PR request, duplicate suppression and rejection of a foreign branch head. The manual pipeline pulls a digest-pinned image and passes an Entra bearer token obtained through a workload identity federation service connection. A live tenant exchange and safe refresh of a changed update remain outstanding.

PR #55 merged the container delivery path. For #23 and #33, the recovery fixture now covers a lost response after each successful Azure write, a second runner winning the branch reservation and pushing the same candidate, and a foreign PR appearing during creation. The rebuilt image reused verified state without repeating writes and refused the foreign PR. Refreshing changed candidates and confirming live tenant federation remain open.

For #25, the read-only advisories command matched an actual Trivy 0.76.2 filesystem report against an npm and uv fixture. The cached database reported four lodash findings. Upkeep matched all four and recorded the two lockfile and two manifest digests. Tests cover severity order, missing fixes, transitive dependencies, stale coverage, malformed input and PEP 440 partitions. Registry-backed fix selection, post-update evidence and PR delivery remain open.

For #25, the advisory planning mode matched the four lodash findings from the Trivy 0.76.2 fixture against the public npm registry. It returned three exact published targets and associated two advisory IDs with 4.17.21. Offline CLI tests covered policy, release age, PEP 440 equivalence and Python marker partitions, npm build metadata, and incomplete coverage. An isolated npm resolver prepared 4.17.21. The patch applied to a disposable clone and a fresh Trivy scan reported two remaining findings out of four. Trivy identified that checkout as a repository artifact. An automated rescan gate and transitive remediation remain outstanding.

For #23 and #33, the locally built delivery image replayed an already merged update after deletion of its source branch and a later target change. It returned the original PR ID and merge commit without writing. It refused missing merge or source evidence, foreign source ownership, altered merged files and oversized history. The same rehearsal passed interrupted and concurrent creation. Replacing a changed candidate and checking CI on the exact PR head remain open.

For #33, historical receipts can coexist with a verified distinct active bot update on the same source ref. The loopback fixture covers both history orders and rejects ambiguous or foreign active evidence without writes.

For #33, Azure marker comparison consistently accepts trailing whitespace on active retries and historical replay; repeated PR IDs in history fail closed.

Issue #32 adds named package pins, blocked ranges and advisory deferrals. The planner considers applicable restrictions before grouping and preserves eligible alternatives. Advisory assessments retain deferred findings and their repository-authored reasons.

For #27, the report-only monitor ran inside the distribution image against the mixed npm/uv fixture and live public registries. Its two registry lookups yielded two proposals. The reusable Azure job's Bash step passed local rehearsals for overlapping runs, incomplete coverage, invalid configuration, and repository and revision mismatches. The rehearsal substituted the locally built image for a registry pull. A hosted Azure schedule, approved image publication, and opt-in remediation orchestration are outstanding.

The #27 local container run against the public npm and PyPI registries was repeated with networking disabled, the original evaluation instant, and a catalog captured from both registries. The two complete JSON reports were byte-identical, including all plan entries and coverage fields.

For #31 the release CLI inventoried the mixed npm and Python advisory fixture. Both projects reported completed coverage, with three verified installations and no declaration-only entries. CLI fixtures cover per-project outcomes, optional declarations, legacy npm lockfiles, and 1,001 excluded projects alongside an enabled project. Excluded paths are bounded independently of enabled coverage.

The #27 Azure consumer example pins the protected provider landing commit and is covered by the local consumer and provider rehearsal. Hosted Azure authorization and scheduling remain unverified.

For #25, preparation scanned the original and resolved npm project offline using the same immutable Trivy/database image. It confirmed both advisory claims for lodash 4.17.21, recorded two remaining findings and rendered this evidence in the draft text. Security plans require a scanner image. Ordinary plans retain their existing preparation path. Transitive remediation and live Azure tenant verification remain outstanding.

For #22 and #25, the public render-pr command now applies its 1 MiB per-field limit to literal template suffixes and appended rescan evidence. The CLI regression reproduced a one-byte overrun before the fix. It now accepts exactly 1 MiB and rejects both oversized cases before emitting a preview.

For #34, Azure publication defaults to report-only and checks ecosystem, group and runner-authorized target before enabling writes. Container rehearsals covered an individual npm update and a multi-project Python group through offline resolution and patch application. Deferred and mismatched scopes retained their draft identity and performed no Azure writes. The npm rehearsal also asserted zero Azure requests.
For #25 and #33, the local delivery image replayed the actual Trivy/locked npm advisory receipt against the Azure fixture. Removing the completed PR's 1538 UTF-16-unit review description caused exit 5 with no writes. Completed advisory receipts now verify the full PR detail against the prepared review context before reporting success; ordinary historical replay continues to allow edited descriptions.

For #30, local CLI fixtures exercised scoped runner credentials and selected npm and Warehouse-compatible Python endpoints, including legacy mixed-case npm names and an authentication failure with no fallback. Ambiguous and unknown aliases leave the plan incomplete; output identifies the alias. An offline preparation fixture confirms that a public candidate is blocked when a filtered-out private dependency shares its ecosystem. Private-feed preparation remains open: the resolver needs feed-correct direct and transitive source attribution, isolated caches and end-to-end parity evidence. PEP 503/691 simple-index support, Azure Artifacts Python compatibility, and a real private-feed rehearsal remain unverified and outstanding. No private production service was contacted.

A separate npm offline resolver experiment found that selecting origin B can retain an existing lockfile's origin A resolved URL and integrity while exiting successfully. Private preparation therefore also needs explicit lockfile origin and digest verification; network isolation or an offline cache miss alone does not establish feed parity.

For #28, GitLab publication defaults to report-only and checks configured ecosystem and group scopes and requires runner authorization. A public CLI loopback fixture created and reconciled an npm draft against a temporary bare Git repository; excluded scopes and unsupported active-PR limits made no HTTP requests or branch writes. It rejected an occupied source without a trusted request, a foreign author, a closed request and a moved source. A local Git race test accepted only one new-branch result. Live GitLab.com authentication and publication remain unverified; project-token scope is a trusted runner attestation, and orphaned branches need manual investigation. No live GitLab writes were made.
