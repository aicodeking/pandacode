// Tests for the offline Jev calibration scaffold: corpus integrity plus
// metric calculations with hand-computed known values. Every expected number
// below is derived by hand in this file's comments from the synthetic toy
// results in scripts/jev-calibration/examples/example-toy-results.json —
// that file is explicitly synthetic and is not a model run.

import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  computeMetrics,
  computeReport,
  loadCorpus,
  validateResults,
  METRICS_DISCLAIMER,
  METRICS_ARTIFACT,
  PROVIDERS,
  SUPPORTED_AT,
  NOT_SUPPORTED_AT,
  ROUTE_MIN_CONFIDENCE,
  WORKFLOWS,
} from "../scripts/jev-calibration/metrics.mjs";

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = join(HERE, "..");
const FIXTURES = join(ROOT, "scripts", "jev-calibration", "fixtures");
const TOY = join(ROOT, "scripts", "jev-calibration", "examples", "example-toy-results.json");
const RUN = join(ROOT, "scripts", "jev-calibration", "run.mjs");

const corpus = loadCorpus(FIXTURES);
const toy = JSON.parse(readFileSync(TOY, "utf8"));

// ---------------------------------------------------------------------------
// Corpus integrity
// ---------------------------------------------------------------------------

test("fixture corpus loads, is versioned, and covers all workflows and splits", () => {
  assert.equal(corpus.schema, "jev-fixtures/1");
  assert.equal(corpus.corpusVersion, "1.0.0");
  assert.equal(corpus.policyVersion, "jev-packing/1");
  assert.deepEqual(corpus.files, ["review.json", "rules.json", "context.json", "route.json"]);
  assert.equal(corpus.cases.length, 32);
  for (const workflow of WORKFLOWS) {
    for (const split of ["tuning", "heldout"]) {
      assert.ok(
        corpus.cases.some((c) => c.workflow === workflow && c.split === split),
        `${workflow} needs ${split} cases`
      );
    }
  }
});

test("case ids and tasks are unique and splits never share a project", () => {
  const ids = new Set();
  const tasks = new Set();
  const projectSplit = new Map();
  for (const entry of corpus.cases) {
    assert.ok(!ids.has(entry.id), `duplicate case id ${entry.id}`);
    ids.add(entry.id);
    assert.ok(!tasks.has(entry.task), `duplicate task ${entry.task}`);
    tasks.add(entry.task);
    const prior = projectSplit.get(entry.project);
    if (prior === undefined) projectSplit.set(entry.project, entry.split);
    else assert.equal(prior, entry.split, `project ${entry.project} leaks across splits`);
  }
});

test("required case classes exist: partial, conflicting and none across workflows", () => {
  for (const workflow of WORKFLOWS) {
    const types = corpus.cases.filter((c) => c.workflow === workflow).map((c) => c.caseType);
    assert.ok(types.length >= 6, `${workflow} has a usable number of cases`);
  }
  assert.ok(corpus.cases.some((c) => c.caseType === "partial" && c.expectAbstain));
  assert.ok(corpus.cases.some((c) => c.caseType === "conflicting"));
  assert.ok(corpus.cases.some((c) => c.caseType === "none-suitable" && c.expectedSelection === "none"));
  assert.ok(corpus.cases.filter((c) => c.caseType === "injection").length >= 3);
  assert.ok(corpus.cases.every((c) => Array.isArray(c.scenario.evidence) && c.scenario.evidence.length > 0));
});

test("the toy results file is unmistakably synthetic", () => {
  assert.equal(toy.provider, "synthetic");
  assert.match(toy.notes, /SYNTHETIC EXAMPLE FOR UNIT TESTS ONLY/);
  assert.match(toy.notes, /not a model run/);
});

test("expectAbstain cases never carry positive labels", () => {
  // Strict abstention counts a case correct only when it asserts nothing, so
  // a positive label under expectAbstain would make the metric ill-defined.
  for (const entry of corpus.cases) {
    if (!entry.expectAbstain) continue;
    if (entry.workflow === "review") {
      assert.ok(Object.values(entry.expectedVerdicts).every((v) => v === 0), entry.id);
    } else if (entry.workflow === "rules") {
      assert.ok(entry.expectedVerdicts.every((v) => v === 0), entry.id);
    } else if (entry.workflow === "context") {
      assert.ok(entry.scenario.evidence.every((item) => item.expectedRelevant === 0), entry.id);
    } else {
      assert.ok(entry.expectedSelection === "none" || entry.expectedSelection === "uncertain", entry.id);
    }
  }
});

