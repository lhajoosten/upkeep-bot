# Native release drafts

Run `src ci start rolling-release-preview --ref main` for the read-only plan. To prepare a review, run `src ci start rolling-release-draft --ref main` from this repository. Only the protected manual job can push to `release/next` and create a draft. It has no tag or publication permission. Source keeps the job credential on the native transport. Public pull request and commit evidence is read anonymously.

The workflow checks the pinned planner, verifies merged PRs back to the latest tag, generates the exact Cargo files, changelog and review record, and confirms the remote ref and PR after creation. Repeating the same request reuses an identical bot-owned draft. If main moves, another proposal exists, or the notes or generated tree differ, inspect the run before taking action. Never force-push a proposal.

Keep the proposal in draft until all required checks pass and the native `v*` tag rule is active. A maintainer marks it ready and squash-merges it through the normal protected review flow. Preserve the generated release title and PR number in the squash subject.

The imported v0.12.0 branch still points to the merged head of #264. Only that specific head can advance to the first native proposal. The job compares its tree with the tagged landing, verifies the merged pull request and preserves the previous head as a second parent. Git rejects changes to the old ref during that push.

## Refresh an existing draft

After main advances, regenerate the plan on the new protected commit. Review the generated files, changelog, version and release notes. Keep the existing bot-owned PR in draft. A maintainer can fast-forward its branch to a commit with the new main as first parent and the previous proposal as second parent. Use the exact generated title as the commit subject and the exact generated title and Markdown for the same PR.

Run the draft job again. It checks the current tree and rebuilds the previous review using the same pinned planner and verified merged PRs. A changed baseline, an extra file or mismatched notes stops the job. The job never rewrites an existing proposal or edits its title or body.

## Publish or resume the latest release

The separate `rolling-release-publish` job runs on protected main. A push without a changed review record does no publication work. The job checks the single parent, regenerated files, merged bot PR, original head tree and exact notes. It checks the current main and protected tag rules before writing, then reads back the stable tag and Source release. Its only push grant is for tags. The draft job cannot publish.

For an interrupted publication, verify the full merge SHA of the latest release PR and run the following from the repository. This can create a public Source release.

```sh
src ci start rolling-release-publish --ref main -f retryLanding="$LANDING"
```

A matching tag and release are reused. Investigate any difference before restarting. Never move a tag. A separate [image build and test](./docker-hub.md) follows successful publication. The native tag job has no registry credential.
