# Implementation progress

Local discovery and registry inspection are available through the CLI. Registry inspection validates package identities, orders npm and Python versions by ecosystem rules, ignores fully yanked Python releases, and reports minimum-age evidence for each available release.

The workspace tests passed with loopback access for PyPI and npm HTTP replays and transport failure cases. The PyPI CLI replay with a one-day minimum at 2024-11-07T00:00:00Z reported 1.2.0 eligible and 4.0.0 too recent.

Formatting, Clippy, workspace tests, the release build and dependency policy passed after updating url to 2.5.9. The CLI regression test checks the recorded age decisions and the failure exit code for a package mismatch. Planning and later stages remain outstanding in the [roadmap](docs/roadmap.md).

PR #46 merged at 0b1cf11 after the required quality and container checks passed. The next #19 increment adds explicit crates.io lookup, unavailable-version evidence, source links and separate transport diagnostics. The planner draft belongs to #20 and #29 and remains in its own worktree.

For #31, the inventory command ties root declarations to adjacent npm package-lock v2/v3 and uv.lock v1 resolutions. The npm fixture retains distinct installations of the same package. A uv 0.13.1 fixture generated from an offline wheel index resolves widget>=1,<2 to 1.2.3. The CLI tests exercise missing, conflicting, stale and symlinked inputs, ambiguous Python versions, disabled ecosystems and a mixed nested repository. Workspace ownership and unsupported lock formats produce incomplete status. Planning integration is tracked by #20 and #29.
