import test from 'node:test';
import assert from 'node:assert/strict';

globalThis.window = { __TAURI_INTERNALS__: {} };
const actions = await import('../src/agent-ui-actions.ts');

test('background browser action names are exact and case-sensitive', () => {
  for (const action of ['open_browser', 'read_browser', 'browser_click', 'browser_type', 'browser_action', 'capture_browser']) {
    assert.equal(actions.isBackgroundBrowserAction(action), true);
  }
  for (const action of ['open_file', 'open_terminal', 'preview_file', 'run_project', 'open_task', 'respond_user_input', 'unknown', 'Open_browser', '']) {
    assert.equal(actions.isBackgroundBrowserAction(action), false);
  }
});
