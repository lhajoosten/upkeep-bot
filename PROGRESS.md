# Implementation progress

Issue #19 closed after PRs #46 and #47 merged. Public npm, PyPI and crates.io inspection passed CLI HTTP fixture replays, workspace gates and container CI. The final registry merge is c0478cf.

For #20 and #29, the plan command now applies repository defaults and exact package overrides to version categories and emits deterministic JSON or human output. Tests cover mixed manifests, markers, retained inputs, default major reporting, per-package skip, patch proposals alongside a major candidate, cutoff age, prerelease opt-in, group filters and incomplete baselines. Resolving lockfile baselines (#31), input-revision binding and grouped candidates remain open.
