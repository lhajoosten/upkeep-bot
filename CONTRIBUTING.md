# Contributing

Use a focused `feat/<description>`, `fix/<description>`, or `docs/<description>` branch. Work in small increments: explain the behavior, run the relevant checks, commit one coherent change, and push the feature branch. Keep `main` unchanged until the work is reviewed.

Follow [AGENTS.md](AGENTS.md), the [crate boundaries](docs/architecture.md), and the [required checks](docs/engineering-standards.md). Public APIs need Rustdoc. Test observable behavior when behavior is introduced. Keep documentation accurate about what is implemented.

Verify a maintained dependency's purpose and Rust compatibility before adding it; commit the lockfile. Update the pinned toolchain and its manifest/lint/documentation references together after running all gates. Review stable toolchain updates monthly and when relevant security or correctness fixes are released.

See [release proposal previews](docs/releasing.md) for release-log onboarding and the PR metadata requirements.

## Lint Gate

Install the scanner revision used by the Source comparison when reproducing a check. The commands below reproduce the historical v0.8.0 GitHub consumer check with Rust and a C compiler.
Run these commands from the repository root.

```sh
cargo install --locked --git https://github.com/lhajoosten/lint-gate --rev 9d31705b5de3a2829b42fd2be9bda4894845a9e3 lint-gate
lint-gate validate --root .
lint-gate scan --root . --format text
```

Use the read-only scanner for local comparison. Source enforces its protected policy independently. Pull requests
use the base policy and validate the candidate policy separately. Review
`.lint-gate/policy.json` changes alongside local results. Run the proposed policy locally before
merging a policy change. Strict mode blocks findings at error severity.
Rust and Python cyclomatic complexity and Python cognitive
complexity must each be at most 12. Python empty exception handlers and
control flow leaving finally blocks also block the check. Fix the source
and rerun the scan. Rust and Python callables with nesting deeper than
three levels or more than five parameters produce nonblocking warnings.
The npm fixtures are data.

## Pull request titles

Use `type(scope): subject` with a lowercase component and a single-line description. The shared Rolling Release check reads the live title on each edit. Use `chore(ci): refresh the scanner pin` for routine maintenance, `fix(azure): retry throttled reads` for a patch and `feat(api)!: remove legacy routes` for a breaking change. Review the release impact before merging.

Open PRs in Source. See [workflow examples](docs/examples/README.md) for
supported downstream Source, GitHub and Azure Pipelines entry points.

### Local qualification

Run `bash scripts/verify-local.sh` from a trusted Linux checkout with the
[pinned tools](docs/engineering-standards.md), Git, Python and loopback
available. The policy check needs a current advisory database. Seed dependencies
before setting `CARGO_NET_OFFLINE=true`. Each layer reports separately.
The container, native Source scan and Windows/macOS journeys remain separate
checks. Use `src ci sync` and `src ci plan` for local workflow planning.
For changed pure decisions record line and branch denominators, aiming for
100% lines and at least 95% branches. A loopback replay does not prove hosted
permissions or atomic writes.
