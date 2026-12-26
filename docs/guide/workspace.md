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
4. Review the stack's status and checks in the panel. Start or adopt the
   stack according to its own deployment guide. Setup registers the stack
   and prepares the panel without starting its containers.

## Open it again

Run `orcargo` in the workspace to open its panel. An instance already running
for that workspace is reused. When a new instance starts, it tries the port
used during setup first and falls back to a free port. The panel runs in the
foreground. Press Ctrl-C in its terminal to stop it. Run `orcargo setup`
to add another environment from the current project's configuration.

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
