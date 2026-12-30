# The list of stacks, and the data folder

Orcargo can keep a list of the stacks of a machine:

```sh
orcargo stacks add shop                # the folder with its orcargo.yaml
orcargo stacks add blog:production     # with the environment, needed when the file has more than one
orcargo stacks                         # the list, and what is wrong with a stack
orcargo stacks remove blog             # by name, or by number
```

```text
  1  shop  dev         /srv/shop
  2  blog  production  /srv/blog
     FAIL  the folder is not there
```

- **Each stack has a number that stays.** A removed number is never given to another stack.
- **Adding and removing change the list only.** Nothing of the stack is touched.
- **A stack that cannot be read stays in the list,** with why: a folder that moved, a settings file with a mistake.
  `orcargo stacks` then exits with 1.
- **`orcargo web`** without folders shows the stack of the folder you are in. When there is no `orcargo.yaml` there, it shows the
  stacks of the list; one that cannot be used is shown with why.
- **[`orcargo serve`](serve.md)** watches every stack of the list, and reads the list again while it runs.

## Adopt a running Compose stack

Use the same folder and Docker context as the running stack. If the stack used a custom
Compose project name, keep that name in `COMPOSE_PROJECT_NAME` in the stack's dotenv file.
If it has no `orcargo.yaml` yet, run `orcargo init` in that folder and review the settings
it wrote. Then run `orcargo stacks add .` from the folder. Give the environment when the
settings file has more than one, for example `orcargo stacks add .:production`.

The panel picks up the entry as it refreshes the list. The same containers, files and
volumes continue to serve the app from their existing locations.

## Who may write a settings file

The commands in `orcargo.yaml` run as whoever runs Orcargo. So a stack of the list is refused, when it is added and every time it is
read, unless its settings file and **every folder above it** belong to you or to root, and neither the group nor others can write them.
A link is followed, and what it leads to is checked the same way. A folder such as `/tmp`, where everybody writes, is refused
wherever it is on the way, as `sshd` does with its own files.

`chmod go-w <path>` mends the usual case. Some systems make new folders writable by your group (`umask 002`); they need it too.
Only the settings file and its folders are checked, not the files it names, such as your Compose file and scripts: keep those just as
safe. A folder you name yourself, as in `orcargo web ./shop`, is not checked.

## The data folder

The list is kept in one SQLite file, `orcargo.db`, in the data folder:

The [workspace panel](workspace.md) opened by running `orcargo` uses its own
data folder under `.orcargo/panel/`. For explicit commands, the data folder
is chosen as follows:

| Who | Where |
|---|---|
| With `ORCARGO_DATA` set | That folder |
| root on Linux | `/var/lib/orcargo` |
| Everybody else | `~/.local/share/orcargo` |

The folder is made with rights for you only (0700, files 0600). Orcargo refuses to use one that others can read, and says which
`chmod` mends it.

**Updating and watching a stack never needs it.** `check`, `status`, `history`, `install`, `update`, `rollback`, `deploy` and `watch`
do not open it, so they work when it is missing or broken.

## Stored secrets and their key

The panel keeps some secrets, such as the files of your apps and the authenticator apps of people, sealed in its database. The key is
made when the first one is stored:

- by default a file, `secret.key`, in the data folder, made once and never written over;
- or a passphrase in the variable `ORCARGO_SECRET`, turned into the key with Argon2id. No program that Orcargo starts gets the
  variable. Choose before the first secret is stored: it cannot be changed later.

A wrong key or passphrase is told at once, and nothing is written.

**When the key or the passphrase is lost,** nobody can open the stored secrets, and `serve` does not start. Orcargo says so and does
not make a new key in its place. A backup of the panel holds the key file.

## Back up the panel

```bash
orcargo panel backup /mnt/safe
```

This writes one file, such as `/mnt/safe/panel-1800000000.orcargo`, and opens it again to prove that it is whole. The panel may keep
running. Orcargo asks for a passphrase of at least 12 characters: the file is always sealed with it. **Without the passphrase nobody
can open the file.** Keep it somewhere else than the file, such as in a password manager.

| In the file | Not in the file |
|---|---|
| The accounts, roles, keys for programs and activity | The data of your apps. The command names the folders with their archives: copy those too |
| The list of stacks, and the addresses you gave them | Stacks that you added from a folder of your own: their files and data |
| The key of the stored secrets, when it is a file | The passphrase in `ORCARGO_SECRET`, when you use one |
| The files, variables and history of the apps made in the panel | Containers and images |

Use the same `ORCARGO_DATA` as the panel; for a service installed as root, use `sudo`. For a [workspace panel](workspace.md), that is
its folder: `ORCARGO_DATA="$PWD/.orcargo/panel" orcargo panel backup /mnt/safe`. The backup may not go into the data folder itself.

To make one every night, put the passphrase into a file that only you can read (`chmod 600`), and let cron run it:

```cron
30 3 * * * /usr/local/bin/orcargo panel backup /mnt/safe --passphrase-file /root/panel-passphrase
```

Orcargo does not remove older files, and a file on the same disk is lost with the disk: copy it to another machine. Or let `serve` make one every
day and send it to [S3 storage](copies.md#one-storage-for-the-whole-panel).

## Bring a panel back

With a backup in S3 storage, first get it: `orcargo panel copies fetch . --env-file copy.env`.

Look at the file. This writes nothing:

```bash
orcargo panel restore /mnt/safe/panel-1800000000.orcargo --check
```

Then, on a machine without a panel:

1. Install Docker and the same or a newer version of Orcargo.
2. Run `orcargo panel restore <file>`. With apps made in the panel, the data folder must have the same path as before; Orcargo says
   which one, and you set it with `ORCARGO_DATA`.
3. Copy the folders with the archives of the apps back to where they were (`cp -Rp` keeps their times), or run `orcargo copies fetch`
   in the folder of each app that has [copies in S3](copies.md). With a storage for the whole panel, that is every catalogue app.
4. Start the panel as before, with `ORCARGO_SECRET` when you used it, and start each app on its page.
5. Put the data of each app back: `orcargo restore <backup>` in its folder, or from its page. See
   [Back to a backup of your choice](updates.md#back-to-a-backup-of-your-choice).
6. When your stacks had names, run `orcargo gateway install` again. See [addresses](addresses.md).

Nothing is ever written over: when there is a panel already, stop it and move its data folder away first. When something goes wrong,
what was written is removed again.

**Look at the people after a restore.** Everybody is signed out and links that waited are gone, but accounts, roles and keys for
programs are as they were when the backup was made. Somebody you removed later is back, and an old password works again.
