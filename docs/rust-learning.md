# Rust concepts: workspace foundation

A **crate** is a Rust compilation unit. A library exposes reusable code; a binary supplies a `main` function. The CLI uses the configuration and manager libraries; managers return core domain records.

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

## Discovery: ownership, Option, and resource lifetimes

`scan(path: &Path)` borrows the input path. A report owns its `String` and `PathBuf` fields so results survive after manifest buffers are dropped. `into_iter()` moves each declaration into its record without cloning its text. Relative paths are cloned where both the manifest list and a dependency record need ownership.

`Option<String>` distinguishes an absent constraint (`None`, JSON null) from a declared one (`Some`). Match arms keep direct references distinct from version ranges rather than inventing a constraint.

RAII means directory iterators and temporary files release resources when dropped. `Read::take(limit + 1)` bounds bytes consumed and detects overflow. Ownership does not itself enforce resource budgets; explicit limits and tests do.

Exercise: scan `tests/fixtures/python` as JSON. Identify one unconstrained dependency, a prerelease, and an optional group. Then add a malformed requirement in a temporary copy and observe the partial report and exit code 4.

## Two ecosystems, one report

`Ecosystem` is an enum: Python and npm are distinct variants. `match` chooses the parser without a speculative trait layer. The common Dependency holds source/declaration data, while each adapter validates its own grammar. For example, npm `^5` and Python `~=5.0` require different parsers even though both constrain versions.

Exercise: scan a temporary root containing both fixtures. Then set `managers: [npm]` and compare the manifest list. Notice that unsupported values create diagnostics and a nonzero status rather than becoming guessed version ranges.
