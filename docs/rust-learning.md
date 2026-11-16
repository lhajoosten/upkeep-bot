# Rust concepts: workspace foundation

A **crate** is a Rust compilation unit. A library exposes reusable code; a binary supplies a `main` function. The CLI now uses the configuration library; the other two libraries remain placeholders.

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

## Configuration: Result and validation

`Config::parse` returns `Result<Config, ConfigError>`: either a validated configuration or a typed error. The CLI uses `?` to return early on errors and `map_err` to add file context and an exit code.

Serde's `Deserialize` derive generates decoding code, but decoding alone does not validate manager support. Only the private `RawConfig` derives Deserialize; the public Config is constructed after validation. Private fields alone would not protect invariants if the public type also derived Deserialize.

Exercise: run `upkeep check` with `version: 2`, then with `version: 1`. Compare the error/status and read the version-validation branch in Config::parse.
