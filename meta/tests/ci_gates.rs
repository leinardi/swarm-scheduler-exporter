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

//! Which CI jobs a change may skip, and the gate that stands for them: `scripts/ci-changes.sh` (the
//! decision, run end to end on scratch merge commits), `scripts/ci-result.sh` (the aggregator's
//! verdict) and the wiring in `ci.yaml` and `integration.yaml` that connects them (parsed, so an
//! edited condition fails here). A skip is allowed only on an explicit, lowercase `false` from
//! the changes decision; anything it cannot judge runs every check.

use std::path::{Path, PathBuf};
use std::process::Command;

use repo_meta::ci::CiGates;
use repo_meta::scratch::ScratchRepo;
use repo_meta::yaml::{self, Value};
use repo_meta::{Problem, report};

const CI_WORKFLOW: &str = ".github/workflows/ci.yaml";
const INTEGRATION_WORKFLOW: &str = ".github/workflows/integration.yaml";
const CHANGES_SCRIPT: &str = "scripts/ci-changes.sh";
const RESULT_SCRIPT: &str = "scripts/ci-result.sh";

/// The jobs of `ci.yaml` that a documentation-only pull request skips.
const CODE_JOBS: [&str; 2] = ["rust", "image"];
/// Their condition: skipped only on a pull request with an explicit false.
const JOB_IF: &str = "github.event_name != 'pull_request' || needs.changes.outputs.code != 'false'";
/// The condition of every step of `integration` after its changes step, but the notice.
const SUITE_IF: &str =
    "github.event_name != 'pull_request' || steps.changes.outputs.code != 'false'";
/// The notice's condition, the suite's inverse.
const SKIP_IF: &str =
    "github.event_name == 'pull_request' && steps.changes.outputs.code == 'false'";
/// The audit's condition: skipped only on an explicit false.
const AUDIT_IF: &str = "needs.changes.outputs.deps != 'false'";
/// How both workflows run the decision.
const CHANGES_RUN: &str = r#"scripts/ci-changes.sh "${GITHUB_EVENT_NAME}" "${GITHUB_OUTPUT}""#;

/// The reviewdog jobs: annotation only, not needed by ci-result.
const ANNOTATE_ONLY: [&str; 5] = [
    "actionlint",
    "pre-commit-hooks",
    "markdownlint",
    "shellcheck",
    "yamllint",
];

fn script(relative: &str) -> PathBuf {
    meta::repo().path(relative)
}

// --- scripts/ci-changes.sh ---------------------------------------------------------------------

/// Where the script writes its decision: inside `.git`, so it is never part of a diff.
const OUTPUT: &str = ".git/ci-output";

/// A scratch repository whose `HEAD` is a merge commit, as GitHub makes for a pull request: its
/// first parent the base (`base` written and committed on `main`), its second the pull request
/// (`change` run on a branch, then committed).
fn merge_commit(base: &[&str], change: impl FnOnce(&ScratchRepo)) -> ScratchRepo {
    let scratch = ScratchRepo::new();
    for path in base {
        scratch.write(path, "base\n");
    }
    scratch.git(&["add", "-A"]);
    scratch.git(&["commit", "-q", "-m", "base"]);
    scratch.git(&["switch", "-q", "-c", "pull"]);
    change(&scratch);
    scratch.git(&["add", "-A"]);
    scratch.git(&["commit", "-q", "-m", "pull"]);
    scratch.git(&["switch", "-q", "main"]);
    scratch.git(&["merge", "-q", "--no-ff", "-m", "merge", "pull"]);
    scratch
}

/// Runs the script in `scratch` for `event`: whether it succeeded, what it printed, and the
/// output file.
fn changes(scratch: &ScratchRepo, event: &str) -> (bool, String, String) {
    let (ok, printed) = scratch.run(&script(CHANGES_SCRIPT), &[event, OUTPUT]);
    let written = std::fs::read_to_string(scratch.path().join(OUTPUT)).unwrap_or_default();
    (ok, printed, written)
}

