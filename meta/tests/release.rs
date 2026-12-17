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

//! What keeps the release's write access away from a build: `release.yaml` compiles the binaries in a
//! job that can write nothing and holds no secret, and the one job that publishes runs no build of
//! its own. A build runs the dependencies' build scripts and procedural macros, so whatever they
//! carry would otherwise hold the release's token, its OIDC identity and its registry login.
//!
//! The rules read the parsed workflow, and each has a negative control on an altered copy of the
//! real file. The step that assembles the binaries is run as it is written, in every state a fresh
//! release or a recovery can leave it.

use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use repo_meta::scratch::ScratchRepo;
use repo_meta::yaml::{self, Value};

const RELEASE_WORKFLOW: &str = ".github/workflows/release.yaml";
/// The job that compiles the binaries.
const BUILD: &str = "build";
/// What it compiles them with.
const BUILD_COMMAND: &str = "make rust-release-binaries ";
/// The job that publishes.
const PUBLISHER: &str = "release";
/// The jobs the publisher's condition requires the success of.
const GATES: &[&str] = &["guard", "ci-green"];
/// The job a dispatch skips, which fails the implicit `success()` of every job after it.
const SKIPPED_ON_DISPATCH: &str = "dependabot";
const BINARY: &str = "swarm-scheduler-exporter";
const ARCHES: [&str; 2] = ["amd64", "arm64"];

/// The steps the rules read by name.
const DOWNLOAD: &str = "Download the built binaries";
const ASSEMBLE: &str = "Assemble the release binaries";
const TAG_GATE: &str = "Gate the tag";

/// A compiler or a build tool as a whole word, a path before it included: what a shell line of a
/// privileged job may not hold.
const BUILD_TOOL: &str = r"(?:^|[^\w.-])((?:cargo(?:-\w+)*|rustc|cross|zig|make|npm|npx|pnpm|yarn)|docker\s+(?:buildx\s+|compose\s+)?(?:build|bake))(?:$|[^\w-])";
/// The text of a privileged job that names a build tool and runs none.
const BUILD_TOOL_TEXT: &[&str] = &["zig and cargo-zigbuild as the repository pins them"];
/// The actions a build needs and a publisher does not.
const BUILD_ACTIONS: &[&str] = &[
    "/setup-zigbuild@",
    "swatinem/rust-cache@",
    "actions/cache@",
    "actions/cache/",
    "actions/setup-node@",
    "actions/setup-go@",
    "dtolnay/rust-toolchain@",
];
/// The actions that restore from the Actions cache unless an input turns it off, with that input. A
/// job that runs third-party code can write the cache, so a privileged job restores nothing.
const DEFAULT_CACHES: &[(&str, &str)] = &[
    ("docker/setup-qemu-action@", "cache-image"),
    ("docker/setup-buildx-action@", "cache-binary"),
];
/// The inputs that turn a cache on.
const CACHE_INPUTS: &[&str] = &["cache", "cache-from", "cache-to"];

/// An edit of the parsed workflow, or of one of its jobs.
type Edit<'edit> = &'edit dyn Fn(&mut Value);
/// A change of the files the assembling step finds.
type Tamper<'tamper> = &'tamper dyn Fn(&ScratchRepo);

fn release() -> Value {
    yaml::parse(RELEASE_WORKFLOW, &meta::repo().read(RELEASE_WORKFLOW))
        .unwrap_or_else(|problem| panic!("{problem}"))
}

fn steps(job: &Value) -> &[Value] {
    job["steps"].as_array().map_or(&[], Vec::as_slice)
}

fn name_of(step: &Value) -> &str {
    step["name"].as_str().unwrap_or("a step with no name")
}

/// Where the step `name` is in the job `job` of `workflow`.
fn position(workflow: &Value, job: &str, name: &str) -> usize {
    steps(&workflow["jobs"][job])
        .iter()
        .position(|step| name_of(step) == name)
        .unwrap_or_else(|| panic!("the {job} job has no step {name:?}"))
}

/// Whether `job` of `workflow` holds anything worth stealing: a token that can write or mint an
/// identity (its own permissions, else the workflow's, else a default that may be either), an
/// environment, or a secret.
fn privileged(workflow: &Value, job: &Value) -> bool {
    let permissions = match (&job["permissions"], &workflow["permissions"]) {
        (Value::Null, inherited) => inherited,
        (own, _) => own,
    };
    let writes = match permissions {
        Value::Object(scopes) => scopes.values().any(|access| access == "write"),
        Value::String(all) => all != "read-all",
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => true,
    };
    writes || !job["environment"].is_null() || holds_a_secret(workflow, job)
}

