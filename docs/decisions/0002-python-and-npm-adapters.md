# ADR 0002: Python and TypeScript/npm in the first slice

Status: accepted, 2026-11-16.

The initial Python-only vertical slice was expanded at the user's request to include TypeScript compatibility. Both managers are enabled by default; package.json is the dependency manifest for TypeScript/JavaScript projects, independent of source-language configuration.

Use a second concrete parser module and node-semver 2.2.0 for npm ranges; retain pep508_rs for Python PEP 440/508. Share traversal, diagnostics, budgets, and reports. Preserve npm declaration values instead of translating them into Python or Cargo semantic-version requirements.

Workspace packages are found recursively. Registry tags, aliases, local/workspace references, overrides, and lockfile resolution remain unsupported with explicit diagnostics where recognized. No generic adapter trait, Node.js runtime, package-manager execution, or source-import scanner is introduced.

This keeps Python/npm version semantics separate while giving mixed repositories one deterministic report. See [configuration](../configuration.md). Parser reference: [node-semver](https://docs.rs/node-semver/2.2.0/node_semver/struct.Range.html).
