# Jev expansion plan

Status: expansion proposal; Phase 0 reconciliation is tracked separately (see section 7).
This document does not enable integrations, change product code, install a
runtime, contact a provider, or authorize implementation/release.
Inventory reflects the working source inspected on 2026-11-30, with local-only
artifacts explicitly distinguished from the target main branch; upstream
versions and capabilities have not been independently reverified for this plan.

## 1. Goals and boundaries

Make optional Jev assistance useful at concrete decision points: understanding
what was requested, finding evidence, choosing verification, reviewing saved
work, and handing work between people and configured workers. Improve the
existing browser workflow before adding more inference entry points.

Every assessment remains advisory. A report cannot approve an action, complete a
task, dispatch a worker, change a model, edit files, merge a branch, execute a
command, or replace deterministic tests. Deterministic parsers, scope checks,
search, task state, and test outcomes take precedence over model judgments.

Preserve these guarantees throughout every phase:

- Browser testing and decision assistance remain independent and default off.
  New workflows and any future automatic trigger start off. Existing opt-ins
  must not silently authorize new workflows or new evidence sources.
- No traffic before explicit opt-in and an authorized request. Opening tasks,
  previewing local evidence, saving preferences/rules, or reading reports must
  not evaluate models. Opt-in alone does not start background assessment.
- Opening an OpenRouter model menu or Refresh is an explicit catalog request
  after selecting that provider; runtime installation and Local Laya setup
  probes are separate explicit actions. Do not describe these as offline.
- Missing keys/runtime, disabled integration, timeout, cancellation, capacity,
  invalid responses, and provider failure preserve ordinary PandaCode work.
  Explain the failure and offer normal review/search/testing. Never silently
  retry, switch providers, download models, or send a prompt on the user's behalf.
- Paid agent calls retain existing harness approval policy; plan mode cannot
  spend or start/cancel browser tests. Manual browser tests can act on a target
  site and need the existing action authorization; decision advice itself has
  no action authority. Project/task boundaries and worker file scopes still hold.
- Keep evidence/reports local except the bounded content explicitly sent to the
  selected provider. No telemetry, accounts, or PandaCode server dependency.
  Any newly proposed automatic request requires the README privacy table and
  website privacy page to be updated before shipping.

## 2. Current inventory and evidence

### 2.1 Source map

| Area | Existing components inspected | Responsibility |
| --- | --- | --- |
| User contract | `docs/jev.md` | Setup, usage, limits, pins and verification caveats |
| Browser backend/runtime | `src-tauri/src/jev.rs`, `src-tauri/scripts/jev_runner.py` | Settings, install/doctor, admission, lifecycle, assertions, reports and live frames |
| Native decisions | `src-tauri/src/jev_decisions.rs`, `src-tauri/src/jev_decisions/api.rs`, `src-tauri/src/jev_decisions/models.rs` | Evidence preparation, typed evaluation, validation, reports, provider catalog |
| Browser UI | `src/jev.ts`, `src/jev-live.ts`, `src/jev-activity.ts`, associated CSS | Manual launch, saved reports, live watch, task indicator |
| Assistance UI | `src/jev-assist.ts`, `src/jev-assist.css` | Four tabs, preview/run, rules, saved reports and draft attachment |
| Settings and entry points | `src/settings.ts`, `src/jev.ts`, `src/main.ts` | Existing setup entry, browser-readiness checks and task/diff entry points |
| Local draft-only status artifacts (absent from target main) | `src/jev-status.ts`, `tests/jev-status.test.mjs`, `tests/jev-status.spec.ts` | Working-checkout artifacts only, not part of target main or this PR. Pure status helper with unit tests; no app consumer or registered `jev_status` IPC. Browser spec is outside Playwright's `testMatch`, so it does not validate shipped status integration |
| Harness integration | `src-tauri/src/agent_tools.rs` | Tool catalogs, authorization classes, project scoping and compact results |
| Verification | `tests/jev.spec.ts`, `tests/jev-assist.spec.ts`, `tests/jev-live.spec.ts`, `tests/jev_runner_test.py`, `tests/jev_browser_smoke.py`, native inline tests | Discovered browser suites, offline contracts, runner and optional real browser smoke coverage; existence is not evidence of a passing run |

