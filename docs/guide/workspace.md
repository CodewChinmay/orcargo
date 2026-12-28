# Open an Orcargo workspace

Open a terminal in your project and run:

```sh
orcargo
```

Orcargo looks for `orcargo.yaml` in your current folder, its `deployment/`
folder, and the folders above it up to the Git root. You can also use a
Compose project outside Git. The Git root, or the project folder outside Git,
holds the workspace panel's data.

## First run

1. If Orcargo finds a Compose file but no settings file, choose whether to
   generate `orcargo.yaml`. A new project can start with a `compose.yaml` that
   declares a service and its image.

   ```yaml
   services:
     app:
       image: nginx:alpine
   ```

2. Choose an environment. The menu suggests `dev` when it exists, or the only
   environment when there is one. You can cancel with **0**. When an environment
   file is missing, Orcargo offers to copy its matching `.example` file if
   one is available. Fill in the settings your project needs before starting it.
3. Orcargo checks Docker and the Compose definition, registers the chosen
   environment, and opens the panel on an available IPv4 loopback port. If
   the browser cannot open, use the link shown in the terminal. On the first
   visit, use the one-time link to create the workspace owner account.
4. The workspace page shows all declared environments. A registered local
   environment opens its services and checks. An environment with a
   `server` section shows its SSH destination. Setup does not start containers.

## Open it again

Run `orcargo` in the workspace to open its panel. An instance already running
for that workspace is reused. When a new instance starts, it tries the port
used during setup first and falls back to a free port. The panel runs in the
foreground. Press Ctrl-C in its terminal to stop it. Run `orcargo setup`
to add another environment from the current project's configuration.

## Deploy to a server from the workspace

Set `server.address` to the SSH destination or an alias in your SSH config.
Connect from a terminal once so the host key can be verified and the local
SSH session can authenticate without prompts. The workspace owner's **Check
VPS** action reads the remote service report. **Full status report** includes
every reported check, service and port. **Deployment readiness** runs the
remote preflight that the CLI exposes as `orcargo check` on the files currently
on the server. Deploying a release runs its own checks. In the panel menu,
**Commands** lets you search for terminal commands and find related screens.
Opening the workspace does not connect to the server by itself.

Choose **Deploy release**, select a Git tag and choose first deployment or
update. Prepare the server's env file beforehand. Orcargo uses that file for
the workspace workflow. It first reviews the release: which images it brings
and their digests, what runs now, what changes in the Compose file, and what
could not be known. Your approval holds for that review only. Orcargo looks
again when the job starts and after you answered, and stops before sending
anything when something changed. A review that shows a failure cannot be
deployed. See [What a review tells](servers.md#what-a-review-tells). The job window follows the output, and **Last
deployment log** reopens the most recent attempt if the window was closed.

## Reset a password

From the project folder, run `orcargo reset-password <username>` and open
the one-time link it prints. Orcargo starts the workspace panel if needed.
If the command starts the panel, keep that terminal open while choosing the
new password. A nonempty `ORCARGO_DATA` selects a data folder explicitly.

## Where the files go

The panel keeps its SQLite database, accounts and local runtime files under
`.orcargo/panel/`, in an owner-only directory. Orcargo adds a Git ignore
file inside that directory. Keep the panel data and its keys in a private
backup. Existing data chosen with `ORCARGO_DATA` or used by a shared
`orcargo serve` remains available through those commands. A workspace panel
uses its own first-owner setup and a local port, without configuring a
gateway or starting alert watchers.

`orcargo deploy`, `update` and `rollback` use the settings and deployment
history of the selected stack. They do not need the workspace panel database.
