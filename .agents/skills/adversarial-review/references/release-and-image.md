# Image, release and CI invariants — swarm-scheduler-exporter

Back to [SKILL.md](../SKILL.md). These items belong to its "Endpoint and image hardening"
invariants. Walk them when the diff touches `deployments/docker/**`, `.trivyignore.yaml`,
`.github/workflows/**`, `.github/ci-changes.rules`, `scripts/image-test.sh`, the Makefile's
`RUST_RELEASE_*` settings, the shared `.mk/rust-release.mk` or `.mk/image.mk`, or
`docs/internal/release.md`.

## The image

`deployments/docker/Dockerfile`:

- Every base is pinned by tag, deliberately not by digest, since dhi.io rebuilds its tags too often
  to follow by digest: the build stage (`dhi.io/rust:…-debian13-dev`) and the shared `base` stage
  (`dhi.io/static:…`). The `# syntax=` frontend line is pinned by tag and index digest. A base on
  `latest` or with no tag, a digest pin on a dhi.io base, a frontend without a digest, a build-stage
  Rust release that differs from `rust-toolchain.toml` (patch included; the workflows install that
  file's release and name none of their own), or a zig, cargo-zigbuild or `rust-std` download
  without its sha256 check, is a finding.
- Two targets share the `base` stage, which sets the explicit `USER 65532:65532` (never root, so
  the uid is pinned in the Dockerfile rather than inherited from the base image's default), the
  port, the `--healthcheck` `HEALTHCHECK` and the entrypoint: `runtime`, the default, whose build
  stage cross-compiles the binary, and `prebuilt`, which CI and the release build and which must
  COPY the release asset from the `dist` build context unchanged, so the image binary stays
  byte-identical to it (`scripts/image-test.sh` checks the sha256, `meta/tests/dockerfiles.rs` the
  stages).

A diff must not make this worse: adding root, removing or changing the explicit `USER`, dropping
the static base, adding a shell or package manager to the base stage, or widening mounts and
capabilities in the compose files is a finding. Socket access is granted by adding the socket's
group (`--group-add`, `user: "65532:<gid>"`), not by running as root.

## Release and CI

`docs/internal/release.md` is the contract; `.github/workflows/release.yaml` implements it. Tags
here are immutable, so the order of the release job is the safety property:

- The mode is decided from two fail-closed lookups before anything is pushed: the Git tag on the
  remote and `ghcr.io/…:<version>`. Only "not found" may read as absent; a lookup whose error is
  treated as absence is critical.
- The release runs no test suite of its own: `ci-green` (`require-ci-green`) gates on CI's
  `ci-result` and on `integration.yaml`'s `integration` for the push of the exact commit; CI's
  `image` job builds the release binaries with `make rust-release-binaries` and the `prebuilt`
  target from them, and runs the full image suite on amd64 and the reduced one on arm64
  (`docs/internal/release.md`, "What CI proves"). A change that weakens CI's `image` or `rust` job,
  or the integration suite, or lets one skip on a push, weakens the release and is a finding.
- Only gh-composite-actions' `ci-changes` decides that a CI job may skip (`ci.yaml`'s `changes` job,
  `integration.yaml`'s `changes` step), from the merge commit the run checked out and the base's
  `.github/ci-changes.rules`, and it fails closed: a path no rule matches, a diff it cannot
  establish, a change of the rules themselves, or a missing or malformed decision runs everything.
  `ci-result` accepts a skip only on an explicit, lowercase `false`, and a push skips nothing but
  the advisory `audit`, which the release's own `audit` job and the weekly scan run. A skip decided
  anywhere else, a condition that skips on a missing decision, an `integration` job that can be
  skipped as a whole (a required check read as passing), or a path under a `none` rule that code,
  tests, the image or the integration suite read, is a finding.
- The binaries are compiled only in the `build` job, with `contents: read`, no `release`
  environment, no secret and no registry login, and a cache only that job writes. The `release` job
  compiles nothing (no cargo, zig, npm or make, no image target but `prebuilt`) and restores no
  Actions cache, since any job on `master` can write one: `setup-qemu-action` and
  `setup-buildx-action` restore one unless `cache-image` and `cache-binary` are `false`.
  Anything that gives the first access, or the second a build, is critical
  (`meta/tests/release.rs`).
- The `release` job takes a built binary only from a `build` that succeeded, by the attempt that
  built it and the sha256 it recorded, and only for a platform `release-mode` asks to rebuild: a
  published binary wins. Its condition names no result of `build`, so a recovery that rebuilds
  nothing survives a failed one. Every job after the skippable `dependabot` job writes out its
  condition, since the implicit `success()` is false on a dispatch.
- The `audit` job (cargo-deny) runs alongside the `build` job; `require-job-success` waits for it
  before the last look at the remote's tags and the first step that publishes. A publishing step or
  the tag gate moved above that wait, or the wait made conditional, is a finding.
- The image is built once, from the binaries the `build` job built (or the published ones
  `release-mode` verified), into the job-local registry, smoke-tested, and only the digest that was
  scanned is copied to GHCR (`skopeo copy --all --preserve-digests`), checked by hashing what GHCR
  serves, attested and signed, and only then tagged `:<version>`. A second image build, a scan of
  anything but the published digest, a copy that can change the digest (the build forces gzip layers
  for this reason), or a version tag added before attest and sign is a finding.
- A reused image is verified by attestation and signature, never by comparing a rebuilt index.
- The scan is `trivy-gate`, at the latest Trivy (never pinned), failing on fixable `HIGH` and
  `CRITICAL` findings (`--ignore-unfixed` by design). Exceptions live only in `.trivyignore.yaml`,
  each scoped to paths or purls, with a `statement` and an `expired_at`; a lowered severity, a
  Trivy pin or an exception anywhere else is a finding.
- Workflow tokens are `contents: read` at the top of every workflow, and a job asks for more only
  with a comment saying why. Every action is pinned to a full commit SHA and every image a
  workflow runs to an index digest; a new floating `@v…` or `:tag` is a finding. The one exception is
  `ai-review.yaml`: it calls [ai-code-review](https://github.com/leinardi/ai-code-review)'s two
  reusable workflows at `@v1`, on `pull_request_target`, and checks out and runs no code of the pull
  request. Any other use of either is a finding.
