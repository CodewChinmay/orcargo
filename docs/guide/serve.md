# One program for all stacks

For the local panel of one workspace, run `orcargo` in the project.
See [Open an Orcargo workspace](workspace.md).

```sh
orcargo stacks add shop:production     # once for each stack
orcargo serve                          # keeps running
```

`serve` takes every stack of [the list](stacks.md):

- it runs the [alerts](alerts.md) of each one that has a `watch` part, in place of one `orcargo watch` for each;
- it watches every [app made in the panel](alerts.md#apps-made-in-the-panel), and tells the chat that an owner set there;
- it serves the page on `127.0.0.1:7410` (`--port` takes another), for [people with an account](people.md).

Run it as the same user as `orcargo stacks add`: each user has a list of their own. A stack you add or remove counts within seconds, and so does a change in an `orcargo.yaml`. A change of the bot or the chat in the
env file needs a restart. A stack that hangs or cannot be read does not stop the others.

With a [gateway](addresses.md), `serve` also gives it what changed: a new name, a container that was made again, or
a [public name](addresses.md#on-a-server) that now leads to the server.

## The panel in the browser

![The list of stacks of a panel: the stacks that need fixing first, then those where everything is good, and the menu that says how the work stands](../images/panel.png)

Sign in with your name and password, and the code of your authenticator app when you set one up.
[People and keys](people.md) says how the first account is made and who may do what.

| Screen | What it shows and does |
|---|---|
| Stacks | Every stack of the list, and at a glance which one is not well. Open one for [all that the page can do with it](browser.md) |
| Addresses | Every [name of a stack](addresses.md) with its link and state, the gateway, and adding and removing names. Everybody reads; admins and owners change |
| Disk | [What uses the disk](good-to-know.md#what-uses-the-disk) of the machine, as Docker said at the last look: how full it is, what images, containers, volumes and the build cache hold, and which unused image a stack still needs. Everybody reads the last look; operators and above start a new one. Nothing there removes anything. A disk line of a stack and a disk problem link to it |
| Activity | What was done on the stacks and to the panel, newest first: who, what, when, and how it ended |
| Problems | What the alerts see now, since when, how many messages wait, whether a stack is watched at all, and whether somebody is told. The menu has a mark when there are some |
| Commands | Every command of Orcargo with examples for the environment you choose, ready to copy into a terminal. The page runs none of them |
| People | Invite, change a role, reset, block, remove. For admins and owners |
| Settings | Whether an authenticator app is required of everybody, and the [chat that is told](alerts.md#apps-made-in-the-panel) of problems in apps made in the panel, with the steps to make a bot. For admins to read, for owners to change |
| My account | Your password, authenticator app, the places where you are signed in, and your keys for programs |

The menu starts with the daily work, Stacks, Problems and Activity, and says under each how it stands now: how many stacks
there are and whether one cannot be used, how many problems the alerts see, and whether a change runs.

The activity of a machine:

![The activity: scheduled backups, updates by a person and by a deploy key, and one update that was taken back](../images/activity.png)

The commands:

![The list of commands, filled in for one environment and ready to copy](../images/commands.png)

### On a phone

The menu is at the foot, and every screen fits:

<img src="../images/phone.png" alt="The list of stacks on a phone, with the menu at the foot" width="300">

### Remove a stack from the list

Removing a stack from the list is at the bottom of its page, under "Remove from this list", for admins and owners. Nothing of the stack is touched. Adding one is
done in a terminal only.

**What could not be checked is never shown as good.** A stack that nobody watches says "Not known" or "Not watched" under
Problems, and an answer that is old is marked as old.

`Ctrl-C` or `SIGTERM` ends it. A stack that another `orcargo watch` watches already is left to that one.

## Start it with the machine

```sh
orcargo service install   # shows the files it will write, and asks
orcargo setup-link        # the first time: the link that makes the owner's account
orcargo service status    # installed? running? which version, which port, where is the log
orcargo service remove    # takes away what install made
```

`install` takes `--port`, `--yes` (do not ask) and `--print` (only show the files, change nothing). Run it again after a change
of port: it replaces the files and starts anew. When nothing changed, it does nothing. It never writes over a file that it did
not make, and `remove` removes only its own. The data folder, with the list of stacks, always stays.

| Where | What `install` makes | The log |
|---|---|---|
| Linux, as root | `orcargo.socket` and `orcargo.service` in `/etc/systemd/system` | `journalctl -u orcargo` |
| Linux, as another user | The same two in `~/.config/systemd/user` | `journalctl --user -u orcargo` |
| macOS | A `LaunchAgent` in `~/Library/LaunchAgents` | `~/Library/Logs/orcargo.log` |

**Only the one who runs the service, or root, may be able to replace what it runs.** `install` refuses a program that somebody
else could change: the file, every folder above it, and where its links lead must belong to that user or root, and neither the
group nor others may write them. For the system service all of it must be root's: a program of your own user, such as one from
Homebrew on Linux, is copied first, `sudo install -m 755 "$(command -v orcargo)" /usr/local/bin/orcargo`. The same holds for a
`docker` in an unusual folder, and for `ORCARGO_DATA`. On a Mac the group of the administrators (`admin`) may write too, as
Homebrew leaves its folders so, and each administrator can use `sudo` anyway. `--print` shows the warning, and `status` tells
when it became so later; such a program is then not started to ask for its version. Access lists beside the rights are not read.

**Nobody sees the terminal of a service,** so make the first account with `orcargo setup-link`, as the same user as the service:
`sudo orcargo setup-link` for the system service. When you installed with `ORCARGO_DATA`, give it here too, written after
`sudo`, which drops it otherwise: `sudo ORCARGO_DATA=/the/folder orcargo setup-link`. The same holds for `reset-password`.

**Install as the user whose stacks it shows.** Each user has a list of their own: with `sudo` it is root's.

- **With systemd, the system holds the port,** also while the panel restarts, so no other program can take it and receive what
  your browser sends. A panel that crashed is started again after five seconds, without end: systemd closes the port of a
  service that it gives up on. To stop it, stop both: `systemctl stop orcargo.socket orcargo.service`; with only the service
  stopped, the next request starts it again.
- **A change that runs is not stopped** with the panel. A restart of the machine does stop it.
- **A user's service** runs only while that user is signed in, and everything it started ends at sign-out. To start it with the
  machine and keep it, run `loginctl enable-linger` yourself. It lets all your services run without you, so Orcargo never does it.
  The user must be able to use Docker without `sudo`.
- **On a Mac** it starts when you sign in, not before, and launchd does not hold the port for the panel: while the panel is down,
  another program on the Mac could take it.
- **`PATH`.** A service starts with a short one. `install` looks where your `docker` is and writes a `PATH` with that folder and
  the usual system folders. A step in an `orcargo.yaml` that needs a program from another folder must name it in full.
  `ORCARGO_DATA`, `DOCKER_HOST` and `DOCKER_CONTEXT` are written into the file too, when they are set as you install.
- **After an upgrade of Orcargo,** start the new one: `systemctl restart orcargo` (the port stays held), or on a Mac
  `launchctl kickstart -k gui/$(id -u)/io.github.faridlab.orcargo`. With Homebrew the file names the link in `bin`, which an
  upgrade keeps.

### The passphrase of stored secrets

`install` never writes `ORCARGO_SECRET` into a file it makes. When you use one, give it to the system service yourself,
**before the first `install`**: the panel chooses its key when it first starts on a data folder, a passphrase or a key file, and
keeps to it. Run `sudo systemctl edit --force orcargo.service` (`--force`, as the service is not there yet), and add

```ini
[Service]
EnvironmentFile=/etc/orcargo/secret.env
```

with `ORCARGO_SECRET=...` in that file, which belongs to root with rights `600`. Then run `sudo orcargo service install`. Your
addition stays through a new install and a `remove`. `setup-link` and `reset-password` do not need the variable. systemd's `LoadCredential` does not work, as Orcargo reads the passphrase from the variable only. On a Mac there is no
safe way to give it to the `LaunchAgent`.
