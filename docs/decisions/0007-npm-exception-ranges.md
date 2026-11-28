# npm exception range evaluation

Status: accepted

Package exceptions must reject malformed ranges and evaluate npm comparator sets, unions, hyphens and prereleases without invoking Node.js or repository scripts. `node-semver` 2.2.0 is already used elsewhere, but its loose range parser can discard invalid tokens and misinterpret disjoint comparator bounds. Rust's `semver` crate uses Cargo range semantics.

Use the published `js-semver` 1.0.2 for exception range evaluation, with default features disabled and no enabled dependencies. It supports the npm range syntax and was compared against npm semver 7.8.6; its compatibility is not assumed to be exhaustive. The public exception API retains the existing parsed version argument and the original publication spelling. Exact pins compare that spelling, including build metadata. Unparseable candidate publications fail closed for active blocks.

For tilde expressions, apply npm’s build-metadata removal and comparator/tilde whitespace normalization before using the parser; a retained npm 7.8.6 matrix checks valid and invalid forms and matching outcomes. Limit input ranges to 256 bytes. Reject hyphen ranges whose left endpoint has a numeric component following a wildcard, such as `1.x.3 - 2`: npm treats this as `1 - 2` but version 1.0.2 does not match that behavior. This narrow rejection prevents an incorrect policy decision while leaving other syntax to the library. Revisit it when upgrading the parser.

The crates.io archive checksum is recorded in Cargo.lock. Its source and MIT-0 license match upstream tag `v1.0.2`, commit `7d70c6ed6fcd0e0e05d8ee1664c50c4d4fc69d17`. Its declared Rust 1.85 minimum is below this workspace's 1.100. The crate uses internal unsafe code for tagged inline/heap identifier storage and for reconstructing UTF-8 when joining valid string slices. Upstream documents ownership, initialization, lifetime and UTF-8 invariants at those sites. Our workspace retains `unsafe_code = forbid`; this dependency is not covered by that lint, and the review does not prove the upstream implementation sound. The version-specific MIT-0 license exception and these implementation details must be reviewed on upgrades.
