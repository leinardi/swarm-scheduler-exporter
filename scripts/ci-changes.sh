#!/usr/bin/env bash
#
# MIT License
#
# Copyright (c) 2026 Roberto Leinardi
#
# Permission is hereby granted, free of charge, to any person obtaining a copy
# of this software and associated documentation files (the "Software"), to deal
# in the Software without restriction, including without limitation the rights
# to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
# copies of the Software, and to permit persons to whom the Software is
# furnished to do so, subject to the following conditions:
#
# The above copyright notice and this permission notice shall be included in all
# copies or substantial portions of the Software.
#
# THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
# IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
# FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
# AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
# LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
# OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
# SOFTWARE.
#
# Decides which CI jobs a change can affect, for ci.yaml's changes job and integration.yaml's
# changes step:
#
#   scripts/ci-changes.sh <event> <output-file>
#
# appends exactly two lines to <output-file> ($GITHUB_OUTPUT in the workflows), code=true|false
# and deps=true|false, and nothing else; what it prints on stdout (the decision, and a ::warning
# when it falls back) never reaches the file.
#
# code=false: every changed path is documentation, which no build, test, image or integration job
#   reads (the Docs workflow builds the site's own files).
# deps=true: a pull request changed an input of make rust-deny (the dependency graph,
#   cargo-deny's configuration, the make targets and their arguments, the make-common bootstrap
#   that fetches them, the toolchain that resolves the graph) or a path this script does not know,
#   so the audit job runs the advisories; any other run decides deps=false.
#
# The paths are those of the commit the run checked out: on a pull_request run, the merge commit
# GitHub made (GITHUB_SHA, fixed for the run and its re-runs) against its first parent, the base,
# never the pull request's current state. NUL-delimited, and --no-renames lists both sides of a
# move, so moving a source file into docs/ is a code change. Fails closed: on a pull_request, a
# HEAD that is not a merge commit (a shallow clone without its parents included), a diff that fails
# or lists nothing, all decide code=true and deps=true.

set -euo pipefail

if (($# != 2)); then
	echo "usage: $0 <event> <output-file>" >&2
	exit 2
fi
event=$1
output=$2

# The one writer of code and deps. GitHub's expressions compare strings case-insensitively, so
# only the exact lowercase pair may ever reach the output.
decide() {
	local code=$1 deps=$2
	if [[ ! "${code}" =~ ^(true|false)$ || ! "${deps}" =~ ^(true|false)$ ]]; then
		echo "::error title=ci-changes::refusing to write the decision code=${code} deps=${deps}"
		exit 1
	fi
	printf 'code=%s\ndeps=%s\n' "${code}" "${deps}" >>"${output}"
	echo "Decided code=${code} deps=${deps}."
}

# Runs every check, saying why.
fall_back() {
	echo "::warning title=ci-changes::$1; running every check."
	decide true true
	exit 0
}

# Off a pull request every job runs but the advisory audit: a push to master is checked whole for
# the release, which runs its own audit, and the weekly scan audits master; a newly published
# advisory must not turn master's CI red and block require-ci-green.
if [[ "${event}" != pull_request ]]; then
	echo "A ${event} run checks everything but the advisories."
	decide true false
	exit 0
fi

if ! git rev-parse --quiet --verify 'HEAD^2^{commit}' >/dev/null ||
	! git rev-parse --quiet --verify 'HEAD^1^{commit}' >/dev/null; then
	fall_back "HEAD is not a merge commit with both parents fetched (checkout fetch-depth: 2)"
fi

list=$(mktemp)
trap 'rm -f "${list}"' EXIT
if ! git diff -z --no-renames --name-only 'HEAD^1' HEAD >"${list}"; then
	fall_back "git diff of the merge commit against its base failed"
fi

count=0
code=false
deps=false
while IFS= read -r -d '' path; do
	count=$((count + 1))
	case "${path}" in
	docs/* | *.md | .agents/* | .serena/* | LICENSE | .coderabbit.yaml | zensical.toml | overrides/* | tools/docs/*) ;;
	*) code=true ;;
	esac
	# The inputs of make rust-deny first (a member's Cargo.toml before its directory, the bootstrap
	# before scripts/, ci.yaml before .github/); then the paths known to be no input of it; and
	# anything else, a path this script does not know, runs the audit too.
	case "${path}" in
	Cargo.lock | Cargo.toml | */Cargo.toml | deny.toml | Makefile | .mk/* | .cargo/* | rust-toolchain.toml | \
		scripts/bootstrap-mk-common.sh | .github/workflows/ci.yaml)
		deps=true
		;;
	docs/* | *.md | .agents/* | .serena/* | LICENSE | .coderabbit.yaml | zensical.toml | overrides/* | tools/docs/*) ;;
	src/* | tests/* | testenv/* | meta/* | scripts/* | deployments/* | .github/* | .claude/* | .idea/*) ;;
	.pre-commit-config.yaml | clippy.toml | rustfmt.toml | droast.toml | .trivyignore.yaml | .dclintrc) ;;
	.editorconfig | .gitattributes | .gitignore | .markdownlint-cli2.yaml | .prettierignore | .prettierrc.json) ;;
	.yamllint.yaml | checkmake.ini) ;;
	*) deps=true ;;
	esac
done <"${list}"

if ((count == 0)); then
	fall_back "the merge commit changes no path"
fi
echo "${count} changed path(s)."
decide "${code}" "${deps}"
