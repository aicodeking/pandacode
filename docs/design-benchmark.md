# Design Studio benchmark

**Scope:** The `after` arm evaluates the Design Studio v2 **protocol and token compiler** through direct workspace files and a harness-driven Chrome audit. It does not invoke live Tauri MCP `pandacode_design_*` tools or use `STUDIO_INSTRUCTIONS` verbatim. Native IPC/tool transport and the full in-app workflow are outside this benchmark.

How Design Studio v2 (design tokens, constitution, foundations, structured clarification, and a single visual self-critique refinement pass) compares against PandaCode v1 (self-contained single-pass HTML artboards). The benchmark lives in `benchmarks/design-bench/`. Every score comes from real headless Chrome rendering and DOM inspection (`audit.mjs`); every artboard produces a 2× PNG screenshot at the task's canonical viewport width. Missing/mismatched artboard-width metadata incurs a separate 25-point layout penalty without changing the capture width. The headline **Shared Craft Score** normalizes the five arm-neutral metrics to 0–100; **Token adherence** is a Design-System metric, and **Overall Score** retains its 10% token component. The v2 harness compiles tokens.json using Studio's exact kebab-case compiler after each generation/refinement, including preserved repo aliases in extra.

> **Workflow-effort asymmetry:** v1 is single-pass generation; v2 adds design-system construction, structured clarification for the ambiguous brief, and one audit-guided refinement pass with screenshots. Information and effort budgets differ. Shared Craft Score removes the token metric but cannot isolate token effects from clarification and extra refinement; the paired result is a workflow comparison, not an equal-budget causal experiment.

> **Scope note:** Live CLI generations are nondeterministic. These deterministic DOM/contrast/layout proxies and visual pixel reviews document one paired live run on one pinned CLI/model; they do not establish a general causal quality claim across all models or prompts.

## Run it

Requires Node 22+, Google Chrome (set `PANDACODE_TEST_CHROME` if Chrome is not at `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`), and `@playwright/test`.

```sh
# 1. Unit, contract, and Chrome browser integration tests (no live LLM calls):
node --test tests/design-bench.test.mjs
# Add the heavy tests (real-Chrome checks, full mock benchmark run, cargo-compiled Rust parity checks):
DESIGN_BENCH_FULL=1 node --test tests/design-bench.test.mjs

# 2. Fast synthetic smoke run (validates plumbing only; never report as live quality):
node benchmarks/design-bench/run.mjs --arm both --provider mock \
  --tasks saas-dashboard,mobile-fintech --out /tmp/design-bench-smoke

# 3. Standalone deterministic audit against any .pandacode/design directory:
node benchmarks/design-bench/audit.mjs /path/to/.pandacode/design /tmp/design-audit mobile-fintech

# 4. Clean paired live run (both processes are awaited in this foreground shell):
node benchmarks/design-bench/run.mjs --arm before --provider codex --allow-unsandboxed-provider \
  --model gpt-6.1-sol \
  --tasks saas-dashboard,repo-matched-panel,underspecified-brief \
  --out benchmarks/design-bench/results/live/arm-before --timeout-ms 480000 &
before_pid=$!
node benchmarks/design-bench/run.mjs --arm after --provider codex --allow-unsandboxed-provider \
  --model gpt-6.1-sol \
  --tasks saas-dashboard,repo-matched-panel,underspecified-brief \
  --out benchmarks/design-bench/results/live/arm-after --timeout-ms 480000 &
after_pid=$!
wait "$before_pid"
before_status=$?
wait "$after_pid"
after_status=$?
# Generate a report only when BOTH statuses are zero:
if [ "$before_status" -eq 0 ] && [ "$after_status" -eq 0 ]; then
  node benchmarks/design-bench/report.mjs \
    benchmarks/design-bench/results/live/arm-before/before/summary.json \
    benchmarks/design-bench/results/live/arm-after/after/summary.json \
    benchmarks/design-bench/results/live
fi
```

