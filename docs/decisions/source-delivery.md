# Keep Source delivery report-only by default and isolate draft writes to the approved pilot

Use the shared planner, isolated resolver, patch verification, PR renderer and deterministic group identity. Keep Source DTOs, installation authorization and forge I/O in the CLI adapter. Local preview cannot grant permission to write. A read-only installation preflight allows operators to verify the identity and scopes without allowing repository mutations.

| Capability | Verified interface and implementation decision |
| --- | --- |
| Repository and contents | The REST repository identity includes an immutable ID, owner, name, default branch and object format. Upkeep verifies metadata and replays local committed files. |
| Exact refs and Git push | HTTPS Git works for the authenticated Source CLI account in the upkeep-bot clone. App installation tokens are documented for repository REST. App-token Git receive-pack, create-only ref leases and default-branch protection still need disposable-repository evidence. |
| Draft creation and state | POST pulls documents explicit base/head branch names and native draft. GET pull detail has draft, author and stored comparison SHAs. The documented create request has no expected base/head SHA condition or idempotency key. Read-before-write and readback cannot prevent a stale or duplicate mutation. The disposable writer calls it only after the create-only ref claim and exact ref readback. Upkeep withholds the receipt if readback detects drift. |
| Draft changes and retries | Source documents ready conversion and metadata changes. The write pilot lets one confirmed ref creator POST. Other attempts only reconcile exact drafts. Inspection surfaces conflicting or edited drafts. The writer provides no update, refresh, deletion or repeated POST. |
| CI dispatch and schedules | Native TypeScript manual and schedule triggers are documented. Examples opt in only to offline scans and report-only public-registry plans. |
| CI credentials | Source supports authenticated app job claims. End-to-end protected artifact handoff, claim verification and replay prevention remain required before any job can publish. |
| Branch rules and cards | Source documents rules applying to apps. Confirm protected default-branch denial and install scope in a disposable pilot. Cards are optional and omitted. |

The pilot should run report-only first, then verify app-token Git transport, install revocation and grant denial, base movement, ambiguous creation, simultaneous group writers and human edits. Require proof of exact-base and exact-head mutation preconditions before broadening the pilot. Checks around creation can detect drift and withhold a receipt, but a draft can already exist. A future write installation should have only contents:read, contents:write, pulls:read and pulls:create, with default-branch writes denied at Source and no merge grant. Capture input SHA, image digest, disposable run and draft URLs, and fresh-checkout Python and npm lockfile checks. The draft delivery PR for this adapter is not the app pilot.

Public Source documentation and scoped local fixtures informed this decision. [REST API](https://source.tanstack.com/docs/rest) · [Drafts](https://source.tanstack.com/docs/pull-requests-drafts) · [Apps](https://source.tanstack.com/docs/apps) · [CI reference](https://source.tanstack.com/docs/ci/reference)
