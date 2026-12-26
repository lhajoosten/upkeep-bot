# TanStack Source dependency delivery

Status: offline preview implemented. Native publication blocked pending disposable-repository evidence.

The CLI reuses discovery, inventory, registry policy, preparation, patch replay, rendering and review identity. Source target data stays outside core. A proposal fingerprint identifies rendered content and cannot authorize publication. Runtime image receipts and workflow releases cannot substitute for dependency preparation.

## Operator preview

Use the existing `scan`, `inventory`, `plan`, `prepare-select` and `prepare` commands unchanged. Keep registry access in planning and use the established isolated resolver during preparation. Supply the same preparation evidence flags as `render-pr` to `upkeep source-preview --path . --target ../source.json`. Keep the descriptor outside the checkout. Example operator input using illustrative opaque IDs and a full base commit follows.

```json
{
  "owner": "lhajoosten",
  "repository": "consumer",
  "repository_id": "repo_123",
  "installation_id": "install_456",
  "branch": "main",
  "base_revision": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
}
```

The optional `rollout` uses shared policy defaults. Active PR budgets require remote inspection and are rejected. The preview checks the supplied base against preparation and replays the patch locally. It cannot confirm the remote base or installation. A deferred result grants no write permission. `source-publish` returns policy deferrals or fails with exit 5 before acquiring credentials. `workflow-pins --source FILE` returns exit 4 because TypeScript workflows have no verified reusable YAML pin contract here.

## Capability matrix and rollout gates

| Capability | Evidence required before enabling writes |
| --- | --- |
| Repository identity and contents | Match immutable repository ID, owner/name and single-repository installation against independent provider reads. |
| Exact refs and Git authentication | Fetch the protected default ref at the receipt SHA in isolated Git. Verify installation-token push and create-only ref leases without candidate hooks, credential helpers or URL secrets. |
| Draft creation and editing | Confirm native draft creation and independent readback of draft state, bot identity, both repositories, refs, commit, title and body. Block edits until conditional updates are proven. |
| Protection and races | Verify default-branch write denial, proposal ownership and durable single-writer reservation per scope. Reconcile ambiguous outcomes by exact readback. Preserve foreign refs and human edits. |
| Scheduling and manual dispatch | Verify native trigger semantics and protected workflow revision before installing TypeScript consumer workflows. Keep recurring writes disabled. |
| CI credentials | Verify job issuer, audience, installation, repository, workflow, protected ref, revision, expiry and replay protection. Separate secret-free scans and receipt production from publication. Validate image digest and registry egress. |
| Cards and status | Omitted. Never report policy success for incomplete evidence. |

No live capability in this table has been verified from the supplied snapshot. Do not substitute ready-for-review PRs, personal tokens or another forge. No hosted endpoint or event subscription is required for offline preview.

## Registration and recovery

1. With owner approval, register `upkeep-bot` under `lhajoosten`. Request only `contents:read`, `contents:write`, `pulls:read` and `pulls:create`. Omit merge, administrative and surface grants.
2. Have a human install on one disposable repository. Record the repository and installation IDs separately from candidate-controlled files. Confirm the `upkeep-bot[app]` identity and default-branch protection.
3. Keep the app secret in protected operator infrastructure. Before enabling delivery, validate short-lived installation token issuance, expiration, revocation and single-repository scope. Never expose the secret to candidate CI, Git URLs or logs.
4. Exercise report-only first. Record the input commit, image digest, run and draft URLs, fresh-checkout lockfile verification, concurrent writer and interrupted creation results. Require owner review before enabling recurring writes.
5. On stale base regenerate preparation. On ambiguous creation inspect the existing proposal before retrying. On denied grants disable publication and check installation scope. Revoke compromised credentials and rotate the app secret. Preserve branches and proposals during rollback.

References: [Apps](https://source.tanstack.com/docs/apps), [app setup](https://source.tanstack.com/docs/apps/build), [CI identity](https://source.tanstack.com/docs/apps/ci-identity), [REST](https://source.tanstack.com/docs/rest).

Snapshot `a4a4dfa2246c3f9012c0b9ed7983959013a5c4b9` supplied no live forge or shell access. Current main, native transport, installation-token lifecycle, protected CI templates, remote race handling and end-to-end draft delivery remain unverified and outstanding. No test execution or deployment evidence is claimed.
