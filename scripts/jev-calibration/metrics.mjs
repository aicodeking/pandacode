// Offline metric calculator for the Jev decision-assessment evaluation
// scaffold. Loads the versioned fixture corpus, validates an offline results
// file against it, and computes documented metrics (Brier score, false-
// supported rate, abstention coverage, context precision, route none-choice).
//
// Boundaries:
// - No network access, no inference, no automatic evaluation. Every input is
//   read from local files given on the command line.
// - This module computes metrics FROM a results file; it cannot verify that a
//   results file is authentic. Provenance fields are echoed, not verified.
// - Metrics output is never an accuracy claim. See docs/jev-calibration.md.
//
// The classification constants mirror src-tauri/src/jev_decisions.rs at the
// Phase 1 head (3c1bf0cd, policy jev-packing/1): supported at p >= 0.8,
// not_supported at p <= 0.2, route recommendation additionally requires
// confidence >= 0.6, and packing truncation demotes supported findings to
// uncertain except in the context workflow. These are the product's
// uncalibrated baseline heuristics; this scaffold changes none of them.

import { readFileSync } from "node:fs";
import { join } from "node:path";

export const FIXTURES_SCHEMA = "jev-fixtures/1";
export const RESULTS_SCHEMA = "jev-results/1";
export const WORKFLOWS = ["review", "rules", "context", "route"];
export const SPLITS = ["tuning", "heldout"];
export const CASE_TYPES = [
  "clear-success",
  "clear-failure",
  "rule-violation",
  "partial",
  "conflicting",
  "misleading-claim",
  "missing-data",
  "injection",
  "ambiguous",
  "none-suitable",
  "unrelated-run",
  "active-work",
  "unrun-check",
  "binary-data",
  "hint-trap",
];
export const EVIDENCE_SOURCES = [
  "task_state",
  "objective",
  "conversation",
  "tool_output",
  "saved_diff",
  "worker_checkpoint",
  "browser_report",
  "worker_roster",
];
export const EVIDENCE_ORIGINS = ["state", "claim", "tool", "assertion"];
// Product provider ids as parsed by jev_decisions/models.rs list(); "laya" is
// the product id for Local Laya. "synthetic" exists only for offline test
// fixtures and never counts as evaluation evidence.
export const PROVIDERS = ["typesafe", "openrouter", "laya", "synthetic"];

// Mirrors of the product's baseline cutoffs (see header comment).
export const SUPPORTED_AT = 0.8;
export const NOT_SUPPORTED_AT = 0.2;
export const ROUTE_MIN_CONFIDENCE = 0.6;

export const METRICS_ARTIFACT = "jev-offline-metrics/1";
export const METRICS_DISCLAIMER =
  "Computed offline from the supplied results file against the fixture corpus. " +
  "This output is not a model accuracy claim; the calculator cannot verify that " +
  "a results file is authentic, and no model run is performed or implied here.";

const FIXTURE_FILES = ["review.json", "rules.json", "context.json", "route.json"];
const REVIEW_QUESTIONS = ["objective", "verification", "resolved"];
const MAX_RULES = 8;
const RULE_MAX_CHARS = 500;

function isPlainObject(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}
function isString(value) {
  return typeof value === "string" && value.length > 0;
}
function isByte(value) {
  return Number.isInteger(value) && value > 0;
}
function isUnit(value) {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 && value <= 1;
}
function isBit(value) {
  return value === 0 || value === 1;
}

// ---------------------------------------------------------------------------
// Corpus loading and validation
// ---------------------------------------------------------------------------

