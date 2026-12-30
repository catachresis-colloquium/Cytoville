#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
#
# PR #244 configuration regressions: the retired runtime policy must not ship,
# and governance must run for pull requests targeting any branch with a locked
# checkout of metadatastician/standards at a full 40-hex SHA.
# Includes the proof-policy mapping and the released canon 2.2.0 identity.
# These are configuration checks, not proof compiler runs or release evidence.
# Usage: bash tests/workflows/governance_policy_test.sh
# Requires Bun; reads local policy documents, YAML and deed fields only.

set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
command -v bun >/dev/null 2>&1 || { echo 'FAIL: Bun is required' >&2; exit 1; }

STANDARDS_REPO="$(bash "$REPO_DIR/scripts/standards-repo.sh" "$REPO_DIR")" || { echo 'FAIL: the standards owner source is missing or malformed' >&2; exit 1; }
export STANDARDS_REPO

bun run - "$REPO_DIR" <<'JS'
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { resolve } from "node:path";

const workflows = resolve(process.argv[2], ".github/workflows");
const readYaml = (name) => Bun.YAML.parse(readFileSync(resolve(workflows, name), "utf8"));
const governance = readYaml("governance.yml");
const lock = readYaml("actions.lock");

for (const extension of ["yml", "yaml"]) {
  const retired = `runtime-policy.${extension}`;
  assert.equal(existsSync(resolve(workflows, retired)), false,
    `${retired} must not be copied into newly minted repositories`);
  assert.equal(Object.hasOwn(lock.workflows, `.github/workflows/${retired}`), false,
    `actions.lock must not retain the retired ${retired} record`);
}
console.log("PASS: runtime policy workflow and lock records are retired");

// Check the parsed event, rather than grep for 'branches': push deliberately
// retains its branch filter, while pull_request must have no branch/path/type
// restrictions. Missing pull_request must fail as well as a filtered event.
assert.ok(Object.hasOwn(governance.on, "pull_request"),
  "governance must be triggered by pull requests");
assert.deepEqual(governance.on.pull_request ?? {}, {},
  "governance must accept pull requests targeting any branch without filters");
assert.deepEqual(governance.on.push.branches, ["main", "master"],
  "removing the pull-request branch filter must preserve the push filter");
assert.ok(Object.hasOwn(governance.on, "workflow_dispatch"),
  "manual governance dispatch must remain available");
console.log("PASS: unrestricted pull requests coexist with filtered pushes and manual dispatch");

// Governance must run the standards policy pinned at a full 40-hex SHA, and
// actions.lock must record what it runs. Two shapes satisfy that, and each is
// checked in full:
//   * inline: a step checks out standards at the SHA and runs its scripts
//     (the template's own governance.yml);
//   * caller: the governance job calls standards' reusable governance
//     workflow at the SHA, so the policy is defined once, in standards (the
//     form children such as secret-types use).
// Anything else fails: a missing pin, a tag or branch ref, or a lock record
// that does not match.
//
// The standards repository is NAMED ONCE, in .machine_readable/standards-repo.txt, and the wrapper passes
// it in as STANDARDS_REPO (scripts/standards-repo.sh). It is never derived from the call under test: a call
// and a lock record that consistently name a forged owner would otherwise agree with each other and pass.
// The canon moved from hyperpolymath/standards to metadatastician/standards, and a call to the old owner now
// starts no jobs, so it is refused with a message that says so.
const STANDARDS = process.env.STANDARDS_REPO ?? "";
assert.match(STANDARDS, /^[A-Za-z0-9][A-Za-z0-9_.-]*\/[A-Za-z0-9][A-Za-z0-9_.-]*$/,
  "STANDARDS_REPO must come from scripts/standards-repo.sh (the one source of the standards owner)");
const FORMER_OWNER = "hyperpolymath";
const [STANDARDS_OWNER, STANDARDS_NAME] = STANDARDS.split("/");
const escapeRe = (t) => t.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const ownerProblem = (owner, where) =>
  owner === STANDARDS_OWNER ? null
  : owner === FORMER_OWNER
    ? `${where} names ${owner}/${STANDARDS_NAME}: the standards owner moved to ${STANDARDS_OWNER}; a call to the old owner starts no jobs`
    : `${where} names ${owner}/${STANDARDS_NAME}, not the canonical ${STANDARDS}`;
