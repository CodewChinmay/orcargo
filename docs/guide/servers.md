# From a laptop to the server


`orcargo deploy` sends the files over SSH and lets the Orcargo on the server do the work. Say where that is, and what a
first start does:

```yaml
    install:                         # the first start on a new server
      - docker compose up -d --wait db
      - docker compose run --rm app shop migrate
      - docker compose up -d
    server:
      address: shop-production       # user@host, or a name from ~/.ssh/config; or give --server
      folder: /srv/shop
      tag_prefix: v                  # version 1.5.0 has the git tag v1.5.0
```

```sh
orcargo deploy 1.4.0 --env production --first --program ./orcargo-linux    # a new server
orcargo deploy 1.5.0 --env production                                       # every version after it
orcargo deploy --follow --env production                                    # what is it doing, or did it do?
```

It looks at the server, says what it will do, and asks. Then:

1. It sends the files of the git tag, from the folder that holds `orcargo.yaml`. Edits you did not commit do not go along.
   They wait in a folder of their own until everything is there. A file that an earlier `deploy` sent and that is no longer in git
   is removed on the server; one that `deploy` never sent stays.
2. When the server has no env file, it sends yours, readable for its owner only. One that is there is never replaced.
3. It runs `install` or `update` there, **apart from your connection:** when that breaks, the server goes on, and `--follow`
   shows the rest.

`--follow` reads the deployment log for the selected environment. If the first deployment has not started yet, run
`orcargo deploy <version> --first` for that environment.

- **Give every environment its own `folder`.** Two in one folder would replace each other's files.
- **Prepare the server first:** Docker, SSH with a key, the firewall, DNS, and `docker login` for a private registry. The user needs
  to write in `folder` and to use Docker. Images come from your registry; Orcargo does not build or send them.
- **The server must be known to SSH.** In a terminal, `ssh` shows the key of a new server and asks; compare it before you say yes. A
  script and the panel refuse such a server, also when your SSH settings would accept it, so connect once by hand or put its key into
  `known_hosts` first. Orcargo forwards no agent, display or port, and does not share a connection that is open already.
