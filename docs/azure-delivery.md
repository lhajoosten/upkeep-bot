# Azure Repos delivery preview

Use a trusted preparation report and its patch to preview the Azure draft pull request. The command runs offline and requires no credentials. Store the target descriptor in operator-controlled configuration. Use the project and repository GUIDs so renames preserve the target identity.

```json
{
  "organization": "example",
  "project_id": "00000000-0000-4000-8000-000000000001",
  "repository_id": "00000000-0000-4000-8000-000000000002",
  "branch": "main"
}
```

```sh
upkeep azure-preview --target azure-target.json \
  --report /tmp/tools-prepared.json --patch /tmp/tools.patch
```

The output includes the expected base commit, verified patch digest, REST endpoint and proposed draft fields. The branch name is derived from the organization, project ID, repository ID, base branch and logical update identity. Group membership and target versions can change while retaining the same source branch. The report describes local intent. Remote ownership checks, branch updates and PR reconciliation are pending. [Azure Repos create pull request API](https://learn.microsoft.com/en-us/rest/api/azure/devops/git/pull-requests/create?view=azure-devops-rest-7.1)

Add `--inspect` to read the target and source refs and look for an active PR for that exact branch pair. Supply a repository-scoped read token from the runner through `UPKEEP_AZURE_TOKEN`. The adapter calls the fixed Azure DevOps HTTPS origin, disables redirects and applies time and response-size limits. A moved base requires preparation against the new revision. An observed PR or source branch still requires ownership verification before publication.

Run the preview from a checkout containing the recorded base commit or pass `--path CHECKOUT`. The CLI checks the original file digests against Git blobs, applies the patch in a temporary index and verifies the resulting bytes and changed paths against the preparation report. The preview lists those paths. Regenerate older reports that lack file digests before using them for delivery.