const CALLER_ANY = new RegExp(`^([^/@\\s]+)/${escapeRe(STANDARDS_NAME)}/\\.github/workflows/governance-reusable\\.yml@([a-f0-9]{40})$`);

// governanceProblem(job, lock, lockRecord): the first thing wrong with how governance runs standards, or null.
function governanceProblem(job, lock, lockRecord) {
  if (job.uses !== undefined) {
    const caller = String(job.uses).match(CALLER_ANY);
    if (!caller) return "a governance caller must call standards' governance-reusable.yml at a full 40-hex commit SHA";
    const wrong = ownerProblem(caller[1], "the governance call");
    if (wrong) return wrong;
    const callerUse = `${STANDARDS}@${caller[2]}`;   // from the constant, never from the call
    if (!lockRecord.includes(callerUse)) return `governance's lock record must hold ${callerUse} (the reusable workflow it calls)`;
    if (!lock.dependencies?.[callerUse]?.commit) return "governance's reusable workflow must have a corresponding locked dependency commit";
    return null;
  }
  const steps = job.steps ?? [];
  const standardsCheckout = steps.find((s) => s.with && new RegExp(`^[^/\\s]+/${escapeRe(STANDARDS_NAME)}$`).test(String(s.with.repository ?? "")));
  if (!standardsCheckout) return "governance must check out standards policy scripts";
  const wrong = ownerProblem(String(standardsCheckout.with.repository).split("/")[0], "the governance checkout");
  if (wrong) return wrong;
  if (!/^[a-f0-9]{40}$/.test(String(standardsCheckout.with.ref ?? ""))) return "governance must pin standards at a full 40-hex commit SHA";
  const checkoutUse = String(standardsCheckout.uses ?? "");
  if (!lockRecord.includes(checkoutUse)) return "governance's lock record must match its checkout action";
  if (!lock.dependencies?.[checkoutUse]?.commit) return "governance's checkout action must have a corresponding locked dependency commit";
  return null;
}

// The check against the real tree.
const job = governance.jobs.governance;
const lockRecord = lock.workflows[".github/workflows/governance.yml"] ?? [];
const problem = governanceProblem(job, lock, lockRecord);
assert.equal(problem, null, problem ?? "");
console.log(job.uses !== undefined
  ? "PASS: governance calls the pinned standards policy, and the call is locked"
  : "PASS: governance executes the pinned standards policy with locked actions");

// The same check against synthetic governance jobs: the canonical owner passes; the former owner fails with a
// message saying it moved; a forged owner fails EVEN WHEN the call and its lock record agree with each other.
{
  const sha = "0123456789abcdef0123456789abcdef01234567";
  const callerFor = (slug) => {
    const use = `${slug}@${sha}`;
    return [{ uses: `${slug}/.github/workflows/governance-reusable.yml@${sha}` }, { workflows: {}, dependencies: { [use]: { commit: sha } } }, [use]];
  };
  const [okJob, okLock, okRec] = callerFor(STANDARDS);
  assert.equal(governanceProblem(okJob, okLock, okRec), null, "control: the canonical caller must pass");
  const [oldJob, oldLock, oldRec] = callerFor(`${FORMER_OWNER}/${STANDARDS_NAME}`);
  assert.match(governanceProblem(oldJob, oldLock, oldRec) ?? "", /owner moved to .*starts no jobs/,
    "the former owner, call and lock agreeing, must fail saying the owner moved");
  const [forgedJob, forgedLock, forgedRec] = callerFor(`someone-else/${STANDARDS_NAME}`);
  assert.match(governanceProblem(forgedJob, forgedLock, forgedRec) ?? "", /not the canonical /,
    "a forged owner, call and lock consistently agreeing, must fail");
  // the lock must hold the CANONICAL record: the right call with a lock naming another owner fails
  assert.match(governanceProblem(okJob, okLock, [`someone-else/${STANDARDS_NAME}@${sha}`]) ?? "", /lock record must hold /,
    "a lock record that names another owner must fail");
  assert.match(governanceProblem({ uses: `${STANDARDS}/.github/workflows/governance-reusable.yml@main` }, okLock, okRec) ?? "", /full 40-hex/,
    "a branch ref must fail");
  const checkoutJob = (repo) => ({ steps: [{ uses: "actions/checkout@abc", with: { repository: repo, ref: sha } }] });
  const coLock = { workflows: {}, dependencies: { "actions/checkout@abc": { commit: sha } } };
  assert.equal(governanceProblem(checkoutJob(STANDARDS), coLock, ["actions/checkout@abc"]), null, "control: the canonical checkout must pass");
  assert.match(governanceProblem(checkoutJob(`${FORMER_OWNER}/${STANDARDS_NAME}`), coLock, ["actions/checkout@abc"]) ?? "", /owner moved/,
    "a checkout of the former owner must fail saying the owner moved");
  assert.match(governanceProblem(checkoutJob(`someone-else/${STANDARDS_NAME}`), coLock, ["actions/checkout@abc"]) ?? "", /not the canonical /,
    "a checkout of a forged owner must fail");
  console.log("PASS: the standards owner is the one in standards-repo.txt (canonical passes; the former owner fails saying it moved; a consistently forged owner fails)");
}