`npm test` (and CI) runs this file without `DESIGN_BENCH_FULL`, so slow tests are skipped with a reason that names the variable: the end-to-end mock benchmark run (~9 minutes in live Chrome), every test that launches real Chrome (10–40 s each), and every test that compiles Rust with `cargo run --offline`. Set `DESIGN_BENCH_FULL=1` to run them, for example `DESIGN_BENCH_FULL=1 node --test --test-name-pattern="native Rust matches" tests/design-bench.test.mjs`. All fast pure-JS tests run either way.

Supported live providers: `antigravity` (`agy`), `codex`, `claude`, `kimi`, and `opencode`. Each provider task executes in a fresh workspace under os.tmpdir(), outside any git repository ancestry. Only the task brief and required fixtures are seeded; artifacts/logs are copied into --out after each phase, and temporary workspaces are removed on completion or failure. CLI environment forwarding is limited to PATH, HOME, USER, LOGNAME, SHELL, TMPDIR, LANG, LC_ALL, TERM, XDG_* plus explicitly allowlisted selected-provider auth/config variables (providers.mjs). HOME-based CLI configuration and credentials remain accessible. Remote assets, scripts and service workers are blocked in Chrome renders; this does not sandbox the CLI. Antigravity denies run_command via CLI settings and allows broad file read/write/edit; Claude requests file tools plus acceptEdits; Codex requests workspace-write sandboxing; Kimi has its configured permissions and prompt confinement; OpenCode --auto automatically executes tools without a harness-enforced filesystem or OS boundary. The runner supplies no general OS sandbox and cannot prevent explicit out-of-workspace reads. Global provider configuration/hooks/skills may still affect generations. Use a clean provider profile and disposable OS/container for stronger containment. `report.mjs` verifies that both summaries match on `provider`, `model`, `synthetic`, `taskDefinitionHash`, `fixtureHashes`, `providerVersion`, `protocolHash`, every recorded harness module hash, and the recorded browser version before emitting `comparison.md` and the offline blind A/B `gallery.html` (all PNGs embedded as base64 data URIs). Both arms must record non-empty provider and browser versions, a protocol hash, a task definition hash, hashes for every fixture used by the compared tasks, and module hashes for audit.mjs, run.mjs, providers.mjs, and pixels.mjs. The caller-supplied summary directory is the trusted artifact root (`artifactRoot` omitted or `"."`); only a standard `<runDir>/<arm>/summary.json` may use `".."` for its immediate parent run directory. Absolute/arbitrary roots, further traversal and symlinked arm directories escaping that parent are rejected. Every screenshot path (including initial audits) is checked lexically and canonically against this constrained artifact root; absolute paths, traversal and escaping symlinks are refused. HTML values are escaped; the blind gallery shows the CSS viewport width derived from the @2x PNG header. Unequal PNG widths fail report generation. A common comparison frame uses the taller image’s height at a shared scale without stretching either variant. Each image sits in an opaque full-height pane, so the clipped A overlay masks B even below the shorter image. A/B badges sit in a dedicated header above the images, and the slider caption stays on one line at desktop widths.

