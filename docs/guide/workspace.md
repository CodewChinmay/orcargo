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
SSH session can authenticate without prompts. On the workspace screen, each
environment is a short card. **Open environment** leads to its page, which
is for the owner of the workspace. Opening the page does not connect to the
server by itself: **Check the server** reads the services and what was done
there, and the page says how old that is. Under **Services**, **Run the
readiness check** runs the remote preflight that the CLI exposes as
`orcargo check` on the files currently on the server. In the panel menu,
**Commands** lets you search for terminal commands and find related screens.

Under **Releases**, select a Git tag, choose first deployment or update, and
choose **Read the review**. Prepare the server's env file beforehand. The
review shows where the release goes, the versions, the images and their
digests, what changes in the Compose file, and what could not be checked. It
changes nothing on the server. See [What a review tells](servers.md#what-a-review-tells).

**Start deployment** opens the page of the attempt, which asks once more before
any file is sent and then shows its stages and its output. Your approval holds
for that review only. Orcargo looks again when the job starts and after you
answered, and stops before sending anything when something changed. A review
that shows a failure cannot be deployed. The same list holds earlier attempts,
and **Recovery** shows the backup, the restore drill and the ways back with the
machine each command runs on.

`orcargo deploy` in a terminal is written down in the same place. It prints the
number of the deployment and, while the workspace panel runs, a link to it. The
page follows it, but the question is answered in the terminal that asked.

## See what happened on the server

```sh
orcargo history --server --env production
```

It reads the history of the server over SSH and adds the deployments that were
started on this machine, from a terminal or the page. A deployment is one entry
when the server wrote down its number; otherwise both records are listed. Then it
says which version works, what the last change did to the database, when the last
backup and restore drill were, and which commands can go on from there, with the
machine to run them on. It runs none of them. `--json` gives the same for programs.

| Exit code | Meaning |
|---|---|
| 0 | Nobody has to decide anything, or nothing was deployed there yet |
| 1 | The last change failed or was broken off, and a person must choose how to go on |
| 2 | The history of the server could not be read, or not completely |

"No record" of a backup or a drill does not say that none was made: it may be
older than the records. Whether a change still works there is only known when the
server has the program `flock`, which most Linux systems have.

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
