import { defineConfig } from '@playwright/test';

// PW_PORT points the suite at another dev server. A server already on the port is reused, so in a
// second checkout pick a free port: 1420 may be serving a different checkout's code. Output then
// goes to a per-port folder so concurrent runs don't collide. PW_PROD=1 serves a fresh production build.
const port = Number(process.env.PW_PORT ?? 1420);
const prodDir = `node_modules/.cache/pandacode-perf-${port}`;
// Outside test-results/, which every default run deletes; playwright-report/ is gitignored too.
export const outputRoot = process.env.PW_PORT ? `playwright-report/port-${port}` : 'test-results';
// The benchmarks (diff ~90 s; long-thread timing, Chromium only) run only when named or with PERF=1. Workers inherit the env.
if (process.argv.some(arg => arg.includes('diff-perf') || arg.includes('transcript-perf'))) process.env.PERF = '1';
export const perfSpecs = process.env.PERF === '1' ? ['**/diff-perf.spec.ts', '**/transcript-perf.spec.ts'] : [];

export default defineConfig({
  testDir: './tests',
  testMatch: ['**/computer-use*.spec.ts', '**/approval-modes.spec.ts', '**/computer-managed.spec.ts', '**/app-mentions.spec.ts', '**/caret-park.spec.ts', '**/boot-launch-contrast.spec.ts', '**/page-state.spec.ts', '**/streaming-contrast.spec.ts', '**/crash-recovery.spec.ts', '**/voice-input-*.spec.ts', '**/voice-local-models.spec.ts', '**/local-models.spec.ts', '**/voice-local-tests.spec.ts', '**/keyboard-layout.spec.ts', '**/desktop-pandas.spec.ts', '**/council/*.spec.ts', '**/design-mode.spec.ts', '**/external-links.spec.ts', '**/remove-project.spec.ts', '**/change-project-folder.spec.ts', '**/project-display-name.spec.ts', '**/project-icon-picker.spec.ts', '**/project-picker.spec.ts', '**/run-project.spec.ts', '**/harness-privacy.spec.ts', '**/terminal.spec.ts', '**/thread-order.spec.ts', '**/sidebar-sections.spec.ts', '**/thread-panels.spec.ts', '**/agent-updates.spec.ts', '**/thread-deletion.spec.ts', '**/unreadable-fields.spec.ts', '**/agent-usage.spec.ts', '**/grok.spec.ts', '**/compact-menus.spec.ts', '**/attachments.spec.ts', '**/sketch.spec.ts', '**/worktrees.spec.ts', '**/auto-settle.spec.ts', '**/github.spec.ts', '**/github-hub.spec.ts', '**/remote.spec.ts', '**/simulator.spec.ts', '**/colors.spec.ts', '**/token-saver.spec.ts', '**/support.spec.ts', '**/jev-live.spec.ts', '**/jev-assist.spec.ts', '**/jev.spec.ts', '**/message-actions.spec.ts', '**/opencode-models.spec.ts', '**/overlay.spec.ts', '**/moodboards.spec.ts', '**/provider-settings.spec.ts', '**/ui.spec.ts', '**/browser.spec.ts', '**/board.spec.ts', '**/streaming.spec.ts', '**/provider-handoff.spec.ts', '**/concurrency/*.spec.ts', '**/subagents.spec.ts', '**/architect.spec.ts', '**/team-profiles.spec.ts', '**/agent-teams.spec.ts', '**/vm.spec.ts', '**/deploy.spec.ts', '**/turn-changes.spec.ts', '**/wallpapers.spec.ts', '**/wallpaper-settings.spec.ts', '**/settings.spec.ts', '**/settings/*.spec.ts', '**/notifications.spec.ts', '**/layout-preferences.spec.ts', '**/reading-width.spec.ts', '**/agent-input.spec.ts', '**/agent-tools.spec.ts', '**/slash-commands.spec.ts', '**/file-mentions.spec.ts', '**/command-center.spec.ts', '**/goal-workflow.spec.ts', '**/conversation-import.spec.ts', '**/message-queue.spec.ts', '**/steering.spec.ts', '**/usage-limit.spec.ts', '**/bots.spec.ts', '**/bots-web.spec.ts', '**/bots-create.spec.ts', '**/bots-thread.spec.ts', '**/bots-channels.spec.ts', '**/bots-relative-time.spec.ts', '**/queue-parity.spec.ts', '**/markdown.spec.ts', '**/document-viewer.spec.ts', '**/file-explorer.spec.ts', '**/file-editor.spec.ts', '**/office-viewer.spec.ts', '**/generative-ui.spec.ts', '**/search-panel.spec.ts', '**/design-canvas.spec.ts', '**/design-canvas-focus.spec.ts', '**/design-canvas-visual.spec.ts', '**/skills-library.spec.ts', '**/skill-manager.spec.ts', '**/jj.spec.ts', '**/capabilities.spec.ts', '**/recipes.spec.ts', '**/github-hub-keyboard.spec.ts', '**/chats.spec.ts', '**/connections.spec.ts', '**/account-pool.spec.ts', '**/inspector-new-task.spec.ts', '**/inspector-tabs.spec.ts', '**/changes-view.spec.ts', '**/diff-prefetch.spec.ts', '**/cloud-agents.spec.ts', '**/tray-popover.spec.ts', '**/model-picker.spec.ts', '**/remote-progress.spec.ts', '**/remote-images.spec.ts', '**/remote-first-message.spec.ts', '**/remote-connect-ux.spec.ts', '**/remote-pairing.spec.ts', '**/remote-agent-login*.spec.ts', '**/remote-diagnostics.spec.ts', '**/remote-thread-open.spec.ts', '**/remote-subagents.spec.ts', '**/agent-traces.spec.ts', '**/sidebar-keyboard.spec.ts', '**/sidebar-update-banner.spec.ts', '**/model-routing.spec.ts', '**/model-tiers.spec.ts', '**/thread-header-overlay.spec.ts', '**/action-dock.spec.ts', '**/thinking.spec.ts', '**/agents-dock.spec.ts', '**/tool-trace-gallery.spec.ts', '**/tool-visuals.spec.ts', ...perfSpecs, '**/progress-pip.spec.ts', '**/colab-pip.spec.ts', '**/schedules.spec.ts', '**/schedules-settings.spec.ts', '**/machine-orchestration.spec.ts', '**/btw.spec.ts', '**/btw-handoff.spec.ts', '**/composer-tray.spec.ts', '**/sky/*.spec.ts', '**/scenes.spec.ts', '**/turn-card/*.spec.ts', '**/thread-tiles.spec.ts', '**/transcript-window/*.spec.ts', '**/prewarm-visibility.spec.ts', '**/live-rehydrate.spec.ts', '**/boot-handoff.spec.ts', '**/reply-clamp-focus.spec.ts', '**/thread-scroll-indicator.spec.ts', '**/transcript-rows.spec.ts', '**/composer-undo.spec.ts', '**/project-relink.spec.ts', '**/cloud-settings.spec.ts', '**/pointer-drag.spec.ts', '**/thread-errors.spec.ts', '**/toast-errors.spec.ts', '**/error-banners.spec.ts', '**/boot-speed/*.spec.ts', '**/new-draft-no-open.spec.ts', '**/composer-typing/*.spec.ts', '**/sky-idle/*.spec.ts', '**/brand-mark-idle.spec.ts', '**/design-roles*.spec.ts', '**/sidebar-scale.spec.ts', '**/web-server-settings.spec.ts', '**/web-bridge.spec.ts', '**/pandaos-settings.spec.ts', '**/pandaos-wizard.spec.ts', '**/pandaos-a11y.spec.ts', '**/pandaos-connect-relay.spec.ts', '**/pandaos-host-key.spec.ts', '**/pandaos-relay-approval.spec.ts', '**/pandaos-server-setup.spec.ts', '**/project-folders.spec.ts', '**/folders-inspector.spec.ts', '**/folders-changes.spec.ts'],
  fullyParallel: true,
  workers: Number(process.env.PW_WORKERS ?? 4),
  timeout: 20_000,
  expect: { timeout: 5_000 },
  reporter: 'list',
  outputDir: outputRoot,
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    viewport: { width: 1440, height: 940 },
    headless: true,
    // Playwright creates disposable browser contexts; never use a personal profile. PANDACODE_TEST_CHROME wins; macOS
    // falls back to the installed Google Chrome; Linux and Windows CI use Playwright's own Chromium.
    launchOptions: process.env.PANDACODE_TEST_CHROME ? { executablePath: process.env.PANDACODE_TEST_CHROME }
      : process.platform === 'darwin' ? { executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome' } : {},
    screenshot: 'only-on-failure',
    trace: 'retain-on-failure',
  },
  webServer: {
    command: process.env.PW_PROD
      ? `npx vite build --outDir ${prodDir} --emptyOutDir && npx vite preview --outDir ${prodDir} --port ${port} --strictPort --host 127.0.0.1`
      : port !== 1420 ? `npx vite --port ${port} --strictPort --host 127.0.0.1` : 'npm run dev',
    url: `http://127.0.0.1:${port}`,
    reuseExistingServer: !process.env.PW_PROD,
    timeout: process.env.PW_PROD ? 180_000 : 30_000,
  },
});
