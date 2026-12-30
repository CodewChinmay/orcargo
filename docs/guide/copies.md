# Copies of backups in S3

A backup on the same machine is lost with the machine. Orcargo can send every good backup to S3 storage: Amazon, or any other that speaks
the same language. The copies are **always sealed with a passphrase** before they leave the machine.

[restic](https://restic.net) does the work, in a helper container, so nothing has to be installed. The same data is sent once only, and the
copies open with restic alone, without Orcargo.

## Set it up

**1. Make a bucket and a key for this server.** The key needs no right to delete copies; see [the key](#the-key) below.

**2. Write a file with the storage**, such as `copy.env` beside `orcargo.yaml`, and make it yours alone with `chmod 600 copy.env`:

```sh
RESTIC_REPOSITORY=s3:https://s3.eu-central-1.amazonaws.com/<bucket>/<server>
RESTIC_PASSWORD=<a passphrase of at least 12 characters>
AWS_ACCESS_KEY_ID=<key>
AWS_SECRET_ACCESS_KEY=<secret>
AWS_DEFAULT_REGION=eu-central-1
```

Write no quotes: they would become a part of the value. Do not put this file into Git.

> **Keep the passphrase somewhere else too,** such as in a password manager. Without it nobody can open the copies, also not you, and on
> the server it is lost together with the server.

**3. Say what is copied.** For your own stack, in `orcargo.yaml`:

```yaml
    backup:
      max_age: 26h
      command: ./scripts/backup.sh
      last_backup_command: ./scripts/last-backup.sh
      copy:
        env_file: copy.env
        folder: backups          # what `command` writes into, and nothing else
```

Orcargo older than 0.15.0 refuses a settings file with `backup.copy`.

A catalogue app needs no setting: Orcargo knows its folder. Give it the file in the next step.

**4. Make the repository and send the first copy:**

```sh
orcargo copies init                        # your own stack
orcargo copies init --env-file copy.env    # a catalogue app, in its folder; Orcargo keeps the file with the app
orcargo copies send
```

`init` uses a repository that is there already. Several stacks can share one: each sees its own copies only, by the name of the stack and
the environment. Two servers with the same names need a `RESTIC_REPOSITORY` each.

## What happens then

After every good backup that `orcargo backup`, the panel or [a schedule](alerts.md#backups-on-a-schedule) made, the folder is sent. An
update goes on meanwhile. The backup that an update makes for itself goes along with the next one.

`orcargo status` and the panel show the line `backup copy`. It fails, and [`watch` or `serve` tells you](alerts.md), when sending failed,
when the newest backup is not in a copy 15 minutes after it was made, or when the last copy is older than `backup.max_age`. A copy that
failed makes the backup itself no worse. Send again with `orcargo copies send`.

This looks at what was sent, and does not ask the storage. To have the copies themselves read and checked, now and then:

```sh
docker run --rm --env-file copy.env restic/restic:0.20.0 check --read-data-subset=10%
```

## Get a backup back

```sh
orcargo copies list                 # which copies there are
orcargo copies fetch                # the newest one, or: orcargo copies fetch 7cd6d6e7
```

The backups go into their folder again. What is there already stays, and nothing is there by half when the connection breaks. Then
continue as with every backup: `orcargo backups` and [`orcargo restore`](updates.md#back-to-a-backup-of-your-choice).

**On a new machine,** first bring [the panel](stacks.md#bring-a-panel-back) back: its backup holds the files of catalogue apps, with the file for the
storage. Then run `orcargo copies fetch` in the folder of each app, start the app and restore. For your own stack, bring `orcargo.yaml`,
its env file and `copy.env`. Orcargo restores only a backup whose version is in the history of the stack; without that history, run
your restore script yourself.

When this number of archives is more than [you chose to keep](../apps.md#keep-only-the-newest-backups), the next backup removes the older
ones from the folder again.

## The key

Orcargo only adds copies. It never removes one, so somebody who breaks into the server cannot destroy your copies with its key, when you
leave out the right to delete. restic needs that right for `locks/` only:

```json
{"Version": "2012-10-17", "Statement": [
  {"Effect": "Allow", "Action": ["s3:ListBucket", "s3:GetBucketLocation"], "Resource": "arn:aws:s3:::<bucket>"},
  {"Effect": "Allow", "Action": ["s3:GetObject", "s3:PutObject"], "Resource": "arn:aws:s3:::<bucket>/<server>/*"},
  {"Effect": "Allow", "Action": "s3:DeleteObject", "Resource": "arn:aws:s3:::<bucket>/<server>/locks/*"}
]}
```

**Switch on versioning for the bucket as well.** Who may write a file may also write over it; with versioning the one before stays.

The storage grows with what is new in each backup. An archive that is compressed or encrypted is new every time. To remove old copies, use
another computer and another key, one that may delete, and never one that lies on the server:

```sh
docker run --rm --env-file admin.env restic/restic:0.20.0 forget --keep-daily 14 --keep-monthly 12 --prune
```

A rule of the storage that deletes files by their age breaks the repository: newer copies use older files.

## Good to know

- While a copy is sent, whoever may use Docker on the machine can read the key and the passphrase. They could read the file too.
- The folder is read as it is. When another backup of your own script is being written at that moment, its half is in this copy, and the
  whole one in the next.
- Orcargo asks the storage for a minute at most before it says that it does not answer. Sending has no limit.
- The [backup of the panel](stacks.md#back-up-the-panel) is a file of its own and is not sent.
