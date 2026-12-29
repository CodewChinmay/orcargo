# Updates, and going back


Add these to an environment. The steps are yours; Orcargo runs them in order and stops at the first failure.

```yaml
    version_setting: SHOP_IMAGE      # in the env file: SHOP_IMAGE=registry.example.com/shop:1.4.0
    confirm: true                    # ask before a change; this is the default
    update:
      before_migrate:                # fetch, stop, back up
        - docker compose pull app jobs
        - docker compose stop app jobs
        - ./scripts/backup.sh
      migrate:
        - docker compose run --rm app shop migrate
      after_migrate:
        - docker compose up -d
    rollback:
      restore_database:              # optional
        - docker compose stop app jobs
        - ./scripts/restore.sh
      start:                         # optional; without it: docker compose up -d
        - docker compose up -d
```

`orcargo update 1.5.0` writes the version in the env file, runs the steps, and waits until every service, the health
address and the health command are good for ten seconds, at most `health.wait` (two minutes unless you set it).

**Running is not the same as working.** Orcargo writes down whether something showed that the new version works: `health.url`
answered, `health.command` succeeded, or a service that runs the version has a `healthcheck` in the Compose file and is healthy. A
healthy database does not count. When nothing showed it, the update still ends well, and the terminal, the history and
the panel say "not verified". With `health.required: true` such an update is refused before anything changes.
`orcargo deploy` always works that way, unless `health.required` is `false`.

What happens after a failure depends on where it is:

| It fails | The database | What Orcargo does |
|---|---|---|
| In the check | Unchanged | Nothing was changed |
| Before the migration | Unchanged | Starts the old version again by itself |
| From the migration on | May be changed | Changes nothing more, and shows your choices |

**Ctrl-C stops a change in order.** It counts as a failure at that place, so the table above holds for it too: the old version starts again,
or you get the choices. Wait for that; a third Ctrl-C ends Orcargo at once, and then only the history says that a change was interrupted.

**Going back changes the code, not the data.** After a migration you choose:

- `orcargo rollback --database keep` starts the old version on the database as it is now.
- `orcargo rollback --database restore` makes a backup with `backup.command`, then runs your `restore_database` steps. When the
  backup cannot be made, nothing is changed. `--without-backup` restores all the same, for a database that is too broken for a
  backup; what is newer is then gone for good. In the panel only an owner can order a restore, with the password given again.
  Everything written since the
  migration began is lost, so Orcargo asks, also with `confirm: false`. Only `--yes` skips the question.
  Without `restore_database` steps this choice is not offered: put the data back yourself first when the old version
  needs it.

What your steps must get right:

- **The backup belongs to an update.** Every step gets `ORCARGO_UPDATE`, a number that names the update. Use it in the
  name of a dump or restore point, and leave that alone when it is there already: an update tried again after a failed
  migration keeps its number, and a new dump would hold the changed database.
- **`backup.command` must not write over the file that a restore needs.** Before a restore it runs without `ORCARGO_UPDATE`, so give
  the file a name of its own then, such as the time.
- **Make it after the application stopped,** or what was written in between is lost in a restore. `ORCARGO_BEFORE` holds
  the moment just before the migration, such as `2026-12-25 10:00:00+00`; it is empty until then. `ORCARGO_VERSION`
  holds the version.
- **A restore must also remove what the new version added.** For PostgreSQL that means a fresh database, not
  `pg_restore --clean` over the old one.
- **Set `backup` as well.** Then Orcargo refuses to migrate when no backup was made.

## Which releases an environment takes

Two things can refuse a version. A rule in `orcargo.yaml`:

```yaml
    release:
      versions: ["*.*.*"]            # takes 1.5.0, and neither 1.5.0-rc1 nor latest
```

A `*` stands for letters and digits, and for no dot, dash or underscore. With several forms, one that fits is enough:
`["*.*.*", "*.*.*-rc*"]` takes release candidates too.

And a hold, for a time in which nothing new should come, such as a stock count or a holiday:

```sh
orcargo hold "stock count until Monday" --env production             # from now on; the reason is shown to who tries
orcargo hold --env production                                        # is there a hold, since when, by whom and why
orcargo hold --end --env production
orcargo hold --server "stock count until Monday" --env production    # the same from a laptop, on the server
```

- **They stop `update`, `install` and `deploy`.** Going back, restarting and backups always work. A change that runs already goes on.
- **The server decides,** by the settings that are in force there now. A release that changes the rule changes it for the next one.
- **In an emergency** give a reason: `orcargo deploy 1.5.1-fix1 --override "the shop is down"`, also with `update` and `install`. That one
  release goes on, and the history keeps who did it, the reason, and what spoke against it. A hold stays for the next release. Nothing else is
  skipped: the check, the backup and the proof of health are as before.
- **The server needs an Orcargo that knows this,** newer than 0.9.0. Bring it along once with `deploy --program` before you use either.
- **They stop mistakes, not a person with a shell there,** who can change the settings file itself. The name in a hold is the user of the
  terminal; with `--server` that is the user that SSH signs in as.

## Over SSH, and the history

Over SSH, run updates inside `tmux` or `screen`. A lost connection stops an update halfway; `orcargo status` shows that,
and you can run the update again or go back.

Orcargo keeps its history in `.orcargo/`, beside `orcargo.yaml`. After an update that [`deploy`](servers.md) sent, the files of the
version before are there too, and going back uses them.

See [Catalogue restore drills](restore-drills.md) to check a catalogue backup on a separate volume.