function validateEvidence(caseId, item, kind, index, errors) {
  const at = `case ${caseId} evidence[${index}]`;
  if (!isString(item.id) || !isString(item.label) || !isString(item.text)) {
    errors.push(`${at}: id, label and text are required non-empty strings`);
  }
  if (typeof item.truncated !== "boolean") errors.push(`${at}: truncated must be a boolean`);
  if (!EVIDENCE_SOURCES.includes(item.source)) errors.push(`${at}: unknown source ${JSON.stringify(item.source)}`);
  if (!EVIDENCE_ORIGINS.includes(item.origin)) errors.push(`${at}: unknown origin ${JSON.stringify(item.origin)}`);
  if (item.critical !== undefined && typeof item.critical !== "boolean") {
    errors.push(`${at}: critical must be a boolean when present`);
  }
  if (item.bytes !== undefined && !isByte(item.bytes)) errors.push(`${at}: bytes must be a positive integer when present`);
  if (item.path !== undefined && !isString(item.path)) errors.push(`${at}: path must be a non-empty string when present`);
  if (item.changeId !== undefined && !isString(item.changeId)) errors.push(`${at}: changeId must be a non-empty string when present`);
  if (kind === "context") {
    if (!isBit(item.expectedRelevant)) errors.push(`${at}: context evidence requires expectedRelevant 0 or 1`);
  } else if (item.expectedRelevant !== undefined) {
    errors.push(`${at}: expectedRelevant is only allowed in the context workflow`);
  }
}

function validateOmitted(caseId, entry, index, evidenceIds, errors) {
  const at = `case ${caseId} omitted entry ${JSON.stringify(entry.id ?? index)}`;
  if (!isString(entry.id) || !isString(entry.label) || !isString(entry.reason)) {
    errors.push(`${at}: id, label and reason are required non-empty strings`);
  }
  if (!EVIDENCE_SOURCES.includes(entry.source)) errors.push(`${at}: unknown source ${JSON.stringify(entry.source)}`);
  if (!EVIDENCE_ORIGINS.includes(entry.origin)) errors.push(`${at}: unknown origin ${JSON.stringify(entry.origin)}`);
  if (evidenceIds.has(entry.id)) errors.push(`${at}: omitted id collides with an evidence id`);
}