/// Whether a secret reaches `job` of `workflow`: one its own text or the workflow's `env` names, or
/// the ones it passes to a reusable workflow. The read-only token a step gets by itself is none.
fn holds_a_secret(workflow: &Value, job: &Value) -> bool {
    !job["secrets"].is_null() || names_secrets(job) || names_secrets(&workflow["env"])
}

/// Whether an expression anywhere in `node` reads the `secrets` context, whole or in part; GitHub
/// ignores the case of a context's name.
fn names_secrets(node: &Value) -> bool {
    match node {
        Value::Object(map) => map.values().any(names_secrets),
        Value::Array(items) => items.iter().any(names_secrets),
        Value::String(text) => {
            repo_meta::pattern(r"(?is)\$\{\{(?:[^}]|\}[^}])*?\bsecrets\b").is_match(text)
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
    }
}

/// Every build step in a privileged job of `workflow`: a shell line that names a build tool, an
/// action only a build needs, an image build of any target but the one that COPYs the binaries, or
/// a cache, which would hand it what another job's build wrote.
fn build_step_problems(workflow: &Value) -> Vec<String> {
    let tool = repo_meta::pattern(BUILD_TOOL);
    let mut problems = Vec::new();
    for (job_name, job) in workflow["jobs"].as_object().into_iter().flatten() {
        if !privileged(workflow, job) {
            continue;
        }
        for step in steps(job) {
            let at = format!("the privileged {job_name} job's step {:?}", name_of(step));
            let script = step["run"].as_str().unwrap_or_default();
            for line in script
                .lines()
                .filter(|line| !line.trim_start().starts_with('#'))
            {
                let code = BUILD_TOOL_TEXT
                    .iter()
                    .fold(line.to_owned(), |code, text| code.replace(text, ""));
                if let Some(found) = tool.captures(&code) {
                    problems.push(format!("{at} runs {}", &found[1]));
                }
            }
            let uses = step["uses"].as_str().unwrap_or_default().to_lowercase();
            if BUILD_ACTIONS.iter().any(|action| {
                uses.starts_with(action) || (action.starts_with('/') && uses.contains(action))
            }) {
                problems.push(format!("{at} uses {uses}"));
            }
            if uses.starts_with("docker/build-push-action@")
                && step["with"]["target"].as_str() != Some("prebuilt")
            {
                problems.push(format!(
                    "{at} builds the image target {}, want prebuilt, which compiles nothing",
                    step["with"]["target"]
                ));
            }
            for (action, input) in DEFAULT_CACHES {
                if uses.starts_with(action) && yaml::scalar_text(&step["with"][input]) != "false" {
                    problems.push(format!("{at} does not set {input}: false"));
                }
            }
            for input in CACHE_INPUTS {
                let value = &step["with"][input];
                if !value.is_null() && yaml::scalar_text(value) != "false" {
                    problems.push(format!("{at} sets {input}"));
                }
            }
        }
    }
    problems
}

/// What is wrong with the job that compiles the binaries: it may read the contents and nothing
/// else, holds no environment, secret or registry login, leaves no token in its checkout, and its
/// only cache is the release's own.
fn build_job_problems(workflow: &Value) -> Vec<String> {
    let job = &workflow["jobs"][BUILD];
    let mut problems = Vec::new();
    let permissions: BTreeMap<&str, &str> = job["permissions"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(scope, access)| (scope.as_str(), access.as_str().unwrap_or_default()))
        .collect();
    if permissions != BTreeMap::from([("contents", "read")]) {
        problems.push(format!("{BUILD} has permissions {permissions:?}"));
    }
    if !job["environment"].is_null() {
        problems.push(format!("{BUILD} runs in an environment"));
    }
    if holds_a_secret(workflow, job) {
        problems.push(format!("{BUILD} holds a secret"));
    }
    let mut compiles = false;
    for step in steps(job) {
        let uses = step["uses"].as_str().unwrap_or_default().to_lowercase();
        let script = step["run"].as_str().unwrap_or_default();
        compiles |= script.contains(BUILD_COMMAND);
        if uses.starts_with("docker/login-action@") || script.contains("docker login") {
            problems.push(format!("{BUILD} logs in to a registry"));
        }
        if uses.starts_with("actions/checkout@")
            && step["with"]["persist-credentials"] != Value::Bool(false)
        {
            problems.push(format!("{BUILD} keeps its token in the checkout"));
        }
        if uses.starts_with("actions/cache")
            || (uses.starts_with("swatinem/rust-cache@")
                && (step["with"]["prefix-key"] != "release"
                    || !step["with"]["shared-key"].is_null()))
        {
            problems.push(format!(
                "{BUILD} uses a cache that is not the release's own"
            ));
        }
    }
    if !compiles {
        problems.push(format!("{BUILD} does not run {BUILD_COMMAND}"));
    }
    problems
}

/// The parts of the GitHub expression `condition` (its `${{ }}` wrapper removed) joined by
/// `operator` outside parentheses and quotes.
fn top_level<'condition>(condition: &'condition str, operator: &str) -> Vec<&'condition str> {
    let expression = condition.trim();
    let expression = expression
        .strip_prefix("${{")
        .and_then(|inner| inner.strip_suffix("}}"))
        .unwrap_or(expression);
    let mut parts = Vec::new();
    let (mut depth, mut quoted, mut start) = (0_i32, false, 0);
    for (at, character) in expression.char_indices() {
        match character {
            '\'' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth -= 1,
            _ if !quoted && depth == 0 && expression[at..].starts_with(operator) && at >= start => {
                parts.push(expression[start..at].trim());
                start = at + operator.len();
            }
            _ => {}
        }
    }
    parts.push(expression[start..].trim());
    parts
}

