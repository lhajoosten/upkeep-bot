# Rolling releases

On merged PRs, the legacy GitHub Actions workflow previews releases with `ghcr.io/lhajoosten/release-log:latest` and a read-only App token. A separate SHA-pinned writer independently recomputes the release before using its own token to open or update the proposal. The writer verifies the exact landing before creating the tag and GitHub Release. It uses no preview outputs or artifacts.

Writes are enabled when the App is configured. Set the Actions variable `RELEASE_LOG_WRITE_ENABLED` to `false` to keep previews and disable writes.

Manual dispatch of **Rolling Release** on `main` rehearses the replacement provider against the current repository and its existing stable tags. It uses the read-only workflow token. The fallback App login `rolling-release-log[bot]` corresponds to the configured bot user ID. Set `ROLLING_RELEASE_BOT` when changing that identity. The preview pins the provider commit because the proposed `consumer-v1` channel was unavailable at adoption. [Pinned preview workflow](https://github.com/lhajoosten/rolling-release/blob/fc38b82798496c6fb268251e0d57ba13d73b3eb3/.github/workflows/release-propose.yaml)

Before switching the merged-PR trigger to the new controller, compare the preview's starting tag and proposed Cargo version with the existing release state. Reconcile the legacy proposal branch and choose one image publisher that preserves Upkeep's smoke test, Grype gate, provenance labels and stable tag behavior. The new provider's publish job also writes GHCR images. Roll back the manual rehearsal by reverting the caller change. [Provider publication workflow](https://github.com/lhajoosten/rolling-release/blob/fc38b82798496c6fb268251e0d57ba13d73b3eb3/.github/workflows/release-publish.yaml)

The first release starts at `0.1.0`. The initial Upkeep commit is the exclusive changelog baseline. The `main` commit that merged PR #9 is the fixed cutoff for accepting legacy PR metadata. It covers the initial release-log setup in PRs #7–#9, whose authored commits used scopes. Keep both configured SHAs fixed. For subsequent PRs, use a scoped conventional PR title such as `fix(config): reject duplicate settings` and unscoped conventional commit subjects such as `fix: reject duplicate settings`. Release context is optional. If you include the block from the PR template, fill it in completely. When the block is absent, release-log uses the title and warns that context is missing. [Initial adoption](https://github.com/lhajoosten/rolling-release/blob/v0.4.1/docs/initial-adoption.md)

Install the GitHub App on Upkeep with Contents and Pull requests write permissions. Store the private key as the Actions secret `RELEASE_APP_PRIVATE_KEY`, then set `RELEASE_APP_ID` and `RELEASE_BOT_USER_ID` as Actions variables. The caller skips the release job until both IDs are set.

Before merging the generated release proposal, review its version, changelog entries and PR attribution, and the changes to the Cargo manifests and lockfile.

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