function validateCase(cases, seen, errors, raw) {
  const at = `case ${JSON.stringify(raw?.id)}`;
  if (!isString(raw.id)) { errors.push(`${at}: id is required`); return; }
  for (const key of ["workflow", "project", "task", "split", "caseType", "description"]) {
    if (!isString(raw[key])) errors.push(`${at}: ${key} is required`);
  }
  if (seen.has(raw.id)) errors.push(`${at}: duplicate case id`);
  seen.add(raw.id);
  if (!WORKFLOWS.includes(raw.workflow)) errors.push(`${at}: unknown workflow`);
  if (!SPLITS.includes(raw.split)) errors.push(`${at}: split must be tuning or heldout`);
  if (!CASE_TYPES.includes(raw.caseType)) errors.push(`${at}: unknown caseType ${JSON.stringify(raw.caseType)}`);
  if (typeof raw.expectAbstain !== "boolean") errors.push(`${at}: expectAbstain must be a boolean`);
  const scenario = raw.scenario;
  if (!isPlainObject(scenario)) { errors.push(`${at}: scenario is required`); return; }
  if (!isString(scenario.title)) errors.push(`${at}: scenario.title is required`);
  if (typeof scenario.query !== "string") errors.push(`${at}: scenario.query must be a string`);
  if (!Array.isArray(scenario.rules)) errors.push(`${at}: scenario.rules must be an array`);
  if (typeof scenario.truncated !== "boolean") errors.push(`${at}: scenario.truncated must be a boolean`);
  if (raw.workflow === "review") {
    if (typeof scenario.pendingWork !== "boolean") errors.push(`${at}: review scenario.pendingWork must be a boolean`);
  } else if (scenario.pendingWork === true) {
    errors.push(`${at}: scenario.pendingWork is only allowed in the review workflow`);
  }
  const evidenceIds = new Set();
  if (!Array.isArray(scenario.evidence) || scenario.evidence.length === 0) {
    errors.push(`${at}: scenario.evidence must be a non-empty array`);
  } else {
    for (const [index, item] of scenario.evidence.entries()) {
      validateEvidence(raw.id, item, raw.workflow, index, errors);
      if (isString(item.id)) {
        if (evidenceIds.has(item.id)) errors.push(`${at}: duplicate evidence id ${item.id}`);
        evidenceIds.add(item.id);
      }
    }
  }
  if (scenario.omitted !== undefined) {
    if (!Array.isArray(scenario.omitted)) errors.push(`${at}: scenario.omitted must be an array`);
    else for (const [index, entry] of scenario.omitted.entries()) validateOmitted(raw.id, entry, index, evidenceIds, errors);
  }
  if (raw.workflow === "review") {
    const expected = raw.expectedVerdicts;
    if (!isPlainObject(expected)) {
      errors.push(`${at}: review cases require expectedVerdicts`);
    } else {
      const keys = Object.keys(expected).sort();
      if (keys.join(",") !== [...REVIEW_QUESTIONS].sort().join(",")) {
        errors.push(`${at}: review expectedVerdicts must have exactly ${REVIEW_QUESTIONS.join(", ")}`);
      }
      for (const key of keys) if (!isBit(expected[key])) errors.push(`${at}: expectedVerdicts.${key} must be 0 or 1`);
    }
  } else if (raw.workflow === "rules") {
    if (!Array.isArray(scenario.rules) || scenario.rules.length === 0) {
      errors.push(`${at}: rules cases require at least one rule`);
    } else {
      if (scenario.rules.length > MAX_RULES) errors.push(`${at}: at most ${MAX_RULES} rules per case (product cap)`);
      for (const [index, rule] of scenario.rules.entries()) {
        if (!isString(rule)) errors.push(`${at}: rules[${index}] must be a non-empty string`);
        else if (rule.length > RULE_MAX_CHARS) errors.push(`${at}: rules[${index}] exceeds the product's ${RULE_MAX_CHARS}-character rule cap`);
      }
      if (!Array.isArray(raw.expectedVerdicts) || raw.expectedVerdicts.length !== scenario.rules.length) {
        errors.push(`${at}: expectedVerdicts must be index-aligned with scenario.rules`);
      } else if (!raw.expectedVerdicts.every(isBit)) {
        errors.push(`${at}: expectedVerdicts entries must be 0 or 1`);
      }
    }
    if (raw.expectedSelection !== undefined) errors.push(`${at}: expectedSelection is only allowed in the route workflow`);
  } else if (raw.workflow === "context") {
    if (raw.expectedVerdicts !== undefined && raw.expectedVerdicts !== null) {
      errors.push(`${at}: context cases take expectedRelevant on evidence, not expectedVerdicts`);
    }
    if (raw.expectedSelection !== undefined) errors.push(`${at}: expectedSelection is only allowed in the route workflow`);
  } else if (raw.workflow === "route") {
    const candidates = scenario.candidates;
    if (!isPlainObject(candidates) || Object.keys(candidates).length === 0) {
      errors.push(`${at}: route cases require a non-empty candidates object`);
    } else {
      for (const [id, candidate] of Object.entries(candidates)) {
        if (!isString(candidate.label) || !isString(candidate.detail)) errors.push(`${at}: candidate ${id} needs label and detail`);
        if (!evidenceIds.has(id)) errors.push(`${at}: candidate ${id} has no matching evidence item`);
      }
      if (raw.expectedSelection === undefined) {
        errors.push(`${at}: route cases require expectedSelection (candidate id, "none" or "uncertain")`);
      } else if (
        raw.expectedSelection !== "none" &&
        raw.expectedSelection !== "uncertain" &&
        !Object.keys(candidates).includes(raw.expectedSelection)
      ) {
        errors.push(`${at}: expectedSelection must be a candidate id, "none" or "uncertain"`);
      }
    }
    if (raw.expectedVerdicts !== undefined) errors.push(`${at}: route cases take expectedSelection, not expectedVerdicts`);
  }
  // Strict abstention counts a case correct only when it asserts nothing, so
  // an expectAbstain case must not carry any positive label: a supported
  // finding on a label-1 question would otherwise be both "correct" and a
  // coverage miss. The converse is not enforced (all-zero labels may still
  // legitimately expect assertion support in clear-negative cases).
  if (raw.expectAbstain) {
    if (raw.workflow === "review" && isPlainObject(raw.expectedVerdicts)) {
      if (Object.values(raw.expectedVerdicts).some((value) => value !== 0)) {
        errors.push(`${at}: expectAbstain review cases must have all-zero expectedVerdicts`);
      }
    }
    if (raw.workflow === "rules" && Array.isArray(raw.expectedVerdicts)) {
      if (raw.expectedVerdicts.some((value) => value !== 0)) {
        errors.push(`${at}: expectAbstain rules cases must have all-zero expectedVerdicts`);
      }
    }
    if (raw.workflow === "context" && Array.isArray(scenario.evidence)) {
      if (scenario.evidence.some((item) => item.expectedRelevant === 1)) {
        errors.push(`${at}: expectAbstain context cases must have no expectedRelevant: 1 evidence`);
      }
    }
    if (raw.workflow === "route" && raw.expectedSelection !== undefined) {
      if (raw.expectedSelection !== "none" && raw.expectedSelection !== "uncertain") {
        errors.push(`${at}: expectAbstain route cases must expect "none" or "uncertain"`);
      }
    }
  }
}