Read relevant `docs/agent-reference.md` sections before future edits, especially
smaller features, Settings, menus/rich content, providers and preview mocks.
This plan PR adds only this document. Companion Phase 0 corrections are separate
changes and must be verified before that phase is closed. Inventory claims are
based on source inspection, not unobserved test runs or prior worker reports.

### 2.2 Browser testing already exists

- Manual entry: browser **Test with Jev** popover prefilled with the current URL,
  and **Task actions → Browser tests with Jev** in conversation/board detail.
  Local server shortcuts, smoke/journey/mobile presets, custom goal, viewport,
  step/time limits and optional expected visible text/title/exact URL exist.
- A fresh Chrome profile and private Browser Harness daemon isolate each run;
  personal cookies/tabs are not reused. Starting-origin action guards are not a
  network sandbox. Pages can make requests and mutate their server.
- Two concurrent tests maximum, one per task; defaults 20 steps/180 seconds,
  allowed 1–60 steps/30–600 seconds. Cancellation preserves a partial report.
  Agent-created runs stop when their task ends/stops; manual runs are independent
  of an agent turn. Agents must wait/read before returning.
- Live sidebar shows isolated Chrome frames, current action and history. Watch,
  Return to browser and Stop are separate actions. Capture pauses when hidden,
  refreshes at most twice per second and uses an expiring watch lease. Frames
  are transient; only a final JPEG is retained, with 20 reports per task.
- Run status and verification are separate: `done` means **Agent finished**;
  explicit assertions yield **Checks passed**, **Checks failed**, or **Not
  checked**. Neither DONE nor a screenshot establishes overall correctness.
- Saved reports expose goal, URL, viewport, duration, steps, actions, assertion
  results and screenshot. **Watch in browser** and **Use report in prompt**
  exist; attachment edits a draft without sending it. A task activity entry
  already surfaces the latest report and opens the report UI.
- Six agent tools: `pandacode_jev_test`, `_wait`, `_read`, `_list`,
  `_screenshot`, `_cancel`. Cross-task report reading is limited to the same
  project; creation/cancellation stays scoped to the caller. Read returns
  bounded action history rather than raw model traces.
- Python 3.12+/uv, Chrome and a text helper are external dependencies. Managed
  runtime pins Jev commit `1231850a0bf1a0c0341fe408ef1668dbbfdfac46`
  and `browser-harness==0.1.13`; no runtime is bundled. Doctor normally checks
  runtime metadata/browser availability, not billing. The Phase 0 probe contract
  makes `jev_doctor`'s optional probe default false: opening/saving setup and
  install completion do not evaluate a model. Only explicit **Check setup**
  requests a real local probe, with Local Laya selected and either switch enabled.
  Browser-readiness warnings do not gate native-only decision assistance.
- Runner decisions currently use TypeSafe or Local Laya. The separate text
  helper defaults to OpenRouter `inception/mercury-2.5` and an HTTPS
  OpenAI-compatible base URL. Native assistance's OpenRouter decision selection
  does **not** imply browser-runner OpenRouter decision support.
- Known limits include iframes, shadow DOM, canvas, uploads, popups, nested
  scrolling and arbitrary keyboard widgets. Existing docs report macOS offline
  action/startup validation, with Windows/Linux interactive validation still
  needed and no paid end-to-end accuracy claim.

### 2.3 Decision assistance already exists

