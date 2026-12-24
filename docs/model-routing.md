# Model routing

In an automatic team the lead can let PandaCode pick each worker's model with
[Panda Router](https://github.com/aicodeking/PandaOrchestrator) v4 (MIT). PandaCode
matches models locally in Rust. On supported arm64 systems, it starts
`pandacode-profiler` on demand. This helper ships beside the app executable
and runs ONNX Runtime and the tokenizer. On x86_64 Linux with glibc 2.28 or
later, the helper loads a downloaded ONNX Runtime shared library at runtime.
On Intel Macs, x86_64 Windows and x86_64 Linux with older glibc, PandaCode uses
a keyword heuristic. Routing keeps the task on your machine and requires no
Python, server or extra install.

## How it works

1. A small ONNX profiler (Ettin-32M, int8) reads the assignment text plus context
   (the repository's top three languages by file count, the files in scope and
   whether tools are required). It outputs a category, a difficulty from 1 to 10,
   the skill levels needed and a few flags.
2. A deterministic matcher scores model cards (per-model skills, price, context
   and latency), and a small learned success head calibrates each P(success) with
   a lower confidence bound. The policy picks one under the mode and also returns an
   **escalation ladder**: the models to try in order if a pick fails.
3. PandaCode launches the worker on the ladder's first rung, the cheapest model
   that is safe to try (Balanced; Cheap uses the first rung whose lower bound clears
   the minimum chance of success; Best, or no such rung, launches the policy's pick). The
   dispatch note says so, for example `routed: Haiku · claude (ladder 1/3, opener;
   policy pick Opus; …)`.
4. The lead checks each routed result with tests, a typecheck or a review. When a
   worker fails, or completes with a result that fails that check, the lead can
   dispatch a replacement with `replaces: <worker ID>` (and optionally
   `replaceReason`, the check it failed) and `profileId: "auto"`. The router treats every model
   that failed that assignment (the whole chain of replaced workers) as evidence the
   task is harder, excludes them, and never steps down: the next rung of the ladder
   at least as strong as the strongest failed model, else a stronger model, else the
   strongest left. The dispatch note names the step (`escalation_ladder`,
   `escalation:stronger` or `escalation:strongest_left`) and the models it passed.
5. An assignment gets at most 2 retries: once three attempts have failed, any
   replacement is refused and the lead reports the failure to you instead.

Model names are matched to cards by exact map, then card id or model string,
loose spelling, vendor prefix, and last a digit-guarded fuzzy match (cutoff 0.75),
as upstream. A model without a card is unrated and never picked automatically.

Dispatch and `route_models` never wait for the download. Until the profiler is
ready they route with a keyword heuristic, which is clearly weaker, and the result
says so. Only Settings' **Route** button may wait briefly.

## Settings

Settings → Agents → Model routing:

- **Pick worker models with Panda Router**: the off switch.
- **Mode**
  - *Cheap*: the lowest expected cost whose P(success) lower bound is at least the
    minimum; when none is, the best that is left (`:relaxed`). A failure escalates.
  - *Balanced* (default): the highest utility (success against cost and latency).
  - *Best*: the model most likely to succeed.
- **Minimum chance of success**: shown for Cheap only. Default 50%, adjustable from
  30 to 90%, compared with the lower bound of P. A saved 0.8 (the old default)
  becomes 0.5; any other saved value is kept.
- **Profiler**: *Ready*, *Downloading…*, *Not downloaded* or *Failed*, with
  **Download** (or **Retry**). *Failed* covers a failed download and a helper that could
  not start or load its files; the keyword heuristic routes until **Retry** succeeds.
  *Keyword heuristic: …* (no button) means the profiler cannot run on this system — a build
  without the profiler (Intel Mac, x86_64 Windows), macOS older than 13.4, or x86_64 Linux
  with glibc older than 2.28 — and the heuristic routes for the rest of the session.
- **Route**: describe a task to see the pick and the alternatives, with
  P(success) and estimated cost.

The prompt box's **Team** button (`showTeamMenu` in `src/main.ts`) offers *No team*,
*Cheap team*, *Balanced team* and *Best team* while routing is on (and *Team*, where the
lead picks models, while it is off). Each routed kind sets the same global mode with
`model_routing_configure` and turns on an automatic team (`setTeam`). It is one global
mode, not a per-task one: switching kinds changes it everywhere, so a running automatic
team's label and its next routed dispatch follow it.

While routing is off, `profileId: "auto"` is not refused: the worker gets the
lead's own model (in a named team without the lead's model, the team's first
model) and the dispatch note says "not routed (routing is off)". `route_models`
and **Route** return a "routing is off" error.

Whole providers and individual provider/model pairs can be switched off for orchestration. These choices are saved separately in `routing-exclusions.json` beside the routing settings and exclude models from Panda Router, the lead's roster and harness failover. Profiles and the unrouted fallback never staff a switched-off or paused model (a profileId naming one is refused); if no roster model is usable, the lead sees an empty roster with a note and workers use the lead's own model. Explicitly naming a provider and model in an automatic team still dispatches it. Only harness failures (the CLI missing or failing to start, session errors, auth, rate limits, crashes) pause a model; PandaCode's own preflight errors do not. A follow-up resets a worker's failover count.

## Tier list

Users can rank models S, A, B, C or D. A ranked model's tier is the major weight in every
routing decision; unranked models route exactly as before. Saved in `routing-tiers.json`
beside the exclusions (written atomically; invalid entries are dropped one by one on load).

- Each tier is an ability on the cards' 1–10 scale (`Tier::ability` in
  `panda_router/tiers.rs`): S 8.9 (the strongest cards, Fable 5.1 and Opus 5.5), A 8.0,
  B 7.0, C 6.0, D 4.5 (small local models).