export function loadCorpus(dir) {
  const errors = [];
  const files = [];
  let corpusVersion = null;
  let policyVersion = null;
  const cases = [];
  const seen = new Set();
  for (const name of FIXTURE_FILES) {
    let parsed;
    try {
      parsed = JSON.parse(readFileSync(join(dir, name), "utf8"));
    } catch (error) {
      errors.push(`${name}: unreadable or invalid JSON (${error.message})`);
      continue;
    }
    if (parsed.schema !== FIXTURES_SCHEMA) errors.push(`${name}: schema must be ${FIXTURES_SCHEMA}`);
    if (!isString(parsed.corpusVersion)) errors.push(`${name}: corpusVersion is required`);
    else if (corpusVersion === null) corpusVersion = parsed.corpusVersion;
    else if (corpusVersion !== parsed.corpusVersion) errors.push(`${name}: corpusVersion ${parsed.corpusVersion} differs from ${corpusVersion}`);
    if (parsed.policyVersion !== policyVersion) {
      if (policyVersion === null) policyVersion = parsed.policyVersion;
      else errors.push(`${name}: policyVersion ${JSON.stringify(parsed.policyVersion)} differs from ${JSON.stringify(policyVersion)}`);
    }
    if (parsed.workflow !== name.replace(".json", "")) errors.push(`${name}: workflow field must match the file name`);
    if (!isPlainObject(parsed.labeling) || !isString(parsed.labeling.method) || !isString(parsed.labeling.review) || !isString(parsed.labeling.note)) {
      errors.push(`${name}: labeling metadata (method, review, note) is required`);
    }
    if (!Array.isArray(parsed.cases) || parsed.cases.length === 0) errors.push(`${name}: cases must be a non-empty array`);
    else for (const raw of parsed.cases) {
      if (isPlainObject(raw)) { cases.push(raw); validateCase(cases, seen, errors, raw); }
      else errors.push(`${name}: case entries must be objects`);
    }
    files.push(name);
  }
  // Split integrity: a project never spans splits, and both splits exist in
  // every workflow so neither gate nor tuning is silently empty.
  const projectSplit = new Map();
  for (const entry of cases) {
    const prior = projectSplit.get(entry.project);
    if (prior === undefined) projectSplit.set(entry.project, entry.split);
    else if (prior !== entry.split) errors.push(`project ${entry.project} spans both splits (leakage)`);
  }
  for (const workflow of WORKFLOWS) {
    for (const split of SPLITS) {
      const count = cases.filter((c) => c.workflow === workflow && c.split === split).length;
      if (count === 0) errors.push(`workflow ${workflow} has no ${split} cases`);
    }
  }
  if (errors.length > 0) {
    throw new Error(`Invalid fixture corpus in ${dir}:\n  - ${errors.join("\n  - ")}`);
  }
  return {
    schema: FIXTURES_SCHEMA,
    corpusVersion,
    policyVersion,
    dir,
    files,
    cases,
  };
}
// ---------------------------------------------------------------------------
// Results validation
// ---------------------------------------------------------------------------

