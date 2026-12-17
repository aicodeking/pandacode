import test from 'node:test';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';

const hooks = registerHooks({
  resolve(specifier, context, next) {
    if (context.parentURL?.endsWith('/src/agent-ui-actions.ts') && specifier === './bridge.ts') {
      return { url: 'data:text/javascript,export const call = async () => {}; export const subscribe = () => () => {};', shortCircuit: true };
    }
    return next(specifier, context);
  },
});
const actions = await import('../src/agent-ui-actions.ts');
hooks.deregister();

test('background browser action names are exact and case-sensitive', () => {
  for (const action of ['open_browser', 'read_browser', 'browser_click', 'browser_type', 'browser_action', 'capture_browser']) {
    assert.equal(actions.isBackgroundBrowserAction(action), true);
  }
  for (const action of ['open_file', 'open_terminal', 'preview_file', 'run_project', 'open_task', 'respond_user_input', 'unknown', 'Open_browser', '']) {
    assert.equal(actions.isBackgroundBrowserAction(action), false);
  }
});
