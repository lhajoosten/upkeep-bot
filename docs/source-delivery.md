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

An optional rollout uses the existing report-only default and group and ecosystem filters. A policy deferral can be evaluated through source-publish. A publication-eligible request exits 5 with an explicit unsupported result before acquiring credentials or attempting repository writes.

## Inspect a picked installation

Only a trusted operator may run source-preview with --inspect. In an independently approved test, register the private upkeep-bot app under lhajoosten and install it on one disposable repository. Request exactly contents:read and pulls:read for this phase. Omit delivery events, webhooks, cards, and write permissions. Read the immutable repository ID from the repository REST response and obtain the installation ID from the owner's Source app setup. Supply the actual app secret through the operator's secret store and set UPKEEP_SOURCE_REPOSITORY_ID, UPKEEP_SOURCE_INSTALLATION_ID, and UPKEEP_SOURCE_APP_SECRET on that protected runner. A descriptor alone cannot authorize an exchange.

Upkeep exchanges the app secret at Source for one short-lived token and checks its expiration, exact actions and single picked repository before making authenticated repository reads. It compares repository identity and the default branch and then reads open PRs using the proposal head filter. A matching draft must have the expected bot author, branch pair, repository, stored base, list/detail head, title and body. A match is an observation of Source's metadata. The live ref is explicitly unverified and an observation does not authorize mutation. Pagination, conflicting matches, changed text and unverifiable metadata fail closed.

The app secret is used only at the install token route. The installation token is used only for repository REST reads. Neither is written to disk or printed. An HTTP error prints the status and operation without including response bodies. Calls have a timeout and do not follow redirects or automatically retry token exchanges. On 401 or 403, confirm installation and permissions before retrying. On 429 or service errors, wait and rerun the preflight. To revoke access, disable the operator invocation, uninstall the app and rotate the app secret if exposed. Preserve existing branches and proposals during rollback. [Source app guide](https://source.tanstack.com/docs/apps/build) · [Install an app](https://source.tanstack.com/docs/apps/install)

## Source CI examples

Copy the examples under [examples/source](../examples/source) into the consumer's .source/workflows directory. Replace the illustrative image reference with the digest of an approved Linux amd64 image containing the Upkeep CLI, /bin/sh and bash. The normal Upkeep scratch image does not provide the required shells. Confirm the image and binary digests in the consumer before relying on the results.

The pull-request example uses the offline scan with no registry egress. The manual and scheduled workflow runs report-only public-registry monitoring on main with only npm and PyPI metadata hosts declared. The optional target and policy files for subsequent preview remain operator-owned. No app, OIDC or registry secrets are requested. Source plans the schedule from the default branch. Locally run src ci plan before installing the examples. Validate scan, egress and pinned image readback in the disposable repository. [Source CI reference](https://source.tanstack.com/docs/ci/reference) · [Custom images](https://source.tanstack.com/docs/ci/custom-images)

Keep trusted preparation in the established isolated offline resolver and pass the report and patch through the approved artifact boundary. A protected Source preparation and delivery workflow needs independent validation of its workflow revision, image, trust, artifacts and per-group writer concurrency. If an app service later accepts Source CI requests, it must verify the signed job identity and enforce issuer, audience, installation, repository, workflow, protected ref, revision, receipt binding, expiration and replay protection before use. Source CI's built-in write token acts as the CI bot. App-attributed publication needs an installation grant. [Source CI job identity](https://source.tanstack.com/docs/apps/ci-identity)

For native module pins, Source uses src: module imports and .source/src.lock. Its native src ci update --check is separate from upkeep workflow-pins --source, which explicitly rejects Source inputs. [Source shared steps](https://source.tanstack.com/docs/ci/share-steps)
