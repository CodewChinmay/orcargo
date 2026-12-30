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

## One storage for the whole panel

With [`orcargo serve`](servers.md), give the storage to the panel once, in place of each app. An owner does this in the page, under
**Settings**, "Copies in S3 storage": Orcargo tries the storage first and keeps only one that opens. The card then shows when the last
copy arrived, sends one now, and stops it.

In a terminal it is the same. Use the `ORCARGO_DATA` of the panel, and `sudo` for
a service that runs as root:

```sh
orcargo panel copies init --env-file copy.env
```

From then on, `serve` sends without anybody asking:

- **a backup of the panel itself,** every day, sealed with the passphrase in `RESTIC_PASSWORD`. See
  [what is in it](stacks.md#back-up-the-panel). The first goes within a minute.
- **the good backups of every catalogue app** that has no storage of its own. `serve` makes no backup of an app for this: set
  [the times](alerts.md#backups-on-a-schedule) for that.

What could not be sent is tried again each hour, and the chat of the panel is told. `orcargo panel copies send` sends the panel now, `list`
shows what is there, and `stop` ends it: the copies in the storage stay. Orcargo keeps the file with the storage in the data folder of the
panel, for its owner only. Your own stacks still name theirs in `backup.copy`.

Two panels need a `RESTIC_REPOSITORY` each.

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

**On a new machine,** you need the file with the storage, so keep it and its passphrase where the server cannot take them along. Bring the panel
back from the storage:

```sh
orcargo panel copies fetch . --env-file copy.env
orcargo panel restore panel-1800000000.orcargo      # the passphrase is RESTIC_PASSWORD
```

It holds the files of catalogue apps, and the file for the storage. [Bring a panel back](stacks.md#bring-a-panel-back) has the details. Then run `orcargo copies fetch` in the folder of each app, start the app and restore. For your own stack, bring `orcargo.yaml`,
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
