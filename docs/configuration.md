# Configuration

```yaml
version: 1
managers:
  - python
  - npm
```

`version` is required and must be 1. `managers` defaults to `[python, npm]`; `[]` disables managers. Only `python` and `npm` are accepted; duplicates, unknown fields/keys, multiple YAML documents, and incorrect types fail validation. At this stage the identifiers select intended ecosystems; scanning arrives in subsequent PRs.

- `upkeep init` writes `./upkeep.yaml`; `--force` replaces an existing regular file atomically. `--config` is rejected for init.
- `upkeep check` requires `./upkeep.yaml`; `--config PATH` selects another required file.
- Configuration symlinks and non-regular files are rejected.
- Inputs are limited to 64 KiB, YAML depth 16, 4096 events, and 64 KiB scalar bytes; parser alias limits also apply. Remote includes and environment interpolation are not enabled.
- `-v` / `-vv` select stderr diagnostic verbosity. Ordinary command output uses stdout.

Exit codes: 0 for success; 1 for output failure; 2 for invalid arguments; 3 for configuration reading/validation/initialization errors. Error messages identify the file and failure without source snippets.