/// The terms `condition` requires all of: none when a top-level `||` lets it pass without them.
fn required(condition: &str) -> Vec<&str> {
    if top_level(condition, "||").len() > 1 {
        return Vec::new();
    }
    top_level(condition, "&&")
}

/// What is wrong with the conditions: every job after the one a dispatch skips writes its own
/// instead of the implicit `success()`; the publisher requires its gates and waits for the build
/// without requiring its success, which a recovery that rebuilds nothing does not need; and it
/// downloads only from a build that succeeded, by the attempt that ran it.
fn condition_problems(workflow: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    let jobs = yaml::jobs(workflow);
    let mut skipped = BTreeSet::from([SKIPPED_ON_DISPATCH.to_owned()]);
    loop {
        let before = skipped.len();
        for (name, job) in &jobs {
            if job.needs.iter().any(|need| skipped.contains(need)) {
                skipped.insert(name.clone());
            }
        }
        if skipped.len() == before {
            break;
        }
    }
    skipped.remove(SKIPPED_ON_DISPATCH);
    for name in &skipped {
        let condition = workflow["jobs"][name]["if"].as_str().unwrap_or_default();
        let terms = required(condition);
        if !terms.contains(&"always()") && !terms.contains(&"!cancelled()") {
            problems.push(format!(
                "{name} is skipped on a dispatch: if: {condition:?}"
            ));
        }
    }

    let publisher = &workflow["jobs"][PUBLISHER];
    let condition = publisher["if"].as_str().unwrap_or_default();
    let needs = jobs.get(PUBLISHER).map_or(&[][..], |job| &job.needs);
    for gate in GATES {
        if !needs.iter().any(|need| need == gate)
            || !required(condition).contains(&format!("needs.{gate}.result == 'success'").as_str())
        {
            problems.push(format!(
                "{PUBLISHER} does not require the success of {gate}"
            ));
        }
    }
    if !needs.iter().any(|need| need == BUILD) {
        problems.push(format!("{PUBLISHER} does not wait for {BUILD}"));
    }
    if condition.contains(&format!("needs.{BUILD}.")) {
        problems.push(format!(
            "{PUBLISHER} depends on the result of {BUILD}, which a recovery that rebuilds nothing \
             must survive"
        ));
    }
    let download = &steps(publisher)[position(workflow, PUBLISHER, DOWNLOAD)];
    let terms = required(download["if"].as_str().unwrap_or_default());
    if !terms.contains(&format!("needs.{BUILD}.result == 'success'").as_str()) {
        problems.push(format!(
            "{DOWNLOAD:?} takes the artifact of a build that failed"
        ));
    }
    if !download["with"]["name"]
        .as_str()
        .is_some_and(|name| name.ends_with(&format!("-${{{{ needs.{BUILD}.outputs.attempt }}}}")))
    {
        problems.push(format!("{DOWNLOAD:?} may take another attempt's artifact"));
    }
    problems
}

