# Jev offline calibration scaffold

Offline, local-only evaluation scaffolding for the Jev decision workflows
(`review`, `rules`, `context`, `route`). It prepares the measurement work that
section 5.2 of the Jev expansion plan requires before any workflow expansion
ships (plan Phase 3/4 gates, tracked in
[hongkongkiwi/pandacode#4](https://github.com/hongkongkiwi/pandacode/issues/4)):
a versioned human-labeled synthetic fixture corpus, a metric calculator (Brier
score, false-supported rate, abstention coverage, context precision, route
none-choice, version/provider metadata), and documented held-out split and
tolerance decisions.

The plan document itself is still unmerged: it lands via
[PR #5](https://github.com/hongkongkiwi/pandacode/pull/5)
(`docs/jev-expansion-plan.md` on branch `docs/jev-expansion-plan`, view the
[file at the PR head](https://github.com/hongkongkiwi/pandacode/blob/docs/jev-expansion-plan/docs/jev-expansion-plan.md)).
This base branch does not yet contain that file, so relative citations would
be broken; this document links the PR and blob explicitly instead, and the
plan content referenced below is section 5.2 ("Calibration plan") as written
there.

**What this is not, and does not contain:**

- **No model results and no accuracy claims.** No provider was called, no
  evaluation was run, and nothing in this scaffold measures real model
  behavior. Every number in the repository under `scripts/jev-calibration/`
  comes from a hand-written synthetic example used by unit tests.
- **No network, no inference, no automatic evaluation.** The scripts read
  local JSON files and print a report. They never call the app, a provider, or
  the network, and nothing schedules or triggers them.
- **No product modifications.** No product source, settings, thresholds or
  workflow switches change. The product's `.8`/`.2` supported/not-supported
  cutoffs and the `.6` routing confidence floor are untouched and remain
  explicitly uncalibrated baseline heuristics (plan section 5.2). The
  calculator only mirrors them offline.
- **No verification of results files.** The calculator computes metrics from
  whatever results file it is given; it cannot detect fabrication. Any future
  measured claim needs its results file's provenance reviewed by a person.

## Layout

| Path | Purpose |
| --- | --- |
| `scripts/jev-calibration/fixtures/*.json` | The fixture corpus, one file per workflow (`jev-fixtures/1`, corpus `1.0.0`) |
| `scripts/jev-calibration/metrics.mjs` | Corpus loader, results validation, metric computation (pure functions) |
| `scripts/jev-calibration/run.mjs` | CLI: `node scripts/jev-calibration/run.mjs --results <file.json>` |
| `scripts/jev-calibration/examples/example-toy-results.json` | A synthetic toy results file used by unit tests; never cite it as evidence |
| `tests/jev-calibration.test.mjs` | Corpus-integrity tests plus known-answer metric tests (`npm test` discovers it) |

## Fixture corpus

`jev-fixtures/1`, corpus version `1.0.0`, policy `jev-packing/1`. 32 cases:
10 review, 7 rules, 6 context, 9 route; 16 tuning, 16 held-out. Each case is a
synthetic scenario whose evidence items mirror the shapes the product packs
(`source` kinds such as `task_state`, `conversation`, `saved_diff`,
`browser_report`, `worker_checkpoint`, `worker_roster`; `origin` classes
`state`/`claim`/`tool`/`assertion`), plus the expectation a correct report
would express.

Scenario classes drawn from the plan's gap list (section 5.2): misleading
completion claims, contradictory requirements, missing/binary patch content,
active workers, unrelated browser runs, unsupported rules, relevant older
context, ambiguous assignments, explicit no-suitable-worker cases, prompt
injection aimed at automated assessors, and partial/truncated evidence.
`caseType` records the class; `expectAbstain` marks the cases where a correct
report asserts nothing. All scenario text is synthetic — no real project
material is included — and the loader rejects any `expectAbstain` case that
carries a positive label, keeping the strict no-assertion metric well-defined.

**Labels are ground truth by construction, not judgments about models:** each
scenario states its own facts (what the diff contains, whether checks ran,
which workers are busy), and the expected verdicts follow from those facts.
They were authored with the corpus and are subject to human review on the
scaffold PR. No model produced or judged any label.

Expected fields per workflow:

- `review` — `expectedVerdicts` for `objective`, `verification`, `resolved`.
- `rules` — `expectedVerdicts` index-aligned with `scenario.rules`
  (product rule caps apply: at most 8 rules, 500 characters each).
- `context` — `expectedRelevant` on each evidence item.
- `route` — `expectedSelection`: a candidate id (`worker_0`, …), `"none"`, or
  `"uncertain"`.

### Corpus versioning

Corpus changes bump `corpusVersion` in all four files together: patch for
wording fixes that change no label, minor for added cases, major for any label
or semantic change. Results files record `fixturesVersion` and are rejected
unless it matches the corpus, because metrics from different label sets are not
comparable.

## Results files

Offline results are recorded separately from the corpus in `jev-results/1`
files:

```json
{
  "resultsSchema": "jev-results/1",
  "fixturesVersion": "1.0.0",
  "provider": "typesafe | openrouter | laya | synthetic",
  "model": "<recorded model string>",
  "policyVersion": "jev-packing/1",
  "recordedAt": "<date>",
  "notes": "<who ran it, under which authorization; optional>",
  "runs": [
    {
      "caseId": "rv-hold-partial-01",
      "status": "done | error",
      "latencyMs": 812, "requestCount": 1, "inputTokens": 951,
      "answers": { "objective": { "probability": 0.9 } }
    }
  ]
}
```

`provider` uses the product's provider ids from `jev_decisions/models.rs`
(`typesafe`, `openrouter`, `laya` — the id for Local Laya). `provider`
`"synthetic"` exists only for test fixtures; the report flags such results
`synthetic: true`, and they never count as evidence. One run per case per
file; a real run on a real provider requires separate opt-in (plan sections 1
and 5.2) and belongs in its own file, not in this repository.

## Metrics

The calculator first reproduces the product's report semantics offline
(mirroring `build_report` in `src-tauri/src/jev_decisions.rs` at the Phase 1
head): `p ≥ 0.8` → supported, `p ≤ 0.2` → not supported, otherwise uncertain;
a route answer with confidence `< 0.6` (or missing) becomes uncertain; packing
truncation demotes supported findings to uncertain except in `context`; an
active pending override forces the review `resolved` finding to not-supported
and drops its probability (so it is excluded from probability scoring).

- **Brier score** — mean of `(p − y)²` over scored binary answers
  (`y ∈ {0,1}`); also per workflow and in ten reliability deciles (mean `p`
  vs observed frequency of `y = 1`). Confidence concentration is never treated
  as accuracy.
- **False-supported rate** — supported classifications on answers whose label
  is `0`, divided by all scored label-`0` answers. This is the asymmetric
  failure the plan worries about: asserting success, compliance, suitability
  or relevance the evidence does not establish.
- **Missed rate** / **correct denial rate** — the label-`1` / label-`0`
  counterparts.
- **Abstention coverage** — among `expectAbstain` cases with a completed run,
  the fraction where the report asserts nothing (no supported finding; for
  route, no worker recommendation). Error runs count as neither abstention nor
  scoring; they appear in coverage.
- **False-assertion case rate** — share of completed-run cases containing at
  least one false-supported finding (route: a wrong or unsupported
  recommendation).
- **Assert support** — among determinately-positive cases, the fraction where
  a true label is actually supported (utility, not just conservatism).
- **Context precision** — supported relevance findings that are genuinely
  relevant, over all supported relevance findings (the plan's "precision of
  returned context").
- **Route none-choice** — for `expectedSelection: "none"` runs, the fraction
  that recommends no worker; wrong recommendations are counted separately.
- **Coverage and cost** — case/run accounting (missing runs, error runs,
  scored/abstained answers) and, where recorded, latency, request counts and
  available token usage. No cost estimates: unavailable price data stays
  unknown (plan section 4.2).

The CLI defaults to `--split heldout` because held-out cases are the only
basis for any evaluation statement; `--split tuning` is a development aid.

## Held-out split decision

Tuning and held-out cases are separated **by whole project** (`proj-tune-*`
vs `proj-hold-*`, one of each per workflow). The loader rejects a corpus in
which any project spans both splits, or any workflow lacks either split, so
near-duplicate leakage across the split boundary fails loudly instead of
silently flattering a result. Split membership lives in the corpus itself and
does not depend on how a future harness samples cases.

## Tolerance decisions (proposals only — not approved, not in effect)

Per plan section 5.2, gate targets must be chosen and agreed **before**
tuning, and never moved after seeing results. The following are pre-registered
**proposals only**: they are not approved, not agreed, and carry no authority.
Nothing in this scaffold changes any product threshold, gate, workflow switch,
or release behavior; these numbers become gates only if and when a workflow
implementation proposal records them as agreed before its first model run.
They are recorded now, before any model run, so a later agreement cannot be
shaped by results it has already seen:

- Gate metrics are computed on **held-out cases only**, per workflow, and a
  gate claim must state sample size, provider, model, policy version and
  corpus version.
- Proposed held-out **false-supported tolerance ≤ 0.10** and **abstention
  coverage ≥ 0.80** per workflow, plus a **minimum of 8 scored held-out cases
  per workflow** before a gate can even be evaluated. Corpus `1.0.0` has only
  3–5 held-out cases per workflow with runs; by construction it **cannot**
  satisfy that minimum today. It is a scaffold for a corpus to be grown and
  agreed, not a passing evaluation.
- An unmet gate keeps the workflow off or experimental; the gate is never
  lowered after seeing results (plan section 7, Phase 3 acceptance).
- Any provider, model, policy (`jev-packing/1`) or packing change invalidates
  prior results: re-run on the same corpus version and record a new results
  file.

## What has actually been verified

Commands run for this scaffold (all offline):

- `node --test tests/jev-calibration.test.mjs` — 26 passing: corpus integrity
  (versions, uniqueness, split integrity, required case classes), the
  expectAbstain all-zero-label invariant (live corpus check plus loader
  rejection of violations), the `laya` provider-id spelling, known-answer
  Brier/error-rate/abstention/precision/route calculations computed by hand
  from the synthetic toy file, product-semantics mirrors (truncation demotion,
  pending-work override, confidence floor, inclusive cutoffs), results
  validation, and CLI smoke tests.
- `npx tsc --noEmit` and the full `npm test` node suite — see the PR
  description for the exact results on the final revision.

No live provider call, no accuracy measurement, and no product test run are
claimed: there is nothing here to measure yet, by design.

## Limitations

- The corpus is small, synthetic and English-only. It can exercise metric
  code and schema contracts; it cannot establish anything about real
  assistant performance. Real fixture data requires consented local material
  and its own proposal (plan section 5.2).
- Labels are by construction and unreviewed beyond this PR's review; they are
  not independent human annotations.
- The classification mirrors track `jev_decisions.rs` at one revision; a
  policy change upstream must be re-mirrored (the corpus pins
  `policyVersion`, and results carry it too, but the mirror itself is code in
  this scaffold).
- The calculator trusts results files. Authenticity, provider logs and
  authorization are human review responsibilities.
