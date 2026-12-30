# Restore drills

A backup that was never put back is a hope. A drill puts the newest one back **beside** the stack, looks whether it is right, and
removes the copy. The stack runs on, and its data is not touched.

```sh
orcargo restore-drill                # once; exit code 1 when the backup could not be proven
orcargo restore-drill --every 7d     # now, and again seven days after each one, for as long as it runs
```

A catalogue app needs no setting for it. For your own stack, say which services to copy and what to do in the copy:

```yaml
    backup:
      max_age: 26h
      last_backup_command: ./scripts/last-backup.sh
      list_command: ./scripts/list-backups.sh      # the newest one it prints is tried
      drill:
        services: [db]
        steps:
          - ./scripts/restore.sh                   # the same script that `orcargo restore` runs
          - ./scripts/check-data.sh                # fails when the data is not right
```

The [demo](../../examples/demo) has such scripts. Orcargo older than 0.14.0 refuses a settings file with `backup.drill`.

## What the copy is

Orcargo starts the services that you name in a Docker project of their own, waits until they are healthy, runs your steps, and removes the
containers, the volumes and the network, whatever the result. The copy has:

- the image, command, variables, secrets and health check of the service;
- **empty volumes,** also in place of one that has a fixed name or is external;
- **no ports, no labels and no way to the internet,** so nobody reaches it and it sends nothing out.

A service that may write to a folder of the machine is refused, because the copy would write there too. Add `:ro` to a mount that is only
read. A database whose data is in such a folder cannot be drilled yet. Give the service a health check: without one, the steps can begin
before the database is ready.

## Your steps

In the steps `docker compose` means the copy, by the variables `COMPOSE_PROJECT_NAME` and `COMPOSE_FILE`. So `docker compose exec db …` in
your restore script reaches the copy by itself.

**This does not hold for a script that names the real thing:** `docker compose -p shop`, `docker exec shop-db-1`, or a database at an address.
Such a script would restore over your live data. Read yours before the first drill, and try it on a machine that may break.
Leave out `-f` too: a step that starts a service from the original file starts it with its original ports and volumes.

| Variable | What it holds |
|---|---|
| `ORCARGO_BACKUP` | The name of the newest backup |
| `ORCARGO_VERSION` | The version in use, when `version_setting` is set |
| `ORCARGO_DRILL` | The name of the project of the copy. It is only there in a drill, so a script can ask for it |

A restore that ends without an error proves little. Let the last step ask for something that must be there, such as an order of yesterday.

## Catalogue apps

The drill takes the newest finished archive from `backups/` and unpacks it into a new volume. A second copy of the app starts on it, with the
image in use and without a network. Orcargo looks whether the archive holds what this app always has, and whether the app answers. A database
whose password was changed since, or an image that does not fit the data, can fail here and needs a restore procedure of its own.

## The result

Each drill writes its start and its result into the history. `orcargo status` says how long ago the last one was. After one that failed it
warns, and says when a backup was last proven. `orcargo history --json` lists them as `drills`, and `orcargo history --server` shows the last
one from another machine. No record means only that: a drill may be older than the records.

A mistake in the settings, such as a service that cannot be copied, is said at once and is not written down, as it says nothing about the
backup.

Plan enough disk space for a second copy of the data. When a drill is broken off, for example with Ctrl-C, its copy stays until the next
drill, which removes it first.