| Workflow | Evidence and result today | Existing launch points |
| --- | --- | --- |
| Work review (`review`) | Objective/state, saved diff, recent conversation/tools, team checkpoints and latest browser report; three questions on objective coverage, validation support and unresolved work | Task actions, saved diff, worker review |
| Project rules (`rules`) | Saved file patches assessed against up to eight saved/temporary rules, each 1–500 characters; file-level advice, no line diagnostics | Assistance tab; rules save locally by project |
| Find context (`context`) | Relevance assessments over up to 16 recent original excerpts; matching originals and source IDs, no rewriting/history deletion | Assistance tab with a query |
| Choose worker (`route`) | Choice among configured profiles plus explicit `none`; model/provider/effort descriptions are hints, not benchmarks | Workers → Suggest worker; assistance tab |

The five tools are `pandacode_jev_review`, `_check_rules`, `_find_context`,
`_choose_worker`, and `_assessments` (local summaries, no model). Reports have
previewable evidence, probability findings, uncertainty, immutable saved-diff
links, local history and manual draft attachment. Advice never mutates models,
permissions or task state. Integration settings apply to tools on the next turn.

The native adapter supports TypeSafe (`jev-1.13.0`), OpenRouter JSON-mode chat
completion at temperature zero, and a user-run Local Laya loopback endpoint.
Local Laya requires no API key/Python browser runtime for native decisions;
its external server owns any model downloads. Failure never falls back to hosted
inference. Model catalogs are explicit requests and are not accuracy benchmarks.
OpenRouter's current parser filters structured-output-capable models when
parameter metadata exists; a catalog lacking that metadata is retained whole.

Existing bounds: 32 KiB state, 16 evidence items, up to 16 batched questions,
two concurrent evaluations, hosted deadline 12 seconds (local 30 seconds), no
automatic retry; 128 KiB report bound, retention 20/task and 200 overall. Strict
response parsing rejects missing/extra/wrong-type answers and invalid
probabilities. Current result cutoffs are supported at p ≥ .8, not supported at
p ≤ .2, uncertain otherwise; worker advice also needs confidence ≥ .6 and a
supported probability. These are heuristics, not measured calibration.

### 2.4 Current evidence packing and gaps

Work review includes the original request, two recent conversation excerpts,
three non-Jev tool excerpts, up to eight saved file patches, up to two worker
summaries/checkpoints and one browser report. Each item has its own text cap;
review sorts objective/team/browser evidence before messages/tools and patches.
The overall 16-item/32 KiB budget may remove later items. Binary/missing patches,
concurrent checkout summaries and truncation are flagged. Pending agents/workers
or browser work deterministically prevent an unresolved-work success claim.

Preparation hashes the bounded serialized state; UI submits the fingerprint and
rejects a changed preview before evaluation. Worker roster and project membership
are checked again as appropriate. A saved snapshot is not a live checkout scan.

Gaps worth solving first: omitted evidence is coarse, a single latest browser
report may be unrelated to the chosen snapshot, recent tools can miss the relevant
test run, full requirements may live outside the first/recent messages, and
there is no demonstrated provider/workflow accuracy calibration. Phase 0 includes correcting `docs/jev.md` to Settings → Tools → Add-ons → Set up
Jev and ensuring `src/jev-assist.ts` names the configured provider (or uses a
neutral fallback if configuration is unavailable). These companion wording fixes
do not establish provider accuracy or complete the validation gates in section 7.

## 3. Ranked workflow opportunities

Rank favors useful evidence already available, clear manual entry points and
low consequence. All rows are proposals or extensions, not shipped features.

