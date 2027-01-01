# Cargo dependencies

Use `upkeep cargo-inventory --path .` for a standalone Cargo package or a workspace with a committed `Cargo.lock`. For a nested workspace use `--workspace path/to/crate` from the repository root. The command reads bounded manifest and lock evidence without starting Cargo. It matches registry declarations to owning lockfile edges, supports dependency aliases, target-specific dependency tables and inherited workspace versions, and follows literal local dependency paths within the repository. Inactive optional or development dependencies of external path crates may be absent from the workspace resolution. The lockfile must contain canonical crates.io registry identities and checksums, or locally owned packages. Unsupported registry sources, Git dependencies, ambiguous resolutions, workspace member glob patterns and overrides stop inventory.

Use `--preparation` to also reject project Cargo config files before requesting registry metadata. Exact toolchain files are bound to the evidence. A stable toolchain request can use an operator-approved immutable stable resolver. An exact declared version requires a matching Cargo executable in the resolver image.

## Prepare a patch

Capture `cargo-inventory` at the reviewed revision. The candidate identifies the repository-relative declaration owner, the slash-delimited native TOML table path and alias, the actual crate name, and the locked baseline. For example, an update to a standalone `socket2` dependency in `backend/Cargo.toml` can use:

```sh
bundle=$(mktemp -d)
upkeep cargo-inventory --workspace backend --preparation > "$bundle/inventory.json"
upkeep cargo-prepare --workspace backend --inventory "$bundle/inventory.json" \
  --base "$(git rev-parse HEAD)" --manifest backend/Cargo.toml \
  --group dependencies/socket2 --package socket2 --from 0.6.5 --to 0.6.6 \
  --resolver-image "$IMAGE_ID" --resolver-cache "$SEED" \
  --output "$bundle/update.patch" > "$bundle/prepared.json"
```

A compatible Cargo range is preserved and only the lockfile changes. Exact `=version` pins are changed with their original TOML literal formatting. An incompatible non-exact range requires operator review. `cargo-prepare` stages manifest and lockfile bytes from the recorded Git commit, with synthetic empty Rust targets for Cargo's manifest validation. The resolver is network-disabled and uses an approved registry seed, executes only `cargo update --precise` and `cargo fetch --locked`, and exports only the lock. Cargo does not compile consumer code or run its build scripts. Changes to unrelated direct declarations or resolved versions stop preparation.

`cargo-stage` accepts the same candidate and reviewed inventory and writes a new isolated input directory for a credential-free, network-enabled cache builder. Use the approved Cargo version to run `cargo update --package CRATE@BASELINE --precise TARGET` and `cargo fetch --locked` there. Retain the crates.io sparse registry index and archive cache under `/seed/registry/index` and `/seed/registry/cache`. Omit extracted crate sources and machine-local state. The offline resolver independently regenerates and validates the lock against those inputs.

Use `github-preview` and `github-publish` with the reviewed checkout, report and patch, following [GitHub delivery](github-delivery.md). The scheduled publisher uses the existing reserved branch and receipt state, and never merges created drafts. Cargo evidence uses the shared Git-based delivery verifier. Hosted Azure and GitLab Cargo publication have not yet been rehearsed.

## Direct Cargo advisory preparation in the RC3 candidate

Use a standalone root package with one ordinary, unaliased crates.io dependency in `[dependencies]`. Generate a schema 2 Trivy filesystem report for this checkout with all packages listed. Supply an independently approved offline Trivy image with the same database, a Cargo image by immutable ID and a credential-free sparse crates.io cache containing **both** original and corrected archives. Stage the reviewed numeric target with `cargo-stage` when seeding. Never run the affected crate to determine whether it is vulnerable.

```sh
out=$(mktemp -d)
upkeep cargo-inventory --preparation > "$out/inventory.json"
upkeep cargo-prepare --inventory "$out/inventory.json" --base "$(git rev-parse HEAD)" \
  --manifest Cargo.toml --group dependencies/regex --package regex --from 1.5.4 \
  --to advisory --trivy-report "$TRIVY_REPORT" --scanner-image "$SCANNER_IMAGE_ID" \
  --resolver-image "$CARGO_IMAGE_ID" --resolver-cache "$CARGO_SEED" \
  --output "$out/update.patch" > "$out/report.json"
```

For CVE-2022-24713 the reported fix is regex 1.5.5. Selection takes the lowest newer stable patch common to every reported fix list. An explicit target must also satisfy every finding. The reviewed declaration and frozen resolver remain authoritative. The command checks archive digests, compares the staged graph, matches all locked names and versions to the scanner package list, and rescans before writing the patch. Any finding after resolution blocks delivery.

This path rejects duplicate crate names, other registries, transitive findings, workspace updates and graph changes beyond the selected version and checksum. Use the resulting report and patch together with the provider preview commands. Generic `plan --trivy-report` remains limited to npm and uv.
