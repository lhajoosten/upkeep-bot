# Rust concepts: workspace foundation

A **crate** is a Rust compilation unit. A library exposes reusable code; a binary supplies a `main` function. Here, three library crates are empty and the CLI binary prints a readiness message.

A **Cargo workspace** groups packages under one lockfile and common settings. In each crate's Cargo.toml:

```toml
version.workspace = true
edition.workspace = true
```

These lines inherit values from the root manifest. `[lints] workspace = true` separately opts a crate into the shared lint policy.

The **edition** selects language compatibility rules; it is `2024`, not the current calendar year. `rust-version` declares the minimum compiler requirement. `rust-toolchain.toml` pins the exact compiler and developer components used here.

Optional exercises:

1. Run `cargo check -p upkeep-core` to check one package instead of the workspace.
2. Compare the CLI and core manifests. Find how the binary gets the executable name `upkeep`.
3. Run `rustup component list --installed` and locate rust-analyzer, rustfmt, and Clippy.

Ownership, error handling, and parsing examples will be added when those concepts appear in implemented behavior.