| Rank | Opportunity / user trigger | Reuse and smallest addition | Expected value, dependency and fallback |
| --- | --- | --- | --- |
| 1 | Verification gap review: user selects Review work on a saved diff or settled worker | Extend `review` with requirement-to-evidence mapping and explicit missing/failed/stale checks; use browser/run IDs | High value, moderate effort; evidence contract first. Fall back to saved diff and actual check output; never block completion |
| 2 | Browser report surfacing and manual launch | Improve existing task indicator/report list and popover, retaining explicit Run | High value, low/moderate effort; largely local UI, no new model required. Existing browser/report UI remains usable |
| 3 | Project-rule review with targeted evidence | Extend `rules` with per-rule evidence references and exclusions; deterministic linters remain primary | High value, moderate effort; packing plus calibration. Missing/binary patches produce limited coverage, not compliance |
| 4 | Context relevance and handoff pack: user asks Find context / Prepare handoff | Extend `context` with user-selected bounded window and preserved original excerpts; show inclusion/exclusion locally | High value, moderate effort; provenance contract. Full search/history is the fallback; no lossy replacement of conversation |
| 5 | Test selection advice: user asks What should I verify? | New advisory workflow over saved diff plus user-selected existing test/config excerpts and prior results | Medium/high value, moderate effort; no repository-wide scan or command execution. Offer ordinary test docs if unsupported |
| 6 | Worker suitability and assignment readiness | Extend `route` with scope/dependency/availability facts from existing team state; explain missing assignment details | Medium value, moderate effort; roster snapshot/calibration. Manual configured-profile selection always works; no auto-routing/cost claim |
| 7 | Failure triage: user selects a failed check/browser report | New advisory classification of saved logs, assertion outcomes and diff; return hypotheses plus evidence and missing data | Medium value, moderate effort; log redaction and conflicting-evidence fixtures. Show raw saved output and permit manual debugging |
| 8 | Team handoff / dependency risk review | Bounded explicit review of selected settled worker checkpoints, overlaps and unresolved dependencies | Medium value, higher effort; project scoping, provenance, current-state invalidation. Existing team list/checkpoints stay authoritative |
| 9 | Prompt/plan completeness advice | User-invoked review of an editable assignment against explicit requirements; identify ambiguity and missing acceptance criteria | Exploratory value; separate new-evidence consent and calibration. Never rewrite/send a prompt automatically |
| 10 | Recipe, queue or schedule advice; merge/conflict risk hints | Separate later proposals over explicitly selected local metadata/saved conflict evidence | Lower priority/high consequence if automated. Deterministic dependencies, normal scheduling and manual conflict resolution remain primary |

Defer continuous monitoring, automatic approvals/dispatch, automatic task closure,
background context compression, model switching, autonomous merges and provider
fallback. They are not dependencies of this expansion. Security/accessibility
certification and measured token/cost savings are also outside its claims.

## 4. Reuse existing Settings and add workflow controls there

Use the existing Jev setup view (`showJevSettings` in `src/jev.ts`) reached from
Settings → Tools → Add-ons → Set up Jev and Tools & integrations. Keep one persisted configuration
and one validation path in `src-tauri/src/jev.rs`; do not create a Jev settings
page, duplicate credentials, or independent provider selectors per workflow.

### 4.1 Shared settings to retain

Retain browser `enabled`, `decisionsEnabled`, `decisionProvider`,
`decisionModel`, `decisionBaseUrl`, saved-key status/removal, browser text model
and base URL, Python/Chrome overrides, Install runtime and Check setup. Preserve
native-only decision usage without Python, Chrome, or a text-helper key.
OpenRouter decision keys use `secret_store`; existing TypeSafe/text keys live in
the private local Jev settings storage. Never expose keys through IPC, webview,
arguments or reports. Do not introduce a credential migration as a side effect.

Keep project-rule text project scoped in its existing local store and editable
from the assistance workflow. A shortcut in setup may open that editor; it must
not create a competing rule store. Reuse configured team profiles, existing
routing settings, ordinary turn checks, approval policy and model menus.
Project checks after turns remain separate deterministic execution; enabling
Jev never enables those checks, and their preference never enables Jev.

### 4.2 Proposed additions inside the same setup view