- With `TIER_WEIGHT` = 0.7, a ranked card's mean ability (so P at every level and the
  escalation posterior) is `0.7·tier + 0.3·card`, and so is its strength (the policy's
  tie-breaks, the ladder and the never-step-down floor after a failure).
- The final P (success head or recentred card P) moves 70% of the way to the P of the
  tier's own ability, put on the head's scale for the task by the covered cards' mean
  logit shift, so an S-ranked weak card beats a D-ranked strong one. A rank is not an
  override: an unranked card whose own P beats the tier's P still wins.
- Keys are the card id for rated models (one rank covers every harness running that
  card) and `<provider>/<model>` for unrated ones. A ranked unrated model becomes routable
  through a synthetic card: the tier on every axis, se 1.0, the catalog-wide median
  discrimination and paid cost (fixed, so toggling other models never moves it), tools on.
  Its `cardId` is its key. A rated card with no card-id rank still takes a rank saved under
  one of its entries' `<provider>/<model>` keys (ranked before it gained a card).
- Routes carry `tier` and `tierP` (the tier's P before the blend) on ranked models (`model_routing_route`, `route_models`) and the
  staffing note says `tier S`.

IPC: `model_routing_tiers() -> {[key]: "S"|"A"|"B"|"C"|"D"}`; `model_routing_set_tiers({tiers})`
returns the same (at most 1000 entries, keys 1–300 bytes with no NUL);
`model_routing_tier_models({pool: PoolEntry[]}) -> [{key, name, cardId|null, providers, rated}]`,
one row per key in pool order, named after its first entry without the trailing
` · <harness>`; `default` entries that resolve to no card are left out.

## Medium work and SWE-2.1 Medium on Devin

After the policy decides, `Router::route` (`src-tauri/src/panda_router.rs`) may hand fresh medium work to
one exact harness entry, `policy::MEDIUM_MODEL` = `devin` / `swe-2-1-medium` (card `devin-swe-2.1`).

- **Medium band**: the route's level, the most likely of the profiler's 1–10 difficulties, is 4–6
  (`policy::MEDIUM_LEVELS`, the same band as `model_efforts::from_difficulty`'s medium rung).
- **Eligible**: the entry is a candidate of this route: in the pool (not switched off in
  `routing-exclusions.json`, not paused, not removed from the team's models) and not filtered out by the task's
  needs. It is never added to a pool that lacks it. When other Devin variants of the same card are in the
  pool, this exact entry stands for the card.
- **When it applies** (`policy::prefers_medium`): no model has failed the assignment (escalations keep their
  rules and never return to a failed Devin); Balanced always; Cheap only when its P lower bound clears the
  minimum chance of success; never Best. A tier on any eligible model is an explicit choice and suppresses
  the preference in every mode; a tier on a model outside the pool does not.
- **Selection**: it becomes the pick and moves to the front of the ranking and the ladder, so a fresh worker
  launches on it; the rest of the ladder is unchanged and stays the fallback. When this changes the pick,
  `decidedBy` gains `:medium_preferred`.
- **Advertised slot**: Devin's catalog is long, so teams see only 10 automatic models. When Devin lists
  `swe-2-1-medium`, it takes one of those slots (`preferred` in `limitTeamModels`, `src/team-catalog.ts`)
  and recent models fill the other nine. Turning it off in Models for teams adds it to
  `pandacode.team-models.excluded.devin`, which removes it from the team catalog even when the catalog is short
  or unlimited, so routing no longer sees it.

## GPT-6.3 Astra on Codex

Panda Router now rates Codex's `gpt-6.3-astra` with its own card, `codex-gpt-6.3-astra`. Its
skill, cost, limit and latency values are estimates carried over from GPT-6.2 Astra.
When Codex lists it and it's enabled in Models for teams, Astra counts toward the existing
10 automatic slots for long catalogs.

- **Ordinary automatic work.** For a fresh assignment, eligible Astra can replace an Opus pick
  or opener, even at tier S. Opus keeps its place if you rank Astra below it (unranked Opus counts
  as S here) or if Astra would miss Cheap's minimum chance of success when Opus meets it. The usual
  fallbacks apply.
- **3D and visual design.** Every mode prefers eligible Astra first, then eligible Opus, then
  the usual routing order. This priority takes precedence over tiers and Cheap's minimum and
  applies to assignments identified by their Design Mode phase, too.
- **Several perspectives.** For visual work, multi-model exploration and Council use the preferred
  model first in each round when eligible and fill the other required seats with distinct models
  wherever the pool allows.

Automatic routing uses models in the team's pool that meet the assignment's needs and skips paused
or excluded models and those that already failed the assignment. Explicit model choices, named team
rosters, existing team limits and the two-retry cap still apply.

## In teams

- In an automatic team, the lead sets `profileId: "auto"` on an assignment in
  `dispatch_workers`. PandaCode routes it over the team's `catalog`: every model
  of every installed harness, up to 1000, ordered round-robin across harnesses. It
  is not limited by the 24-entry roster, and it is rebuilt each time a team turns
  on. The lead prompt names the number of rated models.
- Before dispatching, the lead can call `route_models` with several tasks to
  compare picks: each answer has the pick, why (`decidedBy`), alternatives and the
  first four rungs of the ladder. It can pass the models that already failed, oldest
  first, and the router escalates past them.
- A replacement dispatched with `replaces` marks the old worker abandoned
  ("Replaced by worker …: <reason>"), so finishing does not wait on it. Failed workers
  and completed ones whose result failed the lead's check can be replaced, each once;
  stopped or unfinished workers cannot (a stop is no verdict on the model).
- The lead prompt (only while routing is on) says this in one sentence: `auto` starts
  on the cheapest safe model; verify each routed result; on failure dispatch a
  replacement with `replaces` and `auto`, at most 2 retries, then report.
- Named agent teams route only within their own roster.
- Long catalogs are limited (`teamModels` in `src/team-catalog.ts`, pure part `limitTeamModels`, tested in
  `tests/team-catalog.test.mjs`): a harness with more than 10 models besides `default` (OpenCode without a saved
  Settings selection, Devin, Kilo…) offers teams only its 10 most recently used models (tasks by last prompt, then
  the model picker's `pandacode.recent-models.<harness>`) plus the models added for teams
  (`pandacode.team-models.added.<harness>`, at most 50). The same set feeds the team catalog sent to
  `architect_configure`, Models for teams ("Showing N of M models · Add model…") and Rank models (whose Add model…
  asks for the harness first); both open `src/team-model-add.ts`, a searchable list where recent models are
  on by default and any row can be turned off — dropping a recent model adds it to
  `pandacode.team-models.excluded.<harness>`, which hides it until it is turned on again. Rows whose display
  name another model in the harness shares show their model id beside it, and Rank models chips of a shared
  name list their harnesses (their key when those match too). A ranked model that leaves the set keeps its tier, unshown.
- When you name models in your message, the lead uses those.

## Privacy

The profiler files — `model.int8.onnx` (31 MB) and `tokenizer.json` (3.5 MB) — are
downloaded once from `raw.githubusercontent.com`, from a pinned commit
(`83e408c794ef1d09b6d13b6ad8734e984f552402`) of `aicodeking/PandaOrchestrator`,
and verified by SHA-256 before use. On x86_64 Linux (glibc 2.28 or later), PandaCode
also downloads Microsoft's ONNX Runtime 1.31.0 Linux x86_64 release archive once from
`github.com/microsoft/onnxruntime` releases (pinned, verified by SHA-256), extracts only
its `libonnxruntime.so`, and checks that file again before the helper loads it. The files
go to `panda-router/v4` in app data; the v2 files of earlier releases are deleted once
v4 loads. The requests carry no content from your work. They happen only while routing
is enabled and only when a team needs it (turning a team on, or a team's first routed
dispatch) or when you click **Download** or **Route** in Settings, never at launch.
After a failed attempt it waits 10 minutes before trying again (**Retry** works any
time). On macOS older than 13.4 or x86_64 Linux older than glibc 2.28 it never happens:
the ONNX Runtime needs that version, so routing keeps the keyword heuristic there.
Builds for Intel Macs and x86_64 Windows have no ONNX profiler at all (no
baseline-compatible prebuilt ONNX Runtime; `panda_onnx` in `src-tauri/build.rs`), so
they also route with the heuristic and never download it. Routing itself makes no
network request.

## Limits

- Model cards are estimates, not measurements. See the upstream
  [cards README](https://github.com/aicodeking/PandaOrchestrator/blob/main/cards/README.md)
  for how each number was set.
- The router picks a model; it does not know your account's access. A model must
  still be supported by its harness and your account.

## Where the code lives

- `src-tauri/src/panda_router.rs` and `panda_router/` contain the profiler client,
  keyword heuristic, MIRT matcher, success head and v4 policy with its escalation ladder.
- `src-tauri/engines/profiler` runs tokenization (`tokenizers`) and int8 inference
  (`ort`). The app and helper share the pipe protocol and asset hashes in
  `src-tauri/engines/protocol/src/profiler.rs`. The macOS `router` CI job and the Linux
  `rust` job check exact tokenizer ids and well-formed profiles and routes against the
  pinned assets (on x86_64 Linux, with the downloaded ONNX Runtime). int8 results
  vary slightly by CPU, so numeric parity with the Python reference (1e-4) runs with
  `PANDA_ROUTER_STRICT=1` on the machine that dumped `data/parity.json`; the matcher
  is pinned exactly by the heuristic parity tests.
- `src-tauri/src/model_routing.rs`: settings, the download and the IPC.
- `src-tauri/src/architect/routing.rs`: the team side (`profileId: "auto"`,
  `replaces` and its failure chain, `route_models`, the catalog).
- For a live check on a supported arm64 host, run `npm run engines:build` at the
  repository root, then run `PANDA_ROUTER_ASSETS=<dir> cargo test --manifest-path
  src-tauri/Cargo.toml --lib live_team_routing -- --ignored --nocapture`. It prints each pick, its
  ladder and two escalation steps (`PANDA_ROUTER_MODE=cheapest|quality`).
- `src/model-routing.ts`: the settings panel.

## Unavailable models and failover

Every run's own outcome feeds `src-tauri/src/model_health.rs`. A harness error pauses that model on that harness for 10 minutes, doubling with each further failure up to 2 hours; a team worker that goes silent counts the same. User stops and PandaCode's own failures (launch, saving) do not. Two paused models on one harness pause the whole harness until it has a successful run. Pauses are saved in `model-health.json` in app data. Paused models never reach Panda Router (`route_jobs`, `model_routing_route`) or the lead's roster. When a team worker's run fails and the same model (same card, or the same model ID if it is unrated) runs on another healthy harness in the team's pool, the worker moves there on a fresh session and is queued again. This counts toward `routing::MAX_ATTEMPTS`, and the lead sees a `Failover:` note. Settings → Model routing lists paused models; Allow now lifts a pause.

Leads route first: an assignment with no profileId, provider or model is routed like `auto` while routing is on. The lead's own model is the last resort, and a lead picks a model only when the user names one.
