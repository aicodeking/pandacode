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

`bambooed_status` returns `{connected, signingIn, usage?, usageError?}`. Only when connected does it
fetch `GET <base>/v1/billing/usage` (plan, flagship words used of the monthly allowance, requests,
credits). The card shows Connect (disconnected), Cancel (waiting) or Disconnect plus usage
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

## App instructions

While connected, `app_instructions()` adds one line (`bambooed::instruction`): with the design write
tools, prefer `pandacode_design_generate` for first drafts of new artboards and refine with
`pandacode_design_patch`; and use `pandacode_bambooed_write` for prose. The line rides each turn's
cache prefix, so it stays short. Connecting or disconnecting changes the tool catalog, so a warm
spare made before the change is not reused (its warm key includes the tools).

## Privacy

No request reaches Bambooed before the user clicks Connect. Afterwards PandaCode sends only the usage
fetch (when Settings → Providers is open) and the prompts or briefs of the tool calls agents make.
