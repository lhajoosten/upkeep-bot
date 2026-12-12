# ADR 0008 — Trusted feed routing

## Status

Accepted for registry inspection and planning. See [ADR 0009](0009-private-npm-preparation.md) for private npm preparation and [ADR 0011](0011-private-python-preparation.md) for the restricted Python path.

## Context

A public lookup of a private package name can disclose it or select an unrelated package. Repository contents are untrusted, while endpoint and credential authorization belongs to the runner. ADR 0003 restricted registry origins to public services; configured feeds extend that decision.

## Decision

Repository configuration selects validated aliases using per-ecosystem defaults and package rules. Exact and npm scope rules that overlap are ambiguous. The runner supplies an external alias-to-endpoint mapping and credential environment references. Requests use one selected endpoint, reject redirects and do not fall back. Metadata recordings are separated by alias and ecosystem; reports identify only the alias. Authenticated JSON responses are rejected if a decoded key or string contains the Authorization value or its credential component; identities are never rewritten. Private-feed links are omitted because metadata can reflect credentials in URL paths. Invalid timestamps are emitted as unknown. Runner policy files must be regular files on paths without symlinks or parent traversal, and credential references cannot be shared across feeds. Unconfigured ecosystems retain public defaults.

npm feeds must implement the full packument contract. Python feeds default to the Warehouse project JSON contract. A runner may explicitly select the Simple Repository API JSON protocol; the client derives release evidence from distribution filenames and optional upload times. HTML indexes and Azure Artifacts Python compatibility remain unverified.

Preparation cannot verify feed provenance of the offline resolver cache, including transitive dependencies. It therefore rejects selected projects in an ecosystem with any private route. This conservative boundary permits preparation in an unrelated ecosystem and must be revisited only with end-to-end source and cache isolation evidence.

## Consequences

Operators must configure private names before planning, protect the runner policy and supply feed-scoped credentials. This increment does not deliver private lockfile preparation or imply that all mirrors expose the supported metadata APIs. See [configuration](../configuration.md#registry-feed-routing) and [issue #30](https://github.com/lhajoosten/upkeep-bot/issues/30).
