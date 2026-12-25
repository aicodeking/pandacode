# Contributing to PandaCode

Thanks for helping. PandaCode is an open-source desktop app (MIT-based
[PandaCode License](LICENSE)) built with Tauri 2
(Rust in `src-tauri/`), plain TypeScript (`src/`) and an Astro website
(`website/`). This guide covers setup, checks and pull requests. Code
conventions for humans and coding agents are in [AGENTS.md](AGENTS.md).

By participating you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).
Report security issues privately as described in [SECURITY.md](SECURITY.md),
not in public issues.

## Prerequisites

- **Node.js 22** and npm.
- **Rust stable** via [rustup](https://rustup.rs/).
- **Git**, and at least one coding CLI (Claude Code, Codex, Kimi Code, OpenCode, …)
  if you want to run real agent turns.
- The [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your OS:
  - **macOS:** Xcode Command Line Tools (`xcode-select --install`).
  - **Windows:** Microsoft C++ Build Tools ("Desktop development with C++") and
    the WebView2 runtime (preinstalled on Windows 11).
  - **Linux (Debian/Ubuntu):**

    ```sh
    sudo apt-get install -y libwebkit2gtk-4.1-dev build-essential curl wget file \
      libxdo-dev libssl-dev libdbus-1-dev libayatana-appindicator3-dev librsvg2-dev
    ```

## Set up and run

```sh
git clone https://github.com/aicodeking/pandacode.git
cd pandacode
npm ci                 # on npm 12+: npm ci --allow-remote=root
npm run tauri dev      # or: npm run desktop
```

`npm run dev` starts only the Vite frontend on http://127.0.0.1:1420. In a
normal browser it runs a labeled sample workspace with mocked native commands
(`src/preview.ts`), which is what the Playwright suite uses. Add a preview mock
for every new IPC command.

Never point a development build at your real data with risky changes: pass a
different identifier, for example
`npm run tauri -- dev --config '{"identifier":"ai.pandacode.dev"}'`.

To build an installer for your OS: `npm run tauri build`, or
`npm run release:build` for the same packaging the release workflow uses (see
[docs/releasing.md](docs/releasing.md)).

To pass Cargo flags to both the app and its helpers, use
`npm run tauri -- build -- --offline` or `npm run tauri -- build -- --frozen`.
The first `--` ends npm options and the second ends Tauri options.

## Checks

Run these before opening a pull request:

```sh
npx tsc --noEmit                                     # typecheck
npm run build                                        # typecheck + bundle; tests read dist/
npm test                                             # Node unit tests (tests/*.test.mjs)
npm run test:release                                 # release script tests
npm run test:rust                                    # build native helpers and run Rust app tests
cargo clippy --manifest-path src-tauri/Cargo.toml --workspace --all-targets -- -D warnings
```

Some Rust tests start the same helpers as the desktop app. If you run
`cargo test` directly, first run `npm run engines:build` from the repository
root to build `pandacode-speech` and, on arm64, `pandacode-profiler`. For
`cargo test --release`, use `npm run engines:build -- release` instead.

For UI changes, also run the relevant Playwright tests in Chrome and WebKit
(the app runs in WKWebView on macOS):

```sh
npx playwright install webkit                        # once
npx playwright test tests/your-area.spec.ts
npx playwright test -c playwright.webkit.config.ts tests/your-area.spec.ts
```

The Chrome suite drives your installed Google Chrome rather than Playwright's
bundled Chromium: `playwright.config.ts` sets `executablePath` to
`/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`, which
`PANDACODE_TEST_CHROME` overrides. WebKit is the only browser Playwright has to
download. The test server is reused if one is already on the port, so in a
second checkout set `PW_PORT=<free port>` to avoid testing another checkout.

The full browser suite takes several minutes; pass file paths or `-g "title"`
for a subset. Ordinary tests never call paid models. Live provider tests are
`#[ignore]`d and opt-in.

When a change alters how the app looks, refresh the README screenshots with
`npm run screenshots` (needs `cwebp`, e.g. `brew install webp`). It captures the
browser preview with the sample data in `scripts/screenshots/showcase.js` and
writes framed WebP images to `docs/screenshots/`.

CI (`.github/workflows/ci.yml`) runs four jobs on every pull request: the
typecheck and bundle (`npm run build`), the Node unit tests, the release-script
tests and the website build on Linux; `cargo test --lib` and
`cargo clippy -- -D warnings` on Linux, plus the release-profile real-audio
smoke; the Panda Router ONNX parity tests on macOS; and Clippy across the
Apple silicon, Intel Mac, Windows x64, Windows arm64 and Linux arm64 targets.
It never runs the Playwright suite or builds installers, so run the browser
tests yourself for UI changes.

## Pull requests

1. Open an issue first for large changes so we can agree on the approach.
2. Branch from `main`, keep the change focused, and add or update tests
   (we aim for tests first: write a failing test, then make it pass).
3. Update docs in `docs/` when behavior changes.
4. Make sure the checks above pass, then open a PR using the template. Describe
   what changed, why, and how you tested it, with screenshots for UI changes.
5. A maintainer reviews it; please respond to feedback with new commits rather
   than force-pushing over review history.

### Commit messages

Use `<type>: <description>` in the imperative mood, for example
`fix: keep the caret when the composer re-renders`.

Types: `feat`, `fix`, `refactor`, `docs`, `test`, `chore`, `perf`, `ci`.

### Ground rules

- No telemetry, analytics or calls home. Network requests must go only to
  services the user chose, or be public, anonymous checks documented in the
  README's privacy section.
- Never commit secrets, API keys or personal paths. Provider keys go through
  `secret_store.rs`, which keeps them in a 0600 `secrets.json` in app data on
  macOS (never the Keychain) and in the OS store elsewhere; they must never
  reach the webview or an agent.
- Keep files small and focused, and handle errors explicitly.
- By contributing, you agree your contributions are licensed under the
  [PandaCode License](LICENSE).
