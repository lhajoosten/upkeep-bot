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
