# Offline npm scale regression

Run from the repository root on Linux with Python 3.10+ and the pinned Rust toolchain.

```sh
cargo build --release --locked -p upkeep-cli
python3 -B scripts/check_npm_scale.py --cli target/release/upkeep --sizes 100 1000 5000 10000 --repeats 3
```

The script generates a temporary npm manifest and matching package-lock v3 with distinct direct dependencies pinned to 1.0.0. Each has one eligible 1.0.1 patch in the local catalog. Planning uses standard input and a fixed evaluation time. No registry access or npm installation is needed for the replay.

The check requires complete reports, correct resolution ownership, one decision per package and byte-identical JSON across fresh CLI processes. It exercises three planning policies.

- Independent proposals use default policy.
- Grouped proposals put every package into the libraries group.
- Mixed policy excludes names ending in zero from the group and skips the patch for lib-00001. At 10,000 declarations this yields 8,999 grouped proposals, 1,000 independent proposals and one skipped decision.

The default sizes are 100, 1,000 and 5,000. Use 10,000 to exercise the [discovery record ceiling](configuration.md#scan-contract). The compact fixture stays within the separate one MiB lockfile limit. Larger real lockfiles can reach that byte limit earlier. Group membership is measured at planning time. Preparation, publication, network latency and provider limits are outside this check.

## Local reference measurements

The Linux x86-64 release binary reported version 0.4.2 and SHA-256 `179526d0bfac964f6a88d064718d060893b57ec21574ffd691a691de39e6d9dd`. Each cell gives median elapsed milliseconds and maximum peak resident memory in MiB across three runs. All 16 reports reproduced their SHA-256 values in a second sweep.

| Packages | Inventory | Independent | Grouped | Mixed |
| ---: | ---: | ---: | ---: | ---: |
| 100 | 4.5 / 7.2 | 3.8 / 7.2 | 4.1 / 7.9 | 3.9 / 7.8 |
| 1,000 | 18.0 / 7.3 | 37.4 / 10.6 | 22.2 / 11.4 | 23.5 / 11.3 |
| 5,000 | 81.6 / 14.7 | 106.2 / 26.6 | 118.4 / 27.8 | 111.4 / 27.3 |
| 10,000 | 229.5 / 23.9 | 246.5 / 46.8 | 320.0 / 47.6 | 247.4 / 48.1 |

Each stdout line is a JSON object with the fixture size, scenario, elapsed times in milliseconds, peak RSS in KiB, report digest and applicable decision counts. Timing includes process startup and CLI input and output. Fixture generation and Python report checks run outside the timed interval. Linux `wait4` reports a child high-water mark with an inherited launcher floor around 7 MiB on this machine. Small samples near that floor cannot resolve finer memory differences. Compare repeated sweeps under similar host load. Timing and memory are observations, while missing, inconsistent or incorrect results fail the run.
