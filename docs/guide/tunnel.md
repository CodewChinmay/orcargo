# Private database access

Run the same Orcargo version on your laptop and the Linux Docker host. Set
`server.folder` and `server.address` in the stack's environment as you would
for `orcargo deploy`. The SSH account needs permission to inspect this stack
through the host's Docker daemon. Use an existing SSH key or agent and verify
the host key before connecting.

```sh
orcargo tunnel db --env dev --port 5432 --local-port 15432
psql -h 127.0.0.1 -p 15432 -U app -d app
```

Run the database client from another terminal. Orcargo keeps SSH in the
foreground. Press Ctrl-C to close the forward. The client still signs into the
database with its normal credentials. Ports in the Compose file are optional
and Orcargo leaves the stack configuration alone.

Select an SSH host alias with `--server`. For a service on multiple Docker
bridge networks, pass the actual Docker network name using `--network`. A
service with multiple running containers requires choosing a service with a
single instance. Open a new tunnel after the database container is recreated
so Orcargo resolves its current private address.
