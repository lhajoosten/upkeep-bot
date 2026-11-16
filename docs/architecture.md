# Architecture

The current implementation is a Cargo workspace with four empty crates and a CLI readiness message. There are no third-party dependencies or internal crate dependencies yet.

| Crate | Intended responsibility |
| --- | --- |
| `upkeep-cli` | Commands, composition, output, and exit codes |
| `upkeep-core` | Dependency models and domain rules, without I/O |
| `upkeep-config` | Configuration schema, defaults, and validation |
| `upkeep-managers` | Python and npm manifest discovery and parsing |

As behavior arrives, the CLI may depend on the other crates and managers may depend on core. Core must remain independent of filesystem, CLI, registry, and Git platform operations. Configuration should remain independently testable. Additional adapters and traits require a concrete consumer.

The first functional goal is local, read-only discovery of Python `pyproject.toml` and TypeScript/npm `package.json` dependencies. Registry queries, manifest edits, and Azure DevOps pull requests remain outside that goal.
