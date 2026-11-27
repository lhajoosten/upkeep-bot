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
