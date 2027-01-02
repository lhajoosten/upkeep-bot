import { defineWorkflow, manual, setup } from "@tanstack-source/ci";

export default defineWorkflow("rolling-release", {
  on: [manual({ inputs: {} })],
}).job("plan", {
  size: "small",
  timeoutMinutes: 10,
  checkout: { depth: 0 },
  egress: ["source.tanstack.com", "registry.npmjs.org", "nodejs.org"],
  dependencyCache: false,
  taskCache: false,
  steps: [
    setup.node({ version: "26.15.1" }),
    {
      name: "Read the release plan for public main",
      do: async (ctx) => {
        if (
          ctx.trust !== "protected" ||
          ctx.ref !== "refs/heads/main" ||
          ctx.event !== "manual" ||
          ctx.env.TSS_REPO !== "lhajoosten/upkeep-bot"
        )
          throw Error("Expected a manual preview on protected main");
        await ctx.sh`git fetch --no-tags --no-write-fetch-head origin 'refs/tags/*:refs/tags/*'`;
        await ctx.sh`test "$(git rev-parse HEAD)" = ${ctx.head}`;
        await ctx.sh`if ! git symbolic-ref -q HEAD >/dev/null; then git switch -c main; fi`;
        await ctx.sh`ROLLING_RELEASE_PROVIDER=source RR_EXPECTED_SHA=${ctx.head} bash examples/integrations/plan.sh`;
      },
    },
  ],
});
