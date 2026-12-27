# TanStack Source dependency delivery

Upkeep uses the same offline discovery, inventory, policy, planning and preparation commands for Source checkouts. Source adds a local draft preview and optional read-only installation preflight. Keep the descriptor and app secret on the operator side of the preparation boundary. The preview fingerprint identifies rendered content and carries no publication authority.

## Preview a dependency proposal

Use [local preparation](preparation.md) to produce a report and patch from the same resolver run. Check out the exact prepared revision. Keep the following target descriptor in an operator-owned directory outside the checkout. The IDs and SHA are examples.

~~~json
{
  "owner": "lhajoosten",
  "repository": "consumer",
  "repository_id": "repo_123",
  "installation_id": "install_456",
  "branch": "main",
  "base_revision": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
}
~~~

~~~sh
upkeep source-preview --path . --target ../source.json \
  --report ../prepared.json --patch ../prepared.patch
~~~

Preview reconstructs the prepared files from committed blobs and checks the patch and file digests. It prints the deterministic proposal head, files and draft title and body without network access. The expected base must be the current checkout HEAD and the report's full SHA-1 object ID. Source SHA-256 repositories and active-PR budgets are currently outside this adapter's supported scope.

An optional rollout uses the existing report-only default and group and ecosystem filters. A policy deferral can be evaluated through source-publish. A publication-eligible request outside the explicitly authorized private pilot exits 5 before acquiring credentials.

## Inspect a picked installation

Only a trusted operator may run `source-preview --inspect`. The default requires exactly `contents:read` and `pulls:read`. For an owner-approved pilot with an existing five-grant app, install it on exactly one disposable repository and pass `--inspect --disposable-pilot`. This flag requires exactly `contents:read`, `contents:write`, `pulls:read`, `pulls:create` and `surfaces:write`. Keep the registrations as configured. The flag selects a local inspection policy. The grant remains write-capable at Source. The documented token exchange inherits installation permissions and exposes no downscoping parameters. [Source app guide](https://source.tanstack.com/docs/apps/build#the-routes-of-the-app-server)

On the protected operator runner, set `UPKEEP_SOURCE_REPOSITORY_ID` and `UPKEEP_SOURCE_INSTALLATION_ID` from independently verified Source records. Supply `UPKEEP_SOURCE_APP_SECRET` via the runner's secret store. Both IDs must match the external descriptor. Run the preview command above with the inspection flags appended after the owner approves the disposable pilot.

Upkeep checks expiration, the exact action set and the single picked repository before using the token. The transport can only GET metadata for that repository, GET its open PRs filtered by proposal head, and GET matching PR details. It never pushes Git refs, creates PRs, or writes cards. A matching draft must have the expected bot author, branch pair, repository, stored base, list/detail head, title and body. A match is an observation of Source's metadata. The live ref is explicitly unverified and an observation does not authorize mutation. Pagination, conflicting matches, changed text and unverifiable metadata fail closed.

The app secret is used only at the install token route. The installation token is used only for repository REST reads. Neither is written to disk or printed. An HTTP error prints the status and operation without including response bodies. Calls have a timeout and do not follow redirects or automatically retry token exchanges. On 401 or 403, confirm installation and permissions before retrying. On 429 or service errors, wait and rerun the preflight. To revoke access, disable the operator invocation, uninstall the app and rotate the app secret if exposed. Preserve existing branches and proposals during rollback. [Source app guide](https://source.tanstack.com/docs/apps/build) · [Install an app](https://source.tanstack.com/docs/apps/install)

## Shared picked installation

The default is one picked repository. For the existing five-grant pilot only, the protected operator can set `UPKEEP_SOURCE_PICKED_REPOSITORIES` to an independently approved comma-separated list of exact same-owner `owner/name` values including the target. Reconcile all repository IDs with the owner installation before changing this setting. Never take this list from a job, a checkout or a token response. The whole selection must match on exchange and before publication. Each invocation still reads only its independently bound target. The publisher remains limited to the original private pilot and its fixed installation, repository ID and main branch.

## Create or reuse a draft in the private pilot

The writer is restricted to the existing private `lhajoosten/source-app-pilot` repository and Upkeep app installation on `main`. Once the owner approves the exact prepared base and patch, set the same protected runner credential and IDs as for inspection. Set the external descriptor's rollout to publish for npm, and set `UPKEEP_SOURCE_PILOT_PUBLISH=true` only for the approved invocation of `source-publish` with the same report, patch and target arguments. Keep the exact five-grant installation. The tool returns a draft receipt only after checking the exact live refs and app-attributed draft.

The proposal ref is stable for one repository and dependency group or declaration. An empty expected-value Git lease permits only ref creation. Only the process that receives explicit confirmation it created the ref may submit the draft. Other processes can reuse an exact existing draft after checking its author, state, revisions and text. Changed or closed drafts, and pre-existing branches without an exact draft, require operator review. An ambiguous PR response triggers bounded readback with no repeat create request.

Source's documented draft API takes branch names. The pilot checks exact base and head around creation and withholds a receipt on drift. A draft may remain if a ref moves during the request or if the response cannot be reconciled. Inspect it manually and preserve any human changes. The pilot takes no actions to update, delete or merge branches or drafts. [Source draft API](https://source.tanstack.com/docs/pull-requests-drafts)

## Source CI examples

Copy the examples under [examples/source](../examples/source) into the consumer's .source/workflows directory. Replace the illustrative image reference with the digest of an approved Linux amd64 image containing the Upkeep CLI, /bin/sh and bash. The normal Upkeep scratch image does not provide the required shells. Confirm the image and binary digests in the consumer before relying on the results.

The pull-request example uses the offline scan with no registry egress. The manual and scheduled workflow runs report-only public-registry monitoring on main with only npm and PyPI metadata hosts declared. The optional target and policy files for subsequent preview remain operator-owned. No app, OIDC or registry secrets are requested. Source plans the schedule from the default branch. Locally run src ci plan before installing the examples. Validate scan, egress and pinned image readback in the disposable repository. [Source CI reference](https://source.tanstack.com/docs/ci/reference) · [Custom images](https://source.tanstack.com/docs/ci/custom-images)

Keep trusted preparation in the established isolated offline resolver and pass the report and patch through the approved artifact boundary. A protected Source preparation and delivery workflow needs independent validation of its workflow revision, image, trust, artifacts and per-group writer concurrency. If an app service later accepts Source CI requests, it must verify the signed job identity and enforce issuer, audience, installation, repository, workflow, protected ref, revision, receipt binding, expiration and replay protection before use. Source CI's built-in write token acts as the CI bot. App-attributed publication needs an installation grant. [Source CI job identity](https://source.tanstack.com/docs/apps/ci-identity)

For native module pins, Source uses src: module imports and .source/src.lock. Its native src ci update --check is separate from upkeep workflow-pins --source, which explicitly rejects Source inputs. [Source shared steps](https://source.tanstack.com/docs/ci/share-steps)
