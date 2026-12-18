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
