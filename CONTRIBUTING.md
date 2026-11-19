# Contributing

Use a focused `feat/<description>`, `fix/<description>`, or `docs/<description>` branch. Work in small increments: explain the behavior, run the relevant checks, commit one coherent change, and push the feature branch. Keep `main` unchanged until the work is reviewed.

Follow [AGENTS.md](AGENTS.md), the [crate boundaries](docs/architecture.md), and the [required checks](docs/engineering-standards.md). Public APIs need Rustdoc. Test observable behavior when behavior is introduced. Keep documentation accurate about what is implemented.

Verify a maintained dependency's purpose and Rust compatibility before adding it; commit the lockfile. Update the pinned toolchain and its manifest/lint/documentation references together after running all gates. Review stable toolchain updates monthly and when relevant security or correctness fixes are released.

See [release proposal previews](docs/releasing.md) for release-log onboarding and the PR metadata requirements.
