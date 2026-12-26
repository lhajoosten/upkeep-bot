# Architecture

The CLI composes configuration validation and local Python and TypeScript/npm discovery. Core owns serializable dependency/report models; managers own traversal and ecosystem parsing, including dedicated Cargo workspace and pnpm inventories.

| Crate | Responsibility |
| --- | --- |
| `upkeep-cli` | Commands, composition, output, and exit codes |
| `upkeep-core` | Dependency models and domain rules, without I/O |
| `upkeep-config` | Configuration schema, defaults, and validation |
| `upkeep-managers` | Python, npm and Cargo manifest discovery and parsing |
| `upkeep-edit` | Minimal edits of verified declarations in memory |
| `upkeep-registry` | Bounded registry reads, PyPI/npm/crates.io release decoding and release-age evidence |

Run `cargo tree --locked -p upkeep-cli -e normal --depth 1` to see the five libraries used directly by the Rust executable. Python scripts exercise mock Azure services and preparation fixtures, audit workflow pins and branch protection, and publish container images. Contributors need Python for those checks. The final image runs the compiled Rust binary without a Python interpreter.

Managers depend on core. Config has no internal crate dependencies. Core must remain independent of filesystem, CLI, registry, and Git platform operations. Configuration should remain independently testable. Additional adapters and traits require a concrete consumer.

Discovery extracts Python `pyproject.toml` dependencies and npm `package.json` dependency sections used by TypeScript/JavaScript projects. Registry queries, manifest edits, and Azure DevOps pull requests remain outside that goal.

Configuration flow: YAML → private deserialization type → schema/manager validation → public Config. This prevents callers from using Serde to bypass validation. The CLI owns file reads, atomic initialization, errors, and process exit codes; config parsing itself performs no I/O.

Discovery flow: open root as a cap-std directory capability → bounded streaming traversal → bounded TOML/JSON decoding → PEP 508/npm range extraction → sorted report → human/JSON output. Each lookup stays relative to the root capability, including after path replacements. Directory iterators form an explicit depth-bounded stack, avoiding recursive Rust calls and collecting whole directory listings.

Diagnostics retain partial results but mark discovery incomplete (exit 4). Completed scans of unchanged trees are deterministic. Aborted scans may retain different subsets depending on enumeration order. This is not a filesystem snapshot; mounts and hardlinks already reachable under the root remain reachable. Relative UTF-8 paths keep reports portable.

No trait hierarchy or async runtime is required for these local adapters. Registry adapters live in upkeep-registry. Platform adapters live in upkeep-cli. The [TanStack Source adapter](decisions/source-delivery.md) supports offline dependency previews and read-only installation preflight while native publication remains gated. Planning uses ecosystem-specific versions and update policies. See the [operational assessment](operational-readiness.md) for trust boundaries and verification gaps.

`python.rs` and `npm.rs` implement concrete adapters behind the same traversal/report flow. node-semver validates npm ranges while preserving their original text; it is not used for Python. Scanning nested package.json files does not require interpreting workspace globs or running package-manager scripts. A second parser still needs no dynamic dispatch or generic manager hierarchy.

`upkeep-registry` takes a requested package name and an npm metadata response body. It checks the body size and package identity, then returns the published versions in npm version order with any available raw publication timestamps. The PyPI decoder validates normalized identity and retains the timestamps of all available non-yanked distributions. The inspect command accepts either a bounded stdin recording or a request to the fixed public registry. It evaluates all timestamps against a single instant.

The inventory command composes ordinary discovery with bounded, capability-relative lockfile reads. The first reader verifies adjacent npm package-lock v2/v3 root declarations and installed versions. Installation paths preserve separate copies of transitive dependencies. Workspace links and unverified owners yield incomplete coverage.

The Python inventory reader accepts single-project uv.lock v1 through revision 5. It verifies the adjacent project identity, matches its root and optional dependency edges, and checks selected versions with PEP 440. Ambiguous edges and unsupported sources produce incomplete coverage. The Python fixture was created by uv 0.13.1 using an offline wheel index.

The upkeep-edit crate locates the exact JSON token or TOML string span for one verified declaration. It returns edited bytes to the CLI. The prepare command owns the isolated working copy, offline resolver container, inventory verification and patch output.