fn decided(code: bool, deps: bool) -> String {
    format!("code={code}\ndeps={deps}\n")
}

/// A named change to a pull request branch, and the decision it must get.
type Case = (&'static str, Box<dyn FnOnce(&ScratchRepo)>, String);

/// Each change, the decision a pull request with it gets.
#[test]
fn a_pull_request_skips_only_what_it_cannot_affect() {
    let base = ["src/lib.rs", "docs/a.md", "Cargo.toml", "crate/Cargo.toml"];
    let cases: [Case; 12] = [
        (
            "documentation only",
            Box::new(|repo: &ScratchRepo| {
                repo.write("docs/a.md", "changed\n");
                repo.write("README.md", "new\n");
                repo.write(".agents/skills/x/SKILL.md", "new\n");
                repo.write("zensical.toml", "new\n");
                repo.write("tools/docs/uv.lock", "new\n");
            }),
            decided(false, false),
        ),
        (
            "documentation and one source file",
            Box::new(|repo: &ScratchRepo| {
                repo.write("docs/a.md", "changed\n");
                repo.write("src/lib.rs", "changed\n");
            }),
            decided(true, false),
        ),
        (
            "a source file moved into docs/",
            Box::new(|repo: &ScratchRepo| repo.git(&["mv", "src/lib.rs", "docs/lib.rs"])),
            decided(true, false),
        ),
        (
            "a documentation file deleted",
            Box::new(|repo: &ScratchRepo| repo.git(&["rm", "-q", "docs/a.md"])),
            decided(false, false),
        ),
        (
            "a documentation path holding a newline and a source-like line",
            Box::new(|repo: &ScratchRepo| repo.write("docs/a b\nsrc.rs", "new\n")),
            decided(false, false),
        ),
        (
            "the lock file only",
            Box::new(|repo: &ScratchRepo| repo.write("Cargo.lock", "new\n")),
            decided(true, true),
        ),
        (
            "a member's manifest",
            Box::new(|repo: &ScratchRepo| repo.write("crate/Cargo.toml", "changed\n")),
            decided(true, true),
        ),
        (
            "the Makefile only, which can change make rust-deny's arguments",
            Box::new(|repo: &ScratchRepo| repo.write("Makefile", "new\n")),
            decided(true, true),
        ),
        (
            "the CI workflow",
            Box::new(|repo: &ScratchRepo| repo.write(".github/workflows/ci.yaml", "new\n")),
            decided(true, true),
        ),
        (
            "a path the script does not know, which runs every check",
            Box::new(|repo: &ScratchRepo| repo.write("unknown/file", "new\n")),
            decided(true, true),
        ),
        (
            "the make-common bootstrap, which make runs before rust-deny exists",
            Box::new(|repo: &ScratchRepo| repo.write("scripts/bootstrap-mk-common.sh", "new\n")),
            decided(true, true),
        ),
        (
            "known code that is no input of make rust-deny",
            Box::new(|repo: &ScratchRepo| {
                repo.write("scripts/image-test.sh", "new\n");
                repo.write("deployments/docker/Dockerfile", "new\n");
                repo.write(".github/workflows/integration.yaml", "new\n");
                repo.write("testenv/src/lib.rs", "new\n");
            }),
            decided(true, false),
        ),
    ];
    for (name, change, expected) in cases {
        let scratch = merge_commit(&base, change);
        let (ok, printed, written) = changes(&scratch, "pull_request");
        assert!(ok, "{name}: {printed}");
        assert_eq!(written, expected, "{name}: {printed}");
    }
}

/// A push or a dispatch checks everything but the advisories, without reading git.
#[test]
fn a_push_checks_everything_but_the_advisories() {
    let scratch = ScratchRepo::new();
    for event in ["push", "workflow_dispatch"] {
        std::fs::write(scratch.path().join(OUTPUT), "").unwrap_or_else(|error| panic!("{error}"));
        let (ok, printed, written) = changes(&scratch, event);
        assert!(ok, "{event}: {printed}");
        assert_eq!(written, decided(true, false), "{event}");
    }
}

/// What the script cannot judge runs every check: the fallback goes through the output file like
/// any decision, with its warning on stdout only, earlier lines of the file kept, and success.
#[test]
fn what_cannot_be_judged_checks_everything() {
    // HEAD is no merge commit.
    let plain = ScratchRepo::new();
    plain.write("docs/a.md", "a\n");
    plain.git(&["add", "-A"]);
    plain.git(&["commit", "-q", "-m", "one"]);
    plain.write("docs/a.md", "b\n");
    plain.git(&["commit", "-q", "-am", "two"]);
    std::fs::write(plain.path().join(OUTPUT), "earlier=1\n")
        .unwrap_or_else(|error| panic!("{error}"));
    let (ok, printed, written) = changes(&plain, "pull_request");
    assert!(ok, "{printed}");
    assert_eq!(written, format!("earlier=1\n{}", decided(true, true)));
    assert!(printed.contains("::warning"), "{printed}");
    assert!(!written.contains("::"), "{written}");

    // A merge commit that changes nothing.
    let empty = merge_commit(&["docs/a.md"], |repo| {
        repo.write("docs/b.md", "added, then removed\n");
        repo.git(&["add", "-A"]);
        repo.git(&["commit", "-q", "-m", "add"]);
        repo.git(&["rm", "-q", "docs/b.md"]);
    });
    let (ok, printed, written) = changes(&empty, "pull_request");
    assert!(ok, "{printed}");
    assert_eq!(written, decided(true, true), "{printed}");

    // A shallow clone of a documentation-only merge commit: its parents are not there.
    let source = merge_commit(&["docs/a.md"], |repo| repo.write("docs/a.md", "changed\n"));
    let url = format!("file://{}", source.path().display());
    source.git(&["clone", "-q", "--depth=1", &url, "shallow"]);
    let shallow = source.path().join("shallow");
    let output = shallow.join(".git/ci-output");
    let ran = isolated(&script(CHANGES_SCRIPT), &shallow)
        .args(["pull_request", &output.display().to_string()])
        .output()
        .unwrap_or_else(|error| panic!("run {CHANGES_SCRIPT}: {error}"));
    let printed = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success(), "{printed}");
    assert_eq!(
        std::fs::read_to_string(&output).unwrap_or_default(),
        decided(true, true),
        "{printed}"
    );
    assert!(printed.contains("::warning"), "{printed}");
}