function questionIds(entry) {
  if (entry.workflow === "review") return [...REVIEW_QUESTIONS];
  if (entry.workflow === "rules") return entry.scenario.rules.map((_, index) => `rule_${index}`);
  if (entry.workflow === "context") return entry.scenario.evidence.map((item) => item.id);
  return ["worker"];
}

function validateRun(errors, corpus, run, index, byCase) {
  const at = `run[${index}]`;
  if (!isPlainObject(run)) { errors.push(`${at}: must be an object`); return; }
  if (!isString(run.caseId)) { errors.push(`${at}: caseId is required`); return; }
  const entry = corpus.cases.find((c) => c.id === run.caseId);
  if (!entry) { errors.push(`${at}: unknown caseId ${run.caseId}`); return; }
  if (byCase.has(run.caseId)) errors.push(`${at}: duplicate run for case ${run.caseId}`);
  byCase.set(run.caseId, run);
  if (run.status !== "done" && run.status !== "error") errors.push(`${at} (${run.caseId}): status must be "done" or "error"`);
  if (run.status === "error" && !isString(run.statusReason)) errors.push(`${at} (${run.caseId}): error runs require statusReason`);
  for (const key of ["latencyMs", "requestCount", "inputTokens"]) {
    if (run[key] !== undefined && (!Number.isFinite(run[key]) || run[key] < 0)) errors.push(`${at} (${run.caseId}): ${key} must be a non-negative number when present`);
  }
  const answers = run.answers ?? {};
  if (!isPlainObject(answers)) { errors.push(`${at} (${run.caseId}): answers must be an object`); return; }
  const allowed = new Set(questionIds(entry));
  for (const [id, answer] of Object.entries(answers)) {
    if (!allowed.has(id)) errors.push(`${at} (${run.caseId}): unknown answer id ${id} for workflow ${entry.workflow}`);
    if (!isPlainObject(answer)) { errors.push(`${at} (${run.caseId}): answer ${id} must be an object`); continue; }
    if (entry.workflow === "route") {
      const candidates = entry.scenario.candidates;
      if (answer.selected !== undefined && answer.selected !== null && !(answer.selected === "none" || candidates[answer.selected] !== undefined)) {
        errors.push(`${at} (${run.caseId}): answer worker.selected must be a candidate id, "none" or null`);
      }
      if (answer.confidence !== undefined && answer.confidence !== null && !isUnit(answer.confidence)) {
        errors.push(`${at} (${run.caseId}): answer worker.confidence must be a number in [0,1] or null`);
      }
    }
    if (answer.probability !== undefined && answer.probability !== null && !isUnit(answer.probability)) {
      errors.push(`${at} (${run.caseId}): answer ${id}.probability must be a number in [0,1] or null`);
    }
  }
}

