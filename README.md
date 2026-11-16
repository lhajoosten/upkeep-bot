# Upkeep

Upkeep is an Azure DevOps-first dependency management bot being built in Rust for Python and TypeScript/npm projects.

This first checkpoint establishes the workspace and engineering tooling. Configuration commands and dependency discovery are not implemented in this checkpoint.

## Get started

Install Rust using [rustup](https://rustup.rs/) and a native linker (for example, Ubuntu's `build-essential`). Cargo installs the pinned Rust 1.100.0 toolchain, including rustfmt, Clippy, and rust-analyzer.

```sh
cargo run -p upkeep-cli
```

The executable currently prints a workspace readiness message. It performs no discovery or network operations.

Read [architecture](docs/architecture.md) for crate boundaries, [Rust learning notes](docs/rust-learning.md) for the concepts in this checkpoint, and [engineering standards](docs/engineering-standards.md) for checks and tooling. See [CONTRIBUTING.md](CONTRIBUTING.md) for contribution expectations.

Licensed under [MIT](LICENSE).
