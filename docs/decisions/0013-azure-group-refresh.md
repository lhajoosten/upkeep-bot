# Append verified group updates without editing reviewer text

Azure compares the expected source object ID during a ref update. A pull request metadata change cannot be committed atomically with that ref update. Updating the description first could misrepresent the active commit, and changing it afterwards could overwrite a concurrent reviewer edit.

Routine groups may opt into fixed review instructions and immutable candidate details on each source commit. The group keeps its logical identity and PR. Each staged child is checked against its parent for the exact incremental edits and against the original target for the entire resulting tree. This lets removed group members return to their target state without rewriting history or granting force push.

The history is bounded to 32 commits. Staging and retry identities bind the expected head and both preparation reports. A target change requires separate review. Advisory and runtime proposals retain their mandatory candidate-specific descriptions. The operator-assisted path remains available for drafts that use the original single-commit format.