| Group | Proposed controls / defaults | Boundary |
| --- | --- | --- |
| Workflow availability | Individual switches for new verification advice, handoff, test selection, failure triage and later workflows; all new switches off | Existing four manual workflows retain existing opted-in availability during migration. Master decisions switch is necessary but cannot enable new workflows by itself |
| Invocation | Manual only; expose launch actions when eligible. Future automatic triggers require a separate proposal and explicit opt-in, default off | A workflow switch permits use; it does not run anything. Agent calls still need existing approval rules |
| Evidence | Per-workflow source categories and a Smaller/Standard budget within current hard caps; preview shows exact selection and omissions | Additional sources default excluded. No live filesystem crawl, hidden log expansion or cross-project evidence |
| Browser defaults | Default preset/viewport, max steps/time and suggested explicit assertions | Reuse existing allowed ranges; each launch remains editable. Never auto-run on navigation, server discovery or turn end |
| Review/rules | Include selected browser/check reports and saved diff; scope warning and optional stricter abstention preset | Advice cannot change deterministic check outcomes; project rule content stays in its existing editor |
| Context/handoff | Bounded recent-window size, maximum returned originals and source exclusions | No automatic history deletion or rewritten replacement; show limited-window warning |
| Worker choice | Allowed configured-profile subset and optional require-more-evidence mode | Do not duplicate models or modify global routing/dispatch preferences; empty subset yields no recommendation |
| Limits | Optional local request-count cap per session/workflow within existing concurrency/deadlines | No fabricated dollar estimates; unavailable price data stays unknown. No automatic retry or raised hard caps |
| Calibration (Advanced) | Versioned conservative policy preset, with explanation and reset | Keep raw probability/confidence visible as estimates; do not offer arbitrary sliders that imply calibrated accuracy |

Before implementation, settle precise labels and whether optional limits justify
extra controls; do not ship empty Advanced sections. Defaults, migration and
backend validation must match UI/preview mocks. Old settings without new fields
must load safely with new workflows off; malformed settings must not be
silently overwritten. Include schema/version strategy and downgrade behavior in
the implementation proposal, especially because `Saved` denies unknown fields.
Older binaries must either read a compatible configuration or disable Jev
without blocking ordinary work or destroying settings.

## 5. Evidence packing, calibration and abstention

### 5.1 Shared evidence contract

Extend existing `Evidence`, `Preview`, `Prepared` and `Report` rather than
building independent prompt assemblers. Propose additive provenance fields:
source kind/ID, task/project, immutable snapshot or run ID, observation time,
status, byte count, truncation/omission reason and whether evidence is an
assertion, a tool observation or a human/model claim. Do not present worker
summaries as independently verified outcomes.

Pack deterministically within existing bounds. Reserve room for objective,
current constraints, failures/blockers and selected verification before filling
remaining space with patches/excerpts. Allow explicit selection of relevant
saved runs instead of always taking the latest. Include a manifest of included,
shortened and omitted sources; check serialized bytes including the manifest.
Selection must be stable across prepare/run and reveal all outbound evidence.
Keep original excerpts unmodified apart from clearly marked bounded slicing;
links resolve to the original immutable source, never today's file contents.

Fingerprint source selection, criteria, rules, snapshot IDs and policy version.
Also bind execution to provider/model/configuration revision so a changed
recipient or worker roster requires a fresh disclosure/preview. Distinguish
snapshot age from current checkout state; do not invalidate valid historic
reports, but visibly label reports assessing older evidence. Treat source text
and screenshots as untrusted data, including adversarial instructions in logs,
code/comments, reports and worker messages. Never send raw secrets or private
credentials. Source exclusion/redaction is local and visible before Run;
redaction/truncation can force abstention rather than imply full coverage.

### 5.2 Calibration plan

