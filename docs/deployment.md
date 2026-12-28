# Deployment

The same image runs on Docker, Podman and OpenShift.

## Docker Compose or Podman Compose

```bash
make container                 # the server alone
make container PROFILE=auth    # with PostgreSQL, for ENABLE_AUTH=true
```

`make` uses Podman if it is installed, otherwise Docker. To choose, add `CONTAINER_ENGINE=docker`.

Only your own machine can connect. To open the server to your network, set `BIND_ADDRESS=0.0.0.0` and `MCP_HOST_ENDPOINT` in `.env`. Turn on authentication first, and put TLS in front.

## Docker or Podman by hand

Replace `docker` with `podman` if you like:

```bash
docker build -f Containerfile -t localhost/template-mcp-server .
```

```bash
docker run --rm --env-file .env -e MCP_HOST=0.0.0.0 -p 127.0.0.1:5001:5001 \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  localhost/template-mcp-server
```

## Podman as a systemd service

On a Linux server, `deployment/podman/template-mcp-server.container` runs the server under your own user, without root, and restarts it if it hangs.

```bash
podman build -t localhost/template-mcp-server:latest .
```

```bash
install -m 600 .env ~/.config/template-mcp-server.env
```

```bash
install -D -m 644 -t ~/.config/containers/systemd deployment/podman/template-mcp-server.container
```

```bash
systemctl --user daemon-reload && systemctl --user start template-mcp-server
```

Keep it running after you log out:

```bash
loginctl enable-linger
```

## OpenShift

```bash
make deploy openshift NAMESPACE=my-project
```

This creates a Secret with a random `SESSION_SECRET` the first time, applies the manifests, builds the image in the cluster, and prints the address. Run it again to update.

> The server is public until you set `ENABLE_AUTH: "true"` in `configmap.yaml`. Do that before you add tools that reach real data.

For authentication, fill in the `SSO_*` and `POSTGRES_*` values in `configmap.yaml`, then add the secrets and deploy again:

```bash
oc set data secret/template-mcp-server-secrets SSO_CLIENT_SECRET=... POSTGRES_PASSWORD=...
```

The manifests do not create a database. Use a managed one or an operator such as [CloudNativePG](https://cloudnative-pg.io/). `POSTGRES_SSLMODE` is `verify-full`, so the database certificate must come from a public authority. For a private one, mount its CA certificate and set `PGSSLROOTCERT` to its path, or set `POSTGRES_SSLMODE: require`, which encrypts but does not verify the server.

`make undeploy openshift NAMESPACE=my-project` removes everything except the Secret.

The manifests are plain Kubernetes apart from `buildconfig.yaml`, `imagestream.yaml` and `route.yaml`. Elsewhere, replace those with your own image and Ingress.

## Production checklist

- [ ] `ENVIRONMENT=production`, which refuses weak settings
- [ ] `ENABLE_AUTH=true` and `SSO_EXPECTED_AUDIENCE` set
- [ ] TLS, from a proxy or from `MCP_SSL_CERTFILE` and `MCP_SSL_KEYFILE`. A renewed certificate needs a restart
- [ ] `MCP_HOST_ENDPOINT` set to the public `https://` URL
- [ ] Rate limits in front. The server limits request size, time and concurrency, but not requests per client. The OpenShift Route has a limit
- [ ] `METRICS_PORT` set and scraped, and not reachable from outside
- [ ] The image pinned by digest and scanned; the release workflow scans, signs and publishes it

Secrets can come from files, for Docker and Podman secrets: set `SSO_CLIENT_SECRET_FILE`, `SESSION_SECRET_FILE` or `POSTGRES_PASSWORD_FILE` to a path.
