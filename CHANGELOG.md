# Changelog

## Release: v1.0.0 - (2027-01-02)

### Summary

This release includes 2 features, 6 fixes, 5 documentation updates, and 6 maintenance updates.

### What changed

#### Features

- feat(release): integrate the verified Upkeep V1 candidate ([#331](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/331), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- feat(release): connect Upkeep to Rolling Release v2.1.1 ([#335](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/335), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))

#### Bugfixes

- fix(packaging): retain AWS-LC notices and scope ISC exceptions to locked versions ([#312](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/312), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- fix(release): verify archived Source originals before preview ([#331](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/331), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- fix(release): allow protected Source pull list reads ([#332](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/332), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- fix(release): use a pinned Source checkout for the preview ([#332](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/332), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- fix(release): retain Source runner CA trust during preview bootstrap ([#333](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/333), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- fix(release): verify protected Source origin before preview ([#334](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/334), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))

#### Documentation

- docs: refresh project banner ([#298](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/298), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- docs: standardize Source repository governance ([#299](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/299), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- docs(readme): distinguish stable scans from RC2 qualification ([#324](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/324), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- docs(rc3): document verified security remediation and exact pins ([#327](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/327), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- docs(rc4): link verified private qualification and pinned examples ([#330](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/330), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))

#### Maintenance

- chore: pin Rolling Release v1.3.3 ([#300](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/300), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- refactor(cli): route TLS notices through the local command group ([#312](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/312), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- refactor(cli): separate configuration validation from command routing ([#312](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/312), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- chore(release): pin Rolling Release v2 and request the V1 plan ([#331](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/331), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- refactor(qualification): separate advisory and draft checks ([#331](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/331), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))
- chore(release): retain the stable Cargo baseline for proposal generation ([#331](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/331), by [@lhajoosten](https://source.tanstack.com/@lhajoosten))

**Full changelog**: [v0.13.1...v1.0.0](https://source.tanstack.com/@lhajoosten/upkeep-bot/compare/v0.13.1...v1.0.0)

## v1.0.0-rc.4

This prerelease is for private qualification. Keep stable consumers on their reviewed pins.

- Azure Repos now rechecks the exact promoted head during merge evaluation and verifies the complete draft description on the PR detail response. Recovery and replay preserve the existing PR.
- Source draft publication can use an existing account-wide installation only with explicit target and runner opt-in. The app, owner, repository and installation must match. Atomic same-PR refresh remains unsupported.

## v1.0.0-rc.3

- [Cargo advisory preparation](docs/cargo.md#direct-cargo-advisory-preparation-in-the-rc3-candidate) can select a direct crates.io patch from a complete Trivy report. The offline resolver must preserve the dependency graph and the follow-up scan must clear the findings.
- Existing Cargo preparation without an advisory report and the npm and uv workflows retain their interfaces.

## v1.0.0-rc.2

This candidate is for private qualification. Keep production consumers on their reviewed versions.

- [Azure Pipelines](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/320) accepts digest-pinned Upkeep images from Docker Hub and GHCR. Tag-only references remain invalid.
- [Azure Repos](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/321) now refuses active drafts whose title, description, author, refs or head differ from the reviewed proposal. Preserve the original rendering inputs for replay.

## v1.0.0-rc.1

This prerelease is for private qualification. Keep production consumers pinned to their reviewed versions.

- Inventory npm, pnpm, Python, uv and Cargo dependencies and inspect unsupported inputs before preparing updates.
- Verify the recorded base, manifest and lockfile evidence before delivering a proposal.
- Reconcile owned drafts using provider-specific checks for Source, GitHub and Azure Repos. Source supports a separately pinned app identity. Existing default identities stay compatible.
- Start in report-only mode with the [consumer examples](README.md#copy-a-report-only-integration). Keep draft publication off until the [qualification checks](docs/v1-qualification.md) pass for your provider.

<!-- release-log:pending:v1 sha256:19641318ee21f57ffaade3d15a76d0e43588e90ccb4334548c75bc7afea9cb08 -->

## v0.13.1

### 🐛 Fixes

- publish reviewed releases and verify Docker Hub delivery ([#292](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/292)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)
- separate protected image builds from Docker Hub delivery ([#293](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/293)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)
- publish verified release images with one command ([#294](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/294)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)
- stage the pinned Lint Gate scanner for offline bot checks ([#296](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/296)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)

### 📚 Documentation

- add verified architecture diagram ([#291](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/291)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)

### 🔧 Internal maintenance

- use one shared Rolling Release workflow ([#297](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/297)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)

## v0.13.0

### ✨ Features

- add verified dependency delivery previews ([#281](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/281)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)
- publish and reconcile create-only pilot drafts ([#282](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/282)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)

### 🐛 Fixes

- bind picked grants and prepare registry-free resolvers ([#283](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/283)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)
- build from protected main and restore release previews ([#285](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/285)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)
- verify refreshed drafts against both release plans ([#290](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/290)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)

### 📚 Documentation

- refresh the Upkeep header ([#289](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/289)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)

### 🔧 Internal maintenance

- Update ureq from 3.5.2 to 3.6.0 ([#279](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/279)) by [@up-keep-bot&#91;bot&#93;](https://source.tanstack.com/@up-keep-bot%5Bbot%5D)
- enforce strict lint and add read-only project reports ([#284](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/284)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)
- prepare verified native release drafts on protected main ([#286](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/286)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)
- prepare Docker Hub revision tags and image descriptions ([#288](https://source.tanstack.com/@lhajoosten/upkeep-bot/pull/288)) by [@lhajoosten](https://source.tanstack.com/@lhajoosten)

## v0.12.0

### ✨ Features

- publish atomic reusable workflow pin groups ([#261](https://github.com/lhajoosten/upkeep-bot/pull/261)) by [@lhajoosten](https://github.com/lhajoosten)
- maintain compatible version-range groups ([#268](https://github.com/lhajoosten/upkeep-bot/pull/268)) by [@lhajoosten](https://github.com/lhajoosten)
- synchronize receipt-bound proposal branches ([#269](https://github.com/lhajoosten/upkeep-bot/pull/269)) by [@lhajoosten](https://github.com/lhajoosten)
- publish recurring dependency groups ([#270](https://github.com/lhajoosten/upkeep-bot/pull/270)) by [@lhajoosten](https://github.com/lhajoosten)

### 🐛 Fixes

- wait for synchronization readback ([#272](https://github.com/lhajoosten/upkeep-bot/pull/272)) by [@lhajoosten](https://github.com/lhajoosten)
- skip archived installed consumers ([#275](https://github.com/lhajoosten/upkeep-bot/pull/275)) by [@lhajoosten](https://github.com/lhajoosten)
- disable skill linking during preparation ([#276](https://github.com/lhajoosten/upkeep-bot/pull/276)) by [@lhajoosten](https://github.com/lhajoosten)
- handle larger public registry packuments ([#278](https://github.com/lhajoosten/upkeep-bot/pull/278)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- Update regex from 1.13.1 to 1.13.2 ([#259](https://github.com/lhajoosten/upkeep-bot/pull/259)) by [@up-keep-bot&#91;bot&#93;](https://github.com/up-keep-bot%5Bbot%5D)
- enforce lint and configure dependency maintenance ([#260](https://github.com/lhajoosten/upkeep-bot/pull/260)) by [@lhajoosten](https://github.com/lhajoosten)
- resolve strict lint gate violations ([#263](https://github.com/lhajoosten/upkeep-bot/pull/263)) by [@lhajoosten](https://github.com/lhajoosten)
- Update serde-saphyr from 2.1.1 to 2.2.0 ([#277](https://github.com/lhajoosten/upkeep-bot/pull/277)) by [@up-keep-bot&#91;bot&#93;](https://github.com/up-keep-bot%5Bbot%5D)

[Full changelog v0.11.0...v0.12.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.11.0...v0.12.0)

## v0.11.0

### ✨ Features

- schedule verified dependency drafts ([#246](https://github.com/lhajoosten/upkeep-bot/pull/246)) by [@lhajoosten](https://github.com/lhajoosten)
- refresh approved caches for recurring drafts ([#248](https://github.com/lhajoosten/upkeep-bot/pull/248)) by [@lhajoosten](https://github.com/lhajoosten)
- prepare consumer-declared dependency groups ([#252](https://github.com/lhajoosten/upkeep-bot/pull/252)) by [@lhajoosten](https://github.com/lhajoosten)
- refresh explicitly superseded stale drafts ([#255](https://github.com/lhajoosten/upkeep-bot/pull/255)) by [@lhajoosten](https://github.com/lhajoosten)
- provision verified upstream resolvers on demand ([#257](https://github.com/lhajoosten/upkeep-bot/pull/257)) by [@lhajoosten](https://github.com/lhajoosten)

### 🐛 Fixes

- categorize recurring publication failures ([#250](https://github.com/lhajoosten/upkeep-bot/pull/250)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- Update clap from 4.6.7 to 4.6.10 ([#256](https://github.com/lhajoosten/upkeep-bot/pull/256)) by [@up-keep-bot&#91;bot&#93;](https://github.com/up-keep-bot%5Bbot%5D)
- Update jiff from 1.0.3 to 1.1.1 ([#258](https://github.com/lhajoosten/upkeep-bot/pull/258)) by [@up-keep-bot&#91;bot&#93;](https://github.com/up-keep-bot%5Bbot%5D)

[Full changelog v0.10.0...v0.11.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.10.0...v0.11.0)

## v0.10.0

### ✨ Features

- schedule version-bound dependency drafts ([#244](https://github.com/lhajoosten/upkeep-bot/pull/244)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.9.0...v0.10.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.9.0...v0.10.0)

## v0.9.0

### ✨ Features

- centralize Upkeep monitoring and branch policy ([#211](https://github.com/lhajoosten/upkeep-bot/pull/211)) by [@lhajoosten](https://github.com/lhajoosten)
- persist protected publication receipt state ([#221](https://github.com/lhajoosten/upkeep-bot/pull/221)) by [@lhajoosten](https://github.com/lhajoosten)
- support explicit path exclusions ([#222](https://github.com/lhajoosten/upkeep-bot/pull/222)) by [@lhajoosten](https://github.com/lhajoosten)
- schedule approved workflow draft publication ([#224](https://github.com/lhajoosten/upkeep-bot/pull/224)) by [@lhajoosten](https://github.com/lhajoosten)
- support PEP 735 dependency groups ([#225](https://github.com/lhajoosten/upkeep-bot/pull/225)) by [@lhajoosten](https://github.com/lhajoosten)
- cover standalone projects and workspace settings ([#228](https://github.com/lhajoosten/upkeep-bot/pull/228)) by [@lhajoosten](https://github.com/lhajoosten)
- schedule dependency drafts with private caches ([#229](https://github.com/lhajoosten/upkeep-bot/pull/229)) by [@lhajoosten](https://github.com/lhajoosten)
- seed approved nested Python projects ([#233](https://github.com/lhajoosten/upkeep-bot/pull/233)) by [@lhajoosten](https://github.com/lhajoosten)
- seed approved public npm caches ([#240](https://github.com/lhajoosten/upkeep-bot/pull/240)) by [@lhajoosten](https://github.com/lhajoosten)

### 🐛 Fixes

- inventory pnpm workspaces in scheduler ([#217](https://github.com/lhajoosten/upkeep-bot/pull/217)) by [@lhajoosten](https://github.com/lhajoosten)
- classify redacted publisher failures ([#227](https://github.com/lhajoosten/upkeep-bot/pull/227)) by [@lhajoosten](https://github.com/lhajoosten)
- enforce approved cache seed scope ([#231](https://github.com/lhajoosten/upkeep-bot/pull/231)) by [@lhajoosten](https://github.com/lhajoosten)
- recognize local reusable workflow calls ([#236](https://github.com/lhajoosten/upkeep-bot/pull/236)) by [@lhajoosten](https://github.com/lhajoosten)
- bound larger public npm packuments ([#237](https://github.com/lhajoosten/upkeep-bot/pull/237)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- pin Rolling Release workflows to v1.1.0 ([#207](https://github.com/lhajoosten/upkeep-bot/pull/207)) by [@lhajoosten](https://github.com/lhajoosten)
- pin Lint Gate v0.8.0 and report nesting and parameter counts ([#208](https://github.com/lhajoosten/upkeep-bot/pull/208)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.8.1...v0.9.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.8.1...v0.9.0)

## v0.8.1

### 🐛 Fixes

- migrate bot secrets and publish lint checks ([#204](https://github.com/lhajoosten/upkeep-bot/pull/204)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- require scoped pull request titles ([#203](https://github.com/lhajoosten/upkeep-bot/pull/203)) by [@lhajoosten](https://github.com/lhajoosten)
- pin Rolling Release workflows to v0.12.1 ([#205](https://github.com/lhajoosten/upkeep-bot/pull/205)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.8.0...v0.8.1](https://github.com/lhajoosten/upkeep-bot/compare/v0.8.0...v0.8.1)

## v0.8.0

### ✨ Features

- refresh verified grouped drafts by fast-forward ([#190](https://github.com/lhajoosten/upkeep-bot/pull/190)) by [@lhajoosten](https://github.com/lhajoosten)
- verify groups of private Python wheel pins ([#191](https://github.com/lhajoosten/upkeep-bot/pull/191)) by [@lhajoosten](https://github.com/lhajoosten)
- verify monitoring handoffs and authenticate private pulls ([#193](https://github.com/lhajoosten/upkeep-bot/pull/193)) by [@lhajoosten](https://github.com/lhajoosten)
- guard changed proposals with verified prior reviews ([#194](https://github.com/lhajoosten/upkeep-bot/pull/194)) by [@lhajoosten](https://github.com/lhajoosten)
- publish one authorized CI pin as a GitHub draft ([#195](https://github.com/lhajoosten/upkeep-bot/pull/195)) by [@lhajoosten](https://github.com/lhajoosten)

### 📚 Documentation

- map v0.8 goals to verified Azure adoption limits ([#186](https://github.com/lhajoosten/upkeep-bot/pull/186)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- verify lockfile-only transitive npm remediation ([#187](https://github.com/lhajoosten/upkeep-bot/pull/187)) by [@lhajoosten](https://github.com/lhajoosten)
- retire legacy root files and consolidate project guidance ([#189](https://github.com/lhajoosten/upkeep-bot/pull/189)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.7.0...v0.8.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.7.0...v0.8.0)

## v0.7.0

### ✨ Features

- refresh a verified draft against an expected source head ([#174](https://github.com/lhajoosten/upkeep-bot/pull/174)) by [@lhajoosten](https://github.com/lhajoosten)
- verify private Python pins against the planned index ([#175](https://github.com/lhajoosten/upkeep-bot/pull/175)) by [@lhajoosten](https://github.com/lhajoosten)
- verify Dockerfile rescans before Azure delivery ([#176](https://github.com/lhajoosten/upkeep-bot/pull/176)) by [@lhajoosten](https://github.com/lhajoosten)
- collect and replay approved GitHub release evidence ([#177](https://github.com/lhajoosten/upkeep-bot/pull/177)) by [@lhajoosten](https://github.com/lhajoosten)
- prepare verified workspace patches for Azure drafts ([#178](https://github.com/lhajoosten/upkeep-bot/pull/178)) by [@lhajoosten](https://github.com/lhajoosten)
- recover staged GitHub and GitLab branches with receipts ([#180](https://github.com/lhajoosten/upkeep-bot/pull/180)) by [@lhajoosten](https://github.com/lhajoosten)
- verify lock-only fixes for hoisted npm leaves ([#181](https://github.com/lhajoosten/upkeep-bot/pull/181)) by [@lhajoosten](https://github.com/lhajoosten)
- inventory CI pins and preview verified release changes ([#182](https://github.com/lhajoosten/upkeep-bot/pull/182)) by [@lhajoosten](https://github.com/lhajoosten)
- select verified fallback release links with optional Foundry ([#184](https://github.com/lhajoosten/upkeep-bot/pull/184)) by [@lhajoosten](https://github.com/lhajoosten)
- attach verified public release links to workspace drafts ([#185](https://github.com/lhajoosten/upkeep-bot/pull/185)) by [@lhajoosten](https://github.com/lhajoosten)

### 🐛 Fixes

- verify and reuse container digests across channels ([#173](https://github.com/lhajoosten/upkeep-bot/pull/173)) by [@lhajoosten](https://github.com/lhajoosten)
- keep more release links in large grouped drafts ([#183](https://github.com/lhajoosten/upkeep-bot/pull/183)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.6.0...v0.7.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.6.0...v0.7.0)

## v0.6.0

### ✨ Features

- match public npm updates to recorded GitHub releases ([#165](https://github.com/lhajoosten/upkeep-bot/pull/165)) by [@lhajoosten](https://github.com/lhajoosten)
- prioritize advisory remediations within fixed run budgets ([#167](https://github.com/lhajoosten/upkeep-bot/pull/167)) by [@lhajoosten](https://github.com/lhajoosten)
- support private registry pulls in the monitor job ([#168](https://github.com/lhajoosten/upkeep-bot/pull/168)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- pin the monitor caller to the registry-aware provider ([#169](https://github.com/lhajoosten/upkeep-bot/pull/169)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.5.1...v0.6.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.5.1...v0.6.0)

## v0.5.1

### 🐛 Fixes

- support trusted Foundry proxies and explain fallback ([#163](https://github.com/lhajoosten/upkeep-bot/pull/163)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.5.0...v0.5.1](https://github.com/lhajoosten/upkeep-bot/compare/v0.5.0...v0.5.1)

## v0.5.0

### ✨ Features

- apply explicit dependency labels when creating drafts ([#146](https://github.com/lhajoosten/upkeep-bot/pull/146)) by [@lhajoosten](https://github.com/lhajoosten)
- explain dependency changes, release notes and security evidence ([#149](https://github.com/lhajoosten/upkeep-bot/pull/149)) by [@lhajoosten](https://github.com/lhajoosten)
- inventory workspaces and edit catalog and package pins ([#156](https://github.com/lhajoosten/upkeep-bot/pull/156)) by [@lhajoosten](https://github.com/lhajoosten)
- prepare explicit Dockerfile image and package overrides ([#159](https://github.com/lhajoosten/upkeep-bot/pull/159)) by [@lhajoosten](https://github.com/lhajoosten)
- add optional Foundry review questions with Entra ([#160](https://github.com/lhajoosten/upkeep-bot/pull/160)) by [@lhajoosten](https://github.com/lhajoosten)

### 🐛 Fixes

- distinguish absent release metadata from omitted links ([#161](https://github.com/lhajoosten/upkeep-bot/pull/161)) by [@lhajoosten](https://github.com/lhajoosten)

### 📚 Documentation

- record operational controls and measured readiness ([#114](https://github.com/lhajoosten/upkeep-bot/pull/114)) by [@lhajoosten](https://github.com/lhajoosten)
- add security reporting, code ownership and issue forms ([#125](https://github.com/lhajoosten/upkeep-bot/pull/125)) by [@lhajoosten](https://github.com/lhajoosten)
- start the README with a reproducible dependency update plan ([#126](https://github.com/lhajoosten/upkeep-bot/pull/126)) by [@lhajoosten](https://github.com/lhajoosten)
- add a reusable setup prompt for Azure Repos and Pipelines ([#158](https://github.com/lhajoosten/upkeep-bot/pull/158)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- promote successful protected main builds by SHA and edge ([#112](https://github.com/lhajoosten/upkeep-bot/pull/112)) by [@lhajoosten](https://github.com/lhajoosten)
- separate active PR validation and push reconciliation ([#113](https://github.com/lhajoosten/upkeep-bot/pull/113)) by [@lhajoosten](https://github.com/lhajoosten)
- enforce strict Lint Gate errors for every enabled rule ([#116](https://github.com/lhajoosten/upkeep-bot/pull/116)) by [@lhajoosten](https://github.com/lhajoosten)
- own version precedence and declaration identity ([#117](https://github.com/lhajoosten/upkeep-bot/pull/117)) by [@lhajoosten](https://github.com/lhajoosten)
- separate manifest lookup and baseline validation ([#118](https://github.com/lhajoosten/upkeep-bot/pull/118)) by [@lhajoosten](https://github.com/lhajoosten)
- separate exception validation and npm range parsing ([#119](https://github.com/lhajoosten/upkeep-bot/pull/119)) by [@lhajoosten](https://github.com/lhajoosten)
- isolate protection preflight and verification ([#122](https://github.com/lhajoosten/upkeep-bot/pull/122)) by [@lhajoosten](https://github.com/lhajoosten)
- isolate Simple API metadata and wheel validation ([#124](https://github.com/lhajoosten/upkeep-bot/pull/124)) by [@lhajoosten](https://github.com/lhajoosten)
- isolate npm publication and graph verification ([#127](https://github.com/lhajoosten/upkeep-bot/pull/127)) by [@lhajoosten](https://github.com/lhajoosten)
- separate discovery and lockfile ownership checks ([#128](https://github.com/lhajoosten/upkeep-bot/pull/128)) by [@lhajoosten](https://github.com/lhajoosten)
- identify superseded protected main images ([#129](https://github.com/lhajoosten/upkeep-bot/pull/129)) by [@lhajoosten](https://github.com/lhajoosten)
- isolate Azure replay endpoints ([#130](https://github.com/lhajoosten/upkeep-bot/pull/130)) by [@lhajoosten](https://github.com/lhajoosten)
- separate Azure and private feed rehearsal scenarios ([#131](https://github.com/lhajoosten/upkeep-bot/pull/131)) by [@lhajoosten](https://github.com/lhajoosten)
- separate local commands and delivery dispatch ([#132](https://github.com/lhajoosten/upkeep-bot/pull/132)) by [@lhajoosten](https://github.com/lhajoosten)
- separate feed access from registry inspection ([#133](https://github.com/lhajoosten/upkeep-bot/pull/133)) by [@lhajoosten](https://github.com/lhajoosten)
- separate advisory coverage and fix evidence ([#134](https://github.com/lhajoosten/upkeep-bot/pull/134)) by [@lhajoosten](https://github.com/lhajoosten)
- isolate release selection and report rendering ([#135](https://github.com/lhajoosten/upkeep-bot/pull/135)) by [@lhajoosten](https://github.com/lhajoosten)
- separate verified inputs, selection and resolution ([#136](https://github.com/lhajoosten/upkeep-bot/pull/136)) by [@lhajoosten](https://github.com/lhajoosten)
- separate patch checks and PR evidence rendering ([#137](https://github.com/lhajoosten/upkeep-bot/pull/137)) by [@lhajoosten](https://github.com/lhajoosten)
- separate draft validation and creation ([#140](https://github.com/lhajoosten/upkeep-bot/pull/140)) by [@lhajoosten](https://github.com/lhajoosten)
- isolate remote validation and draft reconciliation ([#141](https://github.com/lhajoosten/upkeep-bot/pull/141)) by [@lhajoosten](https://github.com/lhajoosten)
- separate operation dispatch and evidence staging ([#142](https://github.com/lhajoosten/upkeep-bot/pull/142)) by [@lhajoosten](https://github.com/lhajoosten)
- separate remote observation and evidence validation ([#143](https://github.com/lhajoosten/upkeep-bot/pull/143)) by [@lhajoosten](https://github.com/lhajoosten)
- isolate capacity and coordination decisions ([#144](https://github.com/lhajoosten/upkeep-bot/pull/144)) by [@lhajoosten](https://github.com/lhajoosten)
- separate publication and uncertain write recovery ([#145](https://github.com/lhajoosten/upkeep-bot/pull/145)) by [@lhajoosten](https://github.com/lhajoosten)
- verify interleaved frontend and backend dependency groups ([#152](https://github.com/lhajoosten/upkeep-bot/pull/152)) by [@lhajoosten](https://github.com/lhajoosten)
- exercise grouping and rollout configuration with offline uv ([#153](https://github.com/lhajoosten/upkeep-bot/pull/153)) by [@lhajoosten](https://github.com/lhajoosten)
- exercise npm and Python dependency workloads ([#154](https://github.com/lhajoosten/upkeep-bot/pull/154)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.4.2...v0.5.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.4.2...v0.5.0)

## v0.4.2

### 🐛 Fixes

- retry throttled reads within one deadline ([#107](https://github.com/lhajoosten/upkeep-bot/pull/107)) by [@lhajoosten](https://github.com/lhajoosten)
- replace yanked crates and preserve full advisory checks ([#109](https://github.com/lhajoosten/upkeep-bot/pull/109)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- require Lint Gate v0.5.0 analysis in quality ([#105](https://github.com/lhajoosten/upkeep-bot/pull/105)) by [@lhajoosten](https://github.com/lhajoosten)
- reuse Rust dependencies across portable runs and report hits ([#110](https://github.com/lhajoosten/upkeep-bot/pull/110)) by [@lhajoosten](https://github.com/lhajoosten)
- verify signed container evidence before promotion ([#111](https://github.com/lhajoosten/upkeep-bot/pull/111)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.4.1...v0.4.2](https://github.com/lhajoosten/upkeep-bot/compare/v0.4.1...v0.4.2)

## v0.4.1

### 🐛 Fixes

- update serde&#95;json to 1.0.157 ([#96](https://github.com/lhajoosten/upkeep-bot/pull/96)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- pin reusable workflows to sha ([#92](https://github.com/lhajoosten/upkeep-bot/pull/92)) by [@lhajoosten](https://github.com/lhajoosten)
- classify protected pushes with Rolling Release v0.10.2 ([#104](https://github.com/lhajoosten/upkeep-bot/pull/104)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.4.0...v0.4.1](https://github.com/lhajoosten/upkeep-bot/compare/v0.4.0...v0.4.1)

## v0.4.0

### ✨ Features

- support scheduled advisory preparation ([#90](https://github.com/lhajoosten/upkeep-bot/pull/90)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- pin Rolling Release v0.10.1 ([#89](https://github.com/lhajoosten/upkeep-bot/pull/89)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.3.0...v0.4.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.3.0...v0.4.0)

## v0.3.0

### ✨ Features

- report existing proposal evidence for changed candidates ([#79](https://github.com/lhajoosten/upkeep-bot/pull/79)) by [@lhajoosten](https://github.com/lhajoosten)
- preview and create verified draft merge requests ([#81](https://github.com/lhajoosten/upkeep-bot/pull/81)) by [@lhajoosten](https://github.com/lhajoosten)
- enforce a fixed per-run candidate publication budget ([#82](https://github.com/lhajoosten/upkeep-bot/pull/82)) by [@lhajoosten](https://github.com/lhajoosten)
- consume prepared runs on pipeline completion ([#83](https://github.com/lhajoosten/upkeep-bot/pull/83)) by [@lhajoosten](https://github.com/lhajoosten)
- prepare bounded fixed runs from plans ([#84](https://github.com/lhajoosten/upkeep-bot/pull/84)) by [@lhajoosten](https://github.com/lhajoosten)
- schedule fixed-run preparation ([#85](https://github.com/lhajoosten/upkeep-bot/pull/85)) by [@lhajoosten](https://github.com/lhajoosten)
- prepare verified advisory run artifacts ([#86](https://github.com/lhajoosten/upkeep-bot/pull/86)) by [@lhajoosten](https://github.com/lhajoosten)
- verify active draft receipts ([#87](https://github.com/lhajoosten/upkeep-bot/pull/87)) by [@lhajoosten](https://github.com/lhajoosten)

### 🐛 Fixes

- verify active receipt tree delta ([#88](https://github.com/lhajoosten/upkeep-bot/pull/88)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- pin the released Lint Gate v0.2.0 workflow ([#76](https://github.com/lhajoosten/upkeep-bot/pull/76)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.2.0...v0.3.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.2.0...v0.3.0)

## v0.2.0

### ✨ Features

- inspect npm and PyPI releases with bounded reads ([#46](https://github.com/lhajoosten/upkeep-bot/pull/46)) by [@lhajoosten](https://github.com/lhajoosten)
- report crates.io releases and registry source evidence ([#47](https://github.com/lhajoosten/upkeep-bot/pull/47)) by [@lhajoosten](https://github.com/lhajoosten)
- preview ecosystem-aware update policies ([#48](https://github.com/lhajoosten/upkeep-bot/pull/48)) by [@lhajoosten](https://github.com/lhajoosten)
- report lockfile resolutions and discovery coverage ([#49](https://github.com/lhajoosten/upkeep-bot/pull/49)) by [@lhajoosten](https://github.com/lhajoosten)
- preview lockfile updates and named groups ([#51](https://github.com/lhajoosten/upkeep-bot/pull/51)) by [@lhajoosten](https://github.com/lhajoosten)
- resolve and verify dependency patches offline ([#52](https://github.com/lhajoosten/upkeep-bot/pull/52)) by [@lhajoosten](https://github.com/lhajoosten)
- preview dependency PR content from verified patches ([#54](https://github.com/lhajoosten/upkeep-bot/pull/54)) by [@lhajoosten](https://github.com/lhajoosten)
- deliver verified updates with Entra workload identity ([#55](https://github.com/lhajoosten/upkeep-bot/pull/55)) by [@lhajoosten](https://github.com/lhajoosten)
- match Trivy advisories to installed dependencies ([#57](https://github.com/lhajoosten/upkeep-bot/pull/57)) by [@lhajoosten](https://github.com/lhajoosten)
- plan registry-backed advisory updates ([#58](https://github.com/lhajoosten/upkeep-bot/pull/58)) by [@lhajoosten](https://github.com/lhajoosten)
- verify remediation before publishing dependency patches ([#59](https://github.com/lhajoosten/upkeep-bot/pull/59)) by [@lhajoosten](https://github.com/lhajoosten)
- enforce scoped package exceptions and advisory deferrals ([#60](https://github.com/lhajoosten/upkeep-bot/pull/60)) by [@lhajoosten](https://github.com/lhajoosten)
- report coverage for each observed project ([#61](https://github.com/lhajoosten/upkeep-bot/pull/61)) by [@lhajoosten](https://github.com/lhajoosten)
- monitor dependencies from a reusable report-only pipeline ([#63](https://github.com/lhajoosten/upkeep-bot/pull/63)) by [@lhajoosten](https://github.com/lhajoosten)
- **Breaking:** require repository opt-in for scoped publication ([#64](https://github.com/lhajoosten/upkeep-bot/pull/64)) by [@lhajoosten](https://github.com/lhajoosten)
- route metadata through approved feeds ([#67](https://github.com/lhajoosten/upkeep-bot/pull/67)) by [@lhajoosten](https://github.com/lhajoosten)
- inspect CI statuses on the current PR iteration ([#69](https://github.com/lhajoosten/upkeep-bot/pull/69)) by [@lhajoosten](https://github.com/lhajoosten)
- verify private npm updates against approved publications ([#70](https://github.com/lhajoosten/upkeep-bot/pull/70)) by [@lhajoosten](https://github.com/lhajoosten)
- preview dependency PRs and inspect current refs ([#71](https://github.com/lhajoosten/upkeep-bot/pull/71)) by [@lhajoosten](https://github.com/lhajoosten)
- inspect and plan against Python Simple JSON feeds ([#73](https://github.com/lhajoosten/upkeep-bot/pull/73)) by [@lhajoosten](https://github.com/lhajoosten)
- enforce a per-target active dependency PR ceiling ([#74](https://github.com/lhajoosten/upkeep-bot/pull/74)) by [@lhajoosten](https://github.com/lhajoosten)
- create verified dependency draft pull requests ([#77](https://github.com/lhajoosten/upkeep-bot/pull/77)) by [@lhajoosten](https://github.com/lhajoosten)

### 🐛 Fixes

- recover accepted writes and concurrent branch reservations ([#56](https://github.com/lhajoosten/upkeep-bot/pull/56)) by [@lhajoosten](https://github.com/lhajoosten)
- recover completed pull requests on delivery retry ([#62](https://github.com/lhajoosten/upkeep-bot/pull/62)) by [@lhajoosten](https://github.com/lhajoosten)
- reject unapproved Git patch metadata changes ([#72](https://github.com/lhajoosten/upkeep-bot/pull/72)) by [@lhajoosten](https://github.com/lhajoosten)

### 🔧 Internal maintenance

- update pr template ([#50](https://github.com/lhajoosten/upkeep-bot/pull/50)) by [@lhajoosten](https://github.com/lhajoosten)
- rehearse the replacement rolling release controller ([#53](https://github.com/lhajoosten/upkeep-bot/pull/53)) by [@lhajoosten](https://github.com/lhajoosten)
- verify portable read-only CLI journeys ([#65](https://github.com/lhajoosten/upkeep-bot/pull/65)) by [@lhajoosten](https://github.com/lhajoosten)
- cancel superseded checks and cache Rust dependencies ([#66](https://github.com/lhajoosten/upkeep-bot/pull/66)) by [@lhajoosten](https://github.com/lhajoosten)
- pin scheduled monitoring to the protected provider commit ([#68](https://github.com/lhajoosten/upkeep-bot/pull/68)) by [@lhajoosten](https://github.com/lhajoosten)
- stage the Rolling Release v0.10.0 pilot ([#75](https://github.com/lhajoosten/upkeep-bot/pull/75)) by [@lhajoosten](https://github.com/lhajoosten)

[Full changelog v0.1.0...v0.2.0](https://github.com/lhajoosten/upkeep-bot/compare/v0.1.0...v0.2.0)

## v0.1.0 (2026-11-22)

Initial release of the captured repository state.

> Historical entries predate onboarding and may lack current release metadata. Review their sources and breaking warnings; no missing impact or migration instructions are inferred.

### ✨ Features

- Deliver Upkeep as a Linux&#47;amd64 container on GitHub Container Registry&#46; ([#14](https://github.com/lhajoosten/upkeep-bot/pull/14)) by [&#64;lhajoosten](https://github.com/lhajoosten)

### 📜 Historical changes

- &#91;historical PR&#93; Establish Rust workspace and quality gates ([#1](https://github.com/lhajoosten/upkeep-bot/pull/1)) by [&#64;lhajoosten](https://github.com/lhajoosten)
  - Historical context unavailable; review the linked source.
- &#91;historical PR&#93; Bring reviewed configuration and Python&#47;npm discovery into main ([#5](https://github.com/lhajoosten/upkeep-bot/pull/5)) by [&#64;lhajoosten](https://github.com/lhajoosten)
  - Historical context unavailable; review the linked source.
- &#91;historical PR&#93; Decode npm registry release metadata offline ([#6](https://github.com/lhajoosten/upkeep-bot/pull/6)) by [&#64;lhajoosten](https://github.com/lhajoosten)
  - Historical context unavailable; review the linked source.
- &#91;historical PR&#93; chore&#40;release&#41;&#58; bump release&#45;log to v0&#46;4&#46;1 ([#9](https://github.com/lhajoosten/upkeep-bot/pull/9)) by [&#64;lhajoosten](https://github.com/lhajoosten)
  - Historical context unavailable; review the linked source.
- &#91;historical PR&#93; chore&#40;readme&#41;&#58; add stylish README header ([#16](https://github.com/lhajoosten/upkeep-bot/pull/16)) by [&#64;lhajoosten](https://github.com/lhajoosten)
  - Historical context unavailable; review the linked source.

<details>
<summary>🔧 Internal maintenance</summary>

- Add a dry&#45;run release&#45;log workflow for Upkeep&#46; ([#7](https://github.com/lhajoosten/upkeep-bot/pull/7)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Make structured release context optional in Upkeep PRs&#46; ([#8](https://github.com/lhajoosten/upkeep-bot/pull/8)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Include the initial release&#45;log setup in the legacy metadata window&#46; ([#10](https://github.com/lhajoosten/upkeep-bot/pull/10)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Enable release&#45;log writes for Upkeep&#46; ([#11](https://github.com/lhajoosten/upkeep-bot/pull/11)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Skip redundant CI builds on generated release proposals&#46; ([#13](https://github.com/lhajoosten/upkeep-bot/pull/13)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Reduce CI runtime by parallelizing Rust and container checks and using a verified cargo&#45;deny binary&#46; ([#17](https://github.com/lhajoosten/upkeep-bot/pull/17)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Restore rolling release capture for the two already merged metadata errors&#46; ([#18](https://github.com/lhajoosten/upkeep-bot/pull/18)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Separate read&#45;only Release Log previews from release writes&#46; ([#35](https://github.com/lhajoosten/upkeep-bot/pull/35)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Prepare upkeep&#45;bot&#39;s release workflow for the provider repository rename&#46; ([#36](https://github.com/lhajoosten/upkeep-bot/pull/36)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Add an advisory complexity report&#46; ([#37](https://github.com/lhajoosten/upkeep-bot/pull/37)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Restore Rolling Release preview replay&#46; ([#39](https://github.com/lhajoosten/upkeep-bot/pull/39)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Record and reconcile the shared GitHub repository protection policy&#46; ([#41](https://github.com/lhajoosten/upkeep-bot/pull/41)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Use the shared Rolling Release workflow&#46; ([#42](https://github.com/lhajoosten/upkeep-bot/pull/42)) by [&#64;lhajoosten](https://github.com/lhajoosten)
- Start a fresh Upkeep Bot changelog series at v0&#46;1&#46;0 under release policy v2&#46; ([#44](https://github.com/lhajoosten/upkeep-bot/pull/44)) by [&#64;lhajoosten](https://github.com/lhajoosten)

</details>

<!-- release-log:pending:end -->
