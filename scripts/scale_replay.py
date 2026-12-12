"""Measure deterministic offline CLI invocations on Linux."""

import sys


def _launch():
    import os
    import signal
    import time

    def timed_out(_signal, _frame):
        raise TimeoutError("CLI exceeded 110 seconds")

    if len(sys.argv) < 4 or sys.argv[3] not in {"inventory", "plan"}:
        raise SystemExit("Use a scale check script to launch a measurement.")
    output, *command = sys.argv[1:]
    signal.signal(signal.SIGALRM, timed_out)
    with open(output, "xb") as stream:
        actions = [(os.POSIX_SPAWN_DUP2, stream.fileno(), 1)]
        start = time.perf_counter_ns()
        pid = os.posix_spawn(command[0], command, os.environ, file_actions=actions)
        signal.alarm(110)
        try:
            _, status, usage = os.wait4(pid, 0)
        except TimeoutError:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
            raise
        finally:
            signal.alarm(0)
        elapsed = time.perf_counter_ns() - start
    if status:
        raise SystemExit(f"CLI exited with status {os.waitstatus_to_exitcode(status)}")
    print(elapsed, usage.ru_maxrss)


# Defer report-processing imports to keep the isolated launcher small.
if __name__ == "__main__":
    _launch()
    sys.exit(0)


import hashlib
import json
from pathlib import Path
import subprocess
import tempfile


def measure_plan(cli: Path, root: Path, catalog: dict, repeats: int = 3) -> tuple[dict, dict]:
    """Plan at a fixed instant without registry requests."""
    args = ["plan", "--path", str(root), "--stdin", "--format", "json", "--as-of", "2025-01-01T00:00:00Z"]
    return _measure(cli, args, json.dumps(catalog).encode(), repeats)


def measure_inventory(cli: Path, root: Path, repeats: int = 3) -> tuple[dict, dict]:
    """Inventory a generated project using its adjacent lockfile."""
    return _measure(cli, ["inventory", "--path", str(root)], b"", repeats)


def _measure(cli, args, data, repeats):
    if sys.platform != "linux" or repeats < 2:
        raise ValueError("Scale replays require Linux and at least two runs.")
    metrics = {"elapsed_ms": [], "max_rss_kib": []}
    first = None
    with tempfile.TemporaryDirectory() as temp:
        for index in range(repeats):
            output = Path(temp) / f"report-{index}.json"
            # A fresh, small launcher avoids charging fixture generation and previous
            # reports to the CLI's inherited high-water mark.
            result = subprocess.run(
                [sys.executable, "-IS", __file__, str(output), str(cli), *args],
                input=data, stdout=subprocess.PIPE, check=True, timeout=120,
            )
            elapsed_ns, rss = map(int, result.stdout.split())
            metrics["elapsed_ms"].append(round(elapsed_ns / 1e6, 3))
            metrics["max_rss_kib"].append(rss)
            report = output.read_bytes()
            output.unlink()
            if first is None:
                first = report
            elif first != report:
                raise RuntimeError(f"{args[0]} returned different bytes on replay")
    metrics["sha256"] = hashlib.sha256(first).hexdigest()
    parsed = json.loads(first)
    if parsed["complete"] is not True:
        raise RuntimeError(f"{args[0]} returned an incomplete report")
    return parsed, metrics
