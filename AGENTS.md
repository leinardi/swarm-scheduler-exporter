# AGENTS.md

## What this is

A Prometheus exporter for Docker Swarm's scheduler: desired and running replicas per service (with
accurate eligibility for `global` services), live task state, service update/rollback state, node
availability and, opt-in, container state. It only ever reads from the Docker API. A Rust
workspace (edition 2024, toolchain pinned in `rust-toolchain.toml`) since 2.0; 1.x was written in
Go, and `docs/migration.md` lists every behaviour that changed since. The metrics,
flags and health rules are the contract; Go 1.x is history, not an authority. Fork of
[akerouanton/swarm-tasks-exporter](https://github.com/akerouanton/swarm-tasks-exporter). The README
and `docs/` are the user-facing story; the metrics in `docs/metrics.md` are the public
contract.

## Common commands

Build / test / lint use Make wrappers around `cargo`, workspace-wide and `--locked`:

```bash
make verify               # rust-build (unstamped), rust-fmt-check, rust-clippy, rust-test and rust-doc
make rust-doc             # cargo doc --workspace --all-features --no-deps --locked, warnings as errors
make rust-build           # cargo build --workspace --all-targets --all-features, unstamped (as rust-test)
make rust-test            # cargo test --workspace: every test but the integration suite, meta-tests included
make rust-clippy          # clippy over every target and feature, warnings as errors
make rust-fmt             # cargo fmt --all (rust-fmt-check only checks)
make rust-run ARGS='--containers --log-level debug'  # run the exporter against the local Docker daemon
make rust-deny            # cargo-deny: advisories, licences, bans and sources (network required)
make rust-deny-offline    # cargo-deny: licences, bans and sources, offline (after cargo fetch --locked); CI's rust job
make audit-deps           # cargo-deny advisories only (network required); CI's audit job (on a PR that changes a dependency input) and the cargo-deny hook run every check
make check                # pre-commit on all files: the authoritative local gate, the same as CI's pre-commit-all
make check-stage          # pre-commit on the staging area only
make rust-release-binaries # the static release binaries, dist/swarm-scheduler-exporter-linux-{amd64,arm64} (zig, cargo-zigbuild)
make image-build-prebuilt # the image's prebuilt target from dist/, for IMAGE_PLATFORM (default: the host's; needs a dhi.io login)
make image-test           # scripts/image-test.sh on that image, IMAGE_TEST_TIER full (default), reduced or smoke
make docker-build         # the image's default target, which compiles the binary itself
make docker-run           # runs the image locally (read-only, no capabilities), binding the Docker socket and the metrics port
```

The meta-tests (`meta/tests/`, `cargo test -p meta`) check the repository rather than the exporter,
and need no Docker: the toolchain pins and Trivy never pinned (`toolchain.rs`), the Dockerfile's
frontend, its five stages and their tag-pinned bases (`dockerfiles.rs`), the Docker SDK boundary
(`docker_boundary.rs`), the workspace lints (`workspace_lints.rs`), the rust-common pins
(`rust_common_pins.rs`), one package per crate at rust-common's boundary, taken through its
re-export (`rust_common_boundary.rs`), which CI jobs a change may skip (`ci_gates.rs`: the rules
in `.github/ci-changes.rules`, and the workflow wiring that applies them), and that the release
compiles its binaries in a job with no write access and publishes from one that builds nothing
(`release.rs`: repo-meta's `release` checks with this repository's jobs and steps, which run the
release's assembling step and need `jq`).

Integration tests (a throwaway DinD Swarm on your Docker daemon, privileged containers required; see
[`CONTRIBUTING.md`](CONTRIBUTING.md#integration-tests)):

```bash
make test-integration                            # the whole suite, against the release binary
make test-integration RUN='^TestNode_'           # a subset (a regular expression per /-separated level)
make test-integration UPDATE=1 RUN=TestSnapshot_ # rewrite the golden file
make sweep-test-leaks                            # remove every labelled test container and network
```

Single test:

```bash
cargo test --lib collector::reconciler -- --nocapture
cargo test --test engine_wire
```

The Makefile pulls shared snippets from `leinardi/make-common@v1` into `.mk/` on first run,
`rust.mk` (the `rust-*` targets and `verify-rust`), `rust-release.mk` (the static release binaries,
`rust-release-binaries` and `rust-release-checksums`) and `image.mk` (the prebuilt image and its
tests) among them; the Makefile sets their knobs (`RUST_STAMP_PREFIX`, `RUST_RUN_BIN`, and with `:=`
the release's zig, cargo-zigbuild and `rust-std` pins and digests, triples, shipped platforms and
output directory, which `meta/tests/toolchain.rs` checks against their copies). To refresh:
`make mk-common-update`. Project targets live in the local `.mk/*.mk` files listed in
`MK_LOCAL_FILES` (`docker-socket-run.mk`, `audit-deps.mk`, `integration-test.mk`, `verify.mk`),
never as recipes in the Makefile.

## Layout

Three workspace members, listed explicitly in the root `Cargo.toml`, all under the one
`[workspace.lints]` set:

- the root package, `swarm-scheduler-exporter` (`src/`, `tests/`): the shipped binary.
  - `src/main.rs`, `src/run.rs`, `src/cli.rs` — the flags (clap), the startup order and the
    shutdown budget, on service-kit's runtime and lazy shutdown signal; `src/healthcheck.rs` is
    `--healthcheck` (the image is distroless: there is no shell or curl a `HEALTHCHECK` could run
    instead).
  - `src/docker/` — `DockerApi`, the read-only trait all collector code reaches Docker through, on
    a `Client` over `docker-client`'s bollard connection (features `tcp` and `tls`), the exporter's
    API types (mapped from bollard's models in `convert.rs`) and the timeouts its callers put
    around them.
  - `src/collector/` — the collectors and the reconciler (`reconciler/`), which is the one owner of
    the service and node caches and of every gauge derived from them.
  - `src/server.rs`, `src/server/` — `/metrics` and `/healthz` as an axum router on service-kit's
    HTTP server, with the exporter's timeouts, the listen-error prefix, the bind and the shared
    drain deadline.
  - `src/labels.rs` — sanitizing and validating custom label keys; `src/version.rs` — the build
    stamps (`service_kit::buildinfo!`).
  - `tests/` — the black-box tests: the Engine API wire captures (`engine_wire.rs`, against
    `docker_client::test_util::FakeEngine`), the metrics (`tests/metrics.rs`: the inventory against
    `tests/testdata/metrics/inventory.txt`, values, buckets, removal, scrape atomicity), the run
    lifecycle. The unit tests capture logs with `test_support::capture_logs` (a scoped
    `tracing_setup` subscriber).
  - `src/metrics.rs` — the building blocks over prometheus-client: `GaugeVec`, the snapshot
    collector and builder (families built whole per poll and swapped in at once), `ScrapeGauge`,
    and `render` (OpenMetrics text). The fixed families use prometheus-client's counters and
    histogram directly.
- `testenv/` — the DinD Swarm harness: testenv-core's `dind` Swarm (bring-up, teardown, the
  keep-aware sweep) with the suite's names and keep label (`config.rs`), its `SSE_IT_*` spec
  (`cluster.rs`) and the workload image load, its one setup step inside the bring-up's cleanup
  boundary (`images.rs`), with bollard (`testenv_core::bollard`) behind its `integration` feature (the
  exporter package names none of testenv, testenv-core and bollard in any table;
  `meta/tests/docker_boundary.rs` checks it),
  and the integration suite's runner and tests under `testenv/tests/integration`.
- `meta/` — the meta-tests, which check the repository rather than the exporter by running
  repo-meta's checks with this repository's parameters.
- `deployments/docker/` — the Dockerfile (`dhi.io` bases pinned by tag, deliberately not by
  digest: dhi.io rebuilds its tags too often; the `# syntax` frontend by digest; two targets on one
  `base` stage: `runtime`, the default, whose build stage cross-compiles a static musl binary with
  cargo-zigbuild, and `prebuilt`, which COPYs the release binary from the `dist` build context),
  compose examples and the socket-proxy allowlist.
- `.github/workflows/` — `ci.yaml` (`pre-commit-all`, `changes`, `rust`, `image`, `audit`,
  `conventional-commits` and the `ci-result` aggregator; the reviewdog jobs on pull requests),
  `integration.yaml` (the DinD Swarm suite, required by name), `release.yaml` (`guard`, `ci-green`,
  `audit`, `build`, `release`; [`docs/internal/release.md`](docs/internal/release.md)), `docs.yaml`
  (the documentation site), `scheduled-scan.yaml`, `pre-commit-warmup.yaml` and `ai-review.yaml`
  ([Pull request reviews](#pull-request-reviews)). Shared steps come from
  [gh-composite-actions](https://github.com/leinardi/gh-composite-actions), pinned by SHA.
  `.trivyignore.yaml` holds the scans' accepted findings.
- `docs/` — the user-facing pages (`metrics.md`, `configuration.md`, `deployment.md`,
  `operations.md`, `alerts.md`, `migration.md` and others), published as a Zensical site
  (`zensical.toml`, `overrides/`, `tools/docs/`), and `internal/release.md`, which is not: how a
  release is cut and recovered, and what CI proves for it.
- `.license-headers.conf` — which files carry the licence header and its text, for make-common's
  `check-license-headers` hook.
- `scripts/` — `image-test.sh` (the image tests in three tiers: CI's full amd64 and reduced arm64
  suites, and the release's smoke test), the make-common bootstrap and the Claude Code `rustfmt` hook
  (`scripts/hooks/rustfmt-on-edit.sh`, wired in `.claude/settings.json`).

### Shared code: rust-common

The generic code is [leinardi/rust-common](https://github.com/leinardi/rust-common)'s, a git
dependency pinned by the release tag (`tag`, with `version` the tag's `<major>.<minor>`) in
`[workspace.dependencies]`: clock (the `Clock` trait),
tracing-setup (the logger's subscriber; the code logs with `tracing` macros), docker-client (the
Docker connection, over bollard), service-kit (the runtime, the signals, the stamps, the HTTP
server, the `process_*` collector), testenv-core (the harness's generic half) and repo-meta (the
meta-tests' checks). The exporter keeps only what is its own. `make rust-pin-bump TAG=vX.Y.Z`
moves the pin, and the line below, and checks that only rust-common moved in `Cargo.lock`.

The current pin is `v4.2.0`. <!-- rust-pin-current -->

- Where this exporter behaves differently from another project, the difference is a parameter of
  the shared crate, passed from here, never a fork of the code into this repository.
- A fix to shared code lands in rust-common first; this repository then moves its pin with
  `make rust-pin-bump TAG=vX.Y.Z`.
- A crate whose types cross rust-common's API comes through rust-common's re-export, never a
  declaration of its own: prometheus-client as `service_kit::prometheus_client`, tokio-util as
  `service_kit::tokio_util`, bollard as `testenv_core::bollard`. Two copies compile apart and
  fail at the boundary with E0277 or E0308; `meta/tests/rust_common_boundary.rs` holds each to one
  package (CI runs it before the build). The one exception is testenv's tokio-util, for the `io`
  feature the re-export lacks.
- The parameters this exporter passes (`docs/migration.md` lists what differs from 1.x
  and 2.x):
  the exposition (prometheus-client's OpenMetrics text, `process_*` from service-kit's
  `process-metrics`; Q2); the server's header-read (5s) and write-stall (15s) timeouts and the
  `http listen:` prefix (Q13);
  docker-client's `User-Agent` `swarm-scheduler-exporter/<version>` (Q11) and 30s
  response-header timeout (`RESPONSE_HEADER_TIMEOUT`); the log flags (Q4:
  `--log-format` text|json, `--log-level` debug|info|warn|error, an unknown value refused by clap),
  installed once through `tracing_setup::build` and `install_global`; `lazy_shutdown_signal`, whose
  handlers are installed only once the shutdown watch first polls it, so a signal during startup
  still terminates the process; the `buildinfo!`
  defaults `dev`, `none` and `unknown`, an empty stamp kept.
- Two workspace policies are the exporter's own: `panic = "unwind"` (the reconciler recovers a
  panicking step; see the invariants) and `unsafe_code = "forbid"`, with no exemption.

### Generated or vendored: never hand-edit

- `.mk/{docker,help,password,pre-commit,rust,rust-release,image,zensical}.mk`,
  `.mk/.mk-common-version` and `scripts/bootstrap-mk-common.sh`: fetched from make-common; refresh
  them with `make mk-common-update` and port a change upstream.
- `tests/testdata/**` and `testenv/tests/integration/testdata/**`: Engine API fixtures (captured
  from a daemon) and golden files (the metrics golden was captured from the Go 1.3.2 exporter and
  is kept as a regression pin on values, not as a parity target). The integration golden file is
  rewritten with
  `make test-integration UPDATE=1 RUN=TestSnapshot_`; the whitespace hooks skip them.

## Invariants

The full list, with what counts as a finding, is in `.agents/skills/adversarial-review/SKILL.md`,
"Repository invariants".
The ones to keep in mind while writing code:

- **Read-only against Docker, enforced in code.** A `:ro` socket bind does not make the API
  read-only. `DockerApi` exposes list, inspect and events calls only, and `src/docker` makes
  only the bollard read calls (the version negotiation's `GET /version` included), with
  `docker-client`'s `attach` feature off.
  `meta/tests/docker_boundary.rs` holds it there: no manifest enables that feature, only
  `src/docker` names the crate (and bollard, as `docker_client::bollard`) and builds no request of
  its own, the calls are only reads whose sections the shipped socket-proxy allowlist grants, and
  bollard (which the harness creates and removes things with) is declared directly by no
  manifest: the harness takes it through testenv-core, outside the exporter package.
- **Metrics are the public contract.** A renamed metric or a changed label set updates
  `docs/metrics.md` (and any alert example in `docs/alerts.md`) in the same change. No label fed
  by an unbounded value.
- **Series lifecycle.** A removed resource's series are deleted, never set to 0; known state sets
  are emitted exhaustively; snapshot families are built whole and swapped in one step.
- **One owner for Swarm state.** Only the reconciler task writes the caches and derived gauges;
  the event dispatcher only marks keys dirty through a `ReconcilerHandle`. The dirty set, the
  generations and the resync counters share one lock (`Shared::state`), never held across an
  `.await`.
- **A panic costs a step, not the process.** Each reconciler step runs under `catch_unwind`
  (`reconciler/recover.rs`), logs `reconciler recovered from panic` and requests a resync, which
  is why the release profile keeps `panic = "unwind"`.
- **Bounded work.** Bounded dirty-key set, bounded inspects per cycle, retries with delays, every
  request under a deadline (`with_docker_timeout`, or the container poll's own bounds), and no map
  keyed by an external ID without an eviction path.
- **The clock is injected.** `clippy.toml` bans `Timestamp::now`, `ZonedDateTime::now`,
  `SystemTime::now` and `std::time::Instant::now`; the time comes from the `Clock` trait, so tests
  drive it with tokio's paused clock. The time comes only through `clock::Clock`; the one
  wall-clock read is clock's `SystemClock`, in rust-common, so the exporter has no
  `disallowed_methods` exemption for it.
- **No child process.** `clippy.toml` also bans `std::process::Command::new` and
  `tokio::process::Command::new`: the exporter spawns nothing. The tests, meta-tests and harness
  functions that run a program carry an `#[expect(clippy::disallowed_methods, reason = "...")]`
  each.
- **Health means published data.** The health snapshot is evaluated at scrape time; nothing marks
  health from the poller itself.
- **No gate passes on nothing, and only `changes` decides a skip.** A CI job may be skipped only
  when the changed paths of the checked-out merge commit cannot affect it, as decided by
  gh-composite-actions' `ci-changes` with the base commit's `.github/ci-changes.rules` (`ci.yaml`'s
  `changes` job, `integration.yaml`'s `changes` step). It fails closed: a path no rule matches, a
  diff it cannot establish, a change of the rules themselves, or a missing or malformed decision
  runs everything, and `ci-result` accepts a skip only on an explicit `false` from `changes`. Pushes
  to `master` skip nothing but the advisories (`audit`), which the release's own `audit` job and the
  weekly scan run. A path given a `none` rule must be one no build, test, image or integration job
  reads, and a new top-level file needs a rule.

## Conventions worth knowing

- The version strings come from `SWARM_SCHEDULER_EXPORTER_VERSION`, `_COMMIT` and `_DATE` at
  compile time (`src/version.rs`, `service_kit::buildinfo!`); unset, they read `dev`, `none` and
  `unknown`, and an empty one stays empty. `make rust-dist` and `make rust-run` set them from git;
  `make rust-release-binaries` from rust.mk's `GIT_VERSION`, `GIT_COMMIT` and `BUILD_DATE`, which
  the release sets to the tag, the commit's first seven characters and its commit date; and the
  Dockerfile's build stage from its `VERSION`, `COMMIT` and `DATE` arguments, which also fill the
  image labels. The binary has no `--version`: it logs them in its startup line and exports them as
  `swarm_exporter_build_info`.
- Lints are silenced only with `#[expect(lint, reason = "...")]`: `allow_attributes` is denied,
  the reason is mandatory, and an `#[expect]` that stops firing fails the build.
- Fixtures under `testdata/` are captures (Engine API objects, golden files); the whitespace
  pre-commit hooks skip them, so do not tidy them by hand.
- A new `#[expect]`, `# shellcheck disable=` or `# droast ignore=` explains why the fix does not
  apply here, not which lint fired.
- An older test may carry its Go provenance (`/// Go: TestX`) as a doc comment; new tests do not
  need one, and sources name no Go source file.

## Licence headers

Every Rust and shell source, Dockerfile, Makefile and repo-local `.mk` snippet carries the MIT
header, with the year of the file's first commit (`.license-headers.conf`, read by
make-common's `check-license-headers` hook). The make-common files are exempt: they carry
make-common's own.

## Validation matrix

Run before considering an edit done. `make check` applies to every row.

| You edited | Run |
| --- | --- |
| `**/*.rs`, `Cargo.toml`, `Cargo.lock`, `clippy.toml`, `rustfmt.toml`, `rust-toolchain.toml` | `make verify`; after `testenv/**` or anything the integration suite exercises, `make test-integration` (Docker) |
| `Cargo.toml`, `Cargo.lock`, `deny.toml`, a rust-common `tag` bump | `make rust-deny`, which needs the network (cargo also fetches the git dependency) |
| `deployments/docker/Dockerfile`, `droast.toml`, `deployments/docker/Dockerfile.dockerignore` | `cargo test -p meta --test dockerfiles --test toolchain` (droast runs in `make check`); gh-composite-actions' `check-pinned-bases/check-pinned-bases.sh --tag-only dhi.io deployments/docker/Dockerfile`; `make rust-release-binaries`, then `make image-build-test`, and with QEMU `make image-build-test IMAGE_PLATFORM=linux/arm64 IMAGE_TEST_TIER=reduced`; `make docker-build` (all need a `dhi.io` login) |
| `scripts/image-test.sh`, the Makefile's `RUST_RELEASE_*` settings | `make rust-release-binaries`, then `make image-build-test` (and the arm64 run above); keep `docs/internal/release.md#what-ci-proves` true |
| `.trivyignore.yaml` | every entry scoped to paths or purls, with a statement and an `expired_at`; scan the prebuilt image with the latest Trivy as `trivy-gate` runs it (`--ignore-unfixed --severity HIGH,CRITICAL --ignorefile .trivyignore.yaml`) |
| `.github/workflows/**`, `.github/dependabot.yml` | `pre-commit run actionlint --all-files`, `cargo test -p meta --test toolchain --test dockerfiles --test ci_gates --test release`; reason through each trigger the workflow has (pull request, fork pull request, push, dispatch, schedule); for `release.yaml`, keep `docs/internal/release.md` in step and dispatch a dry run once CI passed on the commit; for `ci.yaml`'s `image` job, keep `docs/internal/release.md#what-ci-proves` true |
| `.pre-commit-config.yaml`, `Makefile`, `.mk/**` | `cargo test -p meta --test toolchain`, `make help` |
| `.github/ci-changes.rules` | `cargo test -p meta --test ci_gates`; keep the skip invariant above and `docs/internal/release.md#required-checks` true |
| `.license-headers.conf` | `pre-commit run check-license-headers --all-files --verbose` |
| `meta/**` | `cargo test -p meta` |
| `**/*.md` | `pre-commit run lychee --all-files`, `pre-commit run markdownlint-cli2 --files <file>`; prose wraps at 100 columns |

To work on a shared crate from here, add an uncommitted
`[patch."https://github.com/leinardi/rust-common"]` table to the root `Cargo.toml`, one
`<name> = { path = "../rust-common/crates/<name>" }` line per rust-common crate the workspace uses
(Cargo resolves two copies otherwise), and remove it before committing: CI cannot see the path.

## Pull request reviews

[ai-code-review](https://github.com/leinardi/ai-code-review) reviews every pull request with Claude
(`.github/workflows/ai-review.yaml`, settings in `.ai-code-review.yaml`; the versions on `master`
count). The App `leinardi-ai-review-public` posts the results. It replaces CodeRabbit: do not comment
`@coderabbitai` any more.

- **It starts by itself** when a pull request is opened, marked ready or pushed to. Comment `/review`,
  with nothing else in the comment, to get a review again or after a failed one. Every review uses the
  maintainer's Claude plan, so push finished work, not every small step.
- **One comment is the summary**, edited after each round: the result, the open findings and a prompt
  with all of them. New findings on the diff also get inline comments. Older reviews are hidden.
- **Check each finding against the code.** Fix it, or answer in its conversation why it does not hold:
  the next round reads the answer. Conversations about fixed findings are resolved automatically.
- **The required check `ai-code-review (master)`** is green when nothing blocks the merge, yellow while
  there is no result, and red for blocking findings or a failed review; its text gives the reason.
- **Approvals:** the App approves the maintainer's pull requests when nothing blocks them. It never
  approves those of bots, such as Dependabot, or from forks: they get the comment, the check and,
  where something blocks, a request for changes, and the maintainer decides. A fork's pull request
  needs a `/review` from the maintainer for each commit.
- A push makes the approval outdated, and a pull request has to be up to date with `master`: update
  it once, right before the merge.

## GitHub conventions

What a change to the workflows and their settings has to keep.

- **Jobs:** every job with steps of its own sets `timeout-minutes` (a composite action cannot time
  out its own steps); one that calls a reusable workflow cannot. Every checkout that pushes nothing
  sets `persist-credentials: false`; the release's checkout sets it too, and its tag push passes the
  token to that one `git push`. A job that publishes runs in an environment held to `master`: the
  `release` job in `release`, the Pages deploy (`docs.yaml`) in `github-pages`. The other write
  permissions are the reviewdog jobs' `pull-requests: write` (`ci.yaml`), and those of two jobs that
  call a reusable workflow and so can name no environment: `resolve` (`ai-review.yaml`) and the
  warm-up's `actions: write`.
- **Pins:** actions and reusable workflows are pinned by commit SHA. The one exception is
  ai-code-review's two reusable workflows in `ai-review.yaml`, which stay at `@v1`: it is the
  maintainer's own, and its releases are to arrive without a pull request here.
- **Concurrency:** CI (and `integration.yaml`) groups a pull request's runs by
  `${{ github.workflow }} @ <head label>` and cancels the older one; every other run (a push to the
  default branch, a dispatch) gets its own group, `${{ github.run_id }}`, because GitHub keeps one
  pending run per group and the release gate needs CI on the exact commit (see `ci.yaml`). A warm-up
  uses `<name>-${{ github.ref }}`, never a static group. A release (a dispatch, or a push that
  merges a Dependabot pull request) uses the one `release` group and is never cancelled.
- **Caches:** the default branch is the only writer, because every pull request can restore its
  caches and the default branch cannot restore a pull request's. The pre-commit cache is saved only
  by `pre-commit-warmup.yaml`; CI restores it with `actions/cache/restore` under the same key,
  `pre-commit|<OS>|<resolved Python version>|<hash of .pre-commit-config.yaml>`, so CI sets up the
  warm-up's exact `python_version` (`ci_gates.rs`) and installs its pre-commit version. The Rust
  cache is `Swatinem/rust-cache` with `shared-key: ci`, saved on `master` only (the `image` job
  under `ci-static`, `integration.yaml` under `ci-integration`; one writer each, and never a `key`
  beside `shared-key`, which the action ignores); the release's `build` job writes its own,
  `prefix-key: release`.
  No image build uses a layer cache: the prebuilt target is the base plus one COPY.
- **pre-commit** is one version everywhere: `pre-commit-all` writes it out, and the warm-up and the
  `gha-pre-commit-reviewdog-actions` jobs take the default of the release they are pinned to.
- **Release:** `release.yaml` is a `workflow_dispatch` with an optional `version` and a `dry_run`,
  built from gh-composite-actions (`release-version`, `require-ci-green`, `release-mode`,
  `toolchain-record`, `toolchain-recover`, `check-pinned-bases`, `trivy-gate`,
  `binary-attestation-status`, `setup-zigbuild`, `setup-cargo-deny`). Its `build` job compiles the
  binaries with `contents: read` and no secret; the `release` job, the only one that can write,
  takes them by sha256 and runs no cargo, zig or make. svu derives the version from the commits only
  when none is given, and is installed only then, so a version entered by hand releases even when
  GitHub's release downloads fail. Trivy is never pinned: `trivy-gate` installs its latest release.
  A push to `master` that merges a Dependabot pull request releases a patch on its own when only
  Dependabot's work is unreleased and one commit is a `fix(deps)` (gh-reusable-workflows'
  `dependabot-release` with `ecosystems: docker cargo`); every other push stops at that job.
- **Dependabot:** monthly, `cooldown: default-days: 7`, labels `dependencies` and `ci`, one group
  per ecosystem. The shipped ecosystems use `fix(deps)`: `cargo` (with
  `prefix-development: chore(deps)` and separate production and development groups) and `docker`
  (the runtime base's tag); GitHub Actions, pre-commit and `uv` (the documentation site's tools) use
  `chore(deps)`.
- **Issue and pull request templates:** keep the Step 1/2/3 structure of template-default, with
  this repository's project name, version command, environment block, snippet language and extra
  checkboxes. The pull request checklist always keeps the Conventional Commits and
  validation-matrix items.

## Project skills

Skills live in `.agents/skills/` (symlinked as `.claude/skills`). Load them before the work, not
after review:

- `adversarial-review` — for any review request ("review my diff", "is this ready to merge").

## Commit messages

All commits MUST be Conventional Commits 1.0.0 **with a scope**:
`<type>(<scope>)[!]: <description>`, optional blank-line body and footers. Enforced by the
`conventional-pre-commit` `commit-msg` hook (`--force-scope`) and by the `conventional-commits` CI
job. Types: `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `build`, `ci`, `chore`, `style`,
`revert`. Breaking changes use `!` before `:` or a `BREAKING CHANGE:` footer. Release notes are not
built from these messages: `gh release create --generate-notes` lists the merged pull requests by
title. Examples: `fix(collector): drop stale task metrics when a service is removed`,
`ci(release): pin trivy`.

Release versions are derived by `svu` from the commits since the last tag, so a wrong type ships a
wrong version:

| Release | Commit | Example |
| --- | --- | --- |
| major | any type with `!` before the colon, or a `BREAKING CHANGE:` footer | `feat(metrics)!: rename the replica gauges` |
| minor | `feat` | `feat(collector): add node labels` |
| patch | `fix` | `fix(collector): skip removed services` |
| none | everything else: `perf`, `refactor`, `build`, `ci`, `chore`, `docs`, `style`, `test`, `revert` | `perf(collector): ...` |

The highest bump among the commits wins; with only "none" commits since the last tag, a release with
no version fails with "nothing to bump".

**Pick the type by whether the change should ship, not by what kind of change it is.** Anything that
changes the shipped binary or image and that users should receive is `fix` (or `feat`), even when it
is a performance improvement, a refactor or a revert. Use `perf`, `refactor`, `style` and `revert`
only when the commit is deliberately not meant to trigger a release on its own. A `revert` of a
shipped `feat` or `fix` is itself a `fix`. `svu` matches `feat`/`fix` anywhere in the subject (e.g.
`prefix:` counts as `fix:`), so avoid a word ending in `feat` or `fix` directly before a colon in
other subjects. PRs land as merge commits, so every commit counts, not just the PR title. See
[`docs/internal/release.md`](docs/internal/release.md).
