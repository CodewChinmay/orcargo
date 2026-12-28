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
   A file you removed from git stays on the server.
2. When the server has no env file, it sends yours, readable for its owner only. One that is there is never replaced.
3. It runs `install` or `update` there, **apart from your connection:** when that breaks, the server goes on, and `--follow`
   shows the rest.

`--follow` reads the deployment log for the selected environment. If the first deployment has not started yet, run
`orcargo deploy <version> --first` for that environment.

- **Prepare the server first:** Docker, SSH with a key, the firewall, DNS, and `docker login` for a private registry. The user needs
  to write in `folder` and to use Docker. Images come from your registry; Orcargo does not build or send them.
- **`--program` sends Orcargo itself,** to `.orcargo/` on the server. It must be built for the server; without it, the server needs
  `orcargo` on its `PATH`. Take it from the [releases](https://github.com/faridlab/orcargo/releases) and unpack it; `--program` wants the
  program, not the `.tar.gz`.
- **`install` never runs on a stack that exists:** a container, a volume or an earlier update stops it. Only a first start that
  failed can be tried again.
- **The new files are there before the update starts.** When it fails early, the old version starts again with the new
  Compose file.
- **A failed update shows its choices.** Run those commands on the server, in `folder`; an Orcargo that came with `--program` is
  `./.orcargo/orcargo` there.

## What a review tells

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

After files were sent, a failure leaves the files of the release in `folder`, also when the message of the server says that nothing
was changed.

To reach a database without publishing its Docker port, see [Private database access](tunnel.md).
