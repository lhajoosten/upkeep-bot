# ADR 0001: Read-only discovery boundaries

Status: accepted, 2026-11-16.

Local discovery is synchronous. Core owns serializable records without I/O; managers own filesystem/parsing operations; config validates independently; CLI owns composition, output, and exit status. Concrete parser functions suffice without a manager trait hierarchy.

Use cap-std directory-relative operations to constrain lookups, streaming bounded traversal, explicit parse/report limits, and no script execution. Canonicalize-then-open checks alone leave a path replacement race. These guarantees do not provide snapshot consistency or isolate mounts/hardlinks already reachable under the root.

Use maintained typed YAML/TOML parsers and pep508_rs for PEP 508/440. Semver is not Python version semantics. Preserve declarations, groups, markers, and source identity. Unsupported inputs produce partial reports with nonzero status rather than invented dependencies.

Registry lookups, policy planning, update classification, editing, and platform automation are deferred until concrete operations establish their contracts. Future npm parsing must use npm-specific range semantics. See [architecture](../architecture.md) and [configuration](../configuration.md).