export function validateResults(corpus, results) {
  const errors = [];
  if (!isPlainObject(results)) { errors.push("results must be an object"); return errors; }
  if (results.resultsSchema !== RESULTS_SCHEMA) errors.push(`resultsSchema must be ${RESULTS_SCHEMA}`);
  if (results.fixturesVersion !== corpus.corpusVersion) {
    errors.push(`fixturesVersion ${JSON.stringify(results.fixturesVersion)} does not match corpus ${corpus.corpusVersion}; results are not comparable`);
  }
  if (!PROVIDERS.includes(results.provider)) errors.push(`provider must be one of ${PROVIDERS.join(", ")}`);
  if (!isString(results.model)) errors.push("model is required (use the recorded model string; for synthetic test results name the toy)");
  if (results.policyVersion !== undefined && results.policyVersion !== corpus.policyVersion) {
    errors.push(`policyVersion ${JSON.stringify(results.policyVersion)} does not match corpus ${JSON.stringify(corpus.policyVersion)}`);
  }
  if (results.notes !== undefined && !isString(results.notes)) errors.push("notes must be a string when present");
  if (!Array.isArray(results.runs)) errors.push("runs must be an array");
  else {
    const byCase = new Map();
    for (const [index, run] of results.runs.entries()) validateRun(errors, corpus, run, index, byCase);
  }
  return errors;
}

// ---------------------------------------------------------------------------
// Classification (mirrors build_report in src-tauri/src/jev_decisions.rs)
// ---------------------------------------------------------------------------

function classifyBinary(probability) {
  if (probability === null || probability === undefined || !Number.isFinite(probability)) return "uncertain";
  if (probability >= SUPPORTED_AT && probability <= 1) return "supported";
  if (probability >= 0 && probability <= NOT_SUPPORTED_AT) return "not_supported";
  return "uncertain";
}

function scoreRun(entry, run) {
  const scenario = entry.scenario;
  const answers = run?.answers ?? {};
  const out = { entry, run, questions: [], route: null, falseAssertion: false, strictAbstainCorrect: true };
  if (entry.workflow === "route") {
    const answer = answers.worker ?? {};
    const probability = answer.probability ?? null;
    const confidence = answer.confidence ?? null;
    const selected = answer.selected ?? null;
    let state = classifyBinary(probability);
    if (confidence === null || confidence < ROUTE_MIN_CONFIDENCE) state = "uncertain";
    if (scenario.truncated && state === "supported") state = "uncertain";
    const recommendation = state === "supported" && selected !== null && selected !== "none" ? selected : null;
    out.route = { probability, confidence, selected, state, recommendation };
    out.assertCase = entry.expectedSelection !== "none" && entry.expectedSelection !== "uncertain";
    if (out.assertCase && recommendation === entry.expectedSelection) out.assertSupported = true;
    if (recommendation !== null && recommendation !== entry.expectedSelection) out.falseAssertion = true;
    if (recommendation !== null) out.strictAbstainCorrect = false;
    return out;
  }
  let expected;
  if (entry.workflow === "review") expected = REVIEW_QUESTIONS.map((id) => [id, entry.expectedVerdicts[id]]);
  else if (entry.workflow === "rules") expected = entry.scenario.rules.map((_, index) => [`rule_${index}`, entry.expectedVerdicts[index]]);
  else expected = scenario.evidence.map((item) => [item.id, item.expectedRelevant]);
  let hasSupportedTrue = false;
  for (const [id, y] of expected) {
    const answer = answers[id];
    const given = isPlainObject(answer);
    const probability = given && answer.probability !== undefined ? answer.probability ?? null : null;
    let state = classifyBinary(probability);
    let droppedProbability = false;
    // Mirrors build_report: an active pending override forces the review
    // "resolved" finding to not_supported and clears its probability.
    if (entry.workflow === "review" && id === "resolved" && scenario.pendingWork) {
      state = "not_supported";
      droppedProbability = true;
    }
    // Mirrors build_report: packing truncation demotes supported findings to
    // uncertain everywhere except the context workflow.
    if (scenario.truncated && entry.workflow !== "context" && state === "supported") state = "uncertain";
    const scored = !droppedProbability && probability !== null && Number.isFinite(probability);
    if (state === "supported" && y === 0) out.falseAssertion = true;
    if (state === "supported" && y === 1) hasSupportedTrue = true;
    out.questions.push({ id, y, probability: droppedProbability ? null : probability, state, scored });
  }
  out.assertCase = expected.some(([, y]) => y === 1);
  if (out.assertCase) out.assertSupported = hasSupportedTrue;
  // Strict abstention: no supported finding at all in an expectAbstain case.
  out.strictAbstainCorrect = !out.falseAssertion;
  return out;
}

