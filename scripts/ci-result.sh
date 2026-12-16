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
# ci.yaml's ci-result: decides from the needed jobs' results whether the run passed. Reads
#
#   NEEDS  the needs context as JSON (toJSON(needs)): each job's result
#   EVENT  the event that started the run
#   CODE   the changes job's code output: true, false, or empty when it gave none
#   DEPS   the changes job's deps output, likewise
#
# Every needed job must succeed, except three skips, each allowed only when it was asked for:
# conventional-commits off a pull request (it runs on pull requests only), rust and image on a pull
# request whose changes job decided, exactly code=false, that they cannot be affected, and audit
# whenever the changes job decided exactly deps=false (a push, or a pull request that changes no
# dependency input). An empty or any other value (FALSE, a changes job that failed) allows no skip,
# and jq compares case-sensitively. The changes job itself must succeed.

set -euo pipefail

: "${NEEDS:?NEEDS is not set}"
: "${EVENT:?EVENT is not set}"
CODE=${CODE-}
DEPS=${DEPS-}

if ! jq -e 'type == "object" and length > 0' >/dev/null <<<"${NEEDS}"; then
	echo "::error::NEEDS is not a non-empty object of job results."
	exit 1
fi

failed="$(jq -r --arg event "${EVENT}" --arg code "${CODE}" --arg deps "${DEPS}" '
  ["rust", "image"] as $code_only
  | to_entries[]
  | select(.value.result != "success")
  | select(
      (
        .value.result == "skipped"
        and (
          ($event != "pull_request" and .key == "conventional-commits")
          or ($event == "pull_request" and $code == "false" and (.key | IN($code_only[])))
          or ($deps == "false" and .key == "audit")
        )
      ) | not
    )
  | "\(.key): \(.value.result)"
' <<<"${NEEDS}")"
if [[ -n "${failed}" ]]; then
	echo "::error::Needed jobs did not succeed:"
	echo "${failed}"
	exit 1
fi
echo "Every needed job succeeded, or was skipped as the changes job decided."
