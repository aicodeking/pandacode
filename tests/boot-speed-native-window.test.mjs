import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';
import ts from 'typescript';

const source = path => readFileSync(new URL('../' + path, import.meta.url), 'utf8').replaceAll('\r\n', '\n');
const startup = source('src-tauri/src/early_startup.rs');
const composer = source('src-tauri/src/boot_composer.rs');
const desktop = source('src-tauri/src/lib.rs');

test('desktop startup gates second launches before the single-instance plugin starts', () => {
  const run = desktop.slice(desktop.indexOf('pub fn run()'));
  const signingExit = run.indexOf('exit(local_signing::cli())');
  const gate = run.indexOf('.manage(StartupMain::launching())');
  assert.ok(signingExit >= 0 && signingExit < gate && gate < run.indexOf('.plugin(tauri_plugin_single_instance'));
  assert.match(run, /install_main_window\(app.handle\(\), &window\);[\s\S]*?tray::main_window_ready/);
  assert.match(startup, /install_and_show\(&window\)[\s\S]*?tray::main_window_ready/);
});

test('show and close find native windows regardless of how many webviews they host', () => {
  const tray = source('src-tauri/src/tray.rs');
  const show = tray.slice(tray.indexOf('pub fn show('), tray.indexOf('fn workspace_window('));
  assert.match(show, /app\.get_window\("main"\)[\s\S]*?reopen_main_window/);
  assert.doesNotMatch(show, /get_webview_window/);
  assert.match(source('src-tauri/src/app_menu.rs'), /fn close_focused\([^{]+\{\s*let windows = app\.windows\(\)/);
});

test('dock and launcher open tasks in main even when it also hosts browser-guest', () => {
  for (const [file, command] of [['agents_dock.rs', 'agents_dock_open_task'], ['overlay.rs', 'overlay_open_task']]) {
    const rust = source('src-tauri/src/' + file);
    const start = rust.indexOf(`pub async fn ${command}(`);
    assert.ok(start >= 0, command);
    const open = rust.slice(start, rust.indexOf('\n}\n', start));
    assert.match(open, /\.get_webview\("main"\)[\s\S]*?main\.window\(\)[\s\S]*?unminimize\(\)[\s\S]*?show\(\)[\s\S]*?set_focus\(\)[\s\S]*?main\s*\.emit\(\s*"overlay-open-task"/, command);
    assert.doesNotMatch(open, /get_webview_window/, command);
  }
});

test('a task link reaches main beside browser-guest and waits out a page reload', () => {
  const start = desktop.indexOf('fn deliver_deep_link_task(');
  const deliver = desktop.slice(start, desktop.indexOf('\n}\n', start));
  assert.match(deliver, /PendingDeepLinkQueue[\s\S]*?app\.get_webview\("main"\)[\s\S]*?deliver_or_queue\([\s\S]*?emit\("overlay-open-task"/);
  assert.doesNotMatch(deliver, /get_webview_window/);
  assert.match(desktop, /fn take_pending_deep_link\([\s\S]*?\.mark_ready\(\)/);
  // The page's three ends (closed, crashed, reloaded) all reset the queue with the tray.
  assert.match(desktop, /fn workspace_page_gone\([^{]+\{\s*tray::workspace_unavailable\(\);[\s\S]*?mark_unavailable\(\)/);
  assert.equal(desktop.match(/tray::workspace_unavailable\(\)/g).length, 1);
  assert.equal(desktop.match(/ workspace_page_gone\((?:app|webview\.app_handle\(\))\);/g).length, 3);
});

test('every startup order entry is a function that keeps its symbol', () => {
  const rust = source('src-tauri/src/main.rs') + desktop;
  const order = source('src-tauri/macos-startup.order').split('\n').filter(line => line && !line.startsWith('#'));
  assert.equal(order[0], '_main');
  const exported = [...rust.matchAll(/export_name = "(\w+)"\)\]\n#\[inline\(never\)\]/g)].map(match => '_' + match[1]);
  assert.deepEqual(order.slice(1).sort(), exported.sort());
});

test('the sole native window owns the editor before WebKit and keeps the configured title bar', () => {
  const early = startup.slice(startup.indexOf('fn open_main_window_early('), startup.indexOf('enum Attach'));
  assert.match(early, /WindowBuilder::from_config/);
  assert.doesNotMatch(early, /WebviewWindowBuilder|add_child/);
  assert.match(early, /install_workspace_events[\s\S]*install_and_show[\s\S]*window_shown/);
  const install = composer.slice(composer.indexOf('fn install_and_show('), composer.indexOf('fn inset_titlebar('));
  assert.match(install, /fit_before_show[\s\S]*contentView\(\)[\s\S]*makeFirstResponder[\s\S]*show\(window, mtm\)/);
  assert.doesNotMatch(install, /schedule_expiry|setContentView/);
  assert.match(desktop, /RunEvent::Ready\)[\s\S]*?if !headless::active\(\) \{\s*schedule_workspace/);
  assert.match(startup, /WebviewBuilder::from_config\(config\)\s*\.focused\(false\)\s*\.auto_resize\(\)[\s\S]*window.add_child/);
  const attach = composer.slice(composer.indexOf('fn attach('), composer.indexOf('fn show('));
  assert.match(attach, /root\.addSubview_positioned_relativeTo\(\s*&webview,\s*NSWindowOrderingMode::Below,\s*Some\(&overlay\),?\s*\)/);
  assert.doesNotMatch(attach, /webview\.(?:setAutoresizingMask|setFrame|removeFromSuperview)|\.addSubview\(&webview\)/);
  assert.doesNotMatch(composer, /WorkspaceHost/);
  assert.match(attach, /schedule_expiry\(handle, key, token, SAFETY_TIMEOUT\)/);
});

test('every native launch milestone is traced without editor contents', () => {
  const rust = [source('src-tauri/src/main.rs'), desktop, startup, composer].join('\n');
  for (const name of [
    'main', 'window_shown', 'boot_composer_ready',
    'first_key_draw', 'wk_attach_start', 'wk_attach_done', 'setup_done', 'handoff_done',
  ]) {
    assert.ok(rust.includes('boot_mark("' + name + '")'), name);
  }
  assert.doesNotMatch(composer, /boot_mark\([^"]/);
});

// Run the actual launch handoff against a fake IPC transport and deterministic
// animation frames. No frontend module or WebKit process is needed for this race.
const entry = source('src/entry.ts');
const handoff = ts.transpile(entry.slice(entry.indexOf('function painted('), entry.indexOf('let savedAppearance =')), {
  target: ts.ScriptTarget.ES2022,
});

test('a marked draft stays native, then newer edits and Escape win over a queued Return', async () => {
  const snapshot = {
    token: 'one-window', text: 'a🦋', revision: 3, start: 1, end: 3, direction: 'backward',
    focused: true, composing: false, detached: false, sendQueued: true, newTaskQueued: true,
  };
  const commits = [];
  const field = {
    value: '', focus() { this.focused = true; },
    setSelectionRange(start, end, direction) { Object.assign(this, { selectionStart: start, selectionEnd: end, direction }); },
    hasAttribute() { return this.queued; },
  };
  let reads = 0;
  const context = {
    requestAnimationFrame: callback => callback(), window: {}, newTaskQueued: 0, nativeBootPreferences: () => ({}),
    stageLaunchSendQueued: (_, queued) => { field.queued = queued; }, BOOT_SEND_QUEUED: 'queued',
    async call(command, args) {
      if (command === 'native_boot_read') {
        assert.equal(field.value, '');
        return ++reads === 1 ? { ...snapshot, composing: true, text: 'uncommitted' } : snapshot;
      }
      assert.equal(command, 'native_boot_commit');
      commits.push([args.token, args.revision]);
      if (commits.length === 1) {
        assert.equal(field.queued, true);
        return { committed: false, snapshot: { ...snapshot, text: 'a🦋b', revision: 5, sendQueued: false } };
      }
      return { committed: true, launch_new_task_at: 42 };
    },
  };
  await runInNewContext(handoff + '\nhandOffNativeBoot', context)(field);
  assert.deepEqual(commits, [['one-window', 3], ['one-window', 5]]);
  assert.equal(field.value, 'a🦋b');
  assert.deepEqual([field.selectionStart, field.selectionEnd, field.direction], [1, 3, 'backward']);
  assert.deepEqual([field.queued, field.focused, context.newTaskQueued], [false, true, 42]);
});

const restore = await import('../src/launch-restore.ts');
const code = ts.transpile(source('src/boot-prompt.ts'), { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS });

for (const mode of ['direct', 'dropped', 'retry', 'queued send']) {
  test(`native receipt follows draft adoption and flush (${mode})`, async () => {
    const data = new Map(), receipts = [];
    const drafts = new restore.PersistedDrafts({
      length: 0, getItem: key => data.get(key) ?? null,
      setItem: (key, value) => data.set(key, value), removeItem: key => data.delete(key),
    }, Date.now, { wait: () => 1, cancel() {} });
    const field = {
      value: '🦋\nexact ', ownerDocument: new EventTarget(), isConnected: true, dataset: { sessionId: 'task' },
      hasAttribute: () => true, getAttributeNames: () => [], setAttribute() {}, removeAttribute() {},
      addEventListener() {}, removeEventListener() {}, setSelectionRange() {}, closest: () => null, replaceWith() {},
    };
    const document = Object.assign(new EventTarget(), { querySelector: () => field, getElementById: () => null });
    const call = async (command, { token }) => {
      receipts.push([command, token, drafts.get('task'), restore.decodeDraft(data.get('pandacode.draft:task'))?.text]);
      if (mode === 'retry' && receipts.length === 1) throw new Error('IPC failed');
    };
    const exports = {};
    runInNewContext(code, {
      exports, document, queueMicrotask, window: { __pandacodeBootToken: 'current' },
      require: () => ({ call, ensureBootQueuedStatus() {}, releaseLaunchComposition() {},
        removeBootQueuedStatus() {}, setBootSendQueuedStatus() {} }),
    });
    let adopted = false, sends = 0;
    const prompt = exports.createBootPrompt({
      prompt: () => adopted ? field : { ...field }, fresh: () => true, booted: () => undefined,
      submit: () => sends++, saveDraft: (id, text) => drafts.set(id, text),
    });
    const drain = () => new Promise(resolve => setImmediate(resolve));
    if (mode === 'dropped') prompt.drop();
    await drain();
    assert.deepEqual(receipts, []);
    assert.equal(data.size, 0);
    const saved = mode === 'queued send' ? '' : 'previous\n';
    const expected = saved + field.value;
    assert.equal(prompt.adopt(prompt.readCaret(), 'task', saved.trim()), expected);
    adopted = true;
    assert.equal(prompt.adopt(undefined, 'task', expected), undefined);
    await drain();
    const receipt = ['native_boot_saved', 'current', expected, expected];
    assert.deepEqual(receipts, [receipt]);
    for (let i = 0; i < 2; i++) {
      document.dispatchEvent(new Event('visibilitychange'));
      await drain();
    }
    assert.deepEqual(receipts, mode === 'retry' ? [receipt, receipt] : [receipt]);
    assert.equal(sends, mode === 'queued send' ? 1 : 0);
  });
}

test('empty native handoff reports only blank transitions until empty adoption', async () => {
  const calls = [], window = { __pandacodeBootToken: 'launch' };
  const field = Object.assign(new EventTarget(), {
    value: '', ownerDocument: new EventTarget(), hasAttribute: () => false, getAttributeNames: () => [],
    setSelectionRange() {}, focus() {}, removeAttribute() {}, setAttribute() {},
  });
  const document = Object.assign(new EventTarget(), { querySelector: () => field, getElementById: () => null });
  const type = value => { field.value = value; field.dispatchEvent(new Event('input')); };
  const call = async (command, args) => {
    if (command === 'native_boot_read') return {
      token: 'launch', revision: 1, text: '', detached: true, focused: true, start: 0, end: 0, newTaskQueued: true,
    };
    calls.push([command, { ...args }]);
    return { committed: true, launch_new_task_at: null };
  };
  const context = {
    window, document, call, newTaskQueued: 0, launchComposition() {}, nativeBootPreferences: () => ({}),
    stageLaunchSendQueued() {}, requestAnimationFrame: callback => callback(),
  };
  await runInNewContext(handoff + '\nhandOffNativeBoot', context)(field);
  assert.equal(context.newTaskQueued, 0, 'the tray pick cancelled the shortcut after the snapshot');
  type(' '); type('private'); type('private text'); type('');
  const exports = {};
  runInNewContext(code, {
    window, document, exports, require: () => ({
      call, ensureBootQueuedStatus() {}, releaseLaunchComposition() {}, removeBootQueuedStatus() {},
    }),
  });
  const prompt = exports.createBootPrompt({ prompt: () => ({ getAttributeNames: () => [], replaceWith() {} }) });
  prompt.adopt(prompt.readCaret(), 'task', '');
  type('ordinary composer');
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(calls, [
    ['native_boot_commit', { token: 'launch', revision: 1, unsent: false, order: 1 }],
    ['native_boot_saved', { token: 'launch', unsent: true, order: 2 }],
    ['native_boot_saved', { token: 'launch', unsent: false, order: 3 }],
    ['native_boot_saved', { token: 'launch' }],
  ]);
});

test('typing during detached paint reports before committing the HTML status over an empty snapshot', async () => {
  const calls = [], window = { __pandacodeBootToken: 'launch' };
  const field = Object.assign(new EventTarget(), { value: '', setSelectionRange() {}, focus() {} });
  await runInNewContext(handoff + '\nhandOffNativeBoot', {
    window, newTaskQueued: 0, launchComposition() {}, nativeBootPreferences: () => ({}), stageLaunchSendQueued() {},
    requestAnimationFrame(callback) {
      field.value = 'private';
      field.dispatchEvent(new Event('input'));
      callback();
    },
    async call(command, args) {
      if (command === 'native_boot_read') return {
        token: 'launch', revision: 1, text: '', detached: true, focused: true, start: 0, end: 0,
      };
      calls.push([command, { ...args }]);
      return { committed: true };
    },
  })(field);
  assert.deepEqual(calls, [
    ['native_boot_saved', { token: 'launch', unsent: true, order: 1 }],
    ['native_boot_commit', { token: 'launch', revision: 1, unsent: true, order: 2 }],
  ]);
});
