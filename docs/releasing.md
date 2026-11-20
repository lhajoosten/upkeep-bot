# Release proposal previews

The GitHub Actions caller uses release-log v0.4.1 to preview the first Upkeep release after a PR merges into `main`. It pins the reusable workflow and tool to the same commit. Keep `write: false` while reviewing the preview. [Release-log consumer setup](https://github.com/lhajoosten/release-log/blob/v0.4.1/docs/release-workflow.md#reusable-workflow-and-callers)

The first release starts at `0.1.0`. The initial Upkeep commit is the exclusive changelog baseline. The `main` commit that merged PR #9 is the fixed cutoff for accepting legacy PR metadata. It covers the initial release-log setup in PRs #7–#9, whose authored commits used scopes. Keep both configured SHAs fixed. For subsequent PRs, use a scoped conventional PR title such as `fix(config): reject duplicate settings` and unscoped conventional commit subjects such as `fix: reject duplicate settings`. Release context is optional. If you include the block from the PR template, fill it in completely. When the block is absent, release-log uses the title and warns that context is missing. [Initial adoption](https://github.com/lhajoosten/release-log/blob/v0.4.1/docs/initial-adoption.md)

To run a preview, install the GitHub App on Upkeep with Contents and Pull requests write permissions. Store the private key as the Actions secret `RELEASE_APP_PRIVATE_KEY`, then set `RELEASE_APP_ID` and `RELEASE_BOT_USER_ID` as Actions variables. The caller skips the preview job until both IDs are set. If the onboarding PR has already merged, the next qualifying merge triggers a preview.

Review the Actions output for release membership, the proposed version, and the change to the Cargo manifests and lockfile. Enabling proposal, tag, and GitHub Release writes requires a separate reviewed workflow change.
