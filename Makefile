.PHONY: help deps install clean test test-all lint format coverage audit pre-commit env local container deploy undeploy openshift

# Docker or Podman, whichever is installed. Override: make container CONTAINER_ENGINE=podman
CONTAINER_ENGINE ?= $(shell command -v podman >/dev/null 2>&1 && echo podman || echo docker)
IMAGE ?= localhost/template-mcp-server:latest
# OpenShift namespace. Override: make deploy openshift NAMESPACE=my-project
NAMESPACE ?= $(shell oc project -q 2>/dev/null)
OC = oc --namespace "$(NAMESPACE)"
APP = template-mcp-server
TEST_DB = $(APP)-test-db
TEST_DB_PORT ?= 55432

.DEFAULT_GOAL := help

help: ## Show this help message
	@echo "Usage: make [target]"
	@grep -E '^[a-zA-Z_-]+:.*##' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*##"}; {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}'

deps: ## Show which tools are installed
	@for tool in cargo docker podman oc pre-commit cargo-deny cargo-llvm-cov openssl; do \
		printf '%-16s' "$$tool"; command -v $$tool || echo "not found"; done

install: ## Fetch dependencies and install the pre-commit hooks
	cargo fetch --locked
	pre-commit install

clean: ## Remove build output
	cargo clean

test: ## Run the tests that need no database
	cargo test --locked

# The database is removed even when a test fails.
test-all: ## Run every test, with PostgreSQL in a throwaway container
	@$(CONTAINER_ENGINE) run --rm -d --name $(TEST_DB) -e POSTGRES_PASSWORD=postgres \
		-p 127.0.0.1:$(TEST_DB_PORT):5432 docker.io/library/postgres:17-alpine >/dev/null
	@trap '$(CONTAINER_ENGINE) stop $(TEST_DB) >/dev/null' EXIT; \
		$(CONTAINER_ENGINE) exec $(TEST_DB) sh -c 'until pg_isready -q -h 127.0.0.1; do sleep 0.2; done'; \
		TEST_POSTGRES_PORT=$(TEST_DB_PORT) cargo test --locked -- --include-ignored

lint: ## Check formatting and run Clippy
	cargo fmt --check
	cargo clippy --all-targets --locked -- -D warnings

format: ## Format the code and apply Clippy's fixes
	cargo clippy --fix --allow-dirty --allow-staged --all-targets
	cargo fmt

coverage: ## Test coverage, 80% minimum (needs cargo-llvm-cov and TEST_POSTGRES_* settings)
	cargo llvm-cov --locked --fail-under-lines 80 -- --include-ignored

audit: ## Check dependencies for vulnerabilities, licenses and sources
	cargo deny check

pre-commit: ## Run all pre-commit hooks
	pre-commit run --all-files

.env:
	@umask 077 && awk -v session="$$(openssl rand -hex 32)" -v db="$$(openssl rand -hex 24)" \
		'/^SESSION_SECRET=$$/ {$$0 = $$0 session} /^POSTGRES_PASSWORD=$$/ {$$0 = $$0 db} {print}' \
		.env.example > .env
	@echo "Created .env from .env.example, with random secrets"

env: .env ## Create .env if it does not exist

local: .env ## Run the server on this machine
	cargo run --locked

container: .env ## Build and run with Compose (add PROFILE=auth for PostgreSQL)
	$(CONTAINER_ENGINE) compose $(if $(PROFILE),--profile $(PROFILE)) up --build

# `openshift` only completes the command line `make deploy openshift`.
openshift:
	@:

# Uploads just what the build needs: `--from-dir=.` would also send .env and target/.
deploy: ## Build and deploy to OpenShift (make deploy openshift NAMESPACE=my-project)
	@test -n "$(filter openshift,$(MAKECMDGOALS))" || { echo "Usage: make deploy openshift NAMESPACE=my-project"; exit 1; }
	@test -n "$(NAMESPACE)" || { echo "Set NAMESPACE=my-project"; exit 1; }
	@$(OC) get secret $(APP)-secrets >/dev/null 2>&1 || \
		openssl rand -hex 32 | tr -d '\n' | $(OC) create secret generic $(APP)-secrets --from-file=SESSION_SECRET=/dev/stdin
	$(OC) apply -k deployment/openshift
	@mkdir -p target && COPYFILE_DISABLE=1 tar -czf target/source.tgz Containerfile Cargo.toml Cargo.lock LICENSE NOTICE template_mcp_server
	$(OC) start-build $(APP) --from-archive=target/source.tgz --follow --wait
	@host=$$($(OC) get route $(APP) -o jsonpath='{.spec.host}') && test -n "$$host" && \
		$(OC) set env deployment/$(APP) MCP_HOST_ENDPOINT="https://$$host" SSO_CALLBACK_URL="https://$$host/auth/callback/oidc"
	@# Picks up the new image and any ConfigMap or Secret change.
	$(OC) rollout restart deployment/$(APP)
	$(OC) rollout status deployment/$(APP) --timeout=5m
	@echo "MCP endpoint: https://$$($(OC) get route $(APP) -o jsonpath='{.spec.host}')/mcp"

undeploy: ## Remove the deployment; keeps the Secret (make undeploy openshift NAMESPACE=my-project)
	@test -n "$(filter openshift,$(MAKECMDGOALS))" || { echo "Usage: make undeploy openshift NAMESPACE=my-project"; exit 1; }
	@test -n "$(NAMESPACE)" || { echo "Set NAMESPACE=my-project"; exit 1; }
	$(OC) delete -k deployment/openshift --ignore-not-found