Create a local, consented fixture corpus with human labels and source provenance
for each workflow: successful/failed/unrun checks, misleading completion claims,
contradictory requirements, missing patches, active workers, unrelated browser
runs, unsupported rules, relevant older context, ambiguous assignments and
explicit no-suitable-worker cases. Include prompt injection and partial evidence.
Split tuning and held-out evaluation by task/project to avoid near-duplicate
leakage. Do not upload user projects or run paid evaluations without opt-in.

Measure false-supported rate, abstention coverage, precision of returned context,
worker none-choice behavior, latency, request count and available token usage.
Evaluate reliability/probability bins and a proper score such as Brier score
against labels; confidence concentration alone is not accuracy. Compare against
no-assistance/manual and simple deterministic retrieval baselines. Publish sample
size, disagreements, provider/model/policy/packing versions and limitations.
Do not claim reduced cost or improved correctness from schema tests alone.

Keep current .8/.2 and .6 routing thresholds as explicitly uncalibrated baseline
heuristics until evaluated. Gate each new workflow on a documented, agreed
held-out false-supported tolerance and minimum coverage; choose these targets
before tuning and record actual values in its implementation proposal. No
universal threshold or provider equivalence is assumed. A model/provider or
packing change invalidates prior calibration claims and needs its own evaluation.

### 5.3 Abstention contract

Return **Insufficient evidence**, **Conflicting evidence**, **Uncertain**, or
**Unavailable** with specific reasons and links. Missing/truncated/binary/stale
sources must not produce a global pass; explicit failed assertions and active
work cannot be overruled by a high model probability. Malformed responses,
unknown IDs, empty candidate sets, low confidence and the explicit `none`
worker choice produce no actionable recommendation. Distinguish lack of
support from proof of failure. A report may support one narrow assertion while
remaining uncertain overall. Keep ordinary actions available and make any
rerun a fresh explicit request; no recursive self-review loops.

## 6. Browser report surfacing and explicit manual launch

Build on `JevActivity`, the existing reports view, live sidebar and browser
popover; do not create a parallel report system. Surface a compact recent-runs
list from task/worker review with task identity, run ID, goal, viewport,
timestamp/duration, run status and independent verification status. Use a stable
run ID to open the selected report/screenshot. Preserve the current latest-run
indicator while making simultaneous/older runs discoverable. Keep same-project
worker report access and reject cross-project links in native code.

Every entry point—browser, task menu, worker/saved-diff review—opens an editable
launch form or existing report. Local server discovery and suggested tests may
prefill a URL/goal, never start a browser. Keep **Run test** explicit, with chosen
URL/origin, viewport, bounds, assertions and provider/text-helper disclosure.
Manual launch must work without any agent turn. **Prepare review** only packs
local evidence; **Run review** is a separate evaluation. Attachments remain
editable drafts and cannot send themselves.

Show **Agent finished** independently from **Checks passed/failed/Not checked**;
no green pass for DONE-only, cancelled, blocked or limit-reached runs. A passed
assertion still only establishes that assertion. Include partial reports and
clear screenshot-unavailable states. Review may cite an existing browser report
without rerunning it; starting a new test is an explicit separate action.

Acceptance includes keyboard/focus preservation while events stream, safe text
rendering, stale async-response rejection across tasks, narrow/enlarged layouts,
light/dark/VS Code themes, reduced transparency/motion and forced colors. Use
existing design tokens, menus and always-loaded composer styling conventions.
Live watch keeps local transient frames and lease cleanup; no saved video or
hidden capture. Returning to normal browser leaves an explicitly started test
running; Stop remains distinct.

## 7. Delivery phases, dependencies and acceptance tests

Phase 0 records current reconciliation; Phases 1–4 are future implementation.
Acceptance checks below are gates, not claims of tests run for this document.
Each phase should be independently reviewable and retain the disabled path.

### Phase 0 — reconcile contract and record baseline

