"""Exercise each shipped Bash image gate before any Docker or Azure call."""
from pathlib import Path
import subprocess
import unittest


EXAMPLES = Path(__file__).resolve().parents[1] / "examples/azure-pipelines"
GATES = {"templates/monitor.yml": 1, "monitor-consumer.yml": 1, "upkeep.yml": 2,
         "prepare-entrypoint.sh": 1, "run-entrypoint.sh": 1}


class AzureImage(unittest.TestCase):
    def test_exact_upkeep_digests_only(self):
        hub = "lhajoosten/upkeep-bot@sha256:"
        valid = [prefix + hub + "a" * 64 for prefix in ("", "ghcr.io/")]
        invalid = ["docker.io/" + valid[0], hub + "a" * 63, hub + "b" * 65, hub + "F" * 64, valid[0] + "\n",
                   "mirror/" + valid[0], "ghcrXio/" + valid[0], "dockerXio/" + valid[0],
                   "lhajoosten/upkeep-bot:v1.0.0-rc.1", "ghcr.io/lhajoosten/upkeep-bot:latest",
                   valid[0].replace("lhajoosten", "other"), valid[1].replace("-bot", "-fork"),
                   valid[1].replace("sha256", "sha512"), valid[0] + ":latest", ""]
        for file, count in GATES.items():
            lines = (EXAMPLES / file).read_text().splitlines()
            gates = [line.strip() for line in lines if line.strip().startswith('[[ "$UPKEEP_IMAGE" =~')]
            self.assertEqual(len(gates), count, file)
            for gate in gates:
                self.check_image_references(file, gate, valid, invalid)

    def check_image_references(self, file, gate, valid, invalid):
        for image in valid + invalid:
            with self.subTest(file=file, image=image):
                result = subprocess.run(["bash", "-c", gate], env={"UPKEEP_IMAGE": image})
                self.assertEqual(result.returncode, 0 if image in valid else 1)
