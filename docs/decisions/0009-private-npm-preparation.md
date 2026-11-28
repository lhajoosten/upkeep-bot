# ADR 0009 — Verify private npm preparation against approved publications

## Status

Accepted for the restricted npm preparation path. This narrows the preparation boundary in [ADR 0008](0008-feed-routing.md); it does not change the private Python boundary.

## Context

npm can reuse an existing lock entry even when its configured registry and offline cache point elsewhere. The same package and version can exist in different feeds with different integrity and dependency metadata. A trusted operator cache is needed for offline resolution, but its contents alone do not establish which feed supplied each lock entry or dependency edge.

## Decision

Bind the approved npm endpoint mapping and the selected publication's tarball, integrity and dependency declarations into the plan. During preparation fetch bounded metadata from the approved feed for every original and resulting lock entry. Verify each publication, its ordinary dependency declarations and resolution, matching root declarations, and reachability before emitting a patch. The resolver receives a generated credential-free default/scope configuration and the operator's offline cache, with network disabled. Reject exact routes npm cannot represent and lock forms whose provenance or graph is unsupported. Private Python preparation remains blocked.

## Consequences

This permits a useful subset without trusting cached metadata to identify feed publications or dependency edges. It requires feed access during planning and preparation, a trusted cache provisioned separately, SHA-512 metadata and a supported lock graph. Optional, peer and bundled dependencies, aliases, links and other unsupported forms fail closed. These limitations and the local rehearsal are documented in [preparation](../preparation.md); follow-up remains under [issue #30](https://github.com/lhajoosten/upkeep-bot/issues/30).