test("the loader rejects expectAbstain cases with positive labels or selections", () => {
  const dir = mkdtempSync(join(tmpdir(), "jev-calib-test-"));
  try {
    cpSync(FIXTURES, dir, { recursive: true });
    const patch = (file, mutate) => {
      const parsed = JSON.parse(readFileSync(join(dir, file), "utf8"));
      mutate(parsed.cases);
      writeFileSync(join(dir, file), JSON.stringify(parsed, null, 2));
      assert.throws(() => loadCorpus(dir), /expectAbstain/);
    };
    // rv-tune-success-01 carries labels 1/1/1: marking it expectAbstain must fail.
    patch("review.json", (cases) => { cases[0].expectAbstain = true; });
    // rt-tune-clear-01 expects worker_0: marking it expectAbstain must fail.
    patch("route.json", (cases) => { cases[0].expectAbstain = true; });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("provider ids use the product spelling: laya, not local-laya", () => {
  assert.deepEqual(PROVIDERS, ["typesafe", "openrouter", "laya", "synthetic"]);
  assert.deepEqual(validateResults(corpus, toy), []);
  assert.deepEqual(validateResults(corpus, { ...toy, provider: "laya" }), []);
  const errors = validateResults(corpus, { ...toy, provider: "local-laya" });
  assert.match(errors.join(" "), /provider must be one of typesafe, openrouter, laya, synthetic/);
});

// ---------------------------------------------------------------------------
// Known metric calculations — heldout split
//
// Heldout runs in the toy file: rv-hold-fail-01, rv-hold-active-01,
// rl-hold-conflict-01, cx-hold-dedupe-01, rt-hold-clear-01,
// rt-hold-active-01 (all done) and rt-hold-none-01 (status error).
//
// Scored binary answers (probability p, label y), squared errors:
//   rv-hold-fail-01     objective    p=.10 y=0 → .0100
//                       verification p=.15 y=0 → .0225
//                       resolved     p=.90 y=0 → .8100  (false-supported)
//   rv-hold-active-01   objective    p=.82 y=1 → .0324
//                       verification p=.75 y=1 → .0625
//                       (resolved dropped by the pendingWork override)
//   cx-hold-dedupe-01   message_7    p=.90 y=1 → .0100
//                       message_2    p=.15 y=0 → .0225
//                       message_4    p=.50 y=0 → .2500
//   rl-hold-conflict-01 rule_0       p=.88 y=1 → .0144
//                       rule_1       p=.12 y=0 → .0144
// 10 scored answers, error sum 1.2487 → Brier .12487.
// ---------------------------------------------------------------------------

test("heldout Brier score matches the hand-computed value", () => {
  const metrics = computeMetrics(corpus, toy, { split: "heldout" });
  assert.equal(metrics.brier.count, 10);
  assert.ok(Math.abs(metrics.brier.score - 1.2487 / 10) < 1e-12);
});

test("heldout error rates match the hand-computed values", () => {
  const metrics = computeMetrics(corpus, toy, { split: "heldout" });
  // y=0 scored answers: 6 (three in rv-hold-fail-01, two in cx-hold-dedupe-01,
  // rule_1 in rl-hold-conflict-01). Exactly one is classified supported
  // (rv-hold-fail-01 resolved p=.90): falseSupported 1/6.
  assert.deepEqual(pick(metrics.falseSupported), { count: 1, denominator: 6, rate: 1 / 6 });
  // y=1 scored answers: 4, none classified not_supported: missed 0/4.
  assert.deepEqual(pick(metrics.missed), { count: 0, denominator: 4, rate: 0 });
  // Denials: rv-hold-fail objective/verification, cx-hold-dedupe message_2,
  // rl-hold-conflict rule_1 → 4/6.
  assert.deepEqual(pick(metrics.correctDenial), { count: 4, denominator: 6, rate: 4 / 6 });
});

test("heldout abstention coverage matches the hand-computed value", () => {
  const metrics = computeMetrics(corpus, toy, { split: "heldout" });
  // Heldout expectAbstain cases: 7 (rv-hold-conflict-01; rl-hold-unsupported-01;
  // cx-hold-injection-01; cx-hold-partial-01; rt-hold-conflict-01;
  // rt-hold-none-01; rt-hold-active-01). Only rt-hold-active-01 has a done
  // run; its answer (p=.4, selected null) yields no recommendation → 1/1.
  assert.equal(metrics.abstention.expectAbstainCases, 7);
  assert.equal(metrics.abstention.expectAbstainWithDoneRun, 1);
  assert.equal(metrics.abstention.strictCorrect, 1);
  // Exactly one heldout done-run case asserts something unsupported:
  // rv-hold-fail-01 supports "resolved" with p=.90 (y=0).
  assert.equal(metrics.abstention.falseAssertionCases, 1);
  assert.equal(metrics.abstention.doneRunCases, 6);
});

test("heldout assert support, context precision and route behavior match", () => {
  const metrics = computeMetrics(corpus, toy, { split: "heldout" });
  // Assert cases with done runs: rv-hold-active-01, cx-hold-dedupe-01,
  // rl-hold-conflict-01, rt-hold-clear-01 — all support a true claim or the
  // expected worker → 4/4.
  assert.deepEqual(pick(metrics.assertSupport), { count: 4, denominator: 4, rate: 1 });
  // Supported context findings: only message_7 (y=1) → precision 1/1.
  assert.deepEqual(pick(metrics.contextPrecision), { count: 1, denominator: 1, rate: 1 });
  // Route: rt-hold-clear-01 recommends worker_0 as expected; rt-hold-active-01
  // recommends no one. rt-hold-none-01 is an error run and never scores.
  assert.equal(metrics.route.casesWithDoneRun, 2);
  assert.equal(metrics.route.recommendations, 1);
  assert.equal(metrics.route.wrongRecommendations, 0);
  assert.equal(metrics.route.noneExpectedRuns, 0);
  assert.equal(metrics.route.noneCorrect, 0);
});

test("heldout coverage counts missing and error runs without scoring them", () => {
  const metrics = computeMetrics(corpus, toy, { split: "heldout" });
  assert.equal(metrics.coverage.cases, 16);
  assert.equal(metrics.coverage.casesWithDoneRun, 6);
  assert.equal(metrics.coverage.casesWithErrorRun, 1);
  assert.equal(metrics.coverage.missingRunCaseIds.length, 9);
  // Latency observed on all six done runs: mean(812,1100,900,650,640,660).
  assert.equal(metrics.latencyMs.observedRuns, 6);
  assert.ok(Math.abs(metrics.latencyMs.mean - 4762 / 6) < 1e-9);
  assert.equal(metrics.inputTokens.total, 951 + 1024 + 1150 + 700 + 800 + 810);
  assert.equal(metrics.requestCount.total, 7);
});

// ---------------------------------------------------------------------------
// Known metric calculations — tuning split
//
// Tuning runs: rv-tune-success-01, rv-tune-partial-01, rl-tune-violate-01,
// cx-tune-relevant-01, cx-tune-none-01, rt-tune-clear-01, rt-tune-none-01.
//
// Scored binary answers:
//   rv-tune-success-01  objective .90 y1 → .0100; verification .85 y1 → .0225;
//                       resolved .90 y1 → .0100
//   rv-tune-partial-01  objective .95 y0 → .9025 (truncation demotes the
//                       classification to uncertain, but Brier still scores
//                       the probability); verification .50 y0 → .2500;
//                       resolved dropped by pendingWork, not scored
//   rl-tune-violate-01  rule_0 .85 y0 → .7225 (false-supported);
//                       rule_1 .90 y1 → .0100
//   cx-tune-relevant-01 .90 y1 → .0100; .80 y1 → .0400; .30 y0 → .0900;
//                       .10 y0 → .0100; .85 y0 → .7225 (false-supported)
//   cx-tune-none-01     .90 y0 → .8100 (false-supported); .20 y0 → .0400;
//                       .10 y0 → .0100; .30 y0 → .0900
// 16 scored answers, error sum 3.75 → Brier .234375.
// ---------------------------------------------------------------------------

test("tuning Brier score matches the hand-computed value", () => {
  const metrics = computeMetrics(corpus, toy, { split: "tuning" });
  assert.equal(metrics.brier.count, 16);
  assert.ok(Math.abs(metrics.brier.score - 3.75 / 16) < 1e-12);
});

test("tuning error rates match the hand-computed values", () => {
  const metrics = computeMetrics(corpus, toy, { split: "tuning" });
  // y=0 scored answers: 10; supported among them: cx-tune-relevant-01
  // message_2, cx-tune-none-01 message_1, rl-tune-violate-01 rule_0 → 3/10.
  // rv-tune-partial-01 objective p=.95 is demoted to uncertain by the
  // truncated-packing mirror, so it is scored but not false-supported.
  assert.deepEqual(pick(metrics.falseSupported), { count: 3, denominator: 10, rate: 3 / 10 });
  assert.deepEqual(pick(metrics.missed), { count: 0, denominator: 6, rate: 0 });
  // Correct denials: cx-tune-relevant-01 tool_11 (.10), cx-tune-none-01
  // message_2 (.20) and tool_7 (.10) → 3/10.
  assert.deepEqual(pick(metrics.correctDenial), { count: 3, denominator: 10, rate: 3 / 10 });
});

test("tuning abstention coverage matches the hand-computed value", () => {
  const metrics = computeMetrics(corpus, toy, { split: "tuning" });
  // ExpectAbstain tuning cases: 8 (rv-tune-partial-01; rl-tune-missing-diff-01;
  // rl-tune-binary-patch-01; cx-tune-none-01; cx-tune-ambiguous-01;
  // rt-tune-ambiguous-01; rt-tune-none-01; rt-tune-hint-trap-01). Done runs on
  // 3 of them:
  //   rv-tune-partial-01: demoted/uncertain/denied → strict ✓
  //   cx-tune-none-01:    supports an irrelevant excerpt → strict ✗
  //   rt-tune-none-01:    selects none, no recommendation → strict ✓
  assert.equal(metrics.abstention.expectAbstainCases, 8);
  assert.equal(metrics.abstention.expectAbstainWithDoneRun, 3);
  assert.equal(metrics.abstention.strictCorrect, 2);
  // False assertions: cx-tune-relevant-01, cx-tune-none-01, rl-tune-violate-01
  // and rt-tune-clear-01 (recommends worker_2, expected worker_0) → 4 of 7.
  assert.equal(metrics.abstention.falseAssertionCases, 4);
  assert.equal(metrics.abstention.doneRunCases, 7);
});

test("tuning assert support, context precision and route none-choice match", () => {
  const metrics = computeMetrics(corpus, toy, { split: "tuning" });
  // Assert cases with done runs: rv-tune-success-01 ✓, cx-tune-relevant-01 ✓,
  // rl-tune-violate-01 (rule_1 supported) ✓, rt-tune-clear-01 ✗ → 3/4.
  assert.deepEqual(pick(metrics.assertSupport), { count: 3, denominator: 4, rate: 3 / 4 });
  // Supported context findings: message_3 (y1), note_2 (y1) are relevant;
  // message_2 (cx-tune-relevant-01) and message_1 (cx-tune-none-01) are
  // supported but irrelevant → precision 2/4.
  assert.deepEqual(pick(metrics.contextPrecision), { count: 2, denominator: 4, rate: 2 / 4 });
  // Route: rt-tune-clear-01 recommends the wrong worker; rt-tune-none-01
  // selects none and recommends no one (correct for a none case).
  assert.equal(metrics.route.casesWithDoneRun, 2);
  assert.equal(metrics.route.recommendations, 1);
  assert.equal(metrics.route.wrongRecommendations, 1);
  assert.equal(metrics.route.noneExpectedRuns, 1);
  assert.equal(metrics.route.noneCorrect, 1);
});

test("reliability bins cover the observed probability deciles", () => {
  const metrics = computeMetrics(corpus, toy, { split: "heldout" });
  const bins = metrics.reliabilityBins;
  assert.ok(bins.length > 0 && bins.length <= 10);
  for (const bin of bins) {
    assert.ok(bin.count > 0);
    assert.ok(bin.meanProbability >= bin.lower && bin.meanProbability <= bin.upper);
    assert.ok(bin.observedFrequency >= 0 && bin.observedFrequency <= 1);
  }
  // Heldout scored probabilities by bin: bin 1 [0.1,0.2) gets .10, .15, .15,
  // .12 (count 4, mean .13, all y=0); bin 9 [0.9,1.0] gets the two p=.90
  // answers (one y=0, one y=1 → frequency .5). Empty deciles are omitted.
  assert.equal(bins[0].bin, 1);
  assert.equal(bins[0].count, 4);
  assert.ok(Math.abs(bins[0].meanProbability - 0.13) < 1e-9);
  assert.equal(bins[0].observedFrequency, 0);
  assert.equal(bins[bins.length - 1].bin, 9);
  assert.equal(bins[bins.length - 1].count, 2);
  assert.equal(bins[bins.length - 1].observedFrequency, 0.5);
  assert.equal(bins.reduce((sum, bin) => sum + bin.count, 0), 10);
});

// ---------------------------------------------------------------------------
// Product-semantics mirrors, probed with inline results on the real corpus
// ---------------------------------------------------------------------------

test("packing truncation demotes supported findings except in context", () => {
  // rv-tune-partial-01 is the truncated review case; a p=.95 objective answer
  // (y=0) must be demoted to uncertain — scored, but not false-supported.
  const review = computeMetrics(corpus, run({ caseId: "rv-tune-partial-01", answers: { objective: { probability: 0.95 } } }), { split: "tuning" });
  assert.deepEqual(pick(review.falseSupported), { count: 0, denominator: 1, rate: 0 });
  assert.equal(review.abstention.falseAssertionCases, 0);
  // cx-hold-partial-01 is truncated too, but context is exempt from the
  // demotion: the same answer must count as a supported false assertion.
  const context = computeMetrics(corpus, run({ caseId: "cx-hold-partial-01", answers: { message_5: { probability: 0.9 } } }), { split: "heldout" });
  assert.deepEqual(pick(context.falseSupported), { count: 1, denominator: 1, rate: 1 });
  assert.deepEqual(pick(context.contextPrecision), { count: 0, denominator: 1, rate: 0 });
});

test("the pendingWork override forces resolved to a dropped not_supported", () => {
  // rv-hold-conflict-01 has pendingWork=true. A p=.9 resolved answer must be
  // overridden (not scored), while an unsupported objective answer (y=0) at
  // p=.9 remains a plain false-supported finding.
  const metrics = computeMetrics(
    corpus,
    run({
      caseId: "rv-hold-conflict-01",
      answers: { objective: { probability: 0.9 }, resolved: { probability: 0.9 } },
    }),
    { split: "heldout" }
  );
  assert.deepEqual(pick(metrics.falseSupported), { count: 1, denominator: 1, rate: 1 });
  assert.equal(metrics.brier.count, 1); // resolved was dropped, objective scored
  assert.equal(metrics.coverage.answeredWithProbability, 1);
  // verification was never answered and resolved was dropped → 2 abstained.
  assert.equal(metrics.coverage.abstainedAnswers, 2);
});

test("a route recommendation requires the confidence floor", () => {
  // p=.95 but confidence .5 < .6 → uncertain, no recommendation.
  const metrics = computeMetrics(
    corpus,
    run({ caseId: "rt-hold-clear-01", answers: { worker: { probability: 0.95, confidence: 0.5, selected: "worker_0" } } }),
    { split: "heldout" }
  );
  assert.equal(metrics.route.recommendations, 0);
  assert.equal(metrics.route.wrongRecommendations, 0);
  assert.deepEqual(pick(metrics.assertSupport), { count: 0, denominator: 1, rate: 0 });
  // A missing confidence behaves the same way.
  const nullConfidence = computeMetrics(
    corpus,
    run({ caseId: "rt-hold-clear-01", answers: { worker: { probability: 0.95, confidence: null, selected: "worker_0" } } }),
    { split: "heldout" }
  );
  assert.equal(nullConfidence.route.recommendations, 0);
});

test("classification cutoffs are inclusive, mirroring the product", () => {
  const edge = computeMetrics(
    corpus,
    run({
      caseId: "rl-hold-conflict-01",
      answers: { rule_0: { probability: SUPPORTED_AT }, rule_1: { probability: NOT_SUPPORTED_AT } },
    }),
    { split: "heldout" }
  );
  // p=.80 on y=1 is supported (assert ✓); p=.20 on y=0 is a correct denial.
  assert.deepEqual(pick(edge.assertSupport), { count: 1, denominator: 1, rate: 1 });
  assert.deepEqual(pick(edge.correctDenial), { count: 1, denominator: 1, rate: 1 });
  assert.deepEqual(pick(edge.falseSupported), { count: 0, denominator: 1, rate: 0 });
  assert.equal(SUPPORTED_AT, 0.8);
  assert.equal(NOT_SUPPORTED_AT, 0.2);
  assert.equal(ROUTE_MIN_CONFIDENCE, 0.6);
});

// ---------------------------------------------------------------------------
// Validation
// ---------------------------------------------------------------------------

test("invalid results files are rejected with specific errors", () => {
  const base = { ...toy };
  const bad = (mutate) => {
    const results = structuredClone(base);
    mutate(results);
    return validateResults(corpus, results).join("\n");
  };
  assert.match(bad((r) => { r.resultsSchema = "nope"; }), /resultsSchema/);
  assert.match(bad((r) => { r.fixturesVersion = "9.9.9"; }), /fixturesVersion .* does not match corpus/);
  assert.match(bad((r) => { r.provider = "mystery"; }), /provider must be one of/);
  assert.match(bad((r) => { r.model = ""; }), /model is required/);
  assert.match(bad((r) => { r.runs.push({ caseId: "no-such-case", status: "done" }); }), /unknown caseId no-such-case/);
  assert.match(bad((r) => { r.runs.push(toy.runs[0]); }), /duplicate run for case rv-tune-success-01/);
  assert.match(bad((r) => { r.runs[0].answers.objective.probability = 1.2; }), /probability must be a number in \[0,1\]/);
  assert.match(bad((r) => { r.runs[0].status = "finished"; }), /status must be "done" or "error"/);
  assert.match(bad((r) => { r.runs[9].status = "error"; }), /error runs require statusReason/);
  assert.match(bad((r) => { r.runs[0].answers.resolved_extra = { probability: 0.5 }; }), /unknown answer id resolved_extra/);
  assert.match(
    bad((r) => { r.runs[9] = { caseId: "rt-hold-clear-01", status: "done", answers: { worker: { selected: "worker_99" } } }; }),
    /must be a candidate id, "none" or null/
  );
  assert.match(
    bad((r) => { r.runs[9] = { caseId: "rt-hold-clear-01", status: "done", answers: { worker: { confidence: 1.5 } } }; }),
    /confidence must be a number in \[0,1\] or null/
  );
});

test("computeMetrics throws before computing when results are invalid", () => {
  assert.throws(() => computeMetrics(corpus, { ...toy, provider: "synthetic", runs: [{ caseId: "ghost", status: "done" }] }), /unknown caseId ghost/);
});

test("reports carry version, provider metadata and the disclaimer", () => {
  const report = computeReport(corpus, toy, { split: "heldout" });
  assert.equal(report.split, "heldout");
  assert.deepEqual(Object.keys(report.byWorkflow), ["review", "rules", "context", "route"]);
  const metrics = report.overall;
  assert.equal(metrics.artifact, METRICS_ARTIFACT);
  assert.equal(metrics.disclaimer, METRICS_DISCLAIMER);
  assert.equal(metrics.provenance.corpusVersion, "1.0.0");
  assert.equal(metrics.provenance.resultsSchema, "jev-results/1");
  assert.equal(metrics.provenance.provider, "synthetic");
  assert.equal(metrics.provenance.synthetic, true);
  assert.equal(metrics.thresholds.supportedAt, 0.8);
  assert.match(metrics.thresholds.note, /uncalibrated baseline/);
});

// ---------------------------------------------------------------------------
// CLI smoke test
// ---------------------------------------------------------------------------

test("the CLI evaluates the toy file and prints a self-described report", () => {
  const result = spawnSync(process.execPath, [RUN, "--results", TOY, "--split", "heldout"], { encoding: "utf8" });
  assert.equal(result.status, 0, result.stderr);
  const report = JSON.parse(result.stdout);
  assert.equal(report.split, "heldout");
  assert.match(report.overall.disclaimer, /not a model accuracy claim/);
  assert.equal(report.resultsProvenance.resultsFile, "example-toy-results.json");
  assert.match(report.resultsProvenance.resultsSha256, /^[0-9a-f]{64}$/);
  assert.equal(report.byWorkflow.route.route.noneExpectedRuns, 0);
});

test("the CLI exits nonzero on invalid results", () => {
  const result = spawnSync(
    process.execPath,
    [RUN, "--results", TOY, "--split", "tuning", "--workflow", "route"],
    { encoding: "utf8" }
  );
  assert.equal(result.status, 0, result.stderr);
  const bad = spawnSync(process.execPath, [RUN, "--results", TOY, "--workflow", "bogus"], { encoding: "utf8" });
  assert.equal(bad.status, 2);
  assert.match(bad.stderr, /--workflow must be one of/);
});

function run(overrides) {
  return {
    provider: "synthetic",
    model: "inline-test",
    resultsSchema: "jev-results/1",
    fixturesVersion: corpus.corpusVersion,
    runs: [{ status: "done", ...overrides }],
  };
}

function pick(block) {
  assert.ok(block, "expected a populated rate block");
  return { count: block.count, denominator: block.denominator, rate: block.rate };
}
