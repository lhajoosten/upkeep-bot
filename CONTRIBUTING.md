# Contributing

Use a focused `feat/<description>`, `fix/<description>`, or `docs/<description>` branch. Work in small increments: explain the behavior, run the relevant checks, commit one coherent change, and push the feature branch. Keep `main` unchanged until the work is reviewed.

Follow [AGENTS.md](AGENTS.md), the [crate boundaries](docs/architecture.md), and the [required checks](docs/engineering-standards.md). Public APIs need Rustdoc. Test observable behavior when behavior is introduced. Keep documentation accurate about what is implemented.

Verify a maintained dependency's purpose and Rust compatibility before adding it; commit the lockfile. Update the pinned toolchain and its manifest/lint/documentation references together after running all gates. Review stable toolchain updates monthly and when relevant security or correctness fixes are released.

See [release proposal previews](docs/releasing.md) for release-log onboarding and the PR metadata requirements.

## Lint Gate

Install the same Lint Gate v0.5.0 revision as CI with Rust and a C compiler.
Run these commands from the repository root.

```sh
cargo install --locked --git https://github.com/lhajoosten/lint-gate --rev c256846c48e2afee65cbd5478041bb8b6ab7e0bd lint-gate
lint-gate validate --root .
lint-gate scan --root . --format text
```

Rust CI requires the read-only scanner to succeed for `quality`. Pull requests
use the base policy and validate the candidate policy separately. Review
`.lint-gate/policy.json` changes alongside local results. Findings remain
advisory during rollout. Review scores above 12 for Rust and Python cyclomatic
complexity and Python cognitive complexity. Check Python empty handlers and
control flow leaving finally blocks for lost errors. Explain retained complexity
in the PR or link a focused follow-up. Duplication analysis in this version
supports TypeScript and TSX only. The npm fixtures are data.