const root = process.argv[2];
const read = (path) => readFileSync(resolve(root, path), "utf8");
// Ignore wrapping and emphasis when checking prose; keep headings and table
// boundaries intact until the relevant section or row has been selected.
const prose = (text) => text.replace(/[*`]/g, "").replace(/\s+/g, " ").trim();
const section = (text, heading) => {
  const lines = text.split(/\r?\n/);
  const start = lines.findIndex((line) => line.trim() === heading);
  assert.notEqual(start, -1, `missing section: ${heading}`);
  const depth = heading.match(/^[#=]+/)[0].length;
  const end = lines.findIndex((line, index) => index > start &&
    new RegExp(`^[#=]{1,${depth}} `).test(line));
  return lines.slice(start + 1, end < 0 ? undefined : end).join("\n");
};
const claude = read("CLAUDE.md");
const arrival = section(claude, "## Proofs — which prover for which obligation");
const guide = read("verification/proofs/README.adoc");
const mapping = section(guide, "== Which prover for which obligation");
const dependencies = section(guide, "== Third-party code");
const layout = section(guide, "== Directory structure");
const adding = section(guide, "== Adding new proofs");

for (const [name, text] of [["arrival guidance", arrival], ["proof guide", guide]]) {
  assert.match(text, /`3-practice\/PROOF-POLICY\.adoc`/,
    `${name} must name the normative proof policy`);
  assert.match(text, /`metadatastician\/standards`/,
    `${name} must identify the policy's authoritative repository by its current name`);
  assert.doesNotMatch(text, /hyperpolymath\/standards/,
    `${name} must not name the policy's former home (moved to metadatastician)`);
}
assert.match(arrival, /`verification\/proofs\/README\.adoc`/);
// The proof guidance is estate-common text, so the arrival-pack engine carries
// it and every repo gets a wording fix by regenerating (owner decision
// 2026-11-15). Before that it was hand-authored below the region, and a fix in
// the template never reached a minted repo.
const proofsAt = claude.indexOf("## Proofs — which prover for which obligation");
const beginAt = claude.indexOf("<!-- ARRIVAL-PACK:BEGIN");
const endAt = claude.indexOf("<!-- ARRIVAL-PACK:END");
assert.notEqual(beginAt, -1, "arrival guidance must retain its generated-region start");
assert.notEqual(endAt, -1, "arrival guidance must retain its generated-region boundary");
assert.ok(proofsAt > beginAt && proofsAt < endAt,
  "proof guidance must live inside the generated arrival pack");
assert.equal(claude.split("## Proofs — which prover for which obligation").length, 2,
  "proof guidance must appear exactly once (no hand-authored copy left below the region)");
assert.ok(read(".machine_readable/arrival-pack/arrival-pack.ncl")
  .includes("## Proofs — which prover for which obligation"),
  "the arrival-pack engine must carry the proof guidance");
console.log("PASS: proof guidance points to the canon and is generated by the arrival pack");

// Check each association independently: finding every prover somewhere in the
// document would still pass if Rust and Ada, or theory and engineering, swapped.
const markdownRows = arrival.split(/\r?\n/).filter((line) => line.startsWith("|"))
  .map((line) => line.split("|").slice(1, -1).map(prose));
const adocTable = mapping.split("|===")[1];
assert.ok(adocTable, "proof guide must contain the obligation table");
const adocCells = adocTable.split("|").slice(1).map(prose);
assert.equal(adocCells.length % 3, 0, "proof guide table must have three cells per row");
const adocRows = [];
for (let index = 0; index < adocCells.length; index += 3) {
  adocRows.push(adocCells.slice(index, index + 3));
}
for (const [label, arrivalLabel, verifier] of [
  ["Rust code", "Rust code", "Creusot"],
  ["Ada code", "Ada code", "SPARK"],
  ["APIs, ABIs and engineering properties", "APIs, ABIs, engineering properties", "Idris2"],
  ["Theory", "Theory", "Agda"],
]) {
  for (const [name, rows, key] of [
    ["arrival guidance", markdownRows, arrivalLabel], ["proof guide", adocRows, label],
  ]) {
    const matches = rows.filter((row) => row[0] === key);
    assert.equal(matches.length, 1, `${name} must map ${key} exactly once`);
    assert.match(matches[0][1], new RegExp(`^${verifier}\\b`),
      `${name} must assign ${key} to ${verifier}`);
    if (key === "Rust code") {
      assert.match(matches[0][1], /\bPearlite\b/, `${name} must name Creusot's contract language`);
      assert.match(matches[0][1], /\bVerus\b/, `${name} must retain the complementary Rust verifier`);
    }
    if (key === "Theory") {
      assert.match(matches[0][1], /Agda, rechecked in Rocq and Lean/);
    }
  }
  console.log(`PASS: both policy tables assign ${arrivalLabel} to ${verifier}`);
}
const location = (label) => adocRows.find((row) => row[0] === label)[2];
assert.match(location("Rust code"), /on the Rust code itself/i);
// PROOF-POLICY section 1.2: agent-facing summaries name Creusot, Pearlite and Verus.
// The proof guide may cite the policy section after the tool list (#303).
assert.match(adocRows.find((row) => row[0] === "Rust code")[1],
  /^Creusot with Pearlite contracts, and Verus( \(policy §1\.2\))?$/);
assert.match(location("Ada code"), /on the Ada code itself.*gnatprove/i);
assert.match(location("APIs, ABIs and engineering properties"), /idris2\/.*ABI proofs are mandatory/);
assert.match(location("Theory"), /agda\/ is the source of truth; coq\/ and lean4\/ hold the recheck legs/);
assert.match(location("Theory"), /Dedukti transport first, hand re-proof as the fallback; no Mathlib/);
assert.match(prose(arrival), /no Mathlib/);
console.log("PASS: proof locations preserve mandatory ABI proofs and both theory recheck legs");

const obligations = prose(mapping);
assert.match(obligations, /types, functions or wire formats are engineering \(Idris2\)/);
assert.match(obligations, /any implementation are theory \(Agda\)/);
assert.match(obligations, /first-party Rust or Ada code.*Creusot\/Pearlite and Verus \(Rust\) or SPARK \(Ada\) on that code, not restated in Idris2/);
assert.match(obligations, /Plan scopes for both Rust verifiers, and record in docs\/status\/PROOF-STATUS\.adoc any that is unsupported, inapplicable or not yet run, with its reason/);
assert.match(obligations, /recorded beside the artefact and in docs\/status\/PROOF-STATUS\.adoc/);
assert.match(obligations, /tlaplus\/.*finite model check is reported as TESTED, with its bounds/);
assert.match(obligations, /Kani \(unsafe and FFI seams, reported TESTED with bounds\)/);
assert.match(obligations, /Aeneas \(Rust that implements an Agda-proved theorem\)/);
assert.match(obligations, /alongside the default toolset, never instead of it/);
assert.match(prose(arrival), /Kani for unsafe\/FFI seams and Aeneas.*Agda theorem.*alongside, never instead/);
console.log("PASS: engineering boundaries and bounded exceptions preserve the primary verifier");

assert.match(prose(dependencies), /not converted, re-proved or annotated/);
assert.match(prose(dependencies), /trusted boundary specification.*ASSUMED.*dependency and version.*docs\/status\/PROOF-STATUS\.adoc/);
assert.match(prose(arrival), /not converted or re-proved.*ASSUMED boundary specification/);
for (const text of [dependencies, arrival]) {
  assert.match(prose(text), /fit equally well.*prefer one that carries its own verification/i);
  assert.match(prose(text), /preference, not a gate/i);
}
// PROOF-POLICY section 1.1: a dependency whose whole import cone passes safe
// mode with zero postulates is checked, not assumed. The guide and the arrival
// guidance must both carry the exception, or they give opposite instructions
// for the same dependency (Codex review of sholes#13).
for (const [name, text] of [["proof guide", dependencies], ["arrival guidance", arrival]]) {
  assert.match(prose(text), /import cone.*safe mode with zero postulates.*checked, not assumed/i,
    `${name} must carry the checked-cone exception`);
  assert.match(prose(text), /record the cone.*instead of an ASSUMED row/i,
    `${name} must say a checked cone is recorded instead of an ASSUMED row`);
  assert.match(prose(text), /root module.*flags.*postulate count.*library name, version and pin/i,
    `${name} must list what a recorded cone holds`);
  assert.match(prose(text), /postulate.*outside safe mode.*not checked/i,
    `${name} must say a cone with a postulate or outside safe mode is not checked`);
}
console.log("PASS: third-party dependencies are ASSUMED boundaries unless the whole import cone is checked; verification is a preference");

// Negative regression: a shipped example, even one with a gated manifest
// entry, must never become evidence of completed proofs or a theory recheck.
const examples = prose(layout);
for (const file of ["Properties.agda", "TypeSafety.v", "ApiTypes.lean", "Types.idr", "StateMachine.tla"]) {
  assert.ok(examples.includes(file), `layout guidance must identify example ${file}`);
}
assert.match(examples, /layout examples, not evidence/);
assert.match(examples, /quarantine.*MANIFEST/);
assert.match(examples, /TypeSafety\.v and ApiTypes\.lean are not rechecks of Properties\.agda/);
assert.match(examples, /replaces them with its own proofs or deletes them, and never counts them in docs\/status\/PROOF-STATUS\.adoc/);
console.log("PASS: shipped examples cannot be counted as proof evidence or theory rechecks");

assert.match(prose(adding), /classify the obligation.*docs\/status\/PROOF-NEEDS\.adoc/i);
assert.match(prose(adding), /put Rust and Ada proofs on the code/i);
assert.match(prose(adding), /%default total/);
assert.match(prose(adding), /run the verification command/i);
assert.match(prose(adding), /docs\/status\/PROOF-STATUS\.adoc.*recheck legs.*ASSUMED boundary specifications/);
for (const path of ["docs/status/PROOF-NEEDS.adoc", "docs/status/PROOF-STATUS.adoc"]) {
  assert.ok(existsSync(resolve(root, path)), `proof tracking document must exist: ${path}`);
}
console.log("PASS: new proof instructions require needs, verification, rechecks and assumptions");

// Keep the independently specified canon tuple together: a version-only
// bump or retaining the previous gates hash would misidentify the canon.
// The upstream release identifies the canon independently of game releases.
const field = (key) => execFileSync("bash", [resolve(root, "scripts/deed-field.sh"),
  resolve(root, "cytoville_chora.deed"), "canon", key], { encoding: "utf8" }).trim();
assert.deepEqual([field("version"), field("criteria-sha256"), field("gates-sha256")], [
  "2.2.1",
  "6a5aa8857bd0d0d58ef48827938ca17c251b6b854dacf59d306388d61694d82a",
  "54610111427ff2a2bffc7eba15da7dd1fa770a0fcf57ff43b23704170c1d8b1e",
], "canon 2.2.1 keeps the criteria identity and adopts the gate table 0.4.1 identity");
// Provenance records the mint that check-mint-drift.sh replays, so it moves
// only with a replay-merge to a new template pin (2026-12-28: acdc0eb ->
// 0b45f4c, canon 2.1.4 -> 2.2.0; 2026-12-30: 0b45f4c -> 0c8c40c, canon 2.2.0 ->
// 2.2.1), never with a canon adoption alone. Bind it
// to the replayed pin so that an adoption edit cannot move it on its own.
const deedField = (clause, key) => execFileSync("bash", [resolve(root, "scripts/deed-field.sh"),
  resolve(root, "cytoville_chora.deed"), clause, key], { encoding: "utf8" }).trim();
assert.equal(deedField("provenance", "canon-version"), "2.2.1",
  "mint provenance records the canon of the replayed mint");
assert.equal(deedField("provenance", "template-commit"), deedField("variant", "parent-pin"),
  "mint provenance must name the template pin the drift check replays");
console.log("PASS: mint provenance follows the replayed template pin, not canon adoption");

// A skipped or failed reusable acceptance job must never turn the established
// required Rust check green. Exercise its actual shell verdict for every result.
const rust = readYaml("rust-ci.yml");
// A push must not cancel a manually requested desktop artifact build.
const rustGroup = (event, ref) => {
  const values = { workflow: rust.name, event_name: event, ref };
  const group = rust.concurrency.group.replace(
    /\$\{\{ github\.(workflow|event_name|ref) \}\}/g, (_, key) => values[key]);
  assert.ok(!group.includes("${{"), "unsupported Rust concurrency expression");
  return group;
};
for (const branch of ["main", "master"]) {
  assert.notEqual(rustGroup("workflow_dispatch", `refs/heads/${branch}`),
    rustGroup("push", `refs/heads/${branch}`));
}
assert.notEqual(rustGroup("pull_request", "refs/pull/1/merge"),
  rustGroup("pull_request", "refs/pull/2/merge"));
assert.equal(rust.concurrency["cancel-in-progress"], true);
// CI/gate must run on PRs and synthetic merge-queue commits, with producers
// that cannot disappear behind path filters. Advisory reporters stay advisory.
const required = read("ci/required-workflows.txt").split(/\r?\n/)
  .filter((line) => line && !line.startsWith("#"));
assert.equal(new Set(required).size, required.length);
const validateProducer = (doc, jobName) => {
  assert.ok(Object.hasOwn(doc.on, "pull_request"));
  const pr = doc.on.pull_request ?? {};
  for (const filter of ["paths", "paths-ignore", "branches-ignore", "types"]) {
    assert.equal(pr[filter], undefined, `required producer cannot use ${filter}`);
  }
  if (pr.branches) {
    assert.ok(pr.branches.includes("main") || pr.branches.includes("**"));
    assert.ok(pr.branches.every((branch) => !branch.startsWith("!")));
  }
  assert.deepEqual(doc.on.merge_group, { types: ["checks_requested"] });
  if (jobName) {
    const jobs = Object.values(doc.jobs).filter((job) => job.name === jobName);
    assert.equal(jobs.length, 1, `missing or ambiguous required job: ${jobName}`);
    assert.equal(jobs[0].if, undefined, "required conformance job cannot be skipped");
    assert.equal(jobs[0].strategy, undefined, "job selector must identify one concrete job");
  }
};
for (const entry of required) {
  const [path, name] = entry.split("|");
  validateProducer(Bun.YAML.parse(read(path)), name);
}
const aggregate = readYaml("ci.yml");
validateProducer(aggregate);
assert.equal(aggregate.jobs.gate.name, "CI/gate");
assert.deepEqual(aggregate.permissions, { contents: "read", actions: "read" });
const trustedCheckout = aggregate.jobs.gate.steps.find((s) =>
  String(s.uses ?? "").startsWith("actions/checkout@"));
assert.equal(trustedCheckout.with.repository, "catachresis-colloquium/Cytoville");
assert.match(trustedCheckout.with.ref, /^[0-9a-f]{40}$/,
  "gate implementation and manifest must come from an immutable trusted revision");
assert.equal(trustedCheckout.with["persist-credentials"], false);
assert.equal(aggregate.concurrency, undefined,
  "PR-editable concurrency must not cancel the ruleset-enforced copy");
assert.ok(aggregate.jobs.gate.steps.some((s) => s.run === "bash tests/workflows/ci_gate_test.sh"));
const collect = aggregate.jobs.gate.steps.find((s) => s.run === "bash scripts/check-ci-gate.sh");
assert.ok(collect);
assert.equal(collect.env.TARGET_SHA, "${{ github.event.pull_request.head.sha || github.sha }}");
assert.equal(collect.env.RUN_EVENT, "${{ github.event_name }}");
for (const mutate of [
  (d) => { delete d.on.merge_group; },
  (d) => { d.on.pull_request.paths = ["src/**"]; },
  (d) => { d.on.merge_group.types = ["destroyed"]; },
]) {
  const broken = structuredClone(aggregate);
  mutate(broken);
  assert.throws(() => validateProducer(broken));
}
const fork = readYaml("fork-governance.yml");
// The template (2026-12) bounds the A2ML ledger by the queue's base commit on
// merge_group and refuses a malformed one, instead of falling back silently.
const forkDeed = fork.jobs.deed.steps.find((s) => s.env?.BASE_REF);
assert.equal(forkDeed.env.BASE_REF, "${{ github.base_ref }}");
assert.equal(forkDeed.env.EVENT_NAME, "${{ github.event_name }}");
assert.equal(forkDeed.env.MG_BASE_SHA, "${{ github.event.merge_group.base_sha }}");
assert.match(forkDeed.run, /if \[ "\$EVENT_NAME" = merge_group \]; then[\s\S]*\^\[0-9a-f\]\{40\}\$[\s\S]*exit 1[\s\S]*BASE_REF="\$MG_BASE_SHA"/,
  "a merge-queue run must take the queue base and fail on a malformed one");
console.log("PASS: required producers and CI/gate run for PR and merge queue; missing and filtered wiring refused");
const e2e = readYaml("e2e.yml");
// The collector must outlive the sequential native-platform jobs, and its
// runner must leave time for the collector's explicit failure at the deadline.
const deadline = Number(read("scripts/check-ci-gate.sh")
  .match(/deadline=\$\(\(SECONDS \+ (\d+)\)\)/)?.[1]);
// The collector observes PR/merge_group producers, not manual release builds.
// Accept only a positive literal or this deliberately narrow manual override;
// an unknown expression must fail rather than silently shortening the budget.
const requiredEventMinutes = (value) => {
  if (Number.isSafeInteger(value) && value > 0) return value;
  const match = typeof value === "string" && value.match(
    /^\$\{\{ github\.event_name == 'workflow_dispatch' && ([1-9]\d*) \|\| ([1-9]\d*) \}\}$/);
  assert.ok(match, "unsupported timeout expression for required producer");
  assert.ok(match.slice(1).every((n) => Number.isSafeInteger(Number(n))),
    "timeout must be a safe positive integer");
  return Number(match[2]);
};
assert.equal(requiredEventMinutes(25), 25);
assert.equal(requiredEventMinutes("${{ github.event_name == 'workflow_dispatch' && 75 || 30 }}"), 30);
for (const invalid of [undefined, 0, -1, 1.5, "20", "${{ inputs.timeout }}",
  "${{ github.event_name == 'pull_request' && 60 || 20 }}",
  "${{ github.event_name == 'workflow_dispatch' && 60 || 0 }}",
  "${{ github.event_name == 'workflow_dispatch' && 60 || 9007199254740992 }}"]) {
  assert.throws(() => requiredEventMinutes(invalid));
}
const nativeMinutes = requiredEventMinutes(rust.jobs["windows-native"]["timeout-minutes"]) +
  requiredEventMinutes(e2e.jobs.acceptance["timeout-minutes"]) +
  requiredEventMinutes(rust.jobs["rust-ci"]["timeout-minutes"]);
assert.ok(Number.isFinite(deadline) && deadline >= (nativeMinutes + 15) * 60,
  "collector must allow sequential native jobs plus scheduling headroom");
assert.ok(aggregate.jobs.gate["timeout-minutes"] * 60 >= deadline + 300,
  "aggregate runner must outlive the collector by at least five minutes");
console.log("PASS: aggregate budgets cover sequential native acceptance");

// Synthetic merge refs support analysis but not a code-scanning upload.
// Keep analysis and zero-critical enforcement unconditional.
const analysis = readYaml("codeql.yml").jobs.analyze.steps
  .find((s) => String(s.uses ?? "").startsWith("github/codeql-action/analyze@"));
assert.ok(analysis);
assert.equal(analysis.if, undefined);
assert.equal(analysis.with.upload, "${{ (github.event_name != 'merge_group' && 'always') || 'never' }}");
const hypatia = readYaml("hypatia-scan.yml").jobs.hypatia.steps;
const sarif = hypatia.find((s) => String(s.uses ?? "").startsWith("github/codeql-action/upload-sarif@"));
assert.equal(sarif.if, "github.event_name != 'merge_group' && (github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == github.repository)");
const critical = hypatia.find((s) => s.name === "Enforce zero critical Hypatia findings");
assert.ok(critical);
assert.equal(critical.if, undefined);
assert.equal(critical["continue-on-error"], undefined);
console.log("PASS: merge queue keeps security analysis and gates without unsupported SARIF uploads");
assert.equal(rust.jobs.acceptance.uses, "./.github/workflows/e2e.yml");
assert.equal(rust.jobs.acceptance.needs, undefined, "Linux acceptance must run independently of Windows");
const gate = rust.jobs["rust-ci"];
assert.equal(rust.jobs.lint.needs, undefined, "lint must run alongside, not after, the native jobs");
const lintRun = rust.jobs.lint.steps.map((s) => s.run ?? "").join("\n");
assert.match(lintRun, /^\s*cargo fmt --all -- --check$/m);
assert.match(lintRun, /^\s*cargo clippy --workspace --locked --all-targets -- -D warnings$/m);
assert.ok(requiredEventMinutes(rust.jobs.lint["timeout-minutes"]) <= requiredEventMinutes(e2e.jobs.acceptance["timeout-minutes"]),
  "parallel lint must not outlast acceptance, which the collector budget assumes");
assert.deepEqual(gate.needs, ["windows-native", "lint", "acceptance"]);
assert.equal(gate.if, "${{ always() }}");
assert.equal(gate.steps.length, 1);
assert.deepEqual(gate.steps[0].env, {
  WINDOWS_RESULT: "${{ needs.windows-native.result }}",
  LINT_RESULT: "${{ needs.lint.result }}",
  ACCEPTANCE_RESULT: "${{ needs.acceptance.result }}",
});
const outcomes = ["success", "failure", "cancelled", "skipped"];
for (const windows of outcomes) {
  for (const lint of outcomes) {
    for (const acceptance of outcomes) {
      const result = spawnSync("bash", ["-c", gate.steps[0].run], {
        env: { ...process.env, WINDOWS_RESULT: windows, LINT_RESULT: lint, ACCEPTANCE_RESULT: acceptance },
      });
      assert.equal(result.error, undefined);
      assert.equal(result.status === 0, windows === "success" && lint === "success" && acceptance === "success");
    }
  }
}
assert.ok(Object.hasOwn(e2e.on, "workflow_call"));
const acceptanceSteps = e2e.jobs.acceptance.steps;
for (const script of ["scripts/cytoville-check.sh", "scripts/cytoville-graphical-acceptance.sh"]) {
  const step = acceptanceSteps.find((s) => (s.run ?? "").includes(script));
  assert.ok(step, `${script} must execute in the reusable acceptance job`);
  assert.equal(step["continue-on-error"], undefined);
}
assert.equal(e2e.jobs.acceptance["continue-on-error"], undefined);
console.log("PASS: both native platforms and complete acceptance are required; skipped work refuses green");
JS