#[expect(
    clippy::disallowed_methods,
    reason = "the meta-test runs the CI scripts it checks"
)]
fn isolated(program: &Path, directory: &Path) -> Command {
    let mut command = Command::new(program);
    command.current_dir(directory);
    testenv_core::gitenv::isolate(&mut command);
    command
}

// --- scripts/ci-result.sh ----------------------------------------------------------------------

/// The needs context of a run: every job successful, but those in `results`.
fn needs(results: &[(&str, &str)]) -> String {
    let jobs = [
        "pre-commit-all",
        "conventional-commits",
        "changes",
        "rust",
        "image",
        "audit",
    ];
    let entries: Vec<String> = jobs
        .iter()
        .map(|job| {
            let result = results
                .iter()
                .find(|(name, _)| name == job)
                .map_or("success", |(_, result)| *result);
            format!(r#""{job}":{{"result":"{result}","outputs":{{}}}}"#)
        })
        .collect();
    format!("{{{}}}", entries.join(","))
}

/// Whether ci-result passes a run of `event` with these `needs` and the changes job's `code`
/// and `deps`.
fn result(needs: &str, event: &str, code: &str, deps: &str) -> bool {
    let root = meta::repo().root().to_path_buf();
    isolated(&script(RESULT_SCRIPT), &root)
        .env("NEEDS", needs)
        .env("EVENT", event)
        .env("CODE", code)
        .env("DEPS", deps)
        .output()
        .unwrap_or_else(|error| panic!("run {RESULT_SCRIPT}: {error}"))
        .status
        .success()
}

#[test]
fn ci_result_allows_only_the_skips_that_were_asked_for() {
    let skipped_code = needs(&[("rust", "skipped"), ("image", "skipped")]);
    let pr_skips = needs(&[("conventional-commits", "skipped")]);
    let cases: [(&str, String, &str, &str, bool); 14] = [
        ("all succeeded", needs(&[]), "pull_request", "true", true),
        (
            "documentation-only skips",
            skipped_code.clone(),
            "pull_request",
            "false",
            true,
        ),
        (
            "the skips with code=true",
            skipped_code.clone(),
            "pull_request",
            "true",
            false,
        ),
        (
            "the skips with no decision",
            skipped_code.clone(),
            "pull_request",
            "",
            false,
        ),
        (
            "the skips with FALSE",
            skipped_code.clone(),
            "pull_request",
            "FALSE",
            false,
        ),
        ("the skips on a push", skipped_code, "push", "false", false),
        (
            "a failure",
            needs(&[("rust", "failure")]),
            "pull_request",
            "true",
            false,
        ),
        (
            "a cancellation",
            needs(&[("image", "cancelled")]),
            "pull_request",
            "true",
            false,
        ),
        (
            "changes failed",
            needs(&[("changes", "failure")]),
            "pull_request",
            "",
            false,
        ),
        (
            "changes failed, its dependents skipped",
            needs(&[
                ("changes", "failure"),
                ("rust", "skipped"),
                ("image", "skipped"),
            ]),
            "pull_request",
            "",
            false,
        ),
        (
            "changes skipped",
            needs(&[("changes", "skipped")]),
            "pull_request",
            "false",
            false,
        ),
        (
            "conventional-commits skipped on a push",
            pr_skips.clone(),
            "push",
            "true",
            true,
        ),
        (
            "conventional-commits skipped on a pull request",
            pr_skips,
            "pull_request",
            "true",
            false,
        ),
        ("no needs at all", "{}".to_owned(), "push", "true", false),
    ];
    for (name, needs, event, code, passes) in cases {
        assert_eq!(result(&needs, event, code, "true"), passes, "{name}");
    }
}

/// The audit skips only on an explicit, lowercase deps=false, on any event.
#[test]
fn ci_result_allows_the_audit_skip_only_on_deps_false() {
    let skipped = needs(&[("audit", "skipped")]);
    let cases = [
        ("a push", "push", "false", true),
        (
            "a pull request with no dependency input",
            "pull_request",
            "false",
            true,
        ),
        ("deps=true", "pull_request", "true", false),
        ("no decision", "pull_request", "", false),
        ("FALSE", "push", "FALSE", false),
    ];
    for (name, event, deps, passes) in cases {
        assert_eq!(result(&skipped, event, "true", deps), passes, "{name}");
    }
    let failed = needs(&[("audit", "failure")]);
    assert!(
        !result(&failed, "pull_request", "true", "true"),
        "a failed audit"
    );
}

// --- the wiring --------------------------------------------------------------------------------

fn text(value: Option<&Value>) -> String {
    value.map(yaml::scalar_text).unwrap_or_default()
}

fn steps(job: &Value) -> Vec<Value> {
    job.get("steps")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// The checkout a changes decision needs: both parents of the merge commit, no credentials.
fn checkout_problems(file: &str, job: &str, steps: &[Value]) -> Vec<Problem> {
    let Some(checkout) = steps.first() else {
        return vec![Problem::at(file, format!("{job} has no steps"))];
    };
    let with = checkout.get("with");
    let mut problems = Vec::new();
    if !text(checkout.get("uses")).starts_with("actions/checkout@")
        || text(with.and_then(|inputs| inputs.get("fetch-depth"))) != "2"
        || text(with.and_then(|inputs| inputs.get("persist-credentials"))) != "false"
    {
        problems.push(Problem::at(
            file,
            format!("{job}'s first step is not a checkout with fetch-depth 2 and no credentials"),
        ));
    }
    problems
}

/// Every problem of the wiring in these two workflow texts.
fn wiring_problems(ci_text: &str, integration_text: &str) -> Vec<Problem> {
    let ci = match yaml::parse(CI_WORKFLOW, ci_text) {
        Ok(document) => document,
        Err(problem) => return vec![problem],
    };
    let integration = match yaml::parse(INTEGRATION_WORKFLOW, integration_text) {
        Ok(document) => document,
        Err(problem) => return vec![problem],
    };
    let mut problems = Vec::new();
    let job = |document: &Value, name: &str| {
        document
            .get("jobs")
            .and_then(|jobs| jobs.get(name))
            .cloned()
    };

    // ci.yaml: the changes job, its outputs, and the jobs that read them.
    match job(&ci, "changes") {
        None => problems.push(Problem::at(CI_WORKFLOW, "has no changes job")),
        Some(changes) => {
            let steps = steps(&changes);
            problems.extend(checkout_problems(CI_WORKFLOW, "changes", &steps));
            if !steps.iter().any(|step| {
                text(step.get("id")) == "changes" && text(step.get("run")) == CHANGES_RUN
            }) {
                problems.push(Problem::at(
                    CI_WORKFLOW,
                    format!("changes has no step with id changes running {CHANGES_RUN}"),
                ));
            }
            for output in ["code", "deps"] {
                let expected = format!("${{{{ steps.changes.outputs.{output} }}}}");
                if text(
                    changes
                        .get("outputs")
                        .and_then(|outputs| outputs.get(output)),
                ) != expected
                {
                    problems.push(Problem::at(
                        CI_WORKFLOW,
                        format!("changes does not declare its {output} output as {expected}"),
                    ));
                }
            }
        }
    }
    match job(&ci, "audit") {
        None => problems.push(Problem::at(CI_WORKFLOW, "has no audit job")),
        Some(audit) => {
            if text(audit.get("needs")) != "changes" || text(audit.get("if")) != AUDIT_IF {
                problems.push(Problem::at(
                    CI_WORKFLOW,
                    format!("audit does not need changes with if: {AUDIT_IF}"),
                ));
            }
            if !steps(&audit)
                .iter()
                .any(|step| text(step.get("run")) == "make rust-deny")
            {
                problems.push(Problem::at(
                    CI_WORKFLOW,
                    "audit does not run make rust-deny",
                ));
            }
        }
    }
    for name in CODE_JOBS {
        let Some(gated) = job(&ci, name) else {
            problems.push(Problem::at(CI_WORKFLOW, format!("has no {name} job")));
            continue;
        };
        if text(gated.get("needs")) != "changes" || text(gated.get("if")) != JOB_IF {
            problems.push(Problem::at(
                CI_WORKFLOW,
                format!("{name} does not need changes with if: {JOB_IF}"),
            ));
        }
    }
    problems.extend(result_job_problems(&ci));
    problems.extend(
        CiGates {
            result_job: "ci-result",
            pre_commit_job: "pre-commit-all",
            annotate_only: &ANNOTATE_ONLY,
            skipped_hook_runners: &[],
        }
        .result_problems(&yaml::jobs(&ci)),
    );

    problems.extend(integration_problems(&integration));
    problems.extend(writer_problems([
        (CI_WORKFLOW, &ci),
        (INTEGRATION_WORKFLOW, &integration),
    ]));
    problems
}

/// ci.yaml's ci-result: it checks out, then runs ci-result.sh with the run's event and the
/// changes job's decision.
fn result_job_problems(ci: &Value) -> Vec<Problem> {
    let mut problems = Vec::new();
    let job = |document: &Value, name: &str| {
        document
            .get("jobs")
            .and_then(|jobs| jobs.get(name))
            .cloned()
    };
    match job(ci, "ci-result") {
        None => problems.push(Problem::at(CI_WORKFLOW, "has no ci-result job")),
        Some(result) => {
            let steps = steps(&result);
            let checkout = steps
                .iter()
                .position(|step| text(step.get("uses")).starts_with("actions/checkout@"));
            let run = steps
                .iter()
                .position(|step| text(step.get("run")) == RESULT_SCRIPT);
            if !matches!((checkout, run), (Some(checkout_at), Some(run_at)) if checkout_at < run_at)
            {
                problems.push(Problem::at(
                    CI_WORKFLOW,
                    format!("ci-result does not check out before running {RESULT_SCRIPT}"),
                ));
            }
            let env = run.and_then(|index| steps[index].get("env"));
            for (name, expected) in [
                ("CODE", "${{ needs.changes.outputs.code }}"),
                ("EVENT", "${{ github.event_name }}"),
                ("DEPS", "${{ needs.changes.outputs.deps }}"),
            ] {
                if text(env.and_then(|vars| vars.get(name))) != expected {
                    problems.push(Problem::at(
                        CI_WORKFLOW,
                        format!("ci-result does not pass {name} as {expected}"),
                    ));
                }
            }
        }
    }
    problems
}

/// integration.yaml: one job that always runs, its steps gated after the decision.
fn integration_problems(integration: &Value) -> Vec<Problem> {
    let mut problems = Vec::new();
    let job = |document: &Value, name: &str| {
        document
            .get("jobs")
            .and_then(|jobs| jobs.get(name))
            .cloned()
    };
    match job(integration, "integration") {
        None => problems.push(Problem::at(INTEGRATION_WORKFLOW, "has no integration job")),
        Some(suite) => {
            if suite.get("if").is_some() || suite.get("needs").is_some() {
                problems.push(Problem::at(
                    INTEGRATION_WORKFLOW,
                    "integration has an if or a needs: the required check must always run",
                ));
            }
            let steps = steps(&suite);
            problems.extend(checkout_problems(
                INTEGRATION_WORKFLOW,
                "integration",
                &steps,
            ));
            match steps
                .iter()
                .position(|step| text(step.get("id")) == "changes")
            {
                Some(at) if text(steps[at].get("run")) == CHANGES_RUN => {
                    let after = &steps[at + 1..];
                    let notices = after
                        .iter()
                        .filter(|step| text(step.get("if")) == SKIP_IF)
                        .count();
                    let gated = after
                        .iter()
                        .filter(|step| text(step.get("if")) == SUITE_IF)
                        .count();
                    if notices != 1 || notices + gated != after.len() || gated == 0 {
                        problems.push(Problem::at(
                            INTEGRATION_WORKFLOW,
                            format!(
                                "every step after changes must run if: {SUITE_IF}, but one \
                                 notice, if: {SKIP_IF}"
                            ),
                        ));
                    }
                }
                _ => problems.push(Problem::at(
                    INTEGRATION_WORKFLOW,
                    format!("integration has no step with id changes running {CHANGES_RUN}"),
                )),
            }
        }
    }

    problems
}

/// No step but ci-changes.sh writes code or deps: every step's whole run block is read, so a
/// write spread over several lines is found too.
fn writer_problems(documents: [(&str, &Value); 2]) -> Vec<Problem> {
    let mut problems = Vec::new();
    for (file, document) in documents {
        for (job, steps) in yaml::jobs(document)
            .into_iter()
            .map(|(name, job)| (name, job.steps))
        {
            for step in steps {
                let run = text(step.get("run"));
                if run.contains("GITHUB_OUTPUT") && (run.contains("code=") || run.contains("deps="))
                {
                    problems.push(Problem::at(
                        file,
                        format!(
                            "a step of {job} writes code= or deps= to GITHUB_OUTPUT: only \
                             ci-changes.sh may"
                        ),
                    ));
                }
            }
        }
    }
    problems
}

#[test]
fn the_workflows_skip_only_on_the_decision() {
    let repo = meta::repo();
    let problems = wiring_problems(&repo.read(CI_WORKFLOW), &repo.read(INTEGRATION_WORKFLOW));
    assert!(problems.is_empty(), "{}", report(&problems));
}

/// Each alteration of the real workflows that would let a check pass on nothing is found.
#[test]
fn the_wiring_controls_fail() {
    let repo = meta::repo();
    let ci = repo.read(CI_WORKFLOW);
    let integration = repo.read(INTEGRATION_WORKFLOW);
    let ci_cases: [(&str, String); 12] = [
        (
            "an audit that runs no advisories",
            ci.replace("        run: make rust-deny\n", "        run: make rust-deny-offline\n"),
        ),
        (
            "a changes job that does not run the decision",
            ci.replacen(CHANGES_RUN, "true", 1),
        ),
        (
            "an audit condition that skips on no decision",
            ci.replace(AUDIT_IF, "needs.changes.outputs.deps == 'true'"),
        ),
        (
            "ci-result without DEPS",
            ci.replace("          DEPS: ${{ needs.changes.outputs.deps }}\n", ""),
        ),
        ("a job condition that skips on no decision", ci.replace(JOB_IF, "needs.changes.outputs.code == 'true'")),
        ("an undeclared output", ci.replace("      deps: ${{ steps.changes.outputs.deps }}\n", "")),
        ("a shallow checkout", ci.replacen("          fetch-depth: 2\n", "", 1)),
        ("ci-result without a checkout", ci.replace(
            "    steps:\n      - name: Checkout\n        uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1\n        with:\n          persist-credentials: false\n\n      - name: Check the needed jobs",
            "    steps:\n      - name: Check the needed jobs",
        )),
        ("ci-result not needing changes", ci.replace("      - changes\n      - rust\n", "      - rust\n")),
        (
            "a hardcoded EVENT",
            ci.replace(
                "          EVENT: ${{ github.event_name }}\n          CODE:",
                "          EVENT: pull_request\n          CODE:",
            ),
        ),
        (
            "a writer of code over two lines",
            ci.replace(
                "        run: scripts/ci-result.sh",
                "        run: scripts/ci-result.sh\n      - run: |\n          { echo code=false; } \\\n            >>\"${GITHUB_OUTPUT}\"",
            ),
        ),
        ("another writer of code", ci.replace(
            "        run: scripts/ci-result.sh",
            "        run: scripts/ci-result.sh\n      - run: echo code=false >>\"${GITHUB_OUTPUT}\"",
        )),
    ];
    for (name, altered) in ci_cases {
        assert_ne!(altered, ci, "{name}: the alteration did not apply");
        assert!(
            !wiring_problems(&altered, &integration).is_empty(),
            "{name}"
        );
    }
    let integration_cases: [(&str, String); 4] = [
        (
            "a changes step that does not run the decision",
            integration.replacen(CHANGES_RUN, "true", 1),
        ),
        (
            "a suite step that skips on no decision",
            integration.replacen(SUITE_IF, "steps.changes.outputs.code == 'true'", 1),
        ),
        (
            "an ungated suite step",
            integration.replacen(&format!("        if: {SUITE_IF}\n"), "", 1),
        ),
        (
            "a job condition",
            integration.replace(
                "  integration:\n",
                "  integration:\n    if: github.event_name == 'push'\n",
            ),
        ),
    ];
    for (name, altered) in integration_cases {
        assert_ne!(altered, integration, "{name}: the alteration did not apply");
        assert!(!wiring_problems(&ci, &altered).is_empty(), "{name}");
    }
}
