# Native release drafts

Run `src ci start rolling-release-preview --ref main` for the read-only plan. To prepare a review, run `src ci start rolling-release-draft --ref main` from this repository. Only the protected manual job can push to `release/next` and create a draft. It has no tag or publication permission. Source keeps the job credential on the native transport. Public pull request and commit evidence is read anonymously.

The workflow checks the pinned planner, verifies merged PRs back to the latest tag, generates the exact Cargo files, changelog and review record, and confirms the remote ref and PR after creation. Repeating the same request reuses an identical bot-owned draft. If main moves, another proposal exists, or the notes or generated tree differ, inspect the run before taking action. Never force-push a proposal.

Leave the proposal in draft until its checks pass and publication is configured. This workflow does not publish on merge.

The imported v0.12.0 branch still points to the merged head of #264. Only that specific head can advance to the first native proposal. The job compares its tree with the tagged landing, verifies the merged pull request and preserves the previous head as a second parent. Git rejects changes to the old ref during that push.
