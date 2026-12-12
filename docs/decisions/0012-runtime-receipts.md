# Verify external image receipts before Azure delivery

A Dockerfile edit can execute arbitrary code when built. Upkeep therefore verifies operator-provided evidence offline and leaves building and running the image to an isolated, trusted job. The operator authenticates the build inputs and receipts, pins the scanner and database and explicitly approves any remaining or new package findings.

Preparation reconstructs the approved edit from the committed root Dockerfile and requires it to match the supplied Git patch and both build receipts. It derives the finding sets from the raw final-image scans. Azure delivery repeats these checks and compares the deterministic report bytes. A package preparation report cannot enable the runtime path. Only this verified path creates the in-memory Dockerfile delivery record.

The same Azure adapter enforces rollout, repository binding, ownership and duplicate prevention for both paths. Runtime delivery needs Git and the exact checkout. A container without Git cannot verify these receipts. The design prioritizes evidence replay over portable embedded edits for this path.
