# Bambooed

[Bambooed](https://bambooed.ai) is a model gateway with two models PandaCode uses as agent tools:
`panda-1` (prose and writing, 32K context; thinking behind a gateway flag) and `pandesign-1` (PanDesign-1: one
self-contained HTML/CSS page or UI component from a brief, thinks by default). Both speak the
OpenAI Chat Completions API at `<base>/v1/chat/completions` with `Authorization: Bearer <key>`.

## Sign-in

Settings → Agents → Providers → **Bambooed** → **Connect** (`src/bambooed-settings.ts`, native
`src-tauri/src/bambooed.rs`):

1. `bambooed_sign_in_start` binds a `TcpListener` on `127.0.0.1:0` and makes a 64-character state
   from two v4 UUIDs (OS CSPRNG). One sign-in runs at a time.
2. It opens `<base>/connect?client=pandacode&port=<port>&state=<state>` in the system browser
   (`open_external_url`) and emits `bambooed-sign-in` `{state:"waiting"}`.
3. Bambooed signs the user in, asks for consent, issues a key named "PandaCode" and sends the browser
   to `http://127.0.0.1:<port>/bambooed/callback?state=<state>&key=<key>`.
4. The listener accepts only `GET /bambooed/callback` with a well-formed state equal to its own
   (constant-time compare) and a key of printable ASCII under 512 characters. Anything else gets a
   short 4xx page and the wait goes on. It saves the key in `secret_store` (service
   `app.pandacode.bambooed`, account `api-key`), answers "PandaCode is connected. You can close this
   tab." and emits `done`. Cancel (`bambooed_sign_in_cancel`) emits `cancelled`; a failed save or the
   10-minute timeout emits `failed` with a message.

The key never reaches the webview, logs or prompts. `bambooed_sign_out` deletes it (the key stays valid
on Bambooed until revoked there). Sign-in commands are desktop-only; web tabs may read `bambooed_status`.

`BAMBOOED_BASE_URL` overrides the origin (default `https://bambooed.ai`) for tests and self-hosting:
https, or plain http only to `127.0.0.1`/`localhost`.

## Settings card

`bambooed_status` returns `{connected, signingIn, usage?, usageError?, pandadive?, pandadiveError?}`.
Only when connected does it fetch `GET <base>/v1/billing/usage` (plan, flagship words used of the
monthly allowance, requests, credits) and `GET <base>/v1/pandadive/quota` (PandaDive and Super Fast
steps used of the month's allowance, metering, compute cap), both with the 15 s timeout. The card
adds "PandaDive this month: 312 of 1,800 steps", "Super Fast this month" when Bambooed offers it,
and a note once the allowance is spent ("Steps now cost $0.015 from credit ($X left)") or the
monthly compute cap is reached. Each PandaDive step's `quota` is emitted as `pandadive-quota`, so the
card follows a running dive without polling. The card shows Connect (disconnected), Cancel (waiting) or Disconnect plus usage
(connected). Preview mock: `previewBambooed` in `src/preview.ts` (`?bambooed=connected` starts
connected); spec `tests/settings/bambooed.spec.ts`.

## Agent tools

Offered only while a key is saved; without one they are not in the catalog at all.

- `pandacode_bambooed_write {prompt, instructions?, max_tokens?, think?}` (`bambooed::with_write`,
  every run): calls `panda-1` (optional system `instructions`, `max_tokens` clamped to 8,192) and
  returns `{model, text, note?}`. Its description points agents at prose: emails, posts, docs copy,
  stories, scripts, release notes, landing-page copy. `think: true` (for long or structured pieces)
  reads `GET /v1/models` (panda-1 `thinking.supported`, cached in memory per base URL for 10
  minutes; a failed read counts as unsupported and is not cached) and, when supported, sends
  `reasoning_effort: "high"`; with no `max_tokens` the gateway's thinking budget applies (reasoning
  counts toward it). When thinking is unsupported, or the gateway answers 400 to the effort (retried
  once without it), the tool writes normally and adds `note: "Panda-1 thinking is not available
  yet; wrote without it."`. The models read, the chat and any retry share one 290 s deadline.
  Only `content` is returned, never `reasoning_content`.
- `pandacode_design_generate {name, brief, width?}`: listed with the design write tools
  (`design::tools::catalog_for_with`, never for read-only design roles), so it follows the design
  tools' approval, Plan-mode, design-only and worker-scope rules (`MUTATING_TOOLS`,
  `DESIGN_TOOL_NAMES`, Pi's `DESIGN_APP_TOOLS`). `with_design` first checks what the save would refuse
  (name, width, Plan mode, worker scope), then calls `pandesign-1` with no `max_tokens` (so the
  gateway's uncapped pandesign-1 budget applies: context window minus input minus a 4,096-token
  margin, not the old 12,288 cap), `reasoning_effort: "high"` and no system message (the gateway adds
  the trained one). It keeps `content` only (never `reasoning_content`), strips Markdown fences unless the text already starts
  with markup, and makes sure `<meta name="artboard-width">` is present (an explicit `width` replaces
  the page's own; otherwise a missing one becomes 1280). The page is then saved as an ordinary
  `pandacode_design_write` call (same validation, size limit, provenance, revision and conflict
  rules: an existing name is refused) and the agent gets only `{saved, bytes, modified, warning?}`.

Both tools strip reasoning that leaks into `content` (`api::strip_think`): every
`<think>…</think>` span, an unclosed leading `<think>`, and text before an orphan `</think>`. The
gateway already does this; PandaCode does not rely on it.

Errors: 401 → "Bambooed sign-in expired, reconnect in Settings."; 402 and 429 → the gateway's own
message; others → "Bambooed request failed (HTTP n)." Timeouts: usage 15 s, write 290 s, design 340 s;
the tool host allows 295 s and 348 s (`host_tools::tool_timeout`), under the 360 s Codex gives a
PandaCode MCP tool, so a pandesign page that needs longer fails cleanly rather than hanging.

## PandaDive

PandaDive (`src-tauri/src/pandadive.rs`, `pandadive/{api,wire,turn}.rs`) is Bambooed's vision agent on
the user's monthly PandaDive steps. It drives one Mac app by sight: each step takes a screenshot of the
app's window, posts it to `POST <base>/v1/pandadive/step` and runs the reply's actions. It needs
computer use on with screenshots allowed (docs/computer-use.md), Bambooed connected, and an
attended turn on macOS.

Two ways in, one loop:

- `pandacode_pandadive_run {app, goal, window?, mode?: "standard"|"fast", maxSteps?}`: listed with
  the computer tools (`computer::tools::attach_with`) only when they are offered and a key is saved,
  so never for unattended, cloud or Plan-mode turns. It is a host-approval tool like `act` (Plan
  mode refuses it) and declares the handoff's 300 s timeout. A call runs at most 25 steps and stops
  starting new ones when less than 70 s are left of the 290 s call budget; it then returns
  `status: "continue"`, and a call with the same app, goal and mode within 15 minutes resumes the
  kept run (history, step count, prior screenshot, the app `open_app` moved to). A failed request
  also keeps the run. The gateway request gets what is left of the budget after the snapshot (its
  approval wait counts) less 15 s for the act, and is not started with under 20 s; a 429/503 is
  retried once only when there is time. Stop and the switch are polled while it is out. Other statuses: `done`, `failed`, `answer` (text is the answer) and
  `stuck` (step cap or loop). Results end with "N of M PandaDive steps used this month".
- The Local harness lists `PandaDive (Bambooed)` (`pandadive`) and `PandaDive Super Fast (Bambooed)`
  (`pandadive-fast`) while connected on macOS (`list_model_catalog`). A turn on one
  (`providers::run_inner_with` → `pandadive::turn`) finds the app mentioned with `@` in the message
  (the longest running app name from `pandacode_computer_app list`), calls the tool through the
  turn's own host up to 8 times while it says `continue`, shows each step as a status line and the
  calls as tool rows, and replies with the answer or summary and the quota. Stop ends it at once
  (also while it looks up the app); steers are refused until it finishes; Plan mode refuses it.
  Sending the message is the go-ahead, so Ask and Review modes do not add a harness approval; the
  per-app approval still asks.

Each step:

1. `pandacode_computer_snapshot {app, mode: "screenshot", purpose: "PandaDive: <goal>"}` through
   `computer::tools::Call::run`, the same entry the agent's own calls take: stop and turned-off
   checks, the organization lock, the screenshot switch, per-app approval (View, then Act on the
   first act), leases, policy walls (walled pages refuse the screenshot before it reaches Bambooed),
   the lock refusal, Take over and the activity log all apply unchanged.
2. The request: `goal`, `image_b64` (the window JPEG, at most 1280 px), the last 12 history lines
   (16 kept, "N. thought → label"), `screen` (window points), `active_app`, `step`. Standard adds
   `max_actions: 3`, `tools: true` (for the server's web search), `actions_v2: true`, a 384×288
   `prior_image_b64` and the previous `tool_output`. Super Fast sends `mode: "fast"` and a per-run
   `session_id` instead. A 429 or 503 is retried once after 2 s.
3. The reply's batch becomes one `pandacode_computer_act` (`wire::plan`; 0..1 fractions × the
   window's size in points from the snapshot header; the far edge is pulled one point in), with
   `snapshot: false` and a 400 ms settle wait: `left/double/triple/right/middle_click` (with
   modifiers) → `click`, `move` → `hover`, `drag` (with path) → `drag`, `type` (+`submit`) → `type`
   (+`key return`), `key` → `key` (Command → cmd, Option → opt, Enter → return, Delete →
   forwarddelete in Standard's v2 and Backspace in Super Fast's v1, F1–F12), `scroll` pixels → lines at 10 px a line (negative dy scrolls down),
   `wait` → waits of at most 30 s. `open_app` → `pandacode_computer_app launch`, then that app is
   the target; `open_url` types the URL into the address bar (⌘L) only when the target is a known
   browser and the URL is https with a host and no spaces or control characters (checked here too,
   since Bambooed does not check Super Fast replies). `answer` and `done` end the run. Local tool kinds (`shell`, `applescript`, file tools,
   `web_fetch`) never run inside a dive: the next step gets `tool_output {ok: false, "Not available
   in PandaCode"}`. `web_search` runs on Bambooed's side.
4. One activity entry per step (`pandadive`, "PandaDive step N: <label>"; labels never carry typed
   text) beside the act's own entries. The same batch three times adds a Note to the history, five
   times a Warning, seven ends the run as `stuck` (waits never count).

A denial or stop (`Denied…`, `Not done…`) ends the run with that error; a refusal, a failed
action or an act cut short by the call's deadline goes back to the model in the history (the latter
then pauses the run). Step caps per task: 75 for Standard, the plan's `max_steps_per_task` for Super
Fast (100 until the first step reports it); `maxSteps` can only lower them.

Errors: 429 with `code: "pandadive_limit_reached"` (the month's steps and prepaid credit are spent)
ends the run with "PandaDive allowance used up: <Bambooed's message>"; other 429s are rate limits,
retried once (`Retry-After` is not read yet). Any other 4xx (expired key, no plan, a rejected request)
ends the run, since calling again would fail the same way; network and 5xx errors keep it so a
second call resumes. A snapshot error keeps the run too.

Standard sends `tools: true` for the server's web search; its prompt also offers shell, AppleScript
and file tools, so each request's history opens with a note that only screen actions and web search
work (a tool reply is still answered "not available"). Thoughts are cut to 100 characters because the
gateway cuts each history line at 160. The goal leaves out the Local turn's `<PandaCode task metadata>`
block. Once the included steps run out Bambooed meters steps from prepaid credit ($0.015
Standard, $0.008 Super Fast) before it refuses. The WebSocket stream is not used.

## App instructions

While connected, `app_instructions()` adds one line (`bambooed::instruction`): with the design write
tools, prefer `pandacode_design_generate` for first drafts of new artboards and refine with
`pandacode_design_patch`; and use `pandacode_bambooed_write` for prose. The line rides each turn's
cache prefix, so it stays short. Connecting or disconnecting changes the tool catalog, so a warm
spare made before the change is not reused (its warm key includes the tools).

## Privacy

No request reaches Bambooed before the user clicks Connect. Afterwards PandaCode sends only the usage
and PandaDive quota fetches (when Settings → Providers is open), the prompts or briefs of the tool
calls agents make, and, during a PandaDive run, the goal, a screenshot of the target app's window
(plus a small copy of the previous one), the app's name and the step history. Screenshots of walled
pages are refused before they are sent.
