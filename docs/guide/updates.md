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
| From the migration on | May be changed | Changes nothing more, and shows your choices, unless you [let it go back](#going-back-by-itself) |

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

### Going back by itself

With `rollback.automatic: true` Orcargo does not wait for your choice after a failure from the migration on: it runs the `restore_database` steps, starts
the version before, and waits until that is healthy. What the new version wrote until then is lost, without a question. The history holds both:
the update that failed, and the way back.

- With `restore_database` it needs [`backup`](settings.md), so that Orcargo knows that the backup is from this update.
- Without `restore_database` steps the version before starts on the data as it is then. Set it that way only when that version can work with it.
- After an attempt that ended badly, or was interrupted, the next one does not go back by itself: people may have used the stack in between, and the
  backup is from before that. You get the choices.
- When going back fails too, Orcargo stops there and shows what you can do.
- A version before that runs, and only fails its health address or command, is taken after half a minute, as "not verified".

An app that Orcargo [builds from code](../apps.md#start-from-code-in-a-folder) works this way. For your own stack it is off.

An app from code or from an image can also go back [to one of its last five versions](../apps.md#back-to-an-earlier-version).

## Back to a backup of your choice

Somebody deleted the wrong thing, and the version is fine. Then the data goes back and the version stays:

```sh
orcargo backups                    # which are there, newest first
orcargo restore manual-1800000000.sql
```

It shows what is lost, and you type the name of the stack to go on; `--yes` answers for you. Then it makes a backup of the data as it
is now, runs your steps, starts the version and waits until it is healthy. When the backup cannot be made, nothing is changed;
`--without-backup` goes on all the same. In the panel an owner does the same under **Put data back**, with the password given again.

![The window that puts the data of a stack back: what is lost, that a backup comes first, and the name to type](../images/restore.png)

A catalogue app needs no setting for it. For your own stack, say how to list the backups and how to put one back:

```yaml
    backup:
      max_age: 26h
      command: ./scripts/backup.sh
      last_backup_command: ./scripts/last-backup.sh
      list_command: ./scripts/list-backups.sh      # prints "1800000000 manual-1800000000.sql", one on each line
      restore:                                     # each step gets the name in ORCARGO_BACKUP
        - docker compose stop app
        - ./scripts/restore.sh
```

The [demo](../../examples/demo) has such scripts. What to know:

- Orcargo older than 0.13.0 refuses a settings file with these two. For a server, bring the new one along with `deploy --program`.
- **Only a backup of the version in use can be put back.** An older version's data under newer code would need its migrations again. Such a
  backup stays in the list with the reason; to go back to the version as well, use `orcargo rollback --database restore`.
- **The version of a backup comes from the history of Orcargo.** When it is not certain, the backup is refused. One made while
  an update was not settled is refused too.
- **The steps must replace everything,** and stop what writes to the data first.
- **`ORCARGO_UPDATE` is empty in these steps,** as no update belongs to them.
- **A restore that did not finish is a problem** in `status` and in the alerts, and no new version is taken until a restore ends well, or
  you go back a version. No backup is made by a schedule and no older archive is removed
  meanwhile. The backup made just before is still there. In an emergency `--override "<why>"` lets a version through.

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
- **The server needs Orcargo 0.10.0 or newer.** Bring it along once with `deploy --program` before you use either.
- **They stop mistakes, not a person with a shell there,** who can change the settings file itself. The name in a hold is the user of the
  terminal; with `--server` that is the user that SSH signs in as.

## Over SSH, and the history

Over SSH, run updates inside `tmux` or `screen`. A lost connection stops an update halfway; `orcargo status` shows that,
and you can run the update again or go back.

Orcargo keeps its history in `.orcargo/`, beside `orcargo.yaml`. After an update that [`deploy`](servers.md) sent, the files of the
version before are there too, and going back uses them.

A [restore drill](restore-drills.md) proves in a copy that the newest backup can be put back.
