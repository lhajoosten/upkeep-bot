"""Generate and validate offline npm inventory and planning workloads."""

import argparse
from collections import Counter
import json
from pathlib import Path
import tempfile

from scale_replay import measure_inventory, measure_plan


def fixture(root, size):
    names = [f"lib-{i:05d}" for i in range(size)]
    dependencies = dict.fromkeys(names, "1.0.0")
    manifest = {"dependencies": dependencies}
    packages = {f"node_modules/{name}": {"version": "1.0.0"} for name in names}
    packages[""] = manifest
    lock = {"lockfileVersion": 3, "packages": packages}
    (root / "package.json").write_text(json.dumps(manifest), encoding="utf-8")
    (root / "package-lock.json").write_text(json.dumps(lock), encoding="utf-8")
    catalog = {
        name: {"name": name, "versions": {"1.0.1": {}}, "time": {"1.0.1": "2024-01-01T00:00:00Z"}}
        for name in names
    }
    return names, {"npm": catalog}


def validate_inventory(report, names):
    if report["diagnostics"] or report["declaration_only"]:
        raise ValueError("unresolved inventory")
    if Counter(row["name"] for row in report["resolved"]) != Counter(names):
        raise ValueError("inventory dropped or duplicated an installation")
    for row in report["resolved"]:
        name = row["name"]
        if row["version"] != "1.0.0" or row["location"] != f"node_modules/{name}":
            raise ValueError(f"unexpected baseline for {name}")
        if [entry["name"] for entry in row["declarations"]] != [name]:
            raise ValueError(f"incorrect installation owner for {name}")


def validate_decision(row, scenario):
    name = row["declaration"]["name"]
    skip = scenario == "mixed" and name == "lib-00001"
    excluded = scenario == "mixed" and name.endswith("0")
    matched = scenario != "independent" and not skip and not excluded
    expected = {
        "action": "update_candidate",
        "policy": "skip" if skip else "propose",
        "category": "patch",
        "baseline": "1.0.0",
        "target": "1.0.1",
        "matched_groups": ["libraries"] if matched else [],
    }
    if any(row[key] != value for key, value in expected.items()):
        raise ValueError(f"unexpected planning decision for {name}")
    if skip:
        return "skipped"
    return "grouped" if matched else "independent"


def validate_plan(report, names, scenario):
    if report["diagnostics"] or report["inventory_diagnostics"]:
        raise ValueError("unexpected planning diagnostics")
    if Counter(row["declaration"]["name"] for row in report["entries"]) != Counter(names):
        raise ValueError("plan dropped or duplicated a package")
    return Counter(validate_decision(row, scenario) for row in report["entries"])


GROUPED = """version: 1
managers: [npm]
updates:
  groups:
    libraries:
      ecosystem: npm
      packages: ['lib-*']
      manifests: ['package.json']
"""
MIXED = GROUPED + """      exclude: ['*0']
  npm:
    lib-00001:
      patch: skip
"""


def exercise(cli, size, repeats):
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        names, catalog = fixture(root, size)
        inventory, metrics = measure_inventory(cli, root, repeats)
        validate_inventory(inventory, names)
        print(json.dumps({"packages": size, "scenario": "inventory", **metrics}), flush=True)
        for scenario, config in [("independent", None), ("grouped", GROUPED), ("mixed", MIXED)]:
            if config:
                (root / "upkeep.yaml").write_text(config, encoding="utf-8")
            report, metrics = measure_plan(cli, root, catalog, repeats)
            counts = validate_plan(report, names, scenario)
            print(json.dumps({"packages": size, "scenario": scenario, **counts, **metrics}), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=Path("target/release/upkeep"))
    parser.add_argument("--sizes", nargs="+", type=int, default=[100, 1000, 5000])
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    for size in args.sizes:
        if not 3 <= size <= 10000:
            parser.error("choose sizes between 3 and 10000")
        exercise(args.cli.resolve(strict=True), size, args.repeats)