/// Whether `step` changes anything outside the run.
fn publishes(step: &Value) -> bool {
    let script = step["run"].as_str().unwrap_or_default();
    step["uses"]
        .as_str()
        .is_some_and(|uses| uses.starts_with("actions/attest"))
        || [
            "push origin",
            "cosign sign",
            "imagetools create",
            "gh release create",
            "\"docker://$LOCAL_IMAGE@$DIGEST\" \"docker://$IMAGE_REPO@$DIGEST\"",
        ]
        .iter()
        .any(|command| script.contains(command))
}

/// What is wrong with the publisher's last checks: the wait for the audit, which nothing may skip,
/// comes first, then the look at the remote's tags, then the first step that publishes.
fn order_problems(workflow: &Value) -> Vec<String> {
    let publisher = steps(&workflow["jobs"][PUBLISHER]);
    let find = |what: &str, wanted: &dyn Fn(&Value) -> bool| {
        publisher
            .iter()
            .position(wanted)
            .unwrap_or_else(|| panic!("the {PUBLISHER} job has no step that {what}"))
    };
    let audit = find("waits for the audit", &|step| {
        step["uses"]
            .as_str()
            .is_some_and(|uses| uses.contains("/require-job-success@"))
            && step["with"]["job"] == "audit"
    });
    let gate = position(workflow, PUBLISHER, TAG_GATE);
    let first = find("publishes", &publishes);
    let mut problems = Vec::new();
    for tolerance in ["if", "continue-on-error"] {
        if !publisher[audit][tolerance].is_null() {
            problems.push(format!("the wait for the audit has {tolerance}"));
        }
    }
    if gate < audit {
        problems.push("the remote's tags are read before the wait for the audit".to_owned());
    }
    if first < gate.max(audit) {
        problems.push(format!(
            "{:?} publishes before the last checks",
            name_of(&publisher[first])
        ));
    }
    problems
}

