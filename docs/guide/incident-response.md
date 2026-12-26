# From alerts to hotfixes

Use the JSON webhook in [Log error alerts](alerts.md#log-error-alerts) as the
entry point. The receiver acknowledges an incident after storing it. It
authenticates the bearer token, deduplicates by event ID, and looks up the
approved repository and environment in its own configuration. Log data is
input for diagnosis. Workflow commands, paths and deploy targets come from
trusted project configuration.

## Choose the approval policy

- **Default.** The agent diagnoses the incident and proposes a PR. A person
  approves and merges it, then triggers the production pipeline manually.
- **Automatic staging.** The pipeline can deploy to staging after tests pass.
  Production waits for a person's approval.
- **Autonomous hotfix.** A workspace owner can opt an environment into an
  automated patch, independent automated review and deployment. Use a
  bounded retry policy and an approved list of services, repositories and
  targets. Keep test, artifact, backup and health gates in the pipeline.

Give the diagnosing agent read access and a separate worktree for its
candidate patch. Review the result against the reported version and its tests.
Keep registry and SSH credentials in the delivery runner. It gets a reviewed
commit or tag and an approved deploy target from the workflow.

## Run the same pipeline locally or in CI

The runner can be a local machine, GitHub Actions or GitLab CI. Use one
project-owned build and test script across them. A local run can be as simple as:

```sh
version=1.2.3
./scripts/test &&
./scripts/build-and-push "$version" &&
orcargo deploy "$version" --env production
```

The first two scripts belong to the project. The release image must be
available to the VPS and the matching tag must exist in the runner's Git
checkout. GitHub Actions or GitLab CI can run the same commands after the
configured approval. An approved non-interactive runner passes `--yes` to
`orcargo deploy`. For local operation run from the workstation or build
machine with Docker and SSH available.

The alert integration supplies the incident event. Configure your chosen AI
receiver, review mechanism and runner separately. Check the response in a
throwaway environment before enabling any automated production deployment.