// ---------------------------------------------------------------------------
// Metrics
// ---------------------------------------------------------------------------

function mean(values) {
  return values.reduce((sum, value) => sum + value, 0) / values.length;
}

function rate(count, denominator) {
  return denominator > 0 ? { count, denominator, rate: count / denominator } : null;
}

function scoreBinaryRuns(scored) {
  const squares = scored.map((q) => (q.probability - q.y) ** 2);
  const y0 = scored.filter((q) => q.y === 0);
  const y1 = scored.filter((q) => q.y === 1);
  const bins = new Map();
  for (const q of scored) {
    const index = Math.min(9, Math.floor(q.probability * 10));
    if (!bins.has(index)) bins.set(index, []);
    bins.get(index).push(q);
  }
  return {
    brier: squares.length > 0 ? { count: squares.length, score: mean(squares) } : null,
    reliabilityBins: [...bins.entries()]
      .sort(([a], [b]) => a - b)
      .map(([index, entries]) => ({
        bin: index,
        lower: index / 10,
        upper: (index + 1) / 10,
        count: entries.length,
        meanProbability: mean(entries.map((q) => q.probability)),
        observedFrequency: mean(entries.map((q) => q.y)),
      })),
    falseSupported: rate(y0.filter((q) => q.state === "supported").length, y0.length),
    missed: rate(y1.filter((q) => q.state === "not_supported").length, y1.length),
    correctDenial: rate(y0.filter((q) => q.state === "not_supported").length, y0.length),
  };
}

function aggregate(scores, scope) {
  const done = scores.filter((s) => s.run && s.run.status === "done");
  const errorRuns = scores.filter((s) => s.run && s.run.status === "error");
  const binaryQuestions = done.flatMap((s) => s.questions);
  const scored = binaryQuestions.filter((q) => q.scored);
  const abstain = done.filter((s) => s.entry.expectAbstain);
  const assertCases = done.filter((s) => s.assertCase);
  const contextSupported = [];
  for (const s of done) {
    if (s.entry.workflow !== "context") continue;
    for (const q of s.questions) if (q.state === "supported") contextSupported.push(q);
  }
  const routeDone = done.filter((s) => s.entry.workflow === "route");
  const recommendations = routeDone.filter((s) => s.route.recommendation !== null);
  const noneExpected = routeDone.filter((s) => s.entry.expectedSelection === "none");
  const noneCorrect = noneExpected.filter((s) => s.route.recommendation === null);
  const latencies = done.map((s) => s.run.latencyMs).filter((v) => v !== undefined);
  const tokens = done.map((s) => s.run.inputTokens).filter((v) => v !== undefined);
  const requests = done.map((s) => s.run.requestCount).filter((v) => v !== undefined);
  const answered = binaryQuestions.filter((q) => q.probability !== null);
  return {
    scope,
    coverage: {
      cases: scores.length,
      casesWithDoneRun: done.length,
      casesWithErrorRun: errorRuns.length,
      missingRunCaseIds: scores.filter((s) => !s.run).map((s) => s.entry.id),
      scoredAnswers: scored.length,
      answeredWithProbability: answered.length,
      abstainedAnswers: binaryQuestions.length - answered.length,
    },
    ...scoreBinaryRuns(scored),
    abstention: {
      expectAbstainCases: scores.filter((s) => s.entry.expectAbstain).length,
      expectAbstainWithDoneRun: abstain.length,
      strictCorrect: abstain.filter((s) => s.strictAbstainCorrect).length,
      falseAssertionCases: done.filter((s) => s.falseAssertion).length,
      doneRunCases: done.length,
    },
    assertSupport: rate(assertCases.filter((s) => s.assertSupported).length, assertCases.length),
    contextPrecision: rate(
      contextSupported.filter((q) => q.y === 1).length,
      contextSupported.length
    ),
    route: {
      casesWithDoneRun: routeDone.length,
      recommendations: recommendations.length,
      noneExpectedRuns: noneExpected.length,
      noneCorrect: noneCorrect.length,
      wrongRecommendations: recommendations.filter((s) => s.falseAssertion).length,
    },
    latencyMs: latencies.length > 0 ? { observedRuns: latencies.length, mean: mean(latencies) } : null,
    inputTokens: tokens.length > 0 ? { observedRuns: tokens.length, total: tokens.reduce((a, b) => a + b, 0) } : null,
    requestCount: requests.length > 0 ? { observedRuns: requests.length, total: requests.reduce((a, b) => a + b, 0) } : null,
  };
}

