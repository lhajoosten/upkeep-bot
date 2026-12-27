"""Offline checks for the protected resolver bootstrap, without Docker or the network."""
from pathlib import Path
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("source-resolvers.sh")
BASE = "ghcr.io/astral-sh/uv@sha256:93691a80d82f3b979ffc967c95354ed4b1c0bb17d035208d73a648872e7a3b1c"


class ResolverTests(unittest.TestCase):
    def simulate(self, failure=""):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            log = root / "log"
            for tool, body in {
                "docker": """
test "$1" = --host && test "$2" = unix:///var/run/docker.sock || exit 7
shift 2
test -d "$DOCKER_CONFIG"
case "$1" in
  image)
    if [ "$#" = 3 ]; then test "$FAIL" = cached; exit; fi
    case "$5" in
      *Architecture*) echo linux/amd64 ;;
      *) printf 'sha256:%064d\\n' 1 ;;
    esac ;;
  pull) test "$FAIL" != pull ;;
  build)
    cat Dockerfile >> "$LOG"
    test "$4" = --iidfile
    printf 'sha256:%064d\\n' 2 > "$5" ;;
  run) test "$FAIL" != probe ;;
  *) exit 7 ;;
esac
""",
                "curl": "true",
                "dpkg-deb": "true",
                "sha256sum": 'read -r sum file; test "$FAIL" != "$file"',
            }.items():
                path = root / tool
                path.write_text('#!/bin/sh\nset -eu\necho "$0 $*" >> "$LOG"\n' + body)
                path.chmod(0o700)
            run = subprocess.run(
                ["bash", str(SCRIPT)], capture_output=True, text=True, timeout=10,
                env={"PATH": f"{root}:/usr/bin:/bin", "LOG": str(log),
                     "FAIL": failure, "TMPDIR": directory},
            )
            return run, log.read_text()

    def test_cold_and_warm(self):
        for mode in ["", "cached"]:
            run, log = self.simulate(mode)
            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertEqual(run.stdout.splitlines(), [f"sha256:{i:064d}" for i in [2, 1]])
            self.assertEqual(log.count(" pull "), int(not mode))
            self.assertIn("FROM " + BASE, log)
            self.assertIn("build --pull=false --network=none", log)
            self.assertEqual(log.count("--pull=never --network=none"), 2)
            self.assertNotIn("docker.io", log)
            self.assertNotIn(" push ", log)

    def test_refuse_unavailable_or_unverified_inputs(self):
        for failure in ["pull", "node.tar.xz", "../atomic.deb", "probe"]:
            with self.subTest(failure=failure):
                run, log = self.simulate(failure)
                self.assertNotEqual(run.returncode, 0)
                self.assertFalse(run.stdout)
                if failure != "probe":
                    self.assertNotIn(" build ", log)


if __name__ == "__main__":
    unittest.main()
