"""Offline checks for the protected resolver bootstrap, without Docker or the network."""
from pathlib import Path
import subprocess
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("source-resolvers.sh")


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
  info) echo linux/x86_64 ;;
  build)
    cat "$6/Dockerfile" >> "$LOG"
    test "$4" = --iidfile
    if [ "$6" = npm ]; then echo "$NPM" > "$5"; else echo "$UV" > "$5"; fi ;;
  run) test "$FAIL" != probe ;;
  *) exit 7 ;;
esac
""",
                "curl": 'for arg do last=$arg; done; touch "$last"',
                "unzip": "true",
                "dpkg-deb": "true",
                "sha256sum": 'read -r sum file; test "$FAIL" != "$file"',
            }.items():
                path = root / tool
                path.write_text('#!/bin/sh\nset -eu\necho "$0 $*" >> "$LOG"\n' + body)
                path.chmod(0o700)
            run = subprocess.run(
                ["bash", str(SCRIPT)], capture_output=True, text=True, timeout=10,
                env={"PATH": f"{root}:/usr/bin:/bin", "LOG": str(log),
                     "FAIL": failure, "TMPDIR": directory,
                     "NPM": f"sha256:{2:064d}", "UV": f"sha256:{1:064d}"},
            )
            return run, log.read_text()

    def test_no_registry_or_build_network(self):
        run, log = self.simulate()
        self.assertEqual(run.returncode, 0, run.stderr)
        self.assertEqual(run.stdout.splitlines(), [f"sha256:{i:064d}" for i in [2, 1]])
        self.assertEqual(log.count("FROM scratch"), 2)
        self.assertEqual(log.count("build --pull=false --network=none"), 2)
        self.assertEqual(log.count("--pull=never --network=none"), 2)
        self.assertEqual(log.count("sha256sum --check"), 5)
        for forbidden in ["docker.io", "ghcr.io", " pull ", " push "]:
            self.assertNotIn(forbidden, log)

    def test_refuse_unavailable_or_unverified_inputs(self):
        for failure in ["npm/rootfs.tar.gz", "npm/node.tar.xz", "atomic.deb",
                        "python/cpython.tar.gz", "uv.whl", "probe"]:
            with self.subTest(failure=failure):
                run, log = self.simulate(failure)
                self.assertNotEqual(run.returncode, 0)
                self.assertFalse(run.stdout)
                if failure != "probe":
                    self.assertNotIn(" build ", log)


if __name__ == "__main__":
    unittest.main()