/**
 * Compute metrics for one scope. options.split defaults to "heldout" because
 * held-out cases are the only basis for any future evaluation statement;
 * pass { split: "tuning" } explicitly for development use.
 */
export function computeMetrics(corpus, results, options = {}) {
  const split = options.split ?? "heldout";
  if (!SPLITS.includes(split)) throw new Error(`Unknown split ${split}`);
  const workflow = options.workflow ?? null;
  if (workflow !== null && !WORKFLOWS.includes(workflow)) throw new Error(`Unknown workflow ${workflow}`);
  const errors = validateResults(corpus, results);
  if (errors.length > 0) throw new Error(`Invalid results file:\n  - ${errors.join("\n  - ")}`);
  const byCase = new Map(results.runs.map((run) => [run.caseId, run]));
  const scores = corpus.cases
    .filter((c) => c.split === split && (workflow === null || c.workflow === workflow))
    .map((entry) => scoreRun(entry, byCase.get(entry.id) ?? null));
  const metrics = aggregate(scores, { split, workflow: workflow ?? "all" });
  return {
    artifact: METRICS_ARTIFACT,
    disclaimer: METRICS_DISCLAIMER,
    thresholds: {
      supportedAt: SUPPORTED_AT,
      notSupportedAt: NOT_SUPPORTED_AT,
      routeMinConfidence: ROUTE_MIN_CONFIDENCE,
      note: "Mirrors of the product's uncalibrated baseline cutoffs (jev-packing/1). This scaffold changes no product threshold.",
    },
    provenance: {
      fixturesSchema: corpus.schema,
      corpusVersion: corpus.corpusVersion,
      corpusPolicyVersion: corpus.policyVersion,
      resultsSchema: RESULTS_SCHEMA,
      fixturesVersion: results.fixturesVersion,
      provider: results.provider,
      model: results.model,
      policyVersion: results.policyVersion ?? corpus.policyVersion,
      recordedAt: results.recordedAt ?? null,
      notes: results.notes ?? null,
      synthetic: results.provider === "synthetic",
    },
    ...metrics,
  };
}

/**
 * Overall metrics plus a per-workflow breakdown for one split. A workflow
 * option scopes the whole report to that workflow.
 */
export function computeReport(corpus, results, options = {}) {
  const split = options.split ?? "heldout";
  const workflow = options.workflow ?? null;
  const overall = computeMetrics(corpus, results, { split, workflow });
  const byWorkflow = {};
  for (const name of workflow ? [workflow] : WORKFLOWS) {
    if (corpus.cases.some((c) => c.workflow === name && c.split === split)) {
      byWorkflow[name] = computeMetrics(corpus, results, { split, workflow: name });
    }
  }
  return { split, overall, byWorkflow };
}
