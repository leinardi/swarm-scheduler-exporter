# Contributing

## Prerequisites

- Rust 1.98: [rustup](https://rustup.rs/) installs the `1.98.1` toolchain that
  `rust-toolchain.toml` pins, with clippy and rustfmt, on the first `cargo` command
- [cargo-deny](https://github.com/EmbarkStudios/cargo-deny), for `make audit-deps` and
  `make rust-deny` (`cargo install --locked cargo-deny`)
- [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) and [zig](https://ziglang.org/),
  only to build the static musl binaries the releases ship outside Docker
  (`make rust-release-binaries`, at the versions the Makefile pins and the Dockerfile's build stage
  and the workflows' `setup-zigbuild` steps copy; `make rust-zigbuild-install` installs them into
  `target/zigbuild-tools`, whose `bin` goes on `PATH`; `rust-toolchain.toml` adds both musl
  targets)
- Docker, for building the container image and running the integration tests, with a `dhi.io`
  login (`docker login dhi.io`) for the image's bases; QEMU (binfmt) to run the arm64 image tests on
  another architecture
- [ShellCheck](https://github.com/koalaman/shellcheck) on `PATH`, at the `shellcheck-py` rev's
  release in `.pre-commit-config.yaml` (CI installs it with gh-composite-actions'
  `setup-shellcheck`), for the Dockerfile hook below
- [`jq`](https://jqlang.org/), for the meta-test that runs the release workflow's assembling step
- [`pre-commit`](https://pre-commit.com/): install the hooks once with `make pre-commit-install`. It
  installs both the `pre-commit` and the `commit-msg` hooks, so commit messages are checked when you
  commit, not when the release runs.

## Building and testing

```bash
make rust-build       # cargo build of the whole workspace, every target and feature, unstamped
make rust-test        # cargo test --workspace, the meta-tests in meta/ included
make rust-fmt         # format the code (rust-fmt-check only checks)
make rust-clippy      # clippy over the workspace, warnings as errors
make verify           # rust-build, rust-fmt-check, rust-clippy, rust-test and rust-doc in one go
make rust-run ARGS="--containers --log-level debug"  # run against the local Docker daemon, version-stamped
make audit-deps       # cargo-deny against the RustSec advisories (network required)
make rust-deny        # every cargo-deny check: advisories, licences, bans, sources (network required)
make rust-deny-offline # licences, bans and sources, offline (after cargo fetch --locked), as CI's rust job
make rust-release-binaries  # the static release binaries in dist/, as the release builds them
make image-build-test       # the image from those binaries, then its full test suite
make docker-build     # the container image's default target, which compiles the binary itself
```

The Dockerfile hook, [droast](https://github.com/immanuwell/dockerfile-roast), is built by
pre-commit from source at its pinned rev with the Rust toolchain above. Its required
ShellCheck bridge runs the `shellcheck` on `PATH`: install ShellCheck at the release the
`shellcheck-py` hook wraps (CI installs it with gh-composite-actions' `setup-shellcheck`).

`make check` runs the full pre-commit suite on every file, and `make check-stage` runs it on the
staged files only.

## Integration tests

`make test-integration` builds the release binary and runs it against a throwaway Swarm: one
manager and two workers, each a privileged `docker:dind` container on your Docker daemon, joined
over a dedicated bridge network. The harness is the `testenv` crate, with the Docker SDK behind its
`integration` feature, and the suite is its `integration` test target (`testenv/tests/integration`),
a runner of its own (`harness = false`): one cluster for the whole run, the tests one after another,
since they share the cluster and several of them disrupt its nodes. A plain `cargo test` never
builds it, because the target requires the `integration` feature; that is what keeps the ordinary
test run free of Docker. The same suite runs on every pull request that changes more than
documentation (`.github/workflows/integration.yaml`); a documentation-only pull request skips it,
and CI's `rust` and `image` jobs, as `.github/ci-changes.rules` decides.

A new test is a function in one of the modules under `testenv/tests/integration`, registered by
name in the `TESTS` table of `main.rs`; the names keep the `TestArea_Behaviour` form, so a `RUN`
pattern selects them the way it always has.

Prerequisites: a Docker daemon that allows privileged containers. The host may itself be a Swarm
node: the test Swarm lives entirely inside the DinD containers, and nothing on the host daemon is
touched except the labelled containers and network the run creates and removes. The nodes never pull
from a registry: the workload image is pulled once on the host and loaded into each of them.

```sh
make test-integration                            # the whole suite
make test-integration RUN='^TestNode_'           # only the tests matching a regexp
make test-integration UPDATE=1 RUN=TestSnapshot_ # rewrite the golden file under testenv/tests/integration/testdata
```

`RUN` takes the patterns of Go's `-run` flag rather than libtest's substring filter: a regular
expression per `/`-separated level (`'^TestSocketProxy_ExampleAllowlist/denied'`), unanchored, with
a top-level `|` separating whole alternatives (`'^TestNode_Drain$|^TestService_'`). A pattern that
selects no test fails the run instead of passing it, so a typo cannot certify coverage, and the run
prints how many tests it selected. Each test and subtest prints a `--- PASS`, `--- FAIL` or
`--- SKIP` line with its duration, then the run prints the selected, passed, skipped and failed
counts (`[it] 21 selected, 21 passed, 0 skipped, 0 failed`): a skipped test is not counted as
passed. `SSE_IT_BINARY` names another binary to test instead of the release build.

- `SSE_IT_KEEP_ON_FAILURE=true` keeps the cluster running when bring-up or a test fails. A test
  failure prints the manager's address and the command that removes the cluster; a bring-up failure
  prints the error and that command. Every resource of such a run carries
  `swarm-scheduler-exporter.it.keep=true`, so no later run's sweep removes it: only that command or
  `make sweep-test-leaks` does.
- `SSE_IT_WORKERS` changes the number of workers, `SSE_IT_DIND_IMAGE` the `docker:dind` image, and
  `SSE_IT_SUITE_TIMEOUT` (default `12m`) the deadline after which every waiting test fails and
  teardown runs.

Every container and network a run creates carries the `swarm-scheduler-exporter.it.envid` label. At
start-up the run logs a cleanup command for its own resources
(`docker ps -aq --filter label=swarm-scheduler-exporter.it.envid=<id> | xargs -r docker rm -fv; …`),
so a run killed half-way can still be cleaned up by hand. Each run also removes the environments of
earlier runs that are abandoned: older than an hour (`SSE_IT_STALE_AFTER`, a Go duration), and owned
(the `swarm-scheduler-exporter.it.owner` label, `<hostname>:<pid>`, and the `.pidns` label) by a
process on this host, in this PID namespace, that no longer exists. An environment of another host,
of a run still going, of a run started with `SSE_IT_KEEP_ON_FAILURE`, or without readable owner and
start labels is kept, and the reason is logged.
`make sweep-test-leaks` removes every labelled environment, whatever its age or owner — do not run
it while another run is in progress.

## Commit messages

All commits must follow [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/)
with a scope: `<type>(<scope>)[!]: <description>`. The `conventional-pre-commit` hook enforces this
on `commit-msg`, and the `conventional-commits` CI job checks it again on every pull request.
Release notes are not built from these messages: `gh release create --generate-notes` lists the
merged pull requests by title.

Common types: `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `build`, `ci`, `chore`, `style`,
`revert`. Use a lower-case, imperative description:

```
fix(collector): drop stale task metrics when a service is removed
fix(deps): bump the Docker client to pick up an upstream fix
feat(metrics)!: rename the replica gauges
```

Mark breaking changes with `!` before the colon or a `BREAKING CHANGE: <description>` footer.

## Versioning

The release version is derived from these types: since the last release, any `feat` makes the next
release a minor, any `fix` a patch, and `!` or a `BREAKING CHANGE:` footer a major; `build`,
`chore`, `ci`, `docs`, `perf`, `refactor`, `revert`, `style` and `test` bump nothing. See
[`docs/internal/release.md`](docs/internal/release.md).

Pick the type by whether the change should ship, not by what kind of change it is. A performance
improvement, a refactor or a revert that changes the shipped binary or image and that users should
receive is a `fix` (or a `feat`). Use `perf`, `refactor`, `style` and `revert` only when the commit
is deliberately not meant to trigger a release on its own.

Pull requests are merged with merge commits; squash and rebase merging are disabled. Every commit in
a pull request therefore lands on `master` as it is and counts toward the version, so each commit
needs a correct type, not just the pull request as a whole. The `conventional-commits` CI job checks
every one of them. Enabling squash merging would make the pull-request title the commit subject
instead, and would need a CI check on pull-request titles first.

An automatic reviewer comments on pull requests. On one from a fork, a maintainer starts it. If one
of its findings is wrong, say why in its conversation.
