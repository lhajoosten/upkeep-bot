# Stage a GitHub or GitLab draft for recovery

Use two-step publication when the branch and draft must be created by separate invocations. Both invocations need the usual publish authorization and the same trusted preparation evidence, target, template and review notes. This works for individual and grouped candidates. A changed base, patch or logical group yields a different source branch. Changed candidates do not replace or close existing reviews.

Use a Unix runner with a filesystem that supports syncing both files and directories. The two-step flags are rejected on other platforms before any provider request. Upkeep syncs each new receipt and claim file and its containing directory before reporting the stage or submitting the draft. A sync failure stops the operation and requires investigation.

Use a private, persistent runner directory **outside the checkout**. Keep exactly one path per attempt, shared by every participating runner on storage supporting exclusive creation. Protect the directory from repository authors and concurrent modification. The receipt contains a commit ID and input fingerprint, and its authority comes from this trusted storage. Never accept receipts from a pull request, copy them to new paths, or restore a stale snapshot. Restrict writes to the proposed branch namespace to the bot.

For [GitHub](github-delivery.md), use a fresh path for the first command and the identical path for the second.

```sh
upkeep github-publish --target .upkeep/github.json --report prepared.json \
  --patch update.patch --stage-branch /private/upkeep/job-42.json
upkeep github-publish --target .upkeep/github.json --report prepared.json \
  --patch update.patch --resume-branch /private/upkeep/job-42.json
```

For [GitLab](gitlab-delivery.md), substitute `gitlab-publish` and the GitLab target. Neither provider updates or deletes existing branches.

- Wait for `observation.outcome: staged` before resuming. Upkeep reserves the receipt path before writing a new branch. It records a receipt only after positive branch creation and readback. An empty file is never proof of ownership. A failed stage or an ambiguous branch creation with no valid receipt needs investigation.
- Resume verifies the target, bot, submission text, branch and expected commit again. GitHub checks the single parent and complete tree. GitLab reconstructs the deterministic commit. Existing matching drafts report `existing`. Conflicting, retargeted, edited or closed reviews block creation. A missing branch cannot be recreated from a receipt.
- Before submitting, resume exclusively creates a sibling `.sent` marker. Keep it with the original receipt. An identical retry can verify a visible draft but cannot submit again, even if the request timed out or the review listing is stale. An interruption between claiming the marker and submitting can leave no draft. Stop other writers and inspect provider history before taking any manual action. Never remove the marker to force another submission.

This protocol cannot atomically lock remote refs and review metadata. The marker coordinates access to one trusted path. It cannot protect against unrelated publishers, tampering with runner storage, or simultaneous human changes. The default one-step commands still refuse unproven orphan branches. Loopback receipts cannot authorize hosted publication.

## Carry a previous review across changed candidates

The default source ref identifies an exact candidate. A new patch or base can therefore produce a new ref even for the same package or named group. To avoid a second draft, **retain the full successful publication JSON in trusted runner storage** and pass it with `--prior-publication` on subsequent publish attempts for that logical update. Use the same option and prior output in both steps of a staged handoff. This option is independent of the Unix-only stage and resume flags.

```sh
upkeep github-publish --target .upkeep/github.json --report prepared.json \
  --patch update.patch --prior-publication /private/upkeep/frontend-last.json \
  > /private/upkeep/frontend-attempt.json
```

For GitLab, use `gitlab-publish` with the GitLab target. Never redirect to the prior input. Keep the last confirmed publication for each target, branch and logical update until a successful `created`, `reconciled` or `existing` result for that update replaces it. The initial publication needs no prior input. To migrate a still-open draft, rerun its original verified publication with this version of Upkeep to obtain the receipt. Older output and stage-only receipts do not contain `observation.review` and cannot serve as prior evidence.

The receipt binds the provider, replay versus live mode, target, bot, logical update, source ref, commit, title, description and proposed member versions. A named group keeps its logical identity when members change. For an individual update, the identity includes ecosystem, manifest, declaration group and package. Upkeep validates the direct provider review by native ID and checks its source ref. Changed text, a different owner or head, retargeting, a missing active ref or a draft promoted to ready for review stops publication. The command never rewrites an existing ref or review.

| Verified prior state | Result |
| --- | --- |
| Same active draft and candidate | Recheck current content and review history, then report `existing`. |
| Active draft with a different candidate | Defer with `changed_candidate` and the prior review ID. Resolve the existing review before proceeding. |
| Closed or merged with the same proposed members and versions | Defer with `closed_review` even if the patch or base changed. A deleted source is allowed when the provider retains exact closed review evidence. |
| Closed or merged with a new member set or version on a different candidate ref | Run normal creation and conflict checks against that ref. |

Compare `publication`, `reason` and `observation.outcome` before advancing stored state. On deferral, the top-level proposal describes the attempted update while `observation.review` remains the earlier review. Retain the prior file on errors. The review receipt is separate from the one-attempt branch receipt and its `.sent` marker.

This is an opt-in check against one retained review, not a search across historical branches. Without prior output, only the candidate-specific history can block publication. Serialize runners for each logical update and restrict access to the stored output. A stale or missing prior file and concurrent provider edits cannot be resolved by a cross-service transaction. Local replay covers the guard. Hosted GitHub and GitLab validation remains outstanding.
