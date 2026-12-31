# Releasing Upkeep Bot

## Source and Docker Hub

The [Source caller](../.source/workflows/rolling-release.ts) and [module lock](../.source/src.lock) pin Rolling Release v1.3.3 at `708f7d540a9614c2ec0f301c0422f4cb074b310d`. [Check the release and Docker Hub image](container-evidence.md) independently. Do not publish stable V1 until the [qualification requirements](v1-qualification.md) are met, Rolling Release V2 is released and separately adopted and the major policy is explicitly approved.

## Private qualification with v1.0.0-rc.2

Only the reviewed merge into `v1/integration` is eligible for this prerelease.
Verify its parents and tree, run `bash scripts/verify-local.sh`, and check all
workspace versions and the packaged executable. The normal caller requires
protected main. Leave it and the last stable review record unchanged.

Use only a fresh `v1.0.0-rc.2` tag at that landing and mark the Source release
as a prerelease. Protect the exact Docker Hub tag against overwrites before
publishing. Verify the pulled Linux amd64 digest, revision, version, notices
and locked dependencies with `bash scripts/check-container.sh IMAGE 1.0.0-rc.2`.
Do not update production pins, aliases or the stable release. Record live
provider outcomes separately from local rehearsals.

## Historical GitHub Rolling Release

The caller pins the release cycle and release proposal verifier to Rolling Release v0.10.2. Ordinary PRs retain the existing Rust, Windows, macOS and container gates. The existing required `quality` check also requires the provider verifier for a same-repository `release/next` PR targeting `main`. [Rolling Release consumer setup](https://github.com/lhajoosten/rolling-release/blob/v0.10.2/docs/consumer-setup.md)

Each push to protected `main` starts the release cycle. The provider serializes writes for the repository. With writes enabled, the provider uses read-only access to match the pushed commit to a merged PR before requesting App credentials. An ordinary merge refreshes the release proposal. Merging a verified release proposal promotes the release. A direct push without a matching PR schedules no release work. If the lookup fails or returns ambiguous results, inspect the **classify-push** job before rerunning the original push workflow.

Keep both provider references on the same reviewed commit. Upgrade the trigger and both references together. The proposal verifier runs in Rust CI, so the release caller needs only the push and manual dispatch events.

The original stable release boundary was `v0.1.0` at `34a6d49ef01840de33da11c40cc91bc7656d971c`. The legacy bootstrap commits, old release landings and both commit-message repairs are ancestors of that tag. Rolling Release reads the [legacy snapshot](https://github.com/lhajoosten/upkeep-bot/blob/34a6d49ef01840de33da11c40cc91bc7656d971c/.release-log/inputs.json) from that historical commit. Keep the current `.rolling-release/review.json` in the repository for proposal verification. Leave `ROLLING_RELEASE_START_SHA` unset so the provider uses the latest stable tag.

Configure `RELEASE_APP_ID`, the `ROLLING_RELEASE_PRIVATE_KEY` secret and the `ROLLING_RELEASE_BOT` login. Restrict creation, updates and deletion of `release/next` to the release App. Writes require `ROLLING_RELEASE_V010_ENABLED=true` and are paused by `RELEASE_LOG_WRITE_ENABLED=false`.

To preview, dispatch **Rolling Release** without a retry number. It reads the default branch with the read-only runner token. Review the stable boundary, selected PRs, version and proposed file changes before enabling writes. A manual retry by PR number requires protected `main` and enabled writes. Merge each release proposal only after its version, changelog and Cargo changes have been reviewed.

The release cycle receives `image-enabled: 'false'`. It owns the stable Git tag and GitHub Release. The Upkeep Container release workflow owns GHCR publication and retains its smoke test and Grype gate. Keep image publication disabled in the provider to avoid competing writers.

To roll back, pause the writer with `ROLLING_RELEASE_V010_ENABLED=false`, allow active publication attempts to settle, then revert the caller and CI together. Check for existing proposals and stable tags before enabling the prior caller. Preserve the release App settings and release history throughout.

## Historical GHCR container images

See [container evidence](container-evidence.md) for staging, signing, independent verification and rollback.

The same workflow publishes `sha-<full commit>` and `edge` after Rust CI passes on the current protected main revision. It publishes stable images when the release App creates a canonical stable Git tag containing the workflow. It checks out the tagged commit, verifies the Cargo CLI version and either builds the locked Linux/amd64 image or [reuses a verified digest for that exact revision](container-evidence.md#matching-a-build-across-channels). It smoke-tests that image with an offline fixture scan and gates publication on Grype's High and Critical findings, including unfixed findings. It uploads the scan report and publication evidence for 90 days. [Release-log's container delivery pattern](https://github.com/lhajoosten/rolling-release/blob/v0.5.0/docs/container-release.md)

`ghcr.io/lhajoosten/upkeep-bot:vMAJOR.MINOR.PATCH` identifies a version. `ghcr.io/lhajoosten/upkeep-bot:latest` tracks the highest published stable version and shares that version's manifest digest. Use the `ghcr.io/lhajoosten/upkeep-bot@sha256:…` reference in the run summary or `publication.json` to pin deployments.

The first successful tag run creates the GHCR package with the workflow's `GITHUB_TOKEN`. Check the package's Actions access if it already exists, and authenticate pulls while the package is private. Package visibility is managed separately in GitHub. [GitHub Container Registry documentation](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry)

The image runs a static musl executable in a `scratch` runtime. It includes dependency and musl notices and the original source archive for the MPL-licensed `version-ranges` crate under `/usr/share/doc/upkeep/third-party/`. [Musl copyright notice](https://git.musl-libc.org/cgit/musl/plain/COPYRIGHT?h=v1.2.5)

To test the image locally from the repository root:

```sh
docker build --platform linux/amd64 --provenance=false --tag upkeep:local .
docker run --rm upkeep:local --version
```

For a transient failure, rerun the original tag job. If the version is already in GHCR, the job verifies its source, pulls by digest, and repeats the smoke test and vulnerability scan before reconciling `latest`. A conflicting version stops the job. The workflow is the sole writer for the stable and `latest` tags. Tags created before the workflow landed, including `v0.1.0`, are outside this publication path.