`layoutIntegrity` is a combination of mobile touch-target and DOM geometry heuristics: document overflow, clipped nowrap/pre text, substantial HTML sibling overlap, excessive height, and missing/incorrect width metadata all incur penalties. Mobile interactive targets below 44px in either dimension cost 8 points each, with the score floored at zero. Thus a visually unclipped mobile screen may still score zero due to small controls; these proxies do not establish visual quality or functional usability. See the [metric rules](../benchmarks/design-bench/README.md#metrics-0100) and inspect the issue lists and PNGs.

Both arms are asked for concise markup (~24 KiB per target; the hard artboard limit remains 128 KiB). The single After refinement sees full metric/failure counts and up to five exact contrast/layout examples per board/theme, alongside the PNGs. It is asked for at most three high-impact fixes and eight file-tool calls, aiming for 120 seconds; those are prompt budgets, while --timeout-ms enforces the real process limit. These prompt bounds were introduced after a 360-second dashboard refine timeout, which is preserved separately rather than presented as a completed pair. A compiler rejection gets at most one contract-only repair turn before that phase is audited, matching native tool validation feedback. Every repair is logged and included in cost/write accounting; a second invalid contract fails the run. The completed run below needed zero repairs.

Provider version queries collect at most 8 KiB of stdout and return at most 1,000 characters. Clarification reads (256 KiB cap), standalone `audit.mjs`, `report.mjs`, and runner inventory/token reads share `fs-safe.mjs`: files are opened with `O_RDONLY | O_NOFOLLOW | O_NONBLOCK`, checked on the opened descriptor for a regular file, exactly one hardlink, and the byte limit before reading. A bounded read loop with one extra byte detects growth after the size check; FIFOs fail without waiting for a writer. Chromium requires its OS sandbox to launch. Audit streams the design directory with a 100-entry cap, then applies a separate 32-artboard cap. It limits each `.html` artboard at 512 KiB, `comments.json` at 512 KiB, and `tokens.css`, `tokens.json`, and `system.md` at 256 KiB each, within a 16 MiB aggregate input budget. Report caps each summary at 16 MiB and each embedded PNG at 16 MiB, with a 64 MiB aggregate image budget. Linked directories checked by callers, symlinked final files, hardlinks, and non-regular files are refused. POSIX rooted reads walk from the filesystem anchor and open the file relative to the checked parent descriptor. Windows reads pin and check every directory from the volume or share anchor, then check and read the file through its open handle. Rootless POSIX reads retain file identity checks.

### Same document as Studio and the screenshot tool

Every board is rendered and audited as the exact document Studio and `pandacode_design_screenshot` render. Before `page.setContent(...)`, `audit.mjs` passes the artboard through `buildInertArtboardDocument`, imported from the Studio's own `src/design-tokens.ts` (as are the hidden-text check from `src/design-studio-types.ts` and the authored-theme reader from `src/design-board-theme.ts`), so the Studio and the Rust screenshotter are the only two implementations:

- **HTML:** blocked elements are removed (`script`, `noscript`, `iframe`, `frame`, `frameset`, `fencedframe`, `portal`, `object`, `embed`, `applet`, `base`, `link`, `marquee`, SVG `animate*`/`set`, and any `meta[http-equiv]`, refresh included). So are inline `on*` handlers, `autofocus`, `xml:base`, and URL attributes (`href`, `src`, `xlink:href`, `action`, `formaction`, `poster`, `data`, `srcdoc`, `srcset`, `ping` and the rest), unless the value is a safe `#fragment` or a base64 raster or web-font `data:` URL.
- **CSS:** in `<style>` and in `style`/presentation attributes, comments and escapes are decoded first. Then `@import`, any `url(...)` that is not a safe `data:`/fragment URL, and `image()`, `image-set()`, `element()`, `cross-fade()` and `src()` are neutralised to `none`.
- **DOM clobbering:** `id`/`name` values that would shadow a member of `document` or an enclosing form are dropped, as Studio does (`<form name="querySelector">`, `<input name="getAttribute">`, an entity-encoded `query&#83;elector`).
- **Offline CSP:** Studio's `<meta http-equiv="Content-Security-Policy">` (`default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; script-src 'none'; object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'`, a superset of the screenshotter's `PREVIEW_CSP`) comes first in `<head>`. The token stylesheet follows it, ahead of every artboard rule, and the theme is set on `<html>`.
- **Automatic theme:** when no theme is requested or declared on the artboard, `audit.mjs` walks the same dominant wrapper selectors (`main, section, article, div, [role="main"], #app, #root`) as Studio and native CDP and compares surface contrast against the Design System token stylesheet's light/dark `--color-text` palette (falling back to `#111827` / `#f9fafb`), ignoring artboard-authored `--color-text` overrides.

This sits on top of the browser's own isolation: JavaScript is disabled in the context, every request is aborted by a route handler, DNS goes nowhere, and traffic goes to a dead proxy. The only benchmark-only change is a motion-freeze stylesheet appended after parsing, which keeps captures deterministic. The token sheet (`style[data-pandacode-tokens]`) is never counted as authored CSS. Authored CSS is measured as the browser reads it back after sanitizing, so a removed loader or comment never counts toward token adherence. `tests/design-bench.test.mjs` checks that `audit.mjs` uses the Studio's own exports rather than a copy. It also checks that the CSP covers every directive of the Rust `PREVIEW_CSP`, that every tag and URL attribute the Rust screenshotter blocks is removed, and that Chrome receives exactly this document. The verified run below predates this alignment and was rendered without the sanitizer. A fresh run records a new `audit.mjs` hash and may score slightly differently.

### What is real and what is modeled

- **Real:** live CLI invocations (`codex exec --skip-git-repo-check --ephemeral --sandbox workspace-write --model gpt-6.1-sol`; failed attempts also used `agy --disable-slash-commands --settings '{"permissions":{"allow":["read_file(*)","write_file(*)","edit_file(*)"],"deny":["run_command(*)"]}}' --model gemini-3.8-flash-low --print`); headless Google Chrome rendering (`--disable-gpu`) and 2× PNG screenshots; exact sRGB WCAG 2.1 luminance + alpha compositing; DOM geometry, touch-target, overflow, and overlap checks; exact PNG pixel diffs outside pinned comment rects; frozen PandaCode `--ds-*` stylesheet fixture (`fixtures/repo-tokens.css`).
- **Modeled / fixed:** deterministic simulated user answers for `underspecified-brief` (matched only to the topic keys the agent actually asked about); fixed seeded artboards and pinned comments for `comment-revision`; lower-bound observed write bytes computed from whole-file size sums at phase boundaries (not filesystem write syscalls or provider token billing).
- **Not measured:** blind multi-rater human preference votes across repeated runs, counterbalanced arm order, multi-model variance, or interactive runtime behavior (scripts are disabled).

## Verified clean live run (2026-11-22)

The complete pair uses **Codex / gpt-6.1-sol**, following the failed Antigravity attempts described below. Both arms ran concurrently in one foreground shell with `wait`, with a **480000 ms per-invocation timeout**. All six task/arm runs completed, no invocations timed out, no token repair turns were needed, and both summaries are `synthetic: false`.

- **CLI:** `codex-cli 0.171.0`; model `gpt-6.1-sol`.
- **Runtime:** Node `v22.22.3`, Google Chrome `155.0.8059.85` (`--disable-gpu`), `darwin/arm64`.
- **Before run:** `2026-11-22T10-52-36-367Z-a7155da7`.
- **After run:** `2026-11-22T10-52-36-399Z-e3bebc15`.
- **Evidence:** ignored local `benchmarks/design-bench/results/live/`: paired summaries, workspace/initial artifact snapshots, phase prompts/invocations/stdout/stderr, audits, lossless PNGs, `comparison.md`, and offline `gallery.html`. Harness and fixture SHA-256 hashes are in each summary.

### Preserved provenance and reproduction

The entire `benchmarks/design-bench/results/` directory is gitignored. The raw local evidence above is not part of the repository. This document preserves the exact verified run IDs, SHA-256 hashes and report tables verbatim so the recorded result remains reviewable without those local files. The two summaries record identical hash fields:

```json
{
  "taskDefinitionHash": "3eda3a74130403738e0c9da23b97b50a2ecf9dfe56270231f7f6c08230aa57ed",
  "protocolHash": "ac3d5aa3901528d2f15aa1ed2206e841669b25b8c0596c138da157716258552d",
  "harnessHashes": {
    "tasks.mjs": "208e1c0f77c38361e2d29a5d0dfe14227eb32508ef439e5db90621db2e25b5c2",
    "run.mjs": "51fdcfd5722d5bffd224d1e3326f6d86ad0db01e80a4511bb9ca806e8c78bdf4",
    "audit.mjs": "b97ac0f8965198e911a91ef5b6a6dfd28cdd57b1fc614f524540264f55a8f345",
    "pixels.mjs": "710f758686ff7fd991cc8aacd691fab726ebaacf635de8db5b88a96b64251712",
    "mock.mjs": "a64510d5013c8514d50df02af9224eff2db2cbb80ca118837fbbee38e406fc9f",
    "providers.mjs": "235d49aa38ed317166b9db73caa90876279a2b39d09ed7b36169bbd053d15cc0",
    "report.mjs": "c4ee5fc292d81ce39bc7963e5615a41a561dab61f13a8c14a76dc54c9795396b"
  },
  "fixtureHashes": {
    "repo-tokens.css": "ab35f94319dab2b55aa58379c3e06e9d1f2e7999ec697c8417c8dbf16061045f"
  }
}
```

These hashes describe the historical verified run, before subsequent security/documentation fixes; a fresh run records its own current harness hashes. The full commands in **Run it** reproduce the paired workflow with fresh outputs and new run IDs, not deterministic live model responses. Use a clean checkout without existing `results/live/` summaries, or select fresh `--out` directories and update both report paths to match; the runner refuses to overwrite existing summaries. If the original ignored evidence is available, regenerate its report independently without another model invocation:

```sh
node benchmarks/design-bench/report.mjs \
  benchmarks/design-bench/results/live/arm-before/before/summary.json \
  benchmarks/design-bench/results/live/arm-after/after/summary.json \
  /tmp/design-bench-verified-report
```

### Shared craft and the Design-System component

**Mean Shared Craft Score: 77.25 → 94.55 (+17.30 pts). Mean Overall Score: 69.53 → 89.79 (+20.27 pts).** Shared Craft Score excludes token adherence: `(25 × WCAG + 25 × Layout + 15 × Typography + 15 × Anti-slop + 10 × Consistency) / 90`. Overall Score includes the separate 10% token component. Equal task weighting, then equal target artboard/theme weighting within each task; foundations are excluded.

The following tables are preserved verbatim from the verified run’s `comparison.md`:

| Task | Metric | Before | After | Delta |
| --- | --- | ---: | ---: | ---: |
| saas-dashboard | Shared Craft Score | 85.68 | 93.66 | +7.98 |
| saas-dashboard | Token adherence (Design System) | 0.00 | 32.16 | +32.16 |
| saas-dashboard | WCAG contrast pass rate | 69.43 | 98.18 | +28.75 |
| saas-dashboard | Layout integrity | 100.00 | 100.00 | 0.00 |
| saas-dashboard | Typography craft | 80.00 | 80.00 | 0.00 |
| saas-dashboard | Anti-slop score | 85.00 | 85.00 | 0.00 |
| saas-dashboard | Cross-screen consistency | 100.00 | 100.00 | 0.00 |
| saas-dashboard | Overall score | 77.11 | 87.51 | +10.40 |
| repo-matched-panel | Shared Craft Score | 96.67 | 93.33 | -3.34 |
| repo-matched-panel | Token adherence (Design System) | 0.00 | 45.61 | +45.61 |
| repo-matched-panel | WCAG contrast pass rate | 100.00 | 100.00 | 0.00 |
| repo-matched-panel | Layout integrity | 100.00 | 100.00 | 0.00 |
| repo-matched-panel | Typography craft | 80.00 | 60.00 | -20.00 |
| repo-matched-panel | Anti-slop score | 100.00 | 100.00 | 0.00 |
| repo-matched-panel | Cross-screen consistency | 100.00 | 100.00 | 0.00 |
| repo-matched-panel | Overall score | 87.00 | 88.56 | +1.56 |
| underspecified-brief | Shared Craft Score | 49.41 | 96.67 | +47.26 |
| underspecified-brief | Token adherence (Design System) | 0.00 | 63.06 | +63.06 |
| underspecified-brief | WCAG contrast pass rate | 41.86 | 100.00 | +58.14 |
| underspecified-brief | Layout integrity | 0.00 | 100.00 | +100.00 |
| underspecified-brief | Typography craft | 60.00 | 80.00 | +20.00 |
| underspecified-brief | Anti-slop score | 100.00 | 100.00 | 0.00 |
| underspecified-brief | Cross-screen consistency | 100.00 | 100.00 | 0.00 |
| underspecified-brief | Overall score | 44.47 | 93.31 | +48.84 |

| Mean across tasks | Before | After | Delta |
| --- | ---: | ---: | ---: |
| Shared Craft Score | 77.25 | 94.55 | +17.30 |
| Token adherence (Design System) | 0.00 | 46.94 | +46.94 |
| WCAG contrast pass rate | 70.43 | 99.39 | +28.96 |
| Layout integrity | 66.67 | 100.00 | +33.33 |
| Typography craft | 73.33 | 73.33 | 0.00 |
| Anti-slop score | 95.00 | 95.00 | 0.00 |
| Cross-screen consistency | 100.00 | 100.00 | 0.00 |
| Overall score | 69.53 | 89.79 | +20.27 |

## Cost and task-specific outcomes

| Task | Before / after time (s) | Before / after observed write bytes | Before / after final bytes | Other outcomes |
| --- | ---: | ---: | ---: | --- |
| saas-dashboard | 213.37 / 294.28 | 24145 / 59629 | 24145 / 33582 | — |
| repo-matched-panel | 111.39 / 184.95 | 12191 / 40129 | 12191 / 25663 | before repo token fidelity 100%; after repo token fidelity 97.26% |
| underspecified-brief | 86.41 / 220.57 | 7756 / 30616 | 7756 / 18961 | after clarification coverage 100% |

### Task-specific fidelity, clarification, and cost

- **repoTokenFidelity:** Before **100.00%**, After **97.26%**. Both preserve **36/36** fixture definitions across both themes. After's small reference-fidelity penalty comes from two non-fixture names (`--font-body`, `--font-mono`) among 73 references; the original `--ds-*`, `--bg`, and `--text` definitions remain intact.
- **clarificationCoverage:** After **100.00%** (all four audience/platform/visual/workflow topics). Before does not elicit answers, so coverage is not measured for that arm; it receives only the same ambiguous brief.
- **Honest regression:** the repo panel's Shared Craft Score falls **96.67 → 93.33**, although Overall Score rises **87.00 → 88.56**. Refinement changes its typography hierarchy check from passing to failing (80 → 60 typography), while contrast and layout remain 100. The token component must not conceal this craft regression.
- **Aggregate task wall time:** 411.16 s → 699.80 s (1.70×); arms ran concurrently, so these task totals are not elapsed foreground-shell time. Observed write bytes: 44,092 → 130,374 (2.96×), including harness token compilation; this is a phase-boundary lower bound, not provider token billing.

### Verified dimensions and visual inspection

All **10 final PNGs** were opened and inspected. There are **zero width mismatches** across all five board/theme pairs, and every target artboard supplies the correct width metadata. Actual PNG dimensions (2× captures):

| Task | Theme | CSS viewport width | Before PNG | After PNG |
| --- | --- | ---: | --- | --- |
| saas-dashboard | light | 1440 | 2880 × 2718 | 2880 × 2708 |
| saas-dashboard | dark | 1440 | 2880 × 2718 | 2880 × 2708 |
| repo-matched-panel | light | 1280 | 2560 × 2364 | 2560 × 2388 |
| repo-matched-panel | dark | 1280 | 2560 × 2364 | 2560 × 2388 |
| underspecified-brief | light | 390 | 780 × 2216 | 780 × 2506 |

- **Dashboard:** both variants show the full four-KPI/chart/service-table composition at 1440px without the Round 1 right-edge clipping. After's secondary text is visibly stronger in both themes (WCAG 69.43% → 98.18%), while the main composition is comparable. Decorative separators and some small text still need review; this is not a claim of perfect accessibility.
- **Repo panel:** both keep the neutral surfaces, inset detail, hairlines, and theme switching. No visible `DATA-THEME="LIGHT"` attribute text appears. Before's larger heading hierarchy remains clearer; After gives rerun a prominent position but loses one typography proxy check. Both have 100% contrast and layout metrics.
- **Habit tracker:** Before invents five habits, completion scoring and streaks, with washed-out secondary labels (41.86% contrast) and 15 small touch-target findings (layout floored at 0). After uses the elicited burnout-recovery preferences: three intentions, optional Skip controls, no streak pressure, a weekly reflection, warmer editorial type, 100% contrast and layout. Both are genuinely 390px mobile captures; After's taller composition is padded by the gallery rather than stretched.

The live offline gallery was also exercised in Chrome: **five matching image frames**, equal natural and rendered widths in every pair, working slider and reveal controls, **zero console errors and zero external requests**. All scores remain DOM/craft proxies; scripts are disabled, so functional interaction, product correctness, blind multi-rater preference and general causal improvement are not established. Repeat/counterbalance runs before generalizing.

### Failed attempts and provenance

Incomplete runs were not mixed into the completed scores or gallery:

1. `results/attempt-1-refine-timeout`: Antigravity / `gemini-3.8-flash-low`, paired parallel run at 360000 ms. Before completed; After dashboard refinement timed out (360073 ms) with no edits. No completed comparison was generated.
2. `results/attempt-2-generate-timeout`: same provider/model/timeout, with smaller audit feedback and concise-markup guidance. Before completed; After dashboard generation wrote files but did not return before the timeout. Files alone were not accepted as a completed provider invocation.
3. `results/attempt-3-token-validation`: Codex / `gpt-6.1-sol`, 480000 ms. Dashboard completed, then the exact Studio compiler rejected an After repo token containing a whole `darkOverrides` CSS block. The prompt now explicitly requires flat, inert values and the adapter models one bounded native validation-error correction. Security checks were retained. The final clean pair needed no repair invocations.

The requested three core tasks are the entire completed comparison. Mobile fintech, editorial landing and comment revision were not rerun live in this pass; their harness/revision behavior is covered by the unit/browser suite, not claimed as fresh live quality evidence.

All live providers, including Codex, fail closed unless `--allow-unsandboxed-provider` (or `PANDACODE_BENCH_ALLOW_UNSANDBOXED=1`, programmatically `allowUnsandboxed: true`) explicitly opts in. Use that override only inside a disposable container or VM with scoped credentials and a clean provider profile. Codex also receives `-c sandbox_mode="workspace-write"`, `-c sandbox_workspace_write.network_access=false`, and `-c approval_policy="never"` to override host configuration. Antigravity file-tool permissions are scoped to the absolute task workspace (`read_file(<cwd>/**)`, `write_file(<cwd>/**)`, `edit_file(<cwd>/**)`); this permission list is not an OS sandbox. On Windows, PowerShell launches native provider executables in a kill-on-close Job Object. The job covers descendant processes after the provider exits and when the runner terminates the wrapper on timeout. If inherited pipes remain open for two seconds, the runner also closes its streams.

The blind gallery counts rated tasks and requires a vote on every task before revealing labels. “Reveal without voting” permits browsing. Reveal shows the Before/After tally mapped from A/B votes and can be hidden again. The tally identifies votes cast after the labels were revealed. Reveal keeps the A/B letters alongside their workflow labels and shows each screenshot’s CSS width and height at @2x. Composite deltas use score points (pts), not percentages. The self-contained offline `gallery.html` stores arm identities and post-reveal audit labels in `data-arm` and `data-revealed-alt` for reveal toggling, keeping them hidden visually and from assistive technology until reveal while leaving them inspectable in View Source or DevTools.

Audit output directories, PNGs and audit.json reject symlinks and hardlinked files. Harness-created log and output directories use owner-only `0o700` permissions on POSIX. Existing caller-supplied output roots retain their permissions. On POSIX, Python 3 opens every directory from the filesystem anchor without following symlinks. It creates, syncs, publishes, and cleans up temporary files relative to the opened parent directory descriptor. Windows pins every directory from the volume or share anchor, refuses reparse points and multiply linked destinations, and renames or deletes the temporary file through its open handle. Use a disposable container or VM when untrusted processes can run concurrently, including processes under the harness UID. Chrome uses one renderer, a 256 MiB V8 heap limit and a 1 GiB process-tree RSS budget sampled every 200 ms during rendering and at render checkpoints. The runner uses a fresh browser for each task arm. The watchdog aborts renders that exceed the deadline or the RSS budget, or receive an invalid RSS sample. Context cleanup gets three seconds before the harness closes the owned browser. On an RSS breach it gives the Playwright browser and server three seconds to close, then invokes the owned server’s kill method if cleanup stalls. PIDs from the RSS sample are used only for accounting. For an OS-enforced memory ceiling, configure the container or VM.
