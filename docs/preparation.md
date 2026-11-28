# Local change preparation

Save a complete JSON plan from a trusted planning run at the root of a Git checkout. Select a proposed entry by its manifest, declaration group, package and target. The command supports individual and grouped npm and Python updates with an adjacent package-lock.json or uv.lock.

```sh
upkeep plan --path . --format json > /tmp/update-plan.json
upkeep prepare --path . --plan /tmp/update-plan.json \
  --manifest package.json --group dependencies --package widget --target 1.0.1 \
  --resolver-image "$RESOLVER_IMAGE_ID" --resolver-cache "$OFFLINE_CACHE" \
  --output /tmp/widget.patch
git apply --check /tmp/widget.patch
```

The operator supplies a trusted, locally installed Linux image by its full sha256 image ID. The image must contain a POSIX shell, cp, and the selected manager. Python resolution also needs a compatible interpreter. Prepare requires Git and access to the local Docker socket. Use a dedicated cache outside the checkout containing the selected packages and their metadata. For npm, use npm's cache layout. For uv, use its cache or configure the pinned image to read a wheel index under /seed. Never place credentials in the image or cache.

When planning with an explicit configuration file, supply the same configuration to prepare with `--config`. A changed configuration or a newly created default configuration makes the plan stale. Regenerate previews produced before configuration fingerprints were recorded.

The CLI checks the Git revision and the SHA-256 of the plan inputs before staging two files in a new directory. The resolver runs as the staging directory owner with a read-only root filesystem, a read-only cache mount, network disabled, all capabilities dropped, one CPU, 512 MiB memory, 64 processes and a 90-second execution timeout. Its writable mounts are the staged project and a bounded temporary filesystem. npm lifecycle scripts and uv source builds are disabled.

Exact updates change the selected declaration. For npm updates within a range, resolution uses a temporary exact pin, then restores the original range and runs the offline resolver again. Python temporarily pins each selected declaration with its extras and environment marker, then restores the original range and rechecks the lockfile with uv. Prepare checks the final inventory, expected version, declaration group and allowed file set. It writes a new Git patch outside the checkout after verification. Failures discard the working copy. An existing output file is preserved.

Use `--update-group NAME` in place of the individual manifest, declaration group, package and target options to prepare a named group. For each declaration, the group selects its highest proposed release using the ecosystem version order. Each owning project resolves its members together. Preparation verifies all projects before publishing one patch. A missing member, conflicting target, changed unselected direct resolution or failed resolver discards the entire staged group. Transitive changes appear in the resulting lockfile diff for review.

To rehearse a multi-project group locally, run `python3 scripts/check-group-preparation.py --cli target/debug/upkeep --resolver-image "$RESOLVER_IMAGE_ID"` with a uv image configured to use the offline wheel index at `file:///seed/index`. The rehearsal builds synthetic wheels, exercises failure in the second project, applies the complete patch to a disposable clone and checks the resulting inventory.

Private npm preparation requires the same runner-owned `--feed-policy` during planning and preparation. Planning binds each selected publication and every configured npm endpoint; preparation fetches approved feed metadata outside the resolver and verifies the original and resulting lock entries, including transitive entries, against their routed feed's tarball and SHA-512 integrity. The selected publication must still match the plan. Unrelated metadata changes do not invalidate it. The resolver receives a generated credential-free npm configuration and the offline cache; feed credentials stay with the host metadata fetcher. A cache seeded for another feed cannot substitute that feed's publication. Metadata evidence is limited to 256 packages and 32 MiB per preparation.

npm supports a default registry and one registry per scope. An exact-package route that differs from the applicable default or scope is rejected because npm cannot express it safely. Private npm preparation also rejects aliases, links, non-registry sources, optional, peer or bundled dependencies, missing SHA-512 integrity, or only legacy SHA-1 integrity. Ordinary dependency declarations must match feed metadata and resolve to satisfying locked versions, including nested installations. Optional, peer and bundled dependency support remains follow-up work under #30. npm lockfile versions 2 and 3 are supported; v2 legacy dependency entries and dev classifications must match the packages tree, including nested entries. Dev-only classifications must also match reachability from the manifest. Optional, peer, devOptional, extraneous and bundled flags are refused when true. Root bundle declarations are also unsupported. The original and resulting lock entries must both be verifiable, so migrate unsupported entries before preparation. Plans created from `--stdin` catalogs lack authenticated publication evidence and cannot authorize private npm preparation. Private Python preparation remains unsupported.

To rehearse private npm preparation with disposable loopback feeds and a local npm resolver image, run `python3 scripts/check-private-npm-preparation.py --cli target/debug/upkeep --resolver-image "$RESOLVER_IMAGE_ID"`. The rehearsal checks cache and old-lock origin mismatches, a forged cached dependency edge, unsupported dependency forms and a successful patch without exposing the fixture credential.

### Prepare a fixed Azure run

`upkeep azure-prepare-run --plan /tmp/plan.json --resolver-image "$RESOLVER_IMAGE_ID" --resolver-cache "$OFFLINE_CACHE" --creation-budget 2 --output /tmp/azure-run` prepares ordinary proposals from a complete revision-bound plan or a monitor report containing one. The target must be the committed `.upkeep/azure.json` in the checkout. Supply the same `--config` and `--feed-policy` as planning when applicable. The command prepares at most ten logical candidates, selecting the highest proposed version for an individual declaration and preparing each configured group once. Ambiguous proposals and unsupported advisory plans stop the run. Each candidate passes the existing preparation gates and an offline Azure preview. Any failure leaves no deliverable `run.json`.

The new directory contains immutable evidence and a manifest with paths for the fixed Azure pipeline mounts. Keep it unchanged along with the matching checkout and target for retries. `creation-budget` is required and controls delivery slots, independently of the ten-candidate preparation limit. This command does not schedule a pipeline or make Azure requests.

To rehearse the local producer with a real offline npm resolver, run `python3 scripts/check-azure-run-preparation.py --cli target/debug/upkeep --resolver-image "$RESOLVER_IMAGE_ID" --npm-cache "$OFFLINE_CACHE"`. The supplied cache must contain registry metadata and tarballs for yallist 3.1.1 and 5.0.0. The fixture prepares a candidate, verifies its manifest and offline delivery preview, then checks that a failure in a second candidate publishes no run manifest.