- **`--program` sends Orcargo itself,** to `.orcargo/` on the server. It must be built for the server; without it, the server needs
  `orcargo` on its `PATH`. **An Orcargo of 0.7.0 or older there cannot take a release as a whole:** `deploy` then stops before
  it sends anything, and `--program` once brings a newer one. Take it from the [releases](https://github.com/faridlab/orcargo/releases) and unpack it; `--program` wants the
  program, not the `.tar.gz`.
- **`install` never runs on a stack that exists:** a container, a volume or an earlier update stops it. Only a first start that
  failed can be tried again.
- **All files change at once, or none.** When something is missing, the check finds a problem, or another change runs, the server
  keeps the files it has. When the update fails before the migration, the old version starts again with its own files.
- **`orcargo rollback` brings the files back too,** so the old version starts with its own Compose file and steps. Containers of
  services that only the newer version has are removed; volumes stay. A file you edited on
  the server is replaced by a release, and comes back in the same way. This holds for versions that `deploy` sent.
- **A failed update shows its choices.** Run those commands on the server, in `folder`; an Orcargo that came with `--program` is
  `./.orcargo/orcargo` there.

## A key that may only change the version

A CI that deploys needs a key, and a key that leaks opens a shell on the server. `orcargo deploy-key` binds a key to one environment, so that it
can only look at it and move it to another version:

```sh
ssh-keygen -t ed25519 -N "" -f ci                                           # on your computer: a key of its own
orcargo deploy-key ci ci.pub --env production                               # on the server, in `folder`: prints one line
```

Add that line to `~/.ssh/authorized_keys` of the user that deploys there, and give the CI the file `ci`. Orcargo does not write that file for you.
From then on:

```sh
orcargo deploy 1.5.0 --version-only --yes --env production                  # with the repository and Orcargo
ssh -i ci deploy@shop.example.com update 1.5.0                              # or with ssh alone
```

| The key may | It may not |
|---|---|
| `update <version>`, with the files and steps that are on the server | Send files, settings or a program |
| `status` and `status --json` | Open a shell, copy files, or forward a port |
| `follow`: the output of the last deployment | Use another environment or folder, go back, end a hold, or use `--override` |

- **When `orcargo.yaml` or the Compose file changes, deploy that version once with your own key.** `--version-only` compares both with those on the server,
  and nothing begins when they differ. Other files, such as a script that a step runs, are not compared. `ssh … update` compares nothing.
- **Everything else is as in every update:** the check, the backup, [the version rules and a hold](updates.md#which-releases-an-environment-takes), and going back after a
  failure. The new version must [prove that it works](#proof-that-the-application-works). The history keeps the name of the key, and the panel shows it.
- **A thief can still start a version that your registry has,** also an old one with a known hole, and can read the output of a deployment. Set
  `release.versions`, and remove the line from `authorized_keys` when the key is lost.
- **The limit is in that one line.** The same key a second time without it opens a shell, and so does another key of that user.
- **The server needs Orcargo 0.11.0 or newer,** at the path that the line names.
- **To look at a release before it goes out,** use `--review` with your own key; a bound key cannot.

## Proof that the application works

Nobody watches a server during a deployment, so `deploy` wants something that tells whether the new version works, and not only that
its container runs. One of these is enough:

- `health.url`: an address that answers with a success code;
- `health.command`: a command on the server that succeeds;
- a `healthcheck` in the Compose file, on a service whose image has the version. That of a database does not count.

Without any of them the review shows `FAIL  health proof`, and nothing is sent, also when you deploy by hand. To go without, write it
down in `orcargo.yaml`, in the release itself:

```yaml
    health:
      required: false
```

The deployment then goes on, and the history calls it "not verified". A check that only the image has (`HEALTHCHECK` in its Dockerfile) cannot be
seen before the image is fetched: repeat it in the Compose file, or set `required: false`. When Docker then says that the container is
healthy, the history says "verified" all the same.

## What a review tells

![The review of a release: the server, the version, each image with its digest, and what changes in the declarations](../images/release.png)

```sh
orcargo deploy 1.5.0 --review --env production              # look only; add --json for a program
orcargo deploy 1.5.0 --approve <id> --env production        # deploy only what that review showed
```

```text
shop, production: what version 1.5.0 would bring
  release      v1.5.0, commit 1111111111111111111111111111111111111111
  server       shop-production, /srv/shop
  runs now     1.4.0
  platform     linux/arm64
  steps        2 before the migration, 1 that can change the database, 1 after
  backup       a backup command is configured
  app          ghcr.io/example/shop:1.5.0
               brings sha256:2222222222222222222222222222222222222222222222222222222222222222
               runs   sha256:3333333333333333333333333333333333333333333333333333333333333333
  images are   compared with this review before the database can change
  changed      app (ports, variables)
  ok           image app: the registry has it, for linux/arm64
  review       0000000000000000000000000000000000000000000000000000000000000000
```

Every `deploy` shows this before it asks. The server is asked with `sh` and `docker` only, so this works with an older Orcargo
there, or none. It writes nothing on the server and starts nothing; the last review is kept in `.orcargo/` on this side, to say
later what changed.

- **The id stands for what was seen:** the commit, the images and their digests, what runs, the differences, the steps, and how
  each finding stands. `--approve` reads all of it again, so an old id is harmless and has no end date: it works only while
  everything is still the same. When something differs, nothing is sent, and Orcargo says what.
- **`--yes` alone has no earlier review.** It deploys what it finds at that moment. In a script that deploys what a person
  approved, use `--approve <id> --yes`.
- **`?` means not known,** never good, and does not stop a deployment. This happens with an override file on the server, a Compose file
  that takes parts from other files, an image that is built on the server, a registry that cannot be asked, or a Docker without
  `buildx`, which cannot tell the digest of an image for several platforms.
- **`FAIL` means that it cannot work,** such as an image the registry does not have or one for another platform. With `--yes`, `--approve`
  and in the panel it stops the deployment. Without them it is shown, and you decide.
- **`FAIL  release rules` means that the environment does not take this version now:** releases are held, or the version has not the form that it
  asks for. Nothing is sent, also when you deploy by hand, unless you give a reason with `--override "<why>"`.
  See [which releases an environment takes](updates.md#which-releases-an-environment-takes).
- **A change that runs on the server stops it always.** Whether one runs is seen with `flock`; without that program it is `?`.
- **No value of a setting is shown.** In the name of an image, every variable but the version stays a variable.

What the last lines about the images mean:

| It says | Meaning |
|---|---|
| compared before the database can change | The Orcargo on the server knows how. After the steps of `before_migrate` it compares each image with its digest, and fetches one that is not the reviewed one. When it still differs, the update stops there and the old version starts again. A first start compares before its first step |
| compared only afterwards | The Orcargo there is older or was not there yet. Another image is told when it runs already |
| NOT tied to this review | The digest of at least one image is not known |

A step after that comparison can still fetch an image again by its name. So Orcargo compares once more at the end, and says
loudly when what runs is not what was reviewed. It does not go back by itself then.

After a failure, `orcargo history --server` says whether the update had begun. If it had not, the files in `folder` are the ones from
before. If the server lost power in between, the next change there first puts them back.

`orcargo logs --server` reads [the logs](good-to-know.md#reading-the-logs) there. The values of the env file are hidden before they leave the server.

To reach a database without publishing its Docker port, see [Private database access](tunnel.md).
