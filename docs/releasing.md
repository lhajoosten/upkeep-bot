# Rolling releases

The GitHub Actions caller runs release-log after a PR merges into `main`. It pins the reusable workflow and tool to the same commit. With `write: true`, release-log opens or updates a release proposal. Merging the verified proposal lets release-log create the tag and GitHub Release. [Release-log consumer setup](https://github.com/lhajoosten/release-log/blob/v0.5.0/docs/release-workflow.md#reusable-workflow-and-callers)

For a manual upgrade, update both pins to the new release-log commit and retain any producer needed to verify the latest release or an open proposal. The caller retains v0.4.1 in `verification-runtimes` so release-log can verify Upkeep's first release proposal.

The first release starts at `0.1.0`. The initial Upkeep commit is the exclusive changelog baseline. The `main` commit that merged PR #9 is the fixed cutoff for accepting legacy PR metadata. It covers the initial release-log setup in PRs #7–#9, whose authored commits used scopes. Keep both configured SHAs fixed. For subsequent PRs, use a scoped conventional PR title such as `fix(config): reject duplicate settings` and unscoped conventional commit subjects such as `fix: reject duplicate settings`. Release context is optional. If you include the block from the PR template, fill it in completely. When the block is absent, release-log uses the title and warns that context is missing. [Initial adoption](https://github.com/lhajoosten/release-log/blob/v0.4.1/docs/initial-adoption.md)

Install the GitHub App on Upkeep with Contents and Pull requests write permissions. Store the private key as the Actions secret `RELEASE_APP_PRIVATE_KEY`, then set `RELEASE_APP_ID` and `RELEASE_BOT_USER_ID` as Actions variables. The caller skips the release job until both IDs are set.

Before merging the generated release proposal, review its version, changelog entries and PR attribution, and the changes to the Cargo manifests and lockfile.

## Container images

The Container release workflow starts when the release App creates a canonical stable Git tag containing the workflow. It checks out the tagged commit, verifies the Cargo CLI version and builds the locked Linux/amd64 image. It smoke-tests that image with an offline fixture scan and gates publication on Grype's High and Critical findings, including unfixed findings. It uploads the scan report and publication evidence for 90 days. [Release-log's container delivery pattern](https://github.com/lhajoosten/release-log/blob/v0.5.0/docs/container-release.md)

`ghcr.io/lhajoosten/upkeep-bot:vMAJOR.MINOR.PATCH` identifies a version. `ghcr.io/lhajoosten/upkeep-bot:latest` tracks the highest published stable version and shares that version's manifest digest. Use the `ghcr.io/lhajoosten/upkeep-bot@sha256:…` reference in the run summary or `publication.json` to pin deployments.

The first successful tag run creates the GHCR package with the workflow's `GITHUB_TOKEN`. Check the package's Actions access if it already exists, and authenticate pulls while the package is private. Package visibility is managed separately in GitHub. [GitHub Container Registry documentation](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry)

The image runs a static musl executable in a `scratch` runtime. It includes dependency and musl notices and the original source archive for the MPL-licensed `version-ranges` crate under `/usr/share/doc/upkeep/third-party/`. [Musl copyright notice](https://git.musl-libc.org/cgit/musl/plain/COPYRIGHT?h=v1.2.5)

To test the image locally from the repository root:

```sh
docker build --platform linux/amd64 --provenance=false --tag upkeep:local .
docker run --rm upkeep:local --version
```

For a transient failure, rerun the original tag job. If the version is already in GHCR, the job verifies its source, pulls by digest, and repeats the smoke test and vulnerability scan before reconciling `latest`. A conflicting version stops the job. The workflow is the sole writer for the stable and `latest` tags. Tags created before the workflow landed, including `v0.1.0`, are outside this publication path.
