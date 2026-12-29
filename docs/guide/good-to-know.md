# Good to know


- **Exit codes:** 0 when all is well, 1 when something must be fixed or a change failed, 2 when Orcargo could not
  run or did not begin a change. When the check before `update` or `install` finds something to fix, nothing is
  changed and the code is 1.
- **Reports fit the terminal.** Long names are shortened in the middle there. To read or keep the whole of them, send
  the report to a file or a pipe, or use `--json`.
- **Your settings stay private.** Orcargo shows the names of settings, not their values, except the version. In messages
  of other programs it replaces the values of the env file by `[hidden]`. Not replaced: values shorter than four
  characters, and plain lowercase words such as `redis`, unless the name of the setting sounds secret (`KEY`, `PASSWORD`,
  `TOKEN` and the like). The base64 form of a value, its form in an address (`%2F`) and in JSON are replaced too. A secret that is
  not in the env file, or that a program encrypts, compresses or cuts, is not found, so read the output of your own commands before you share it.
  Without an `env_file` it uses the `.env` beside the Compose file.
- **A health address may hold a login or a token.** Reports show `https://[hidden]@…` and `?[hidden]` in their place.
- **An override file counts.** `compose.override.yaml` beside a Compose file with a standard name is used, as Compose
  itself does.
- **Services without a health check** show as `no check`; in the panel such a stack reads "Running", not "Good". Add a `healthcheck` in your Compose file to do better.
  Without one for the application, and without `health`, `orcargo deploy` [refuses the release](servers.md#proof-that-the-application-works).
- **A machine cannot report its own death.** Keep a monitor somewhere else as well.

## Reading the logs

`orcargo logs` shows the last 200 lines of each service, in one order by time and with the values of the env file as `[hidden]`:

```
orcargo logs                               # all services
orcargo logs web worker --since 15m        # two of them, the last 15 minutes
orcargo logs --since update                # since the last update began
orcargo logs --find timeout --around 5     # each match with five lines before and after it
orcargo logs --follow                      # go on until Ctrl-C, also when an update replaces a container
orcargo logs --server --env production     # from a laptop: the logs on the server
```

Lines around a match are of the same container, and `--` stands where something was left out. At most 10,000 lines of each container are
read. Docker keeps the log of a container only as long as the container: what one wrote before an update replaced it is gone.
`--server` needs this version of Orcargo on the server too. For a program, `--json` gives one object for each line.

## What uses the disk

![What uses the disk: how full it is, and what images, containers, volumes and the build cache hold](../images/disk.png)

`orcargo status` says that 86% of the disk is used. `orcargo disk` says where to look:

```
Disk of /var/lib/docker: 86% used, 35.0 GB free of 250.0 GB

Docker, as it was at 2027-01-15 08:00:00+00 (measured in 17 seconds)
                 count  in use        size  Docker calls reclaimable
  images            55      40     16.7 GB  2.1 GB
  containers       105      23      1.7 GB  659 MB
  volumes          177      62     90.3 GB  15.9 GB
  build cache      363       0           0  0

Images that no container uses, the largest first (2):
          size  only its own  image
        726 MB         12 MB  shop:1.3.0
                              keep: the last change of shop production names this version
        505 MB       unknown  blog:7
                              not of a stack in the list
```

- **It removes nothing,** and offers nothing that does. Whether to remove something is yours to decide, with Docker's own
  commands. Volumes hold your data and are never listed.
- **It is slow on a full machine.** Docker measures every image and every volume, which can take minutes; Orcargo waits two
  minutes at most. That is why `status` and `check` do not do it. In the panel a look runs only when somebody with the role
  of an operator asks for one, at most once in 60 seconds, and everybody else reads that one.
- **Do not add the sizes of images up.** Images share layers. Docker's total counts a shared layer once; the size of each
  image counts it again. "Only its own" is what removing that one image alone would free.
- **"Reclaimable" is Docker's word and Docker's estimate.** For volumes it means volumes that no container uses now, which
  can be the database of a stack that is stopped.
- **Keep** marks an image that a stack of `orcargo stacks` still needs: its files name it now, or its last change names that
  version, so `orcargo rollback` would start it. Orcargo knows this only for the stacks of the list.
- **"Not of a stack in the list" does not mean unused.** The image may belong to another stack or program on the machine.
- **Unknown is not zero.** What Docker did not say is shown as unknown. The disk itself is unknown when Docker runs in a
  virtual machine, as Docker Desktop does: its disk is not visible from outside.
- The panel shows the same on its screen **Disk**, in the menu and behind the link "What uses the disk" at a disk line of a
  stack or a disk problem. It shows the last look and when it was made; **Look now** starts a new one.
- `orcargo disk --json` gives the same for a program, as `answer` of [`GET disk`](../api.md#what-uses-the-disk) shows it.