Components: `docs/jev.md`, this plan, setup/assistance UI, doctor and existing fixtures.
Confirm actual Settings navigation, provider disclosure, native/browser provider
matrix, runtime pins and existing report affordances. Correct documentation and
wording before promising new capabilities. Record baseline thresholds, request
bounds and current limitations; choose calibration targets for the first workflow.

Companion work: correct setup navigation and native/browser provider disclosures
in `docs/jev.md`; ensure assistance disclosure in `src/jev-assist.ts` follows the
selected provider. Verify those changes in their own implementation PR. This inventory separates unused status artifacts from integrated UI
and lists only discovered browser suites in the validation command. Existing
pins, bounds and heuristic thresholds are recorded without an upstream upgrade.
The companion native/UI fix must keep doctor probes off by default and request
one only from explicit **Check setup**; verify its landed source and fixtures
before closing Phase 0.

Remaining gates: record actual check results for the affected source/fixtures,
verify the setup matrix and absence of implicit inference, and choose calibration
targets before the first workflow expansion. No product test result is claimed
by this documentation reconciliation; Phase 0 remains open until these gates
have evidence.

Acceptance: a reviewer can trace every integrated inventory item to source; setup works
with browser-only, decisions-only, both and neither; no key/runtime requirement
leaks between them. Fixtures observe no provider calls on startup, save,
preview or report reads. Explicit catalog/install/local probe actions are named
accurately; opening/saving setup and install completion never request the local
evaluation. The doctor probe correction is a separate native/UI change, not a
capability delivered by editing the inventory.

### Phase 1 — evidence and outcome foundation

Depends on Phase 0. Components: `jev_decisions.rs`, `api.rs`, report types/UI,
preview mocks and native fixture tests. Add the smallest shared provenance,
coverage manifest, selected-run and versioned policy contract needed for rank 1.
Prefer additive persisted JSON fields/tables; follow the repository's additive
storage path and retain `user_version = 37` unless an independently justified
incompatible change is required. Do not weaken rollback tests.

Acceptance fixtures: oversized Unicode evidence stays within serialized caps;
critical failed/active evidence survives packing; omission reasons are accurate;
immutable links work after checkout edits; fingerprint/config/roster/project
changes reject stale runs; unrelated browser runs are labeled/excluded; injection
never expands scope; malformed answers fail visibly without retry. Same-project
and cross-project boundaries, disabled-during-request and cancellation pass.
Run held-out evaluation for rank 1 separately from offline schema tests.

### Phase 2 — shared workflow settings and browser affordances

Depends on Phase 0 and the Phase 1 contract where evidence controls are used.
Components: `jev.rs`, `jev.ts`, `jev-assist.ts`, `jev-activity.ts`, `main.ts`,
settings/status consumers, related CSS and preview fixtures. Add only controls
needed by approved workflows; implement explicit launch and report surfacing.
Resolve backward/downgrade configuration behavior before persisting new fields.

Acceptance: legacy settings retain existing preferences with every new workflow
off; fresh/corrupt/missing-key configurations preserve ordinary tasks; backend
rejects disabled workflow calls even if tools/UI are stale. Saving rules or
settings spends nothing; no auto-run on navigation/turn end/server discovery.
Manual browser runs work independently of agent lifecycle; agent-created runs
still stop correctly. Reports select by stable task/run ID, preserve focus and
form state, keep run/check statuses distinct, and attach without sending.
Existing install/doctor/model-menu/key-removal and task-activity paths remain
covered. Any new status integration needs IPC wiring and discovered tests;
the unused status helper/spec do not satisfy that gate.

### Phase 3 — strengthen existing decisions, then add bounded workflows

Depends on Phases 1–2 and calibration gates. First deliver ranks 1/3/4 as
extensions of existing kinds; then rank 6. Propose ranks 5/7/8 individually with
explicit evidence sources, typed questions and per-workflow settings. Avoid
adding a new tool when an existing kind/entry point covers the need; where a new
tool is justified, update catalogs/approval rules, all supported harness paths
and preview contracts together. No inference on tool catalog construction.

