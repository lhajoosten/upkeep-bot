# Architecture

The CLI implements `init` and `check`, using upkeep-config for strict, bounded YAML parsing. Core and managers remain placeholders.

| Crate | Responsibility |
| --- | --- |
| `upkeep-cli` | Commands, composition, output, and exit codes |
| `upkeep-core` | Dependency models and domain rules, without I/O |
| `upkeep-config` | Configuration schema, defaults, and validation |
| `upkeep-managers` | Python and npm manifest discovery and parsing |

The CLI currently depends on configuration. When discovery arrives, it will compose managers and managers may depend on core. Core must remain independent of filesystem, CLI, registry, and Git platform operations. Configuration should remain independently testable. Additional adapters and traits require a concrete consumer.

The first functional goal is local, read-only discovery of Python `pyproject.toml` and TypeScript/npm `package.json` dependencies. Registry queries, manifest edits, and Azure DevOps pull requests remain outside that goal.

Configuration flow: YAML → private deserialization type → schema/manager validation → public Config. This prevents callers from using Serde to bypass validation. The CLI owns file reads, atomic initialization, errors, and process exit codes; config parsing itself performs no I/O.
