# Catalogue restore drills

Run a drill on a catalogue app's host. Make a backup first if the app has none.

```sh
orcargo backup --file /srv/example/orcargo.yaml
orcargo restore-drill --file /srv/example/orcargo.yaml
```

The drill picks the most recently written completed catalogue archive from
`backups/`. It extracts into a fresh volume and starts a separate copy of the
catalogue app with the current image and the applicable database settings.
The copy has no network or published ports. Orcargo checks that the archive
contains the recipe's data marker and that the service responds inside its
container. It removes the test container and volume after either outcome.
The source backup is mounted read-only. The running app and its volume are
outside the test project.

To opt in to a repeating drill, supervise the foreground command or run the
one-shot command from an existing scheduler. The foreground command runs a
drill immediately, then waits for the interval after each attempt.

```sh
orcargo restore-drill --file /srv/example/orcargo.yaml --every 7d
```

A one-shot command exits with code 1 when it cannot verify a restore. The
schedule logs a UTC timestamp and outcome for each attempt. Check those logs
for failures and plan enough Docker disk space for a second copy of the data.
A database with changed credentials or an incompatible image may fail this
check and need its own restore procedure.

Each drill of an app that can be drilled writes its start and result into the
history of the stack. `orcargo history --json` lists them as `drills`, and
`orcargo history --server` shows the last one from another machine. `orcargo status`
says how long ago the last one was, and warns when it failed. No record
means only that: a drill may have been made before these records existed.

If a drill is interrupted, the next run cleans up the recorded test project
before restoring another copy.
