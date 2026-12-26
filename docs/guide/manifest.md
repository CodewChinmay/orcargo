# Export and compare stack declarations

Save a snapshot of the stack declarations and compare it with the current Compose files.

```sh
orcargo export --file ./orcargo.yaml > stack.manifest.json
orcargo plan ./stack.manifest.json --file ./orcargo.yaml
```

The JSON manifest holds declared images, published and target ports, mount types, container
mount targets, and variable names from the stack dotenv file and inline service environments.
It leaves out variable values, host addresses, host mount sources and service env-file contents.
Review literal image names and container mount targets before committing the manifest when those
identify private infrastructure.

The plan lists additions, removals and changed fields. The `unresolved` section identifies
fields such as interpolated images or ports that require a closer look. Compose override files
and services behind profiles are included. Both commands read the stack’s files without starting
containers or changing the panel's store.
