# Orcargo operator experience review

This review covers the signed-in panel, the temporary stack panel, the workspace, and the public CLI. Astra reviewed the source, existing guides, and the checked-in screenshot. The new command and readiness screens were verified in Chrome at 390 and 1440 CSS pixels. The remaining visual acceptance checks below need a live review.

## How operators find their work

| Area | Experience after this pass | Follow-up for Fable |
|---|---|---|
| Workspace and release | The workspace shows each environment. An owner can read live status and preflight, review a tag, confirm the target, and follow the deployment. | Give the selected environment a stable detail page. Put current version, target, last observation and active job at the top. Keep the release action near the version. |
| Stack and services | The stack shows services, logs, checks, version history, backup, and recovery actions. Changes wait for status and recent activity to be available. | Make service name, state, ports, and log access easy to scan together. Use a compact table on desktop and service facts on small screens. |
| Reports and terminal | **Commands** offers search, copy, and links into the panel. Remote reports use the same JSON as CLI status and preflight. Terminal reports label columns and show service identity and ports. | Design a consistent report hierarchy across local, remote and temporary panels. Add an accessible copy action for filtered report text. Keep the command, host and time visible when someone shares a result. |
| Deployment progress and activity | The workspace follows its last deployment. The activity screen records panel operations and registered-stack changes. | Give remote and local changes one timeline. Show actions waiting for confirmation, current stage, elapsed time, outcome and relevant log excerpt. Provide full output in a secondary view with search and pause follow. |
| Backup and recovery | The panel exposes backup status and supported stack actions. CLI exposes an isolated restore drill for catalogue apps. | Put backup age, repository type, last successful restore drill and recovery bounds together. Give a failed first install its own recovery action and distinguish code rollback from database restore. |
| Problems, alerts, disk and addresses | Each area has a dedicated screen with existing scopes and permissions. | Link active problems to the affected service or environment. Use clear observation times. Keep live incidents visible even when the latest health observation is green. Group candidate disk cleanup separately from disk facts. |
| App creation, variables and backups kept | The shared panel has separate image, catalogue, variable and retention controls. | Show creation progress and what remains before the app is reachable. Keep private values write-only. Preview retention impact before an owner changes it. |
| People, sessions, keys and settings | Authenticated pages retain role-specific controls. Account recovery and first-owner links stay in the terminal. | Make role scope and expiry visible in the list. Design empty, loading, denied and failed states for each section. |
| Terminal administration | The command browser points to setup, config, manifest, preview, gateway, service, tunnel and recovery commands. | Add contextual guidance for which machine runs a command, required privileges, and what gets changed. Use the current CLI definitions as the source for a full flag and subcommand index. |

### Visual acceptance

- Prototype the workspace, environment detail and deployment progress together. Use one sample each for a running stack, an unobservable target and a failed deployment.
- Keep the existing Orcargo mark and theme tokens. Review dense and narrow layouts at 360, 768 and 1440 CSS pixels, with both themes and 200% zoom. Give long command paths, hostnames and log lines room to wrap or scroll.
- A keyboard user can move from workspace to service logs, open and dismiss a report, copy a command and return to the source action. Screen readers can distinguish severity, a stale observation, and a job awaiting confirmation.
- For deployment, always show environment, destination and reviewed revision before approval. For rollback, show what happens to the live database and which recovery point applies.

## DevOpSec priorities

1. **Verify the artifact that actually runs.** The SSH deploy path pins the reviewed Git commit. Image tags in Compose can still move. For production, resolve and record image digests before approval, verify provenance against the release policy, and carry those digests into execution and audit. [SLSA artifact verification](https://slsa.dev/spec/v1.0/verifying-artifacts)
2. **Use a dedicated deployment identity.** The local workspace runs commands through an owner session and the configured SSH host. Prefer a narrowly scoped deploy account with only the required remote paths and commands. Docker group access grants powerful host control. Document how to issue and rotate credentials, review authorized keys, and verify SSH host keys through a trusted channel. [Docker Engine access guidance](https://docs.docker.com/engine/install/linux-postinstall/)
3. **Record evidence for sensitive actions.** Preserve requester and approver, environment, target, commit, artifact digest, times, step outcomes and final version. Keep detailed logs behind the required role. Keep provider diagnostics useful by retaining a concise error code and trace identifier, and redact request headers and full structured response bodies before they enter logs.
4. **Prove recoverability.** Treat a completed backup, reachable archive and tested restore as separate signals. Schedule restore drills outside production, record their outcome, and make restore-point coverage visible before a migration. Measure initial full backup separately from routine incremental backups. [pgBackRest restore guidance](https://pgbackrest.org/user-guide.html)
5. **Test authorization on a configured workspace.** Exercise viewer, operator, admin, owner and API key routes with fake SSH. Include changes to target mappings, inaccessible hosts, failure to read history, expired sessions, declined approval, and interrupted deployment. Verify that reading a report never starts a deployment.

## Changes already implemented

- Owner-only remote target details and reports, fixed SSH commands with strict host verification, and explicit disabling of agent and X11 forwarding and SSH connection sharing.
- Report state tied to the workspace target and the current deployment. Local stack action controls wait for readable history and recent jobs.
- Structured status and preflight reports, a searchable command page, and interactive CLI report headings with readable status marks.
