# Builds with Docker, Podman and OpenShift. Dependabot keeps the digests current.

FROM registry.access.redhat.com/ubi9/ubi-minimal:9.9@sha256:66d1fdeeb28ccb47a769750494fddba2b23ddbca7dc3958f67ede3ff1d501b3d AS build
# The repository keeps only the newest version of a package, so a pinned one would stop building.
# hadolint ignore=DL3041
RUN microdnf install -y --nodocs --setopt=install_weak_deps=0 cargo gcc rust \
    && microdnf clean all
WORKDIR /build

# Compile the dependencies in their own layer, so changing the source does not rebuild them.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p template_mcp_server/src \
    && touch template_mcp_server/src/lib.rs \
    && echo 'fn main() {}' > template_mcp_server/src/main.rs \
    && cargo build --release --locked

COPY template_mcp_server template_mcp_server
# COPY keeps file times, and cargo only rebuilds what is newer than the stubs above.
RUN touch template_mcp_server/src/lib.rs template_mcp_server/src/main.rs \
    && cargo build --release --locked

# No package manager and few packages: little to attack, little to patch.
FROM registry.access.redhat.com/ubi9/ubi-micro:9.9@sha256:1e9b608b3cc00106edbb51b396c9cc4abd7f390b1bec3dbff769afd14ec12d03
COPY --from=build /etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem /etc/pki/tls/certs/ca-bundle.crt
COPY LICENSE NOTICE /licenses/
COPY --from=build /build/target/release/template-mcp-server /usr/local/bin/

ENV MCP_HOST=0.0.0.0 MCP_PORT=5001
EXPOSE 5001
# OpenShift replaces this with a random user ID; nothing here depends on it.
USER 1001
# Podman drops this line from OCI images, so compose.yaml and the Quadlet file repeat it.
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s CMD ["/usr/local/bin/template-mcp-server", "--healthcheck"]
ENTRYPOINT ["/usr/local/bin/template-mcp-server"]
