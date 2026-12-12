"""Measure offline Python inventory and planning against synthetic uv projects."""

import argparse
import json
from pathlib import Path
from tempfile import TemporaryDirectory

from scale_replay import measure_inventory, measure_plan


# Each manifest and lockfile must fit the scanner's independent 1 MiB read cap.
PER_PROJECT = 2_000
CONFIG = """version: 1
updates:
  groups:
    tools:
      ecosystem: python
      packages: ['tool-*']
"""


def distribution(name: str, dependency: str = "") -> str:
    wheel = name.replace("-", "_") + "-1.2.3-py3-none-any.whl"
    edge = f'dependencies = [{{ name = "{dependency}" }}]\n' if dependency else ""
    return f"""
[[package]]
name = "{name}"
version = "1.2.3"
source = {{ registry = "../fixture-index" }}
{edge}wheels = [{{ path = "../fixture-index/{name}/{wheel}" }}]
"""


def write_project(directory: Path, packages: dict[str, str]) -> None:
    directory.mkdir()
    direct = [name for name, group in packages.items() if group == "project"]
    optional = [name for name, group in packages.items() if group == "optional:tools"]
    identity = f'name = "{directory.name}"\nversion = "0.1.0"'
    manifest = f"""[project]
{identity}
requires-python = ">=3.11"
dependencies = {json.dumps([name + ">=1,<2" for name in direct])}

[project.optional-dependencies]
tools = {json.dumps([name + ">=1,<2" for name in optional])}
"""
    (directory / "pyproject.toml").write_text(manifest, encoding="utf-8")
    metadata = []
    for name, group in packages.items():
        marker = "" if group == "project" else ", marker = \"extra == 'tools'\""
        metadata.append(f'{{ name = "{name}", specifier = ">=1,<2"{marker} }}')
    common = f"{directory.name}-shared"
    lock = f"""version = 1
revision = 5
requires-python = ">=3.11"

[[package]]
{identity}
source = {{ virtual = "." }}
dependencies = [{edges(direct)}]

[package.optional-dependencies]
tools = [{edges(optional)}]

[package.metadata]
provides-extras = ["tools"]
requires-dist = [{", ".join(metadata)}]
"""
    lock += distribution(common)
    lock += "".join(distribution(name, common) for name in packages)
    (directory / "uv.lock").write_text(lock, encoding="utf-8")


def edges(names: list[str]) -> str:
    return ", ".join(f'{{ name = "{name}" }}' for name in names)


def fixture(root: Path, count: int) -> dict[str, tuple[str, str]]:
    expected = {}
    for start in range(0, count, PER_PROJECT):
        project = f"project-{start // PER_PROJECT}"
        packages = {}
        for index in range(start, min(start + PER_PROJECT, count)):
            if index % 4 == 3:
                packages[f"tool-{index}"] = "optional:tools"
            else:
                packages[f"lib-{index}"] = "project"
        write_project(root / project, packages)
        expected.update({name: (project, group) for name, group in packages.items()})
    return expected


def release(name: str) -> dict:
    file = {"yanked": False, "upload_time_iso_8601": "2024-01-01T00:00:00Z"}
    return {
        "info": {"name": name},
        "releases": {"1.2.4": [file], "1.2.5rc1": [file], "2.0.0": [file]},
    }


def check_declaration(declaration: dict, expected: dict) -> str:
    name = declaration["name"]
    project, group = expected[name]
    if (declaration["manifest"], declaration["group"], declaration["ecosystem"]) != (
        f"{project}/pyproject.toml", group, "python"
    ):
        raise ValueError(f"Incorrect declaration for {name}")
    return f"{project}/uv.lock"


def check_resolution(row: dict, expected: dict, transitive: dict) -> None:
    name = row['name']
    if name in transitive:
        if row["declarations"] or row["lockfile"] != transitive[name]:
            raise ValueError(f"Unexpected transitive declaration for {name}")
        return
    declaration, = row["declarations"]
    if name != declaration["name"] or row["lockfile"] != check_declaration(declaration, expected):
        raise ValueError(f"Incorrect uv association for {name}")


def check_inventory(report: dict, expected: dict) -> None:
    projects = {project for project, _ in expected.values()}
    summary = {
        "declarations": len(expected),
        "resolutions": len(expected) + len(projects),
        "manifests": len(projects),
        "lockfiles": len(projects),
        "diagnostics": 0,
    }
    if report["summary"] != summary:
        raise ValueError(report["summary"])
    transitive = {f"{project}-shared": f"{project}/uv.lock" for project in projects}
    resolved = set()
    for row in report["resolved"]:
        name = row["name"]
        if name in resolved or row["version"] != "1.2.3":
            raise ValueError(f"Unexpected uv resolution for {name}")
        resolved.add(name)
        check_resolution(row, expected, transitive)
    if resolved != expected.keys() | transitive.keys():
        raise ValueError("Missing or unexpected uv resolution")


def check_plan(report: dict, expected: dict, grouped: bool) -> None:
    if report["diagnostics"] or report["inventory_diagnostics"]:
        raise ValueError("Unexpected planning diagnostics")
    entries = report["entries"]
    names = {row["declaration"]["name"] for row in entries}
    if names != expected.keys() or len(entries) != len(expected):
        raise ValueError("Missing or duplicate Python update")
    for row in entries:
        check_decision(row, expected, grouped)


def check_decision(row: dict, expected: dict, grouped: bool) -> None:
    declaration = row["declaration"]
    lock = check_declaration(declaration, expected)
    groups = ["tools"] if grouped and declaration["group"] == "optional:tools" else []
    decision = {
        "action": "update_candidate",
        "baseline": "1.2.3",
        "target": "1.2.4",
        "category": "patch",
        "policy": "propose",
        "footprint": "lockfile_only",
        "matched_groups": groups,
    }
    if any(row[key] != value for key, value in decision.items()) or row["resolution"]["lockfile"] != lock:
        raise ValueError(f"Unexpected plan for {declaration['name']}")


def run(cli: Path, count: int, repeats: int) -> None:
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        expected = fixture(root, count)
        inventory, metrics = measure_inventory(cli, root, repeats)
        check_inventory(inventory, expected)
        print(json.dumps({
            "packages": count, "scenario": "inventory", **inventory["summary"], **metrics
        }), flush=True)
        catalog = {"pypi": {name: release(name) for name in expected}}
        for scenario in ("independent", "mixed"):
            grouped = scenario == "mixed"
            if grouped:
                (root / "upkeep.yaml").write_text(CONFIG, encoding="utf-8")
            plan, metrics = measure_plan(cli, root, catalog, repeats)
            check_plan(plan, expected, grouped)
            grouped_count = sum(bool(entry["matched_groups"]) for entry in plan["entries"])
            print(json.dumps({
                "packages": count, "scenario": scenario, "independent": count - grouped_count,
                "grouped": grouped_count, **metrics,
            }), flush=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, default=Path("target/release/upkeep"))
    parser.add_argument("--sizes", type=int, nargs="+", default=[100, 1000, 5000])
    parser.add_argument("--repeats", type=int, default=3)
    args = parser.parse_args()
    if any(size < 1 or size > 9_995 for size in args.sizes):
        parser.error("use 1 to 9995 direct packages, allowing one transitive per project")
    if args.repeats < 2:
        parser.error("at least two repetitions are required to compare results")
    for count in args.sizes:
        run(args.cli.resolve(strict=True), count, args.repeats)


if __name__ == "__main__":
    main()