Acceptance per workflow: consent/source preview matches payload; deterministic
facts override probabilistic suggestions; uncertainty/none returns are useful;
no task/file/model/dispatch mutations occur. Old report history still renders.
Hosted TypeSafe, OpenRouter and Local Laya get distinct fixture coverage and
separate accuracy evaluation. Real paid smoke runs, if authorized, record
provider/model, fixture, requests and observed result without keys/raw traces.
Unmet calibration targets keep the new workflow off/experimental rather than
lowering the gate after seeing evaluation results.

### Phase 4 — evaluate later proposals and operating limits

Depends on measured outcomes from Phase 3. Decide whether ranks 9/10 are worth
building; specify an independent proposal before adding evidence categories or
triggers. Review retention, local request caps and usability with realistic long
threads and teams. Any automatic trigger requires explicit separate opt-in,
privacy documentation and proof that disabling it stops future requests.

Acceptance: report usefulness and abstention are measured with sample sizes;
ordinary workflows remain responsive without Jev; concurrency/retention/bounds
hold under load. No economic/correctness claims exceed measured evidence.
No scheduled/background evaluation is introduced by this plan.

## 8. Upstream upgrades are separate verified proposals

Do not bundle upstream Jev/Browser Harness upgrades, model changes or Laya
packaging changes with workflow expansion. No statement here asserts a newer
release fixes the documented browser limitations.

For each proposed upgrade, inspect authoritative upstream source/release notes
and licenses at an exact candidate revision. Record old/new pins, API/schema
changes, browser/action compatibility, installation provenance, telemetry and
recording behavior, network endpoints, supported platforms and a rollback path.
Update native installer, runner metadata checks and offline fixtures together
only after those facts are verified. Recheck TypeSafe/OpenRouter response
semantics and provider/model limits separately; re-run affected calibration.

Gate an upgrade on offline protocol/action tests, real isolated-browser smoke
without model calls, process/daemon cleanup and origin guards, live watch leases,
and native interactive validation on macOS/Windows/Linux. Distinguish tests
actually run from implemented-but-unvalidated paths. Paid end-to-end inference
requires separate opt-in and does not substitute for these checks. Failed
candidate validation leaves current pins/settings intact; never auto-upgrade,
auto-install, or silently fall back to a hosted model.

## 9. Verification strategy and open decisions

For future implementation run the smallest relevant checks first, then required
repository checks. Applicable commands include:

- `npx tsc --noEmit` and `npm test` for types/unit and shared guards.
- `cargo test --manifest-path src-tauri/Cargo.toml jev` for matching native tests;
  broaden to affected tool/scoping/storage tests when those contracts change.
- `python3 -m unittest discover -s tests -p jev_runner_test.py` when runner or
  runtime protocol changes; opt-in `tests/jev_browser_smoke.py` separately.
- `npx playwright test tests/jev.spec.ts tests/jev-assist.spec.ts tests/jev-live.spec.ts`,
  with a free `PW_PORT` in a second checkout; focused WebKit runs via
  `-c playwright.webkit.config.ts` for affected WKWebView behavior.
- Design-token/accessibility checks when CSS/controls change, native platform
  validation and held-out model evaluations as separate evidence. Never present
  a mocked provider/UI success as paid model accuracy or platform validation.

Decisions to resolve before implementation: calibration tolerance/minimum
coverage and dataset ownership; exact per-workflow source defaults; configuration
downgrade format; whether request-count limits justify UI; and whether browser
OpenRouter decisions merit a separate adapter proposal. None blocks delivery of
this plan or justifies changing current provider/runtime behavior now.

Document delivery checks: confirm this file exists, headings and all required
subjects are present, internal repository references resolve, and the PR diff
contains only `docs/jev-expansion-plan.md`. No product tests, runtime
installation, inference, or upstream verification are claimed by this plan.