#[test]
fn no_privileged_job_builds() {
    let workflow = release();
    assert!(
        privileged(&workflow, &workflow["jobs"][PUBLISHER]),
        "the {PUBLISHER} job is not read as privileged; the scan would check nothing"
    );
    assert!(
        !privileged(&workflow, &workflow["jobs"][BUILD]),
        "the {BUILD} job is privileged"
    );
    let problems = build_step_problems(&workflow);
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The negative control: each way to build in the publisher, added to the real workflow, is one
/// problem.
#[test]
fn a_build_step_in_the_publisher_is_refused() {
    let run = |script: &str| Value::from_iter([("run", script)]);
    let uses = |action: &str| Value::from_iter([("uses", action)]);
    let configured = |action: &str, input: &str, value: Value| {
        Value::from_iter([
            ("uses", action.into()),
            ("with", Value::from_iter([(input, value)])),
        ])
    };
    let with = |input: &str, value| configured("docker/setup-qemu-action@0", input, value);
    let with_any = |input: &str, value| configured("owner/action@0", input, value);
    for (step, want) in [
        (run("make rust-release-checksums"), "runs make"),
        (run("set -e\nif true; then make -C . x; fi"), "runs make"),
        (run("/usr/bin/make all"), "runs make"),
        (
            run("CARGO_TERM_COLOR=never cargo build --release"),
            "runs cargo",
        ),
        (run("bash -c 'cargo zigbuild'"), "runs cargo"),
        (run("cargo-zigbuild zigbuild"), "runs cargo-zigbuild"),
        (run("zig cc main.c"), "runs zig"),
        (run("npm ci"), "runs npm"),
        (run("docker build ."), "runs docker build"),
        (run("docker buildx build ."), "runs docker buildx build"),
        (
            uses("leinardi/gh-composite-actions/setup-zigbuild@0"),
            "uses leinardi/gh-composite-actions/setup-zigbuild@0",
        ),
        (uses("Swatinem/rust-cache@0"), "uses swatinem/rust-cache@0"),
        (
            uses("actions/cache/restore@0"),
            "uses actions/cache/restore@0",
        ),
        (uses("docker/build-push-action@0"), "want prebuilt"),
        (
            uses("docker/setup-qemu-action@0"),
            "does not set cache-image: false",
        ),
        (
            uses("docker/setup-buildx-action@0"),
            "does not set cache-binary: false",
        ),
        (
            with("cache-image", true.into()),
            "does not set cache-image: false",
        ),
        (with_any("cache-from", "type=gha".into()), "sets cache-from"),
        (with_any("cache", true.into()), "sets cache"),
    ] {
        let mut workflow = release();
        push_step(&mut workflow, PUBLISHER, step.clone());
        let problems = build_step_problems(&workflow);
        assert_eq!(problems.len(), 1, "{step}: {problems:#?}");
        assert!(problems[0].contains(want), "{step}: {problems:#?}");
    }
    // A comment and a message that only name a tool are no build.
    let mut workflow = release();
    push_step(
        &mut workflow,
        PUBLISHER,
        run("# make would fetch code\ndocker buildx imagetools inspect x"),
    );
    assert_eq!(build_step_problems(&workflow), Vec::<String>::new());
}

/// The negative control of what counts as privileged: the build job, given any one thing worth
/// stealing, is refused its own build.
#[test]
fn a_build_job_with_access_is_refused() {
    let edits: [(&str, Edit); 5] = [
        ("a write", &|workflow| {
            workflow["jobs"][BUILD]["permissions"]["packages"] = "write".into();
        }),
        ("an identity", &|workflow| {
            workflow["jobs"][BUILD]["permissions"]["id-token"] = "write".into();
        }),
        ("every write", &|workflow| {
            workflow["jobs"][BUILD]["permissions"] = "write-all".into();
        }),
        ("an environment", &|workflow| {
            workflow["jobs"][BUILD]["environment"] = "release".into();
        }),
        ("inherited secrets", &|workflow| {
            workflow["jobs"][BUILD]["secrets"] = "inherit".into();
        }),
    ];
    for (name, edit) in edits {
        let mut workflow = release();
        edit(&mut workflow);
        assert_privileged_build(name, &workflow);
    }
    for expression in [
        "${{ secrets.TOKEN }}",
        "${{ Secrets.TOKEN }}",
        "${{ secrets['TOKEN'] }}",
        "${{ toJSON(secrets) }}",
        "${{ format('{0}',\nsecrets.TOKEN) }}",
    ] {
        let mut workflow = release();
        workflow["jobs"][BUILD]["env"]["TOKEN"] = expression.into();
        assert_privileged_build(expression, &workflow);
        let mut workflow = release();
        workflow["env"]["TOKEN"] = expression.into();
        assert_privileged_build(&format!("{expression} for every job"), &workflow);
    }
    // Text that only says the word reads no secret.
    let mut workflow = release();
    workflow["env"]["NOTE"] = "${{ github.sha }} holds no secrets".into();
    assert!(!privileged(&workflow, &workflow["jobs"][BUILD]));
}

/// The build job of `workflow` is read as privileged, and that is its one problem.
fn assert_privileged_build(name: &str, workflow: &Value) {
    assert!(
        build_step_problems(workflow)
            .iter()
            .any(|problem| problem.contains("the privileged build job")
                && problem.ends_with("runs make")),
        "{name} is not read as privileged"
    );
    let problems = build_job_problems(workflow);
    assert_eq!(problems.len(), 1, "{name}: {problems:#?}");
}

#[test]
fn the_build_job_holds_nothing() {
    let problems = build_job_problems(&release());
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The negative control of the rest of the build job's rules.
#[test]
fn a_build_job_that_shares_state_is_refused() {
    let step = |workflow: &mut Value, action: &str| -> usize {
        steps(&workflow["jobs"][BUILD])
            .iter()
            .position(|step| {
                step["uses"]
                    .as_str()
                    .is_some_and(|uses| uses.starts_with(action))
            })
            .unwrap_or_else(|| panic!("the {BUILD} job has no {action} step"))
    };
    let edits: [(&str, Edit); 5] = [
        ("has permissions {}", &|workflow| {
            workflow["jobs"][BUILD]["permissions"] = Value::Null;
        }),
        ("logs in to a registry", &|workflow| {
            let login = Value::from_iter([("uses", "docker/login-action@0")]);
            push_step(workflow, BUILD, login);
        }),
        ("keeps its token in the checkout", &|workflow| {
            let at = step(workflow, "actions/checkout@");
            workflow["jobs"][BUILD]["steps"][at]["with"]["persist-credentials"] = Value::Null;
        }),
        ("a cache that is not the release's own", &|workflow| {
            let at = step(workflow, "Swatinem/rust-cache@");
            workflow["jobs"][BUILD]["steps"][at]["with"] =
                Value::from_iter([("shared-key", "ci-static")]);
        }),
        ("does not run make rust-release-binaries", &|workflow| {
            let at = position(workflow, BUILD, "Build the release binaries");
            workflow["jobs"][BUILD]["steps"][at]["run"] = "true".into();
        }),
    ];
    for (want, edit) in edits {
        let mut workflow = release();
        edit(&mut workflow);
        let problems = build_job_problems(&workflow);
        assert_eq!(problems.len(), 1, "{want}: {problems:#?}");
        assert!(problems[0].contains(want), "{want}: {problems:#?}");
    }
}

#[test]
fn the_conditions_hold_for_every_trigger_and_recovery() {
    let problems = condition_problems(&release());
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The negative control: each altered condition is one problem, but for the top-level `||`, which
/// voids every term of the publisher's.
#[test]
fn a_condition_that_skips_or_publishes_too_much_is_refused() {
    let replace = |value: &mut Value, from: &str, to: &str| {
        let text = value.as_str().unwrap_or_default().to_owned();
        assert!(text.contains(from), "{from:?} is gone from {text:?}");
        *value = text.replacen(from, to, 1).into();
    };
    let edits: [(&str, usize, Edit); 9] = [
        ("build is skipped on a dispatch", 1, &|workflow| {
            replace(&mut workflow["jobs"][BUILD]["if"], "!cancelled() && ", "");
        }),
        ("audit is skipped on a dispatch", 1, &|workflow| {
            workflow["jobs"]["audit"]["if"] = Value::Null;
        }),
        ("release is skipped on a dispatch", 1, &|workflow| {
            replace(
                &mut workflow["jobs"][PUBLISHER]["if"],
                "!cancelled() && ",
                "",
            );
        }),
        ("does not require the success of ci-green", 1, &|workflow| {
            replace(
                &mut workflow["jobs"][PUBLISHER]["if"],
                " && needs.ci-green.result == 'success'",
                "",
            );
        }),
        ("does not require the success of guard", 3, &|workflow| {
            replace(
                &mut workflow["jobs"][PUBLISHER]["if"],
                "${{ ",
                "${{ github.event_name == 'push' || ",
            );
        }),
        ("depends on the result of build", 1, &|workflow| {
            replace(
                &mut workflow["jobs"][PUBLISHER]["if"],
                " }}",
                " && needs.build.result == 'success' }}",
            );
        }),
        ("does not wait for build", 1, &|workflow| {
            workflow["jobs"][PUBLISHER]["needs"] = GATES.iter().copied().collect();
        }),
        (
            "takes the artifact of a build that failed",
            1,
            &|workflow| {
                let at = position(workflow, PUBLISHER, DOWNLOAD);
                replace(
                    &mut workflow["jobs"][PUBLISHER]["steps"][at]["if"],
                    " && needs.build.result == 'success'",
                    "",
                );
            },
        ),
        ("may take another attempt's artifact", 1, &|workflow| {
            let at = position(workflow, PUBLISHER, DOWNLOAD);
            replace(
                &mut workflow["jobs"][PUBLISHER]["steps"][at]["with"]["name"],
                "-${{ needs.build.outputs.attempt }}",
                "",
            );
        }),
    ];
    for (want, count, edit) in edits {
        let mut workflow = release();
        edit(&mut workflow);
        let problems = condition_problems(&workflow);
        assert_eq!(problems.len(), count, "{want}: {problems:#?}");
        assert!(
            problems.iter().any(|problem| problem.contains(want)),
            "{want}: {problems:#?}"
        );
    }
}

#[test]
fn the_last_checks_come_right_before_publishing() {
    let problems = order_problems(&release());
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The negative control: the tag gate moved before the audit's wait, the tag pushed before both,
/// and a wait for the audit that a condition can skip.
#[test]
fn a_late_or_optional_last_check_is_refused() {
    let before_audit = |workflow: &mut Value, name: &str| {
        let at = position(workflow, PUBLISHER, name);
        let audit = position(workflow, PUBLISHER, "Require the audit to have passed");
        let list = workflow["jobs"][PUBLISHER]["steps"]
            .as_array_mut()
            .unwrap_or_else(|| panic!("the {PUBLISHER} job has no steps"));
        let step = list.remove(at);
        list.insert(audit, step);
    };
    let edits: [(&str, Edit); 3] = [
        ("read before the wait", &|workflow| {
            before_audit(workflow, TAG_GATE);
        }),
        ("publishes before the last checks", &|workflow| {
            before_audit(workflow, "Push the tag");
        }),
        ("the wait for the audit has if", &|workflow| {
            let at = position(workflow, PUBLISHER, "Require the audit to have passed");
            workflow["jobs"][PUBLISHER]["steps"][at]["if"] = "inputs.dry_run".into();
        }),
    ];
    for (want, edit) in edits {
        let mut workflow = release();
        edit(&mut workflow);
        let problems = order_problems(&workflow);
        assert_eq!(problems.len(), 1, "{want}: {problems:#?}");
        assert!(problems[0].contains(want), "{want}: {problems:#?}");
    }
}

fn push_step(workflow: &mut Value, job: &str, step: Value) {
    workflow["jobs"][job]["steps"]
        .as_array_mut()
        .unwrap_or_else(|| panic!("the {job} job has no steps"))
        .push(step);
}

fn asset(arch: &str) -> String {
    format!("{BINARY}-linux-{arch}")
}

/// What the assembling step finds: the architectures release-mode asks to rebuild (it fetches the
/// published binary of the others), how the build job ended, the architectures its artifact holds,
/// and the published `checksums.txt`, when there is one.
struct State<'state> {
    rebuild: &'state [&'state str],
    build_result: &'state str,
    built: &'state [&'state str],
    published_checksums: Option<String>,
}

/// Runs the assembling step of the real workflow in `state`, where a built binary reads "built
/// ARCH" and a published one "published ARCH", after `tamper` changed the built files: whether it
/// succeeded, its output, and the directory it ran in.
fn assemble(state: &State, tamper: Tamper) -> (bool, String, ScratchRepo) {
    let workflow = release();
    let script =
        steps(&workflow["jobs"][PUBLISHER])[position(&workflow, PUBLISHER, ASSEMBLE)]["run"]
            .as_str()
            .unwrap_or_else(|| panic!("{ASSEMBLE:?} runs nothing"))
            .to_owned();
    let dir = ScratchRepo::new();
    for arch in state.built {
        dir.write(
            &format!("built/{}", asset(arch)),
            &format!("built {arch}\n"),
        );
    }
    let binaries: Value = ARCHES
        .iter()
        .map(|arch| {
            let rebuild = state.rebuild.contains(arch);
            if !rebuild {
                dir.write(&format!("plan/{arch}"), &format!("published {arch}\n"));
            }
            Value::from_iter([
                ("asset", asset(arch)),
                (
                    "source",
                    if rebuild { "rebuild" } else { "asset" }.to_owned(),
                ),
                ("file", format!("plan/{arch}")),
            ])
        })
        .collect();
    dir.write(
        "plan/plan.json",
        &Value::from_iter([("binaries", binaries)]).to_string(),
    );
    if let Some(checksums) = &state.published_checksums {
        dir.write("plan/published-checksums.txt", checksums);
    }
    let rebuild: Vec<String> = state
        .rebuild
        .iter()
        .map(|arch| format!("{BINARY}@linux/{arch}"))
        .collect();
    // The digests are the build job's output: recorded by its own step, and empty unless it passed.
    let record = steps(&workflow["jobs"][BUILD])
        [position(&workflow, BUILD, "Record the sha256 of each binary")]["run"]
        .as_str()
        .unwrap_or_else(|| panic!("the {BUILD} job records no digest"))
        .to_owned();
    let environment = format!(
        "export APP_NAME={BINARY} PLATFORMS=linux/amd64,linux/arm64 GITHUB_OUTPUT=output LC_ALL=C\n"
    );
    dir.write("record.sh", &format!("{environment}{record}"));
    let sums = if state.build_result == "success" && !state.rebuild.is_empty() {
        let (passed, output) = dir.run(
            Path::new("bash"),
            &["-c", "mv built dist && bash record.sh && mv dist built"],
        );
        assert!(passed, "{output}");
        dir.read("output")
            .strip_prefix("sha256sums<<EOF\n")
            .and_then(|text| text.strip_suffix("EOF\n"))
            .unwrap_or_else(|| panic!("the output is not one sha256sums value"))
            .to_owned()
    } else {
        String::new()
    };
    tamper(&dir);
    dir.write(
        "assemble.sh",
        &format!(
            "{environment}export REBUILD='{}' PLAN=plan/plan.json CHECKSUMS={} BUILD_RESULT={} \
             BUILT=built BUILT_SHA256SUMS='{sums}'\n{script}",
            rebuild.join(" "),
            if state.published_checksums.is_some() {
                "verify"
            } else {
                "upload"
            },
            state.build_result,
        ),
    );
    let (passed, output) = dir.run(Path::new("bash"), &["assemble.sh"]);
    (passed, output, dir)
}

/// Every state a run can publish from: a fresh release, a recovery missing one platform, whose
/// published binary wins over the one just built, and a recovery that rebuilds nothing, however the
/// build job ended. The assets come out executable, with the checksums make-common would write.
#[test]
fn every_recoverable_state_assembles_the_binaries() {
    let nothing_to_rebuild = ["success", "failure", "cancelled", "skipped"];
    let mut states = vec![
        (&ARCHES[..], "success", ["built amd64\n", "built arm64\n"]),
        (
            &["arm64"],
            "success",
            ["published amd64\n", "built arm64\n"],
        ),
    ];
    states.extend(
        nothing_to_rebuild
            .map(|result| (&[][..], result, ["published amd64\n", "published arm64\n"])),
    );
    for (rebuild, build_result, want) in states {
        let mut state = State {
            rebuild,
            build_result,
            built: if build_result == "success" {
                &ARCHES
            } else {
                &[]
            },
            published_checksums: None,
        };
        let (passed, output, dir) = assemble(&state, &|_| ());
        assert!(passed, "{rebuild:?} {build_result}: {output}");
        for (arch, want) in ARCHES.iter().zip(want) {
            let path = format!("dist/{}", asset(arch));
            assert_eq!(dir.read(&path), want, "{rebuild:?} {build_result}");
            let mode = std::fs::metadata(dir.path().join(&path))
                .unwrap_or_else(|error| panic!("{path}: {error}"))
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755, "{path}");
        }
        let names = ARCHES.map(asset);
        let (passed, checksums) = dir.run(
            Path::new("bash"),
            &["-c", &format!("cd dist && sha256sum {}", names.join(" "))],
        );
        assert!(passed, "{checksums}");
        assert_eq!(dir.read("dist/checksums.txt"), checksums);

        // The same state with that checksums.txt published already, and with another one.
        state.published_checksums = Some(checksums);
        let (passed, output, _) = assemble(&state, &|_| ());
        assert!(passed, "{rebuild:?} {build_result}: {output}");
        state.published_checksums = Some("0  another\n".to_owned());
        let (passed, output, _) = assemble(&state, &|_| ());
        assert!(!passed, "a checksums.txt that differs passed: {output}");
        assert!(output.contains("it needs a human"), "{output}");
    }
}

