# Upkeep

Upkeep is an Azure DevOps-first dependency management bot being built in Rust for Python and TypeScript/npm projects.

The CLI currently creates and validates YAML configuration. Dependency discovery is the next increment.

## Get started

Install Rust using [rustup](https://rustup.rs/) and a native linker (for example, Ubuntu's `build-essential`). Cargo installs the pinned Rust 1.100.0 toolchain, including rustfmt, Clippy, and rust-analyzer.

```sh
cargo install --path crates/upkeep-cli --locked
upkeep init
upkeep check
```

`init` creates `upkeep.yaml` without overwriting an existing file; use `--force` to replace a regular file. `check --config PATH` validates an explicit file. See [configuration](docs/configuration.md) for schema, defaults, and exit codes.

Read [architecture](docs/architecture.md) for crate boundaries, [Rust learning notes](docs/rust-learning.md) for the concepts in this checkpoint, and [engineering standards](docs/engineering-standards.md) for checks and tooling. See [CONTRIBUTING.md](CONTRIBUTING.md) for contribution expectations.

Licensed under [MIT](LICENSE).
