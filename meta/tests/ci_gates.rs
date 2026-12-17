/*
 * MIT License
 *
 * Copyright (c) 2026 Roberto Leinardi
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */

//! Which CI jobs a change may skip, and the gates that stand for them: the rules that decide it
//! (`.github/ci-changes.rules`), and the wiring of `ci.yaml` and `integration.yaml` to
//! gh-composite-actions' `ci-changes` and `ci-result`. A skip is allowed only on an explicit
//! `false`; anything that cannot be judged runs every check. The checks are `repo_meta::ci`'s, which
//! holds their negative controls; the one here shows that each reads this repository's own files.

use repo_meta::ci::{
    AuditSplit, ChangeRules, CiGates, CiWiring, GatedSteps, JobSkip, Output, cache_problems,
    python_problems,
};
use repo_meta::yaml::{self, Value};
use repo_meta::{Problem, report, strings};

const CI: &str = ".github/workflows/ci.yaml";
const INTEGRATION: &str = ".github/workflows/integration.yaml";
const WARM_UP: &str = ".github/workflows/pre-commit-warmup.yaml";
const RULES: &str = ".github/ci-changes.rules";
const HOOKS: &str = ".pre-commit-config.yaml";

/// The reviewdog jobs: annotation only, not needed by ci-result.
const ANNOTATE_ONLY: &[&str] = &[
    "actionlint",
    "pre-commit-hooks",
    "markdownlint",
    "shellcheck",
    "yamllint",
];

const GATES: CiGates<'static> = CiGates {
    result_job: "ci-result",
    pre_commit_job: "pre-commit-all",
    annotate_only: ANNOTATE_ONLY,
    skipped_hook_runners: &[("cargo-test", "rust"), ("cargo-deny", "rust")],
};

const WIRING: CiWiring<'static> = CiWiring {
    file: CI,
    result_job: "ci-result",
    changes_job: "changes",
    annotate_only: ANNOTATE_ONLY,
    skips: &[
        JobSkip::non_pr("conventional-commits"),
        JobSkip::unneeded("rust", Output::Code),
        JobSkip::unneeded("image", Output::Code),
        JobSkip::unneeded("audit", Output::Deps),
    ],
};

const AUDIT: AuditSplit<'static> = AuditSplit {
    file: CI,
    offline_job: "rust",
    audit_job: "audit",
    audit_command: "make rust-deny",
};

/// The integration suite's required job, which reports on every run.
const SUITE: GatedSteps<'static> = GatedSteps {
    file: INTEGRATION,
    job: "integration",
    guard: None,
};

fn parse(file: &str, content: &str) -> Value {
    yaml::parse(file, content).unwrap_or_else(|problem| panic!("{problem}"))
}

/// Every problem of the two workflows, given their text, with the repository's other files.
fn problems(ci: &str, integration: &str) -> Vec<Problem> {
    let repo = meta::repo();
    let (ci, integration) = (parse(CI, ci), parse(INTEGRATION, integration));
    let warm_up = parse(WARM_UP, &repo.read(WARM_UP));
    let hooks = yaml::pre_commit_hooks(HOOKS, &parse(HOOKS, &repo.read(HOOKS)))
        .unwrap_or_else(|problem| panic!("{problem}"));
    let mut problems = WIRING.problems(&ci);
    problems.extend(GATES.skip_problems(&yaml::jobs(&ci), &hooks));
    problems.extend(AUDIT.problems(&ci));
    problems.extend(SUITE.problems(&integration));
    problems.extend(cache_problems(&[(CI, &ci), (INTEGRATION, &integration)]));
    problems.extend(python_problems(&[(CI, &ci), (WARM_UP, &warm_up)]));
    problems
}

#[test]
fn the_workflows_skip_only_on_the_decision() {
    let repo = meta::repo();
    let problems = problems(&repo.read(CI), &repo.read(INTEGRATION));
    assert!(problems.is_empty(), "{}", report(&problems));
}

#[test]
fn every_tracked_file_has_a_rule() {
    let repo = meta::repo();
    let rules =
        ChangeRules::parse(RULES, &repo.read(RULES)).unwrap_or_else(|problem| panic!("{problem}"));
    let problems = rules.problems(&repo.tracked(&[]), &[CI]);
    assert!(problems.is_empty(), "{}", report(&problems));
    let (none, code, both): (&[Output], &[Output], &[Output]) =
        (&[], &[Output::Code], &[Output::Code, Output::Deps]);
    for (path, needed) in [
        ("docs/metrics.md", none),
        ("README.md", none),
        ("tools/docs/uv.lock", none),
        ("deployments/docker/Dockerfile", code),
        ("scripts/image-test.sh", code),
        (INTEGRATION, code),
        (CI, both),
        ("Cargo.lock", both),
    ] {
        assert_eq!(rules.outputs(path), Some(needed), "{path}");
    }
}

/// Negative control: one alteration of the real workflows per check, each found for its own reason.
#[test]
fn the_checks_read_the_real_workflows() {
    let repo = meta::repo();
    let (ci, integration) = (repo.read(CI), repo.read(INTEGRATION));
    for (from, to, want) in [
        (
            "rust,image:code",
            "rust:code",
            "ci-result accepts the skips",
        ),
        (
            "SKIP: cargo-test,cargo-deny",
            "SKIP: cargo-test,cargo-deny,cargo-nothing",
            "skips cargo-nothing, which is no hook",
        ),
        (
            "make rust-deny-offline",
            "make rust-deny",
            "rust reads the advisories, which only audit may",
        ),
        (
            "shared-key: ci-static",
            "shared-key: ci-integration",
            "the Rust cache ci-integration has more than one writer",
        ),
        (
            "python-version: \"",
            "python-version: \"9",
            "Python is not one value",
        ),
        (
            "if: steps.changes.outputs.code != 'false'",
            "if: steps.changes.outputs.code == 'true'",
            "does not run if: steps.changes.outputs.code != 'false'",
        ),
    ] {
        let altered = [&ci, &integration].map(|text| text.replacen(from, to, 1));
        assert_ne!(
            altered,
            [ci.clone(), integration.clone()],
            "{from:?} is gone"
        );
        let problems = strings(&problems(&altered[0], &altered[1]));
        assert!(
            problems.iter().any(|problem| problem.contains(want)),
            "{from:?} -> {to:?}: {problems:#?}"
        );
    }
}
