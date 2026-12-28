# spoonstill — developer entry points (plan.md M0).
#
# `just` is not installed on this machine and plan.md M0 permits "justfile (or
# Makefile)", so this is make: nothing to install, and CI runs the same targets
# a developer runs.
#
# Homebrew's rustup keeps its shims outside ~/.cargo/bin, so PATH is set here
# too — `make test` works in a shell that has never sourced a rust profile.

export PATH := /opt/homebrew/opt/rustup/bin:$(PATH)

CARGO ?= cargo

.DEFAULT_GOAL := help
# Scratch for `make demo`. Outside the tree: it holds a render, not a fixture.
DEMO_DIR ?= $(CURDIR)/target/demo

.PHONY: help test tts-live lint workflows shell ui fmt fixtures brand demo check clean gates gates-m0 gates-m1 gates-m2

help: ## Show available targets
	@grep -hE '^[a-z-]+:.*?## ' $(MAKEFILE_LIST) \
	  | awk 'BEGIN{FS=":.*?## "}{printf "  \033[36m%-10s\033[0m %s\n",$$1,$$2}'

test: ## Run every test in the workspace
	$(CARGO) test --workspace

tts-live: ## Exercise the Edge provider against the real service (D-094)
	@# Ignored by `make test` on purpose: these cross a network. They prove the
	@# stderr fixtures in edge.rs still match the installed edge-tts, which is
	@# the thing that goes stale.
	$(CARGO) test -p spoonstill-tts --test edge_live -- --ignored --nocapture

lint: ## clippy with warnings denied, a format check, the workflows, the scripts and the window's JavaScript
	$(CARGO) clippy --workspace --all-targets -- -D warnings
	$(CARGO) fmt --all --check
	@$(MAKE) --no-print-directory workflows
	@$(MAKE) --no-print-directory shell
	@$(MAKE) --no-print-directory ui

workflows: ## Validate .github/workflows — this one cannot be done in CI (D-136)
	@# A workflow GitHub rejects runs **no jobs at all**: no logs, no
	@# annotations, one red tick and nothing to read. So CI can never catch its
	@# own syntax errors, and this check has to happen before the push.
	@# `runner.temp` in a job-level `env:` is exactly that failure, and
	@# actionlint was already installed on this machine when it happened.
	@if command -v actionlint >/dev/null 2>&1; then \
	  actionlint -shellcheck= .github/workflows/*.yml && echo "  workflows OK"; \
	else \
	  echo "  actionlint is not installed — the workflows were NOT checked."; \
	  echo "  brew install actionlint   (or see https://github.com/rhysd/actionlint)"; \
	  exit 1; \
	fi

shell: ## Check every shell script — the harness runs `rm -rf` (D-175)
	@# `.github/` was the one corner of the tree no gate covered until D-136;
	@# `scripts/` was the other one. These scripts remove directories built from
	@# variables, and `set -u` does not catch a variable that is set and empty.
	@# There are no suppressions: every finding was fixed rather than silenced,
	@# so a new one means a new defect and not a new exception.
	@if command -v shellcheck >/dev/null 2>&1; then \
	  shellcheck -S warning scripts/*.sh && echo "  scripts OK"; \
	else \
	  echo "  shellcheck is not installed — the scripts were NOT checked."; \
	  echo "  brew install shellcheck   (or see https://www.shellcheck.net)"; \
	  exit 1; \
	fi

ui: ## Check the window's JavaScript parses and starts — a webview fails in silence (D-190, D-194)
	@# A syntax error in app.js is not reported anywhere an operator can see:
	@# the window opens, draws its markup, and every control is dead. Nothing
	@# else in this tree parses the file, so until this existed every edit to
	@# it was checked by hand with `node --check` or not at all.
	@if command -v node >/dev/null 2>&1; then \
	  for f in apps/desktop/ui/*.js; do node --check "$$f" || exit 1; done && \
	  node scripts/ui-smoke.mjs apps/desktop/ui/app.js && \
	  node scripts/ui-open-race.mjs apps/desktop/ui/app.js && \
	  node scripts/ui-render-screen.mjs apps/desktop/ui/app.js && \
	  node scripts/ui-artwork.mjs apps/desktop/ui/app.js && \
	  node scripts/ui-pictures.mjs apps/desktop/ui/app.js crates/spoonstill-app/tests/drops.json && \
	  node scripts/ui-preview.mjs apps/desktop/ui/app.js apps/desktop/tests/motion.hex && echo "  window scripts OK"; \
	else \
	  echo "  node is not installed — the window's JavaScript was NOT checked."; \
	  echo "  brew install node   (or see https://nodejs.org)"; \
	  exit 1; \
	fi

fmt: ## Reformat the workspace in place
	$(CARGO) fmt --all

brand: ## Regenerate every logo asset from its one description (D-079)
	@python3 scripts/gen-brand.py

demo: ## Rebuild README.md's demo from a real render of assets/demo/scenes (D-134, D-235)
	@command -v ffmpeg >/dev/null || { echo "needs ffmpeg"; exit 1; }
	@ffmpeg -hide_banner -encoders 2>/dev/null | grep -q libsvtav1 \
	  || { echo "needs an ffmpeg built with libsvtav1, for the AVIF"; exit 1; }
	$(CARGO) build --release -p spoonstill-cli
	rm -rf "$(DEMO_DIR)/project"
	./target/release/still new "$(DEMO_DIR)/project" assets/demo/scenes/*
	./target/release/still render "$(DEMO_DIR)/project" --out "$(DEMO_DIR)/demo.mp4" \
	  --camera recap --provider kokoro --voice Atlas --subtitles follow --resolution 720p
	ffmpeg -hide_banner -loglevel error -y -i "$(DEMO_DIR)/demo.mp4" -an \
	  -vf "scale=1024:576:flags=lanczos,format=yuv420p" \
	  -c:v libsvtav1 -preset 4 -crf 34 -g 300 -svtav1-params tune=0 -loop 0 \
	  assets/demo/render.avif
	@ls -lh assets/demo/render.avif | awk '{print "  assets/demo/render.avif", $$5}'

fixtures: ## Generate the synthetic test fixtures (see scripts/gen-fixtures.sh)
	@bash scripts/gen-fixtures.sh

check: test lint ## Test and lint — what CI runs

gates: ## Run every milestone's exit gates and report pass/fail
	@bash scripts/m0-gates.sh
	@echo
	@bash scripts/m1-gates.sh
	@echo
	@bash scripts/m2-gates.sh

gates-m0: ## Just the M0 gates
	@bash scripts/m0-gates.sh

gates-m1: ## Just the M1 gates
	@bash scripts/m1-gates.sh

gates-m2: ## Just the M2 gates
	@bash scripts/m2-gates.sh

clean: ## Remove build output and generated fixtures
	$(CARGO) clean
	rm -rf fixtures/generated
