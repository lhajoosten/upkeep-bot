# Engineering standards

[AGENTS.md](../AGENTS.md) is the behavior contract. This document defines tooling and checks; [architecture](architecture.md) records actual boundaries. Passing tools does not establish that a design is appropriate.

## Required tooling and gates

Use rustup and the pinned toolchain's rust-analyzer for editor diagnostics. Run:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
cargo build --workspace --release
cargo install cargo-deny --version 0.21.0 --locked
cargo deny --locked check
```

CI runs these checks for pull requests and pushes to main, avoiding duplicate feature-branch push runs. It uses Linux and enforces Cargo.lock. GitHub Actions are pinned by commit. The foundation has no behavioral tests yet; successful test execution currently checks compilation and test harness setup.

## Lints and dependency policy

The workspace forbids unsafe code, documents public interfaces, and warns on missing Debug implementations. Clippy checks include fallible `unwrap`/`expect`; CI treats warnings as errors. Any future exception must be narrow and explain its invariant or test-only purpose. No broad warning suppression is permitted.

`deny.toml` checks advisories, licenses, dependency bans, and sources across all features. It currently permits the workspace's MIT license, rejects wildcard requirements and unknown sources, and ignores no advisories. Review policy changes with the dependency that requires them. Multiple transitive versions warn and require review rather than forced incompatible upgrades.

## Later tooling

Coverage with cargo-llvm-cov is recommended but is not yet installed or a gate. Introduce cargo-nextest, cargo-mutants, and cargo-fuzz in separate increments when there are useful test/manifest targets. No numerical coverage threshold is established yet.

Report only checks actually executed. Add behavioral tests alongside each feature and use temporary directories for filesystem tests. Keep scripts, credentials, and network services out of local discovery tests.
