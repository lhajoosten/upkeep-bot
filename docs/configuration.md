# Configuration

```yaml
version: 1
managers:
  - python
  - npm
```

`version` is required and must be 1. `managers` defaults to `[python, npm]`; `[]` disables managers. Only `python` and `npm` are accepted; duplicates, unknown fields/keys, multiple YAML documents, and incorrect types fail validation. Python scanning is implemented here; npm manifests produce unsupported diagnostics until the TypeScript increment.

- `upkeep init` writes `./upkeep.yaml`; `--force` replaces an existing regular file atomically. `--config` is rejected for init.
- `upkeep check` requires `./upkeep.yaml`; `--config PATH` selects another required file.
- Configuration symlinks and non-regular files are rejected.
- Inputs are limited to 64 KiB, YAML depth 16, 4096 events, and 64 KiB scalar bytes; parser alias limits also apply. Remote includes and environment interpolation are not enabled.
- `-v` / `-vv` select stderr diagnostic verbosity. Ordinary command output uses stdout.

Exit codes: 0 for success; 1 for output failure; 2 for invalid arguments; 3 for configuration reading/validation/initialization errors. Error messages identify the file and failure without source snippets.

## Scan contract

`scan --path DIR` uses `DIR/upkeep.yaml`, defaulting to both manager identifiers if absent. `--config PATH` selects a required file relative to the working directory; no ancestor search occurs. `managers: []` returns an empty report after validating the root.

Python `project.dependencies` and `project.optional-dependencies` contain PEP 508 strings. Package names are normalized; constraints retain PEP 440 semantics, while the original requirement preserves extras and unevaluated markers. Base group is `project`; optional groups are `optional:<extra>`. Unconstrained packages have `constraint: null`; duplicate declarations remain separate.

Dynamic dependency sections are diagnosed and skipped. Invalid TOML/section types, invalid requirements, direct references, PEP 735 groups, Poetry declarations, and recognized PDM/uv dependency/source overrides are explicit failures. Build-system requirements, requirements files, lockfiles, and unrelated tool metadata are outside scope. This is not a complete PEP 621 metadata validator.

JSON contains sorted `manifests`, `dependencies`, and `diagnostics` arrays. Dependency fields: `manifest`, `group`, `name`, `ecosystem`, `requirement`, `constraint`. Diagnostic fields: `manifest`, `code`, `message`. Codes: `unsupported`, `invalid_manifest`, `invalid_dependency`, `filesystem`, `limit`. Paths are relative to the root; human output escapes untrusted text. Debug logs stay on stderr. Any diagnostic exits 4; configuration failures exit 3; invalid arguments exit 2; output failures exit 1. Root/configuration failures have no JSON report.

Traversal skips symlink directories and diagnoses symlink/non-regular manifests. Ignored basenames: `.git`, `.hg`, `.svn`, `.venv`, `venv`, `env`, `.env`, `node_modules`, `target`, `build`, `dist`, `__pycache__`, `.tox`, `.nox`, `.mypy_cache`, `.pytest_cache`, `.ruff_cache`, `.cache`, `site-packages`. Explicitly chosen roots are scanned even with an ignored basename; `.gitignore` is not consulted. Non-UTF-8 paths are diagnosed and skipped.

Fixed limits: 100,000 entries; 64 traversal levels including root; 1,000 manifests; 1 MiB per manifest plus one overflow-detection byte; 4 KiB per requirement; 32 opening delimiters in Python requirements (a conservative parser guard including quoted text); 10,000 dependency/diagnostic records plus one limit diagnostic. Reduce the scan root when a limit is reached. Limit-aborted reports are incomplete, and concurrent edits do not have snapshot consistency.