/// The negative control: a platform that must be rebuilt stops the run when the build job did not
/// succeed, even beside an artifact of an earlier attempt, and when a built binary is not the one
/// the build job recorded, or is missing.
#[test]
fn a_binary_the_build_job_did_not_hand_over_is_refused() {
    for build_result in ["failure", "cancelled", "skipped", ""] {
        let state = State {
            rebuild: &["arm64"],
            build_result,
            built: &ARCHES,
            published_checksums: None,
        };
        let (passed, output, _) = assemble(&state, &|_| ());
        assert!(!passed, "{build_result:?} passed: {output}");
        assert!(
            output.contains(&format!("which ended '{build_result}'")),
            "{output}"
        );
    }
    let file = format!("built/{}", asset("arm64"));
    let tampers: [(&str, Tamper); 2] = [
        ("is not the one the build job recorded", &|dir| {
            dir.write(&file, "other bytes\n");
        }),
        ("No such file or directory", &|dir| {
            std::fs::remove_file(dir.path().join(&file))
                .unwrap_or_else(|error| panic!("{file}: {error}"));
        }),
    ];
    for (want, tamper) in tampers {
        let state = State {
            rebuild: &ARCHES,
            build_result: "success",
            built: &ARCHES,
            published_checksums: None,
        };
        let (passed, output, _) = assemble(&state, tamper);
        assert!(!passed, "{want}: {output}");
        assert!(output.contains(want), "{want}: {output}");
    }
}
