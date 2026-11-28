# GitHub delivery preview

GitHub delivery currently supports offline preview and read-only remote inspection. It does not publish or modify branches or pull requests. Create and retry reconciliation remain future work.

Store a target descriptor in operator-controlled configuration, for example `.upkeep/github.json`:

```json
{"owner":"example","repository":"project","repository_id":123,"bot_id":456,"branch":"main"}
```

`repository_id` is the numeric GitHub repository ID and `bot_id` is the expected PR author's numeric GitHub user ID. Use a trusted preparation report and patch:

```sh
upkeep github-preview --target .upkeep/github.json --report prepared.json --patch update.patch
```

Run this first GitHub slice on a host with Git installed and a checkout containing the recorded base commit, or pass `--path CHECKOUT`. Even when the report embeds file contents, the command checks the base blobs, applies the patch in an isolated temporary index and compares its result with the report before making any remote request. File creation, deletion, renames and mode changes are rejected, including executable-bit changes on Windows where the filesystem may not expose them. The checkout itself is not modified. The producer's report is trusted for update titles and version semantics; this check does not independently resolve or interpret the changed dependency versions.

The command renders the same review context as Azure. It emits a draft PR proposal, exact expected base, file paths and a deterministic candidate-specific source branch. The branch identity includes the target, logical update, base revision and patch digest; different candidates do not share a source ref. The target must be reviewed by the operator and preparation artifacts must come from a trusted run.

Add `--inspect` and supply `UPKEEP_GITHUB_TOKEN` with repository read access to inspect GitHub. The adapter uses the fixed GitHub API origin, does not follow redirects, and limits request time and response size. It confirms the numeric repository identity, exact ref names, expected base head, PR branch pair, PR author ID and PR source head, then reads both refs again and rejects movement during inspection. A moved base or conflicting PR fails closed. Inspection does not prove who created a source branch or that its content matches the patch; the output reports `source_ownership: unverified`. It must not be used as authorization to write. `--replay-port` is a credential-free loopback fixture for inspection.

A later publication increment must establish branch and commit ownership and content, use explicit runner target authorization and report-only defaults, and reconcile ambiguous writes without changing human work. Candidate-specific refs enable a create-only design; an occupied or unverifiable ref must fail closed.
