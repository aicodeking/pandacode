import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';
import ts from 'typescript';

const source = path => readFileSync(new URL('../' + path, import.meta.url), 'utf8');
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
    requestAnimationFrame: callback => callback(), newTaskQueued: false, nativeBootPreferences: () => ({}),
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
      return { committed: true };
    },
  };
  await runInNewContext(handoff + '\nhandOffNativeBoot', context)(field);
  assert.deepEqual(commits, [['one-window', 3], ['one-window', 5]]);
  assert.equal(field.value, 'a🦋b');
  assert.deepEqual([field.selectionStart, field.selectionEnd, field.direction], [1, 3, 'backward']);
  assert.deepEqual([field.queued, field.focused, context.newTaskQueued], [false, true, true]);
});

const restore = await import('../src/launch-restore.ts');
const code = ts.transpile(source('src/boot-prompt.ts'), { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS });
const main = source('src/main.ts');
const bind = ts.transpile(main.slice(main.indexOf('function releasePlaceholder('), main.indexOf('function abandonPendingDraft(')), {
  target: ts.ScriptTarget.ES2022,
});

for (const mode of ['direct', 'dropped', 'cleared', 'write failed', 'silent migration failure', 'thrown migration failure']) {
  test(`native launch waits for adoption and the exact persisted draft before acknowledging (${mode})`, async () => {
    const migrating = mode.endsWith('migration failure');
    let failing = migrating || mode === 'write failed';
    const data = new Map(), receipts = [];
    const localStorage = {
      length: 0, getItem: key => data.get(key) ?? null,
      setItem(key, value) {
        if (!failing) data.set(key, value);
        else if (mode === 'thrown migration failure') throw new Error('storage unavailable');
      },
      removeItem: key => data.delete(key),
    };
    const drafts = new restore.PersistedDrafts(localStorage, Date.now, { wait: () => 1, cancel() {} });
    drafts.newTaskKey = () => 'new:project';
    const field = {
      value: '🦋\nexact ', hasAttribute: () => false, getAttributeNames: () => [],
      addEventListener() {}, removeEventListener() {}, setSelectionRange() {}, closest: () => null, replaceWith() {},
    };
    const document = Object.assign(new EventTarget(), { querySelector: () => field, getElementById: () => null });
    const call = async (command, { token }) => receipts.push([command, token,
      restore.decodeDraft(localStorage.getItem('pandacode.draft:new:project'))?.text]);
    const exports = {};
    runInNewContext(code, {
      exports, document, localStorage, window: { __pandacodeBootToken: 'current' },
      require: () => ({ ...restore, call, ensureBootQueuedStatus() {}, releaseLaunchComposition() {},
        removeBootQueuedStatus() {}, setBootSendQueuedStatus() {} }),
    });
    const prompt = exports.createBootPrompt({ prompt: () => ({ ...field }), saveDraft: (id, text) => drafts.set(id, text) });
    if (mode === 'dropped') prompt.drop();
    if (mode === 'cleared') field.value = '';
    await Promise.resolve();
    assert.deepEqual(receipts, []);
    assert.equal(data.size, 0);
    const pending = { id: migrating ? 'pending-draft:1' : 'task' };
    prompt.adopt(prompt.readCaret(), pending.id, 'previous');
    await new Promise(resolve => setImmediate(resolve)); // drain the bridge import
    if (migrating) {
      const state = { drafts, sessions: [pending] };
      const bindPendingDraft = runInNewContext(bind + '\nbindPendingDraft', {
        state, bootPrompt: prompt, promptField: () => null, deletedSessions: new Set(), btwDrafts: new Map(),
        threadPages: new Map(), teams: new Map(), draftWaitingSends: new Map(), moveDraftAttachments() {},
        btwPanel: { moveUnlinkedDraft() {} }, voiceDictation: { migrateThread() {} },
      });
      assert.equal(bindPendingDraft(pending, { id: 'created' }), true);
      assert.equal(drafts.has(pending.id), false);
      assert.equal(drafts.get('created'), field.value);
      const hide = async () => {
        drafts.flush();
        document.dispatchEvent(new Event('visibilitychange'));
        await new Promise(resolve => setImmediate(resolve));
      };
      await hide();
      assert.equal(data.size, 0);
      assert.deepEqual(receipts, [], 'moving a draft is not a send or discard');
      failing = false;
      drafts.set('created', field.value + 'edited');
      await hide();
      await hide();
      assert.deepEqual(receipts, [['native_boot_saved', 'current', field.value + 'edited']]);
      return;
    }
    if (mode === 'write failed') {
      assert.deepEqual(receipts, [], 'a failed flush is not a save');
      drafts.delete('task'); // Sent or discarded before the next visibility change.
      document.dispatchEvent(new Event('visibilitychange'));
      await new Promise(resolve => setImmediate(resolve));
    }
    const stored = mode === 'direct' || mode === 'dropped' ? 'previous\n🦋\nexact ' : undefined;
    assert.deepEqual(receipts, [['native_boot_saved', 'current', stored]], mode);
  });
}

for (const [draft, expected] of [
  ['untyped variable', 'untyped variable\ntyped'],
  ['untyped', 'untyped\ntyped'],
  ['typed', 'typed'],
  ['previous\ntyped', 'previous\ntyped'],
  ['previous\ntyped plus edits', 'previous\ntyped plus edits\ntyped'],
  ['', 'typed'],
]) {
  test(`recovered launch text stays unsent with saved draft ${JSON.stringify(draft)}`, async () => {
    for (const dropped of [false, true]) {
      const field = {
        value: 'typed', setAttribute() {}, ownerDocument: new EventTarget(), isConnected: true, dataset: { sessionId: 'task' }, hasAttribute: () => true, getAttributeNames: () => [], removeAttribute() {},
        addEventListener() {}, removeEventListener() {}, setSelectionRange() {}, closest: () => null, replaceWith() {},
      };
      const document = { querySelector: () => field, getElementById: () => null };
      const exports = {}, receipts = [], saved = [];
      let sends = 0, adopted = false;
      runInNewContext(code, {
        exports, document, queueMicrotask, window: { __pandacodeBootToken: 'recovered:second' },
        require: () => ({ ...restore, call: async (_, { token }) => receipts.push(token),
          ensureBootQueuedStatus() {}, releaseLaunchComposition() {}, removeBootQueuedStatus() {}, setBootSendQueuedStatus() {} }),
      });
      const prompt = exports.createBootPrompt({
        prompt: () => adopted ? field : { ...field }, fresh: () => true, booted: () => undefined, submit: () => sends++,
        saveDraft(_, text) { saved.push(text); return { flush() {}, has: () => false }; },
      });
      if (dropped) prompt.drop();
      assert.equal(prompt.adopt(prompt.readCaret(), 'task', draft), expected);
      adopted = true;
      assert.equal(prompt.adopt(undefined, 'task', expected), undefined);
      await new Promise(resolve => setImmediate(resolve));
      assert.equal(sends, 0);
      assert.deepEqual(saved, [expected]);
      assert.deepEqual(receipts, ['recovered:second']);
    }
  });
}
