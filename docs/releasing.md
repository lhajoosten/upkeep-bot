# Releasing Upkeep Bot

## Rolling Release pilot

The caller pins the release cycle and release proposal verifier to Rolling Release v0.10.0. Ordinary PRs retain the existing Rust, Windows, macOS and container gates. The existing required `quality` check also requires the provider verifier for a same-repository `release/next` PR targeting `main`. [Rolling Release consumer setup](https://github.com/lhajoosten/rolling-release/blob/v0.10.0/docs/consumer-setup.md)

The stable release boundary is `v0.1.0` at `34a6d49ef01840de33da11c40cc91bc7656d971c`. The legacy bootstrap commits, old release landings and both commit-message repairs are ancestors of that tag. The existing changelog and legacy capture remain in Git. Leave `ROLLING_RELEASE_START_SHA` unset so the provider uses the stable tag.

The existing release App ID, private key and bot login are reused. The replacement caller stays paused until an administrator sets `ROLLING_RELEASE_V010_ENABLED=true` after reviewing the read-only dispatch and restricting creation, updates and deletion of `release/next` to the release App. Before cutover, confirm there are no outstanding legacy proposals or publication runs. The caller also honors `RELEASE_LOG_WRITE_ENABLED=false`.

To preview, dispatch **Rolling Release** without a retry number. It reads the default branch with the read-only runner token. Review the stable boundary, selected PRs, version and proposed file changes before enabling writes. A manual retry by PR number requires protected `main` and enabled writes. Merge each release proposal only after its version, changelog and Cargo changes have been reviewed.

The release cycle receives `image-enabled: 'false'`. It owns the stable Git tag and GitHub Release. The tag-triggered Upkeep workflow owns GHCR publication and retains its smoke test and Grype gate. The Rolling Release pilot needs no GHCR setting change.

To roll back, pause the replacement writer with `ROLLING_RELEASE_V010_ENABLED=false`, allow active publication attempts to settle, then revert the caller and CI together. Check for existing proposals and stable tags before enabling the prior caller. Preserve the release App settings and release history throughout.

## Container images

The Container release workflow starts when the release App creates a canonical stable Git tag containing the workflow. It checks out the tagged commit, verifies the Cargo CLI version and builds the locked Linux/amd64 image. It smoke-tests that image with an offline fixture scan and gates publication on Grype's High and Critical findings, including unfixed findings. It uploads the scan report and publication evidence for 90 days. [Release-log's container delivery pattern](https://github.com/lhajoosten/rolling-release/blob/v0.5.0/docs/container-release.md)

`ghcr.io/lhajoosten/upkeep-bot:vMAJOR.MINOR.PATCH` identifies a version. `ghcr.io/lhajoosten/upkeep-bot:latest` tracks the highest published stable version and shares that version's manifest digest. Use the `ghcr.io/lhajoosten/upkeep-bot@sha256:…` reference in the run summary or `publication.json` to pin deployments.

The first successful tag run creates the GHCR package with the workflow's `GITHUB_TOKEN`. Check the package's Actions access if it already exists, and authenticate pulls while the package is private. Package visibility is managed separately in GitHub. [GitHub Container Registry documentation](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry)

The image runs a static musl executable in a `scratch` runtime. It includes dependency and musl notices and the original source archive for the MPL-licensed `version-ranges` crate under `/usr/share/doc/upkeep/third-party/`. [Musl copyright notice](https://git.musl-libc.org/cgit/musl/plain/COPYRIGHT?h=v1.2.5)

To test the image locally from the repository root:

```sh
docker build --platform linux/amd64 --provenance=false --tag upkeep:local .
docker run --rm upkeep:local --version
```

For a transient failure, rerun the original tag job. If the version is already in GHCR, the job verifies its source, pulls by digest, and repeats the smoke test and vulnerability scan before reconciling `latest`. A conflicting version stops the job. The workflow is the sole writer for the stable and `latest` tags. Tags created before the workflow landed, including `v0.1.0`, are outside this publication path.
