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
