# Engineering standards

[AGENTS.md](../AGENTS.md) is the behavior contract. This document defines tooling and checks; [architecture](architecture.md) records actual boundaries. Passing tools does not establish that a design is appropriate.

## Required tooling and gates

Use rustup and the pinned toolchain's rust-analyzer for editor diagnostics. Run:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo build --workspace --release
cargo install cargo-deny --version 0.22.3 --locked
cargo deny --locked check
```

CI runs these checks for pull requests and pushes to main, avoiding duplicate feature-branch push runs. The full gate uses Linux and enforces Cargo.lock; a separate Windows and macOS matrix runs the offline mixed-repository CLI journey. GitHub Actions are pinned by commit. Configuration tests cover parsing, invalid schemas, budgets, command statuses, overwrite protection, and symlink refusal. Rustdoc examples are executed as tests.

The Rust checks, native CLI journey, and Linux container smoke test run in parallel. Branch protection uses the `quality` job to report their combined result and honor release-controller skips. CI verifies the SHA-256 of the pinned upstream `cargo-deny` executable archive before running the same dependency policy command as local development.

The Linux, macOS and Windows jobs cache dependencies separately using the job and toolchain keys. Workspace crates and installed binaries are excluded. Only pushes to main save the cache. Pull requests may restore it but still run every check. To assess the hosted benefit, compare cache restore and save times plus Rust job duration across representative cold and warm runs, including changes to the lockfile or toolchain. Each job summary records an exact cache hit when available. A partial restore may still save work on an exact miss.

## Lints and dependency policy

The workspace forbids unsafe code, documents public interfaces, and warns on missing Debug implementations. Clippy checks include fallible `unwrap`/`expect`; CI treats warnings as errors. Any future exception must be narrow and explain its invariant or test-only purpose. Test setup/assertions narrowly allow `clippy::unwrap_used` to fail fast; production code propagates errors. No broad warning suppression is permitted.

`deny.toml` checks advisories, licenses, dependency bans, and sources across all features. It permits MIT, Apache-2.0, BSD-3-Clause (encoding_rs), and Unicode-3.0 (unicode-ident), rejects wildcard requirements and unknown sources, and ignores no advisories. We explicitly check unmaintained advisories across the entire dependency graph because cargo-deny 0.22 narrowed the default to workspace crates. Review policy changes with the dependency that requires them. Multiple transitive versions warn and require review rather than forced incompatible upgrades.

Upkeep remains MIT. The locked ureq TLS stack requires ISC for
`aws-lc-rs@1.20.0` and `aws-lc-sys@0.48.0`. Only those exact versions receive
the new exceptions. Keep their original LICENSE files and the nested
`aws-lc/third_party/fiat/LICENSE` under `crates/upkeep-cli/licenses/` for
standalone installs. The native `aws-lc/LICENSE` repeats the sys license
with one additional trailing space. The CLI prints the shared text once.
The image retains both originals. Its build compares the embedded inputs
against the locked crates. Review the entire notice set again on upgrades,
then run `cargo deny --locked check` and the container smoke test.

## Later tooling

Coverage with cargo-llvm-cov is recommended but is not yet installed or a gate. Introduce cargo-nextest, cargo-mutants, and cargo-fuzz in separate increments when there are useful test/manifest targets. No numerical coverage threshold is established yet.

Report only checks actually executed. Add behavioral tests alongside each feature and use temporary directories for filesystem tests. Keep scripts, credentials, and network services out of local discovery tests.

Python discovery adds cap-std for root-confined lookups, toml for manifests, and pep508_rs for Python version semantics. The Windows winx dependency requires Apache-2.0 WITH LLVM-exception. `version-ranges@0.1.3` has a narrow MPL-2.0 exception; preserve upstream notices and re-review the exception when updating. `js-semver@1.0.2` has a narrow MIT-0 exception for npm exception ranges; re-review on upgrade. No advisory ignores are added. Discovery tests cover malformed/unsupported inputs, deterministic output, bounds, ignored locations, and read-only operation.

TypeScript discovery adds node-semver for npm-compatible ranges and uses serde_json for package manifests. Tests include mixed/nested projects, manager selection, every dependency section, unsupported references, and byte-for-byte read-only assertions. No Node.js installation or package-manager script execution is needed for discovery.
