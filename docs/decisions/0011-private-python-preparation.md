# ADR 0011 — Verify private Python wheel pins against the planned index

## Status

Accepted for the restricted preparation path described in [preparation](../preparation.md#private-python-preparation).

## Context

A uv cache can contain multiple indexes and different distributions for the same package and version. The Simple JSON response describes files and hashes. It cannot independently establish a general dependency graph or authorize arbitrary URLs.

## Decision

Bind live plans to a digest of the alias, canonical Simple JSON endpoint and credential reference, plus a separate digest of the complete metadata response. Recheck both before resolving. Read credentials only in the host registry client. Give network-disabled uv an explicit default index, a clean environment and only the matching cache subdirectory. Verify both input and output against the complete supported lock shape, including the root edge, registry, exact wheel URL and SHA-256.

## Consequences

The runner must provision a trusted, credential-free cache and trusted resolver image. Verification compares publication metadata with recorded hashes. It does not download wheel contents or independently validate transitive metadata. Changes to unrelated index metadata require replanning. Projects outside the single-wheel subset remain blocked pending stronger graph evidence under [issue #30](https://github.com/lhajoosten/upkeep-bot/issues/30).
