import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

const [provider, root] = process.argv.slice(2);
const repository = "lhajoosten/upkeep-bot";
if (!provider || !root || process.env.TSS_REPO !== repository) {
  throw new Error("Expected the pinned provider and Upkeep Source checkout");
}
const loadProvider = (relative) => import(pathToFileURL(resolve(provider, relative)).href);
const { createLivePlanPorts } = await loadProvider("src/cli/compose.ts");
const { parseReleasePlanEvidence } = await loadProvider("src/domain/release-plan/evidence.ts");
const { originalObject } = await loadProvider("scripts/source-self.ts");
const { planRelease } = await loadProvider("src/application/plan-release.ts");

const ports = createLivePlanPorts(root, repository, { ROLLING_RELEASE_PROVIDER: "source" });
const evidence = parseReleasePlanEvidence(await ports.readEvidence());
if (evidence.source !== process.env.RR_EXPECTED_SHA) {
  throw new Error("The observed Source main differs from the reviewed checkout");
}
for (const pull of evidence.pullRequests) {
  for (const commit of pull.originalCommits) {
    if (await ports.git.readCommit(commit.sha)) continue;
    const url = `https://source.tanstack.com/api/v1/repos/${repository}/commits/${commit.sha}`;
    const response = await fetch(url, { redirect: "error", signal: AbortSignal.timeout(15_000) });
    if (!response.ok) throw new Error(`Unable to read original for PR #${pull.number}`);
    const bytes = originalObject(commit.sha, await response.json());
    const actual = execFileSync("git", ["hash-object", "-w", "-t", "commit", "--stdin"], {
      cwd: root,
      encoding: "utf8",
      input: bytes,
    }).trim();
    if (actual !== commit.sha) throw new Error(`Original object mismatch for PR #${pull.number}`);
  }
}
const plan = await planRelease({ ...ports, readEvidence: async () => evidence });
console.log(JSON.stringify(plan, null, 2));
if (plan.status === "blocked") process.exitCode = 1;
