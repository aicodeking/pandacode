import assert from 'node:assert/strict';
import test from 'node:test';
import startNativeComposer, { canActivate, installNativeComposer, opaqueBackground, parseCssColor } from '../src/native-composer.ts';
import { LATE_KEY_MS } from '../src/native-composer-merge.ts';
import { FLAT_FADE_MS } from '../src/flat-look-fade.ts';

test('computed RGB colors and translucent layers resolve to opaque sRGB', () => {
  assert.deepEqual(parseCssColor('rgba(255, 0, 128, 0.4)'), [1, 0, 128 / 255, .4]);
  assert.deepEqual(parseCssColor('rgb(100% 0% 50% / 25%)'), [1, 0, .5, .25]);
  assert.deepEqual(parseCssColor('color(srgb 0.25 0.5 1 / 0.75)'), [.25, .5, 1, .75]);
  assert.deepEqual(parseCssColor('transparent'), [0, 0, 0, 0]);
  assert.deepEqual(opaqueBackground([[1, 0, 0, .5], [0, 1, 0, .5]], [0, 0, 1, 1]), [.5, .25, .25, 1]);
});

const rect = { x: 30, y: 80, width: 240, height: 50 };
const snapshot = (text, rev) => ({ text, rev, selectionStart: text.length, selectionEnd: text.length });

function fixture(t, { platform = 'MacIntel', missingIpc = false, forcedColors = false } = {}) {
  const events = new Map(), sent = [], hides = [], actions = [], keys = [], paints = new Map(), timers = new Map();
  const box = { classList: new Set(), parentElement: null };
  box.classList.remove = box.classList.delete;
  let bounds = rect, rectReads = 0, appearanceReads = 0, frameRequests = 0;
  let onResize, onMutation;
  const observers = [];
  class Prompt extends EventTarget {
    #value = '';
    get value() { return this.#value; }
    set value(text) { this.#value = text; }
    id = 'prompt';
    tabIndex = 0;
    matches() { return this.disabled ?? false; }
    getClientRects() { return [rect]; }
    isConnected = true;
    dataset = {};
    placeholder = 'Message';
    selectionStart = 0;
    selectionEnd = 0;
    getBoundingClientRect() { rectReads++; return bounds; }
    closest(selector) { return selector.includes('.composer') ? box : null; }
    attributes = new Map();
    getAttribute(name) { return name === 'aria-expanded' && this.popup ? 'true' : this.attributes.get(name) ?? null; }
    setSelectionRange(start, end) { this.selectionStart = start; this.selectionEnd = end; }
    focus() { document.activeElement = this; }
  }
  const prompt = new Prompt(), doc = new EventTarget(), win = new EventTarget();
  const media = Object.assign(new EventTarget(), { matches: forcedColors });
  const reducedMotion = Object.assign(new EventTarget(), { matches: false });
  let current = prompt, native = snapshot('', 0), opened = false, dictating = false, nextId = 0, now = 0;
  Object.assign(doc, { activeElement: prompt, documentElement: { dataset: { theme: 'light' } }, body: {}, hidden: false,
    hasFocus: () => true, querySelector: () => null, getElementById: () => null });
  Object.assign(win, {
    __TAURI_INTERNALS__: missingIpc ? undefined : { invoke() {}, transformCallback() {} },
    __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener() {} },
    matchMedia: query => query.includes('reduced-motion') ? reducedMotion : media,
    requestAnimationFrame: fn => { frameRequests++; paints.set(++nextId, fn); return nextId; },
    cancelAnimationFrame: id => paints.delete(id),
    setTimeout: (fn, delay) => { timers.set(++nextId, { fn, due: now + delay }); return nextId; },
    clearTimeout: id => timers.delete(id),
  });
  const globals = {
    window: win, document: doc, navigator: { platform }, matchMedia: win.matchMedia,
    getComputedStyle: (element, pseudo) => {
      if (pseudo === '::placeholder') { assert.equal(element.dataset.nativeInput, undefined); appearanceReads++; }
      return { color: 'rgba(20, 40, 60, .5)', backgroundColor: 'rgb(255, 255, 255)', visibility: 'visible', opacity: '1',
        caretColor: 'auto', fontSize: '14px', lineHeight: '20px', paddingTop: '1px', paddingRight: '2px', paddingBottom: '3px', paddingLeft: '4px', getPropertyValue: () => '' };
    },
    ResizeObserver: class { constructor(callback) { onResize = callback; } observe() {} disconnect() {} },
    MutationObserver: class {
      constructor(callback) { this.callback = onMutation = callback; this.targets = new Map(); observers.push(this); }
      observe(target, options) { this.targets.set(target, options); }
      disconnect() { this.targets.clear(); }
    },
    KeyboardEvent: class extends Event { constructor(type, options) { super(type, options); const { key, code, ctrlKey, shiftKey } = options; Object.assign(this, { key, code, ctrlKey, shiftKey }); } },
    HTMLTextAreaElement: Prompt,
  };
  for (const [name, value] of Object.entries(globals)) {
    const original = Object.getOwnPropertyDescriptor(globalThis, name);
    Object.defineProperty(globalThis, name, { value, configurable: true });
    t.after(() => original ? Object.defineProperty(globalThis, name, original) : Reflect.deleteProperty(globalThis, name));
  }
  prompt.addEventListener('keydown', event => keys.push(event.key));
  function promptEvent(name, field = current, relatedTarget = null, isComposing = false) {
    // Node's EventTarget has no DOM bubbling. Deliver the event at the document listener.
    const event = new Event(name);
    Object.defineProperties(event, { target: { value: field }, relatedTarget: { value: relatedTarget }, isComposing: { value: isComposing } });
    doc.dispatchEvent(event);
  }
  const host = {
    prompt: () => current, ownedElsewhere: () => opened, dictating: () => dictating,
    onInput: (field, _composing, changed) => { actions.push(['input', field.value]); if (changed) promptEvent('input', field); },
    submit: () => { actions.push(['submit', current.value]); current.value = ''; current.setSelectionRange(0, 0); },
    newTask: () => actions.push(['new-task']), paste: () => actions.push(['paste']),
    park: () => actions.push(['park']),
  };
  const ipc = {
    invoke: async (command, args) => {
      if (command === 'native_composer_hide') { hides.push(args); return native; }
      assert.equal(command, 'native_composer_sync');
      sent.push(args.state);
      if (args.state.text != null) {
        if (!args.state.forceText && args.state.baseRev !== native.rev) {
          return { rev: native.rev, active: true, conflict: { ...native, composing: false } };
        }
        const state = args.state;
        if (state.forceText && native.rev > state.expectedRev) {
          const length = native.text.startsWith(state.submittedText) ? state.submittedText.length : 0;
          native = snapshot(native.text.slice(length), native.rev + 1);
          return { rev: native.rev, active: true, snapshot: { ...native, composing: false } };
        }
        native = { ...snapshot(state.text, native.rev + 1),
          selectionStart: state.selectionStart, selectionEnd: state.selectionEnd,
          ...(state.mergeId === undefined ? {} : { mergeId: state.mergeId }) };
      }
      return { rev: native.rev, active: true };
    },
    listen: async (name, callback) => { events.set(name, callback); return () => events.delete(name); },
  };
  async function flush() {
    for (let i = 0; i < 6; i++) {
      await Promise.resolve();
      const frame = [...paints.values()]; paints.clear();
      frame.forEach(fn => fn());
    }
  }
  return { host, prompt, box, doc, win, media, reducedMotion, ipc, sent, actions, keys, events, flush, promptEvent, hideArgs: hides,
    rectReads: () => rectReads, appearanceReads: () => appearanceReads, frameRequests: () => frameRequests,
    resize: next => { bounds = next; onResize(); },
    setTheme: theme => {
      doc.documentElement.dataset.theme = theme;
      onMutation([{ target: doc.documentElement, attributeName: 'data-theme' }]);
    },
    cover: () => { opened = true; }, dictate: () => { dictating = true; },
    replacePrompt: (next = new Prompt()) => {
      current.isConnected = false; current = next; current.isConnected = true; current.focus(); return current;
    },
    mutate: (records = []) => onMutation(records),
    rootObserverOptions: () => observers.find(item => item.targets.has(doc.documentElement))?.targets.get(doc.documentElement),
    mutateHint: node => {
      const observer = observers.find(item => item.targets.get(node)?.characterData);
      assert.ok(observer, 'referenced text is observed outside the composer');
      observer.callback([{ target: node, type: 'characterData' }]);
    },
    native: value => { native = value; },
    nativeSnapshot: () => { const { mergeId, ...draft } = native; return draft; },
    nativeEventSnapshot: () => native,
    emit: (name, payload) => events.get(`native-composer-${name}`)?.({ payload }),
    advance: ms => { now += ms; for (const [id, timer] of timers) if (timer.due <= now) { timers.delete(id); timer.fn(); } },
    hides: () => hides.length,
  };
}

test('modified Return submits the native snapshot before a batched change arrives', async t => {
  const h = fixture(t);
  h.host.submit = steer => h.actions.push(['submit', h.prompt.value, steer]);
  h.prompt.value = 'draft';
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();

  h.native(snapshot('draft!', 2));
  h.emit('action', { action: 'submit', text: 'draft!', steer: true, rev: 2 });
  assert.deepEqual(h.actions.at(-1), ['submit', 'draft!', true]);
  h.native(snapshot('draft!!', 3));
  h.emit('action', { action: 'submit', text: 'draft!!', steer: false, rev: 3 });
  assert.deepEqual(h.actions.at(-1), ['submit', 'draft!!', false]);
});

test('rapid native Returns consume a submitted revision once and allow newer edits', async t => {
  const h = fixture(t);
  h.prompt.value = 'first draft';
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  const submit = { action: 'submit', text: 'first draft', rev: h.nativeSnapshot().rev };
  h.emit('action', submit);
  h.emit('action', submit);
  assert.deepEqual(h.actions, [['submit', 'first draft']]);
  assert.equal(h.prompt.value, '');
  await h.flush();

  h.native(snapshot('next draft', h.nativeSnapshot().rev + 1));
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  h.emit('action', submit);
  assert.equal(h.prompt.value, 'next draft');
  h.emit('action', { ...submit, text: h.prompt.value, rev: h.nativeSnapshot().rev });
  await h.flush();
  assert.deepEqual(h.actions, [['submit', 'first draft'], ['input', 'next draft'], ['submit', 'next draft']]);
  assert.equal(h.prompt.value, '');
});

for (const delivery of ['before sync', 'while syncing', 'batched in AppKit']) {
  test(`typing after Return survives the clear with the native change ${delivery}`, async t => {
    const h = fixture(t);
    const clear = Promise.withResolvers();
    const invoke = h.ipc.invoke;
    h.ipc.invoke = async (command, args) => {
      const state = args.state;
      if (command !== 'native_composer_sync' || !state.forceText) return invoke(command, args);
      if (delivery === 'while syncing') await clear.promise;
      assert.equal(state.expectedRev, 1);
      assert.equal(state.submittedText, '😀 send');
      h.sent.push(state);
      h.native(snapshot('new', 3));
      return { rev: 3, active: true, snapshot: { ...h.nativeSnapshot(), composing: false } };
    };
    h.prompt.value = '😀 send';
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.emit('action', { action: 'submit', text: '😀 send', rev: 1 });
    if (delivery === 'while syncing') await h.flush();
    h.native(snapshot('😀 sendnew', 2));
    if (delivery !== 'batched in AppKit') h.emit('change', { ...h.nativeSnapshot(), composing: false });
    clear.resolve();
    await h.flush();
    assert.deepEqual(h.actions, [['submit', '😀 send'], ['input', 'new']]);
    assert.equal(h.prompt.value, 'new');
    assert.equal(h.prompt.selectionStart, 3);
  });
}

test('the native accessibility help follows references and the live description', async t => {
  const h = fixture(t);
  const send = { textContent: '  Enter to send. ' }, newline = { textContent: ' Shift Enter for a new line. ' };
  const descriptions = new Map([['send', send], ['newline', newline]]);
  h.doc.getElementById = id => descriptions.get(id) ?? null;
  h.prompt.attributes.set('aria-describedby', 'send missing newline');
  h.prompt.attributes.set('aria-description', 'Fallback');
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.sent.at(-1).accessibilityHelp, 'Enter to send. Shift Enter for a new line.');
  send.textContent = 'Enter to queue. Command Enter to steer.';
  h.mutateHint(send);
  await h.flush();
  assert.equal(h.sent.at(-1).accessibilityHelp, 'Enter to queue. Command Enter to steer. Shift Enter for a new line.');
  h.prompt.attributes.delete('aria-describedby');
  h.mutate([{ target: h.prompt, attributeName: 'aria-describedby' }]);
  await h.flush();
  assert.equal(h.sent.at(-1).accessibilityHelp, 'Fallback');
  h.prompt.attributes.delete('aria-description');
  h.mutate([{ target: h.prompt, attributeName: 'aria-description' }]);
  await h.flush();
  assert.equal(h.sent.at(-1).accessibilityHelp, '');
});

test('Return starts a new idle deadline after the clear is acknowledged', async t => {
  const h = fixture(t);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('send', 2));
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  h.emit('action', { action: 'submit', text: 'send', rev: 2 });
  await h.flush();
  h.advance(2000);
  await h.flush();
  assert.deepEqual(h.hideArgs, [{ release: true }]);
});

test('a Return submitted from a pending draft guards its clear after binding the real thread', async t => {
  const h = fixture(t);
  h.prompt.dataset.sessionId = 'pending-draft:1';
  h.prompt.value = 'send';
  h.host.submit = () => h.actions.push(['submit', h.prompt.value]);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.advance(0);
  await h.flush();
  h.emit('action', { action: 'submit', text: 'send', rev: 1 });
  h.prompt.dataset.sessionId = 'created';
  h.prompt.value = '';
  await h.flush();
  assert.equal(h.sent.at(-1).expectedRev, 1);
  assert.equal(h.sent.at(-1).submittedText, 'send');
  assert.equal(h.nativeSnapshot().text, '');
});

for (const batched of [false, true]) {
  test(`activation preserves both editors' keystrokes with ${batched ? 'a pending' : 'a delivered'} native change`, async t => {
    const h = fixture(t);
    h.prompt.value = 'a';
    h.prompt.setSelectionRange(1, 1);
    const { promise, resolve } = Promise.withResolvers();
    const invoke = h.ipc.invoke;
    h.ipc.invoke = async (command, args) => {
      const result = await invoke(command, args);
      if (h.sent.length === 1) await promise;
      return result;
    };
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    assert.equal(h.sent[0].text, 'a');
    h.prompt.value = 'ab';
    h.prompt.setSelectionRange(2, 2);
    h.promptEvent('input');
    const native = { ...snapshot('ac', 2), composing: false };
    h.native(native);
    if (!batched) h.emit('change', native);
    resolve();
    await h.flush();
    await h.flush();
    assert.equal(h.prompt.value, 'abc');
    assert.equal(h.nativeSnapshot().text, 'abc');
    assert.equal(h.prompt.selectionStart, 3);
    assert.ok(h.sent.slice(1).every(state => !state.forceText));
  });
}

test('idle detach combines a late native key and a web key typed before hide resolves', async t => {
  const h = fixture(t);
  const { promise, resolve } = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (command === 'native_composer_hide') await promise;
    return result;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('a', 1));
  h.advance(2000);
  await h.flush();
  assert.equal(h.hides(), 1);
  h.prompt.value = 'b';
  h.prompt.setSelectionRange(1, 1);
  h.promptEvent('input');
  resolve();
  await h.flush();
  assert.equal(h.prompt.value, 'ab');
  assert.equal(h.prompt.selectionStart, 2);
  assert.deepEqual(h.actions.at(-1), ['input', 'ab']);
});

test('activation retries on a frame if AppKit edits again before the immediate merge is applied', async t => {
  const h = fixture(t);
  h.prompt.value = 'a';
  const shown = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    if (h.sent.length === 1) h.native(snapshot('acd', 3));
    const result = await invoke(command, args);
    if (h.sent.length === 1) await shown.promise;
    return result;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.prompt.value = 'ab';
  h.promptEvent('input');
  const native = { ...snapshot('ac', 2), composing: false };
  h.native(native);
  h.emit('change', native);
  shown.resolve();
  await new Promise(setImmediate); // Settle IPC and microtasks without advancing animation frames.
  assert.deepEqual(h.sent.slice(1).map(({ baseRev, text }) => [baseRev, text]), [[2, 'abc']]);
  await h.flush();
  await h.flush();
  assert.deepEqual(h.sent.slice(1).map(({ baseRev, text }) => [baseRev, text]), [[2, 'abc'], [3, 'abcd']]);
  assert.equal(h.prompt.value, 'abcd');
  assert.equal(h.nativeSnapshot().text, 'abcd');
});

test('a WebKit keystroke during activation reaches AppKit before another frame', async t => {
  const h = fixture(t);
  const shown = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (h.sent.length === 1) await shown.promise;
    return result;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.sent[0].text, '');
  h.prompt.value = 'x';
  h.prompt.setSelectionRange(1, 1);
  h.promptEvent('input');
  shown.resolve();
  await new Promise(setImmediate);

  assert.equal(h.sent.length, 2);
  assert.equal(h.sent[1].baseRev, 1);
  assert.equal(h.sent[1].forceText, undefined);
  assert.deepEqual(h.nativeSnapshot(), snapshot('x', 2));
  assert.equal(h.prompt.value, 'x');
});

test('leaving the prompt cancels native activation before the pending sync replies', async t => {
  const h = fixture(t);
  const pending = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  let activationId, activations = 0;
  h.ipc.invoke = (command, args) => {
    if (command === 'native_composer_sync') {
      if (++activations > 1) {
        assert.notEqual(args.state.activationId, activationId);
        return invoke(command, args);
      }
      activationId = args.state.activationId;
      return pending.promise;
    }
    assert.ok(activationId);
    assert.equal(args.activationId, activationId);
    return invoke(command, args);
  };
  h.prompt.value = 'draft';
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.doc.activeElement = h.doc.body;
  h.promptEvent('focusout');
  assert.equal(h.hides(), 1);
  assert.equal(control.active(), false);
  h.prompt.focus();
  h.promptEvent('focusin', h.prompt, h.doc.body);
  await h.flush();
  assert.equal(activations, 1);
  pending.resolve({ rev: 0, active: false });
  await new Promise(setImmediate);
  await h.flush();
  assert.equal(activations, 2);
  assert.equal(h.prompt.value, 'draft');
  assert.equal(h.prompt.dataset.nativeInput, '1');
});

for (const [base, web, caret, native, nativeCaret, result] of [
  ['aa', 'aaa', 1, 'baa', 1, 'abaa'],
  ['aaa', 'aa', 0, 'abaa', 2, 'baa'],
  ['😀😀', '😀😀😀', 2, 'b😀😀', 1, '😀b😀😀'],
]) {
  test(`activation locates the edit before repeated text in ${JSON.stringify(web)}`, async t => {
    const h = fixture(t);
    h.prompt.value = base;
    const shown = Promise.withResolvers();
    const invoke = h.ipc.invoke;
    h.ipc.invoke = async (command, args) => {
      const result = await invoke(command, args);
      if (h.sent.length === 1) await shown.promise;
      return result;
    };
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.prompt.value = web;
    h.prompt.setSelectionRange(caret, caret);
    h.promptEvent('input');
    h.native({ ...snapshot(native, 2), selectionStart: nativeCaret, selectionEnd: nativeCaret });
    h.emit('change', { ...h.nativeSnapshot(), composing: false });
    shown.resolve();
    await h.flush();
    await h.flush();
    const merged = { text: result, selectionStart: caret + 1, selectionEnd: caret + 1, rev: 3 };
    assert.deepEqual(h.nativeSnapshot(), merged);
    assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], [result, caret + 1, caret + 1]);
  });
}

test('detach rebases the web caret after a native insertion into an existing draft', async t => {
  const h = fixture(t);
  h.prompt.value = 'a😀d';
  const hidden = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (command === 'native_composer_hide') await hidden.promise;
    return result;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('ab😀d', 2));
  h.cover();
  h.mutate();
  await h.flush();
  h.prompt.value = 'a😀de';
  h.prompt.setSelectionRange(5, 5);
  h.promptEvent('input');
  hidden.resolve();
  await h.flush();
  assert.equal(h.prompt.value, 'ab😀de');
  assert.equal(h.prompt.selectionStart, 6);
});

for (const eventName of ['compositionstart', 'beforeinput']) {
  test(`deferred activation waits for WebKit composition reported by ${eventName}`, async t => {
    const h = fixture(t);
    h.prompt.dataset.sessionId = 'pending-draft:ime';
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.promptEvent(eventName, h.prompt, null, eventName === 'beforeinput');
    h.prompt.value = 'marked';
    assert.equal(h.sent.length, 0);
    assert.equal(h.rectReads(), 0);
    h.advance(0);
    await h.flush();
    assert.equal(h.sent.length, 0);
    assert.equal(h.rectReads(), 0);
    assert.equal(h.prompt.dataset.nativeInput, undefined);
    h.promptEvent('compositionend');
    h.prompt.value = '確定';
    h.prompt.setSelectionRange(2, 2);
    h.promptEvent('input');
    await h.flush();
    assert.equal(h.sent.length, 1);
    assert.equal(h.sent[0].text, '確定');
    assert.equal(h.prompt.dataset.nativeInput, '1');
  });
}

test('activation retries when WebKit commits before the native composition refusal arrives', async t => {
  const h = fixture(t);
  const reply = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  let requested = false;
  h.ipc.invoke = (command, args) => {
    if (requested) return invoke(command, args);
    requested = true;
    return reply.promise;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(requested, true);
  h.promptEvent('compositionstart');
  h.prompt.value = 'marked';
  await h.flush();
  assert.equal(h.prompt.dataset.nativeInput, undefined);
  h.promptEvent('compositionend');
  h.prompt.value = '確定';
  h.promptEvent('input');
  await h.flush();
  reply.resolve({ rev: 0, active: false, composing: true });
  await h.flush();
  await h.flush();
  assert.equal(h.sent[0].text, '確定');
  assert.equal(h.prompt.dataset.nativeInput, '1');
});

test('a hide snapshot waits for marked WebKit text to commit before merging', async t => {
  const h = fixture(t);
  const hidden = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (command === 'native_composer_hide') await hidden.promise;
    return result;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('a', 2));
  h.advance(2000);
  await h.flush();
  h.promptEvent('compositionstart');
  h.prompt.value = 'marked';
  hidden.resolve();
  await h.flush();
  assert.equal(h.prompt.value, 'marked');
  assert.equal(h.prompt.dataset.nativeInput, undefined);

  h.promptEvent('compositionend');
  h.prompt.value = '確定';
  h.prompt.setSelectionRange(2, 2);
  h.promptEvent('input');
  await h.flush();
  assert.equal(h.prompt.value, 'a確定');
  assert.equal(h.prompt.selectionStart, 3);
  assert.equal(h.sent.at(-1).text, 'a確定');
});

for (const [label, setup, preview] of [
  ['preview', {}, true], ['Windows', { platform: 'Win32' }, false],
  ['missing Tauri', { missingIpc: true }, false], ['forced colors', { forcedColors: true }, false],
]) test(`the bridge is a no-op in ${label}`, async t => {
  const h = fixture(t, setup);
  await installNativeComposer(h.host, preview, h.ipc);
  assert.equal(h.events.size, 0);
  assert.equal(h.sent.length, 0);
});

test('activation rejects an unavailable or covered textarea', t => {
  const h = fixture(t);
  const eligible = () => canActivate(h.prompt, h.host, h.media);
  assert.equal(eligible(), true);
  h.prompt.disabled = true; assert.equal(eligible(), false); h.prompt.disabled = false;
  h.prompt.readOnly = true; assert.equal(eligible(), false); h.prompt.readOnly = false;
  h.prompt.dataset.caretPark = 'idle'; assert.equal(eligible(), false); delete h.prompt.dataset.caretPark;
  h.doc.hidden = true; assert.equal(eligible(), false); h.doc.hidden = false;
  h.media.matches = true; assert.equal(eligible(), false); h.media.matches = false;
  h.cover(); assert.equal(eligible(), false);
});

test('native events guard revisions and route actions through the existing composer', async t => {
  const h = fixture(t);
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(control.active(), true);
  assert.deepEqual(h.sent[0].rect, rect);
  assert.deepEqual(h.sent[0].style.bg, [255, 255, 255, 1]);
  assert.deepEqual(h.sent[0].style.fg, [20, 40, 60, .5]);
  assert.equal(h.prompt.dataset.nativeInput, '1');

  h.native(snapshot('new', 5));
  h.emit('change', { ...snapshot('new', 5), selectionStart: 1, composing: false });
  h.emit('change', { ...snapshot('stale', 4), composing: false });
  assert.equal(h.prompt.value, 'new');
  assert.equal(h.prompt.selectionStart, 1);
  assert.deepEqual(h.actions, [['input', 'new']]);
  h.prompt.popup = true;
  h.emit('action', { action: 'key', key: 'ArrowDown', rev: 5 });
  h.emit('action', { action: 'escape', rev: 5 });
  // The native editor may still be receiving the update that the picker opened.
  h.emit('action', { action: 'submit', text: 'new', rev: 5 });
  assert.deepEqual(h.keys, ['ArrowDown', 'Escape', 'Enter']);
  assert.deepEqual(h.actions.at(-1), ['input', 'new']);

  h.prompt.popup = false;
  h.emit('action', { action: 'submit', text: 'latest', rev: 5 });
  await h.flush();
  assert.deepEqual(h.actions.at(-1), ['submit', 'latest']);
  assert.equal(h.sent.at(-1).text, '');
  assert.equal(h.sent.at(-1).forceText, true);

  h.emit('blur', { ...snapshot('last keystroke', 7), reason: 'resign' });
  await h.flush();
  assert.equal(h.prompt.value, 'last keystroke');
  assert.deepEqual(h.actions.at(-1), ['input', 'last keystroke']);
  assert.equal(control.active(), false);
  assert.equal(h.prompt.dataset.nativeInput, undefined);
  assert.equal(h.hides(), 0);
});

for (const trigger of ['/', '@']) {
  test(`native ${trigger} autocomplete yields focus and selection to WebKit until it closes`, async t => {
    const h = fixture(t);
    const hidden = Promise.withResolvers();
    const invoke = h.ipc.invoke;
    h.ipc.invoke = async (command, args) => {
      const result = await invoke(command, args);
      if (command === 'native_composer_hide') {
        h.doc.activeElement = h.doc.body;
        await hidden.promise;
      }
      return result;
    };
    h.prompt.addEventListener('blur', () => {
      h.prompt.attributes.delete('aria-expanded');
      h.prompt.attributes.delete('aria-activedescendant');
    });
    const control = await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    assert.equal(control.active(), true);

    const text = `${trigger}abc`;
    h.native({ ...snapshot(text, h.nativeSnapshot().rev + 1), selectionStart: 1, selectionEnd: 3 });
    h.emit('change', { ...h.nativeSnapshot(), composing: false });
    h.prompt.attributes.set('aria-expanded', 'true');
    h.prompt.attributes.set('aria-activedescendant', 'suggestion-1');
    h.mutate([{ target: h.prompt, attributeName: 'aria-expanded' }]);
    await h.flush();
    assert.equal(h.hides(), 1);
    assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], [text, 1, 3]);

    // A WebKit caret move while the hide reply is pending survives the native snapshot.
    h.prompt.setSelectionRange(2, 2);
    hidden.resolve();
    await h.flush();
    assert.equal(control.active(), false);
    assert.equal(h.doc.activeElement, h.prompt);
    assert.equal(h.prompt.getAttribute('aria-expanded'), 'true');
    assert.equal(h.prompt.getAttribute('aria-activedescendant'), 'suggestion-1');
    assert.equal(h.prompt.dataset.nativeInput, undefined);
    assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], [text, 2, 2]);
    assert.equal(canActivate(h.prompt, h.host, h.media), false);

    h.prompt.value = `${text}def`;
    h.prompt.setSelectionRange(3, 5);
    h.promptEvent('input');
    await h.flush();
    assert.equal(h.sent.length, 1);
    h.prompt.attributes.delete('aria-expanded');
    h.prompt.attributes.delete('aria-activedescendant');
    h.mutate([{ target: h.prompt, attributeName: 'aria-expanded' }]);
    await h.flush();
    assert.equal(control.active(), true);
    assert.deepEqual([h.sent.at(-1).text, h.sent.at(-1).selectionStart, h.sent.at(-1).selectionEnd], [`${text}def`, 3, 5]);
  });
}

test('a native paste with Finder paths goes to host.pastePaths, a plain paste to host.paste', async t => {
  const h = fixture(t);
  const pasted = [];
  h.host.pastePaths = paths => pasted.push(paths);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  const paths = ['/tmp/shot.png', '/tmp/src', '/tmp/notes.md'];
  const rev = h.nativeSnapshot().rev;
  h.emit('action', { action: 'paste', paths, rev });
  assert.deepEqual(pasted, [paths]);
  assert.equal(h.actions.some(([name]) => name === 'paste'), false);
  h.emit('action', { action: 'paste', rev });
  assert.deepEqual(pasted, [paths]);
  assert.deepEqual(h.actions.at(-1), ['paste']);
});

test('native focus loss to another control still dismisses autocomplete', async t => {
  const h = fixture(t);
  const outside = {};
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.prompt.popup = true;
  h.prompt.addEventListener('blur', () => { h.prompt.popup = false; });
  h.doc.activeElement = outside;
  h.emit('blur', { ...h.nativeSnapshot(), reason: 'resign' });
  await h.flush();
  assert.equal(h.prompt.popup, false);
  assert.equal(h.doc.activeElement, outside);
});

test('native edits mirror without a frame while resize, value replacement and external input still sync', async t => {
  const h = fixture(t);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  const frames = h.frameRequests(), reads = h.rectReads(), syncs = h.sent.length;

  h.native(snapshot('abc', 2));
  h.emit('change', { ...snapshot('abc', 2), selectionStart: 0, selectionEnd: 2, composing: false });
  await h.flush();
  assert.equal(h.prompt.value, 'abc');
  assert.deepEqual([h.prompt.selectionStart, h.prompt.selectionEnd], [0, 2]);
  assert.deepEqual(h.actions, [['input', 'abc']]);
  assert.equal(h.frameRequests(), frames);
  assert.equal(h.rectReads(), reads);
  assert.equal(h.sent.length, syncs);

  h.resize({ ...rect, height: 70 });
  await h.flush();
  assert.equal(h.sent.length, syncs + 1);
  assert.equal(h.sent.at(-1).rect.height, 70);
  assert.equal(h.sent.at(-1).text, undefined);

  // A page write is rebased at the revision it was based on, never forced over newer AppKit keys.
  h.prompt.value = 'replacement';
  await h.flush();
  assert.equal(h.sent.length, syncs + 2);
  assert.equal(h.sent.at(-1).text, 'replacement');
  assert.equal(h.sent.at(-1).baseRev, 2);
  assert.equal(h.sent.at(-1).forceText, undefined);
  assert.equal(h.nativeSnapshot().text, 'replacement');

  h.prompt.placeholder = 'Updated by external input';
  h.promptEvent('input');
  await h.flush();
  assert.equal(h.sent.length, syncs + 3);
  assert.equal(h.sent.at(-1).placeholder, 'Updated by external input');
});

for (const known of [true, false]) {
  test(`restored text merges with the IME commit when marked text is ${known ? 'known to WebKit' : 'reported as a native conflict'}`, async t => {
    const h = fixture(t);
    h.prompt.value = 'a';
    h.prompt.setSelectionRange(1, 1);
    const invoke = h.ipc.invoke;
    let marked = false;
    h.ipc.invoke = async (command, args) => {
      if (marked && command === 'native_composer_sync' && args.state.text != null) {
        h.sent.push(args.state);
        return { rev: h.nativeSnapshot().rev, active: true, conflict: { ...h.nativeSnapshot(), composing: true } };
      }
      return invoke(command, args);
    };
    const events = [];
    for (const name of ['compositionstart', 'compositionend']) h.prompt.addEventListener(name, () => events.push(name));
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    marked = true;
    h.native(snapshot('ax', 2));
    if (known) h.emit('change', { ...h.nativeSnapshot(), composing: true });
    const syncs = h.sent.length;
    h.prompt.value = 'restored\n' + h.prompt.value;
    h.prompt.setSelectionRange(h.prompt.value.length, h.prompt.value.length);
    await h.flush();
    assert.equal(h.sent.length, syncs + (known ? 0 : 1));
    assert.deepEqual(events, ['compositionstart']);
    assert.equal(h.nativeSnapshot().text, 'ax');
    assert.equal(h.prompt.value, known ? 'restored\nax' : 'restored\na');

    h.native(snapshot('axy', 3));
    h.emit('change', { ...h.nativeSnapshot(), composing: true });
    assert.equal(h.prompt.value, known ? 'restored\nax' : 'restored\na');
    marked = false;
    h.native(snapshot('a漢', 4));
    h.emit('change', { ...h.nativeSnapshot(), composing: false });
    await h.flush();
    assert.deepEqual(events, ['compositionstart', 'compositionend']);
    assert.deepEqual(h.nativeSnapshot(), snapshot('restored\na漢', 5));
    assert.equal(h.prompt.value, 'restored\na漢');
    assert.equal(h.prompt.selectionStart, h.prompt.value.length);
  });
}

test('an IME commit received before the write conflict reply still includes the restored draft', async t => {
  const h = fixture(t);
  const forced = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  h.ipc.invoke = (command, args) => {
    if (command === 'native_composer_sync' && args.state.text === 'restored\n') {
      h.sent.push(args.state);
      return forced.promise;
    }
    return invoke(command, args);
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.prompt.value = 'restored\n';
  await h.flush();
  h.native(snapshot('漢', 3));
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  forced.resolve({ rev: 2, active: true, conflict: { ...snapshot('x', 2), composing: true } });
  await h.flush();
  assert.deepEqual(h.nativeSnapshot(), snapshot('restored\n漢', 4));
  assert.equal(h.prompt.value, 'restored\n漢');
});

/** A key WebKit accepted earlier and delivers now: trusted beforeinput, then WebKit's own edit unless it was cancelled.
 * Returns whether the page cancelled it. */
function webKey(h, inputType, data = null, dataTransfer = null) {
  const event = new Event('beforeinput', { cancelable: true });
  Object.defineProperties(event, { target: { value: h.prompt }, isTrusted: { value: true }, isComposing: { value: false },
    inputType: { value: inputType }, data: { value: data }, dataTransfer: { value: dataTransfer } });
  h.doc.dispatchEvent(event);
  if (event.defaultPrevented) return true;
  // WebKit's own edit at the textarea caret: one UTF-16 unit, or back to a space, is enough for these fakes.
  const { value: text, selectionStart: start, selectionEnd: end } = h.prompt;
  const insert = inputType === 'insertText' ? data ?? ''
    : /^insert(FromPaste|ReplacementText)$/.test(inputType) ? (data ?? dataTransfer?.getData('text/plain') ?? '').replace(/\r\n?/g, '\n')
    : /^insert(LineBreak|Paragraph)$/.test(inputType) ? '\n' : '';
  const from = start !== end ? start : inputType === 'deleteContentBackward' ? Math.max(0, start - 1)
    : inputType === 'deleteWordBackward' ? text.lastIndexOf(' ', start - 2) + 1
    : inputType === 'deleteSoftLineBackward' ? text.lastIndexOf('\n', start - 1) + 1 : start;
  const to = start === end && inputType === 'deleteContentForward' ? Math.min(text.length, end + 1) : end;
  setWebText(h, text.slice(0, from) + insert + text.slice(to));
  h.prompt.setSelectionRange(from + insert.length, from + insert.length);
  h.promptEvent('input');
  return false;
}

/** WebKit's editing and setRangeText never call the page's value setter. */
function setWebText(h, text) {
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(h.prompt), 'value').set.call(h.prompt, text);
}

/** An attachment name the way main.ts inserts it: setRangeText after the draft, then an untrusted input event. */
function pageAppend(h, text) {
  setWebText(h, h.prompt.value + text);
  h.promptEvent('input');
}

test('a key WebKit delivers after the takeover goes before newer AppKit keys and never overwrites them', async t => {
  const h = fixture(t);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.prompt.dataset.nativeInput, '1');
  h.native(snapshot('q', 2));
  h.emit('change', { ...snapshot('q', 2), composing: false });
  assert.equal(h.prompt.value, 'q');
  // AppKit takes another key (its change is still batched) while WebKit delivers one typed before the takeover.
  h.native(snapshot('qu', 3));
  webKey(h, 'insertText', 't');
  await h.flush();
  assert.deepEqual(h.nativeSnapshot(), snapshot('tqu', 4));
  assert.equal(h.prompt.value, 'tqu');
  assert.ok(h.sent.every(state => !state.forceText));
});

test('a queued WebKit key preserves AppKit typing over the takeover selection during resize', async t => {
  const h = fixture(t);
  h.prompt.value = 'XoldY';
  h.prompt.setSelectionRange(1, 4);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.deepEqual(h.nativeSnapshot(), { ...snapshot('XoldY', 1), selectionStart: 1, selectionEnd: 4 });

  // WebKit accepted "a" before takeover. AppKit takes "b" over the same selection,
  // then sync_active flushes its pending change before replying to a geometry-only update.
  const resize = Promise.withResolvers(), invoke = h.ipc.invoke;
  h.native({ ...snapshot('XbY', 2), selectionStart: 2, selectionEnd: 2 });
  h.ipc.invoke = async (command, args) => {
    if (args.state && args.state.text == null) {
      h.emit('change', { ...h.nativeSnapshot(), composing: false });
      const result = await invoke(command, args);
      await resize.promise;
      return result;
    }
    return invoke(command, args);
  };
  h.resize({ ...rect, width: 260 });
  await h.flush();
  assert.equal(h.prompt.value, 'XbY');
  assert.equal(webKey(h, 'insertText', 'a'), true);
  h.native({ ...snapshot('XbcY', 3), selectionStart: 3, selectionEnd: 3 });
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  resize.resolve();
  await h.flush();
  await h.flush();

  assert.deepEqual(h.nativeSnapshot(), { ...snapshot('XabcY', 4), selectionStart: 4, selectionEnd: 4 });
  assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['XabcY', 4, 4]);
  assert.equal(h.sent.at(-1).baseRev, 3);
  assert.ok(h.sent.every(state => !state.forceText));
});

for (const [key, letter, expected, caret] of [
  ['deleteContentBackward', 'o', 'oY', 1],
  ['deleteContentForward', 'd', 'Xd', 2],
]) {
  test(`a queued ${key} consumes the replaced selection only once`, async t => {
    const h = fixture(t);
    h.prompt.value = 'XoldY';
    h.prompt.setSelectionRange(1, 4);
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    // Even a replacement sharing a prefix or suffix with the selection belongs to AppKit.
    const replacement = { ...snapshot(`X${letter}Y`, 2), selectionStart: 2, selectionEnd: 2 };
    h.native(replacement);
    h.emit('change', { ...replacement, composing: false });
    webKey(h, key);
    await h.flush();
    assert.deepEqual(h.nativeSnapshot(), replacement);
    assert.equal(h.prompt.value, replacement.text);
    webKey(h, key);
    await h.flush();
    assert.deepEqual(h.nativeSnapshot(), { ...snapshot(expected, 3), selectionStart: caret, selectionEnd: caret });
    assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], [expected, caret, caret]);
  });
}

for (const order of ['before', 'after']) {
  for (const [native, web] of [['b', 'y'], ['X', 'b']]) {
    test(`queued replacement preserves repeated letters (${web} ${order} native change to ${native})`, async t => {
      const h = fixture(t);
      h.prompt.value = 'abcd';
      h.prompt.setSelectionRange(1, 3);
      await installNativeComposer(h.host, false, h.ipc);
      await h.flush();
      h.native({ ...snapshot(`a${native}d`, 2), selectionStart: 2, selectionEnd: 2 });
      if (order === 'before') webKey(h, 'insertText', web);
      h.emit('change', { ...h.nativeSnapshot(), composing: false });
      if (order === 'after') webKey(h, 'insertText', web);
      await h.flush();
      const expected = `a${web}${native}d`;
      assert.deepEqual(h.nativeSnapshot(), { ...snapshot(expected, 3), selectionStart: 3, selectionEnd: 3 });
      assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], [expected, 3, 3]);
    });
  }

  test(`a queued replacement delivered ${order} a native caret move keeps the subsequent insertion separate`, async t => {
    const h = fixture(t);
    h.prompt.value = 'abcd';
    h.prompt.setSelectionRange(1, 3);
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    if (order === 'before') webKey(h, 'insertReplacementText', 'y');
    h.native({ ...snapshot('abcd', 2), selectionStart: 3, selectionEnd: 3 });
    h.emit('change', { ...h.nativeSnapshot(), composing: false });
    h.native({ ...snapshot('abcXd', 3), selectionStart: 4, selectionEnd: 4 });
    h.emit('change', { ...h.nativeSnapshot(), composing: false });
    if (order === 'after') webKey(h, 'insertReplacementText', 'y');
    await h.flush();
    assert.deepEqual(h.nativeSnapshot(), { ...snapshot('ayXd', 4), selectionStart: 3, selectionEnd: 3 });
    assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['ayXd', 3, 3]);
  });
}

for (const order of ['before', 'after']) {
  for (const [start, end, native, web, inputType, expected, caret] of [
    [1, 2, 'b', 'y', 'insertText', 'aybcd', 3],
    [1, 2, 'X', 'b', 'insertText', 'abXcd', 3],
    [1, 2, 'b', 'b', 'insertText', 'abbcd', 3],
    [1, 3, 'bc', 'y', 'insertText', 'aybcd', 4],
    [1, 3, 'X', 'bc', 'insertReplacementText', 'abcXd', 4],
    [1, 3, 'bc', 'bc', 'insertReplacementText', 'abcbcd', 5],
  ]) {
    test(`identical typed replacement (${web} ${order} native ${native} over [${start},${end})) preserves both insertions`, async t => {
      const h = fixture(t);
      h.prompt.value = 'abcd';
      h.prompt.setSelectionRange(start, end);
      await installNativeComposer(h.host, false, h.ipc);
      await h.flush();
      const nativeText = `abcd`.slice(0, start) + native + `abcd`.slice(end);
      const nativeCaret = start + native.length;
      h.native({ ...snapshot(nativeText, 2), selectionStart: nativeCaret, selectionEnd: nativeCaret, nativeEdit: true });
      if (order === 'before') webKey(h, inputType, web);
      h.emit('change', { ...h.nativeSnapshot(), composing: false });
      if (order === 'after') webKey(h, inputType, web);
      await h.flush();
      await h.flush();
      assert.deepEqual(h.nativeSnapshot(), { ...snapshot(expected, 3), selectionStart: caret, selectionEnd: caret });
      assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], [expected, caret, caret]);
      assert.ok(h.sent.every(state => !state.forceText));
    });
  }
}

for (const [timing, native, nativeEdit, expected, caret, extraSyncs] of [
  ['before reply with native X', 'X', true, 'abXcd', 3, 1],
  ['before reply with native b', 'b', true, 'abbcd', 3, 1],
  ['after reply with native X', 'X', true, 'abXcd', 3, 1],
  ['without native edit', null, false, 'abcd', 2, 0],
  ['before native caret move only', 'b', false, 'abcd', 2, 0],
]) {
  test(`identical typed replacement before activation reply (${timing})`, async t => {
    const h = fixture(t);
    h.prompt.value = 'abcd';
    h.prompt.setSelectionRange(1, 2);
    const reply = Promise.withResolvers();
    const invoke = h.ipc.invoke;
    h.ipc.invoke = async (command, args) => {
      const result = await invoke(command, args);
      if (h.sent.length === 1) await reply.promise;
      return result;
    };
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    assert.equal(h.sent.length, 1);

    webKey(h, 'insertText', 'b');
    const emitNative = () => {
      const next = { ...snapshot(`a${native}cd`, 2), selectionStart: 2, selectionEnd: 2, ...(nativeEdit ? { nativeEdit: true } : {}) };
      h.native(next);
      h.emit('change', { ...next, composing: false });
    };
    if (native && timing.startsWith('before')) emitNative();
    reply.resolve();
    await h.flush();
    await h.flush();
    if (timing.startsWith('after')) {
      assert.equal(h.sent.length, 1, 'same-value web edit sends no speculative IPC before a native edit');
      emitNative();
      await h.flush();
      await h.flush();
    }
    assert.equal(h.sent.length, 1 + extraSyncs);
    assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], [expected, caret, caret]);
    if (extraSyncs) assert.deepEqual(h.nativeSnapshot(), { ...snapshot(expected, 3), selectionStart: caret, selectionEnd: caret });
    assert.ok(h.sent.every(state => !state.forceText));
  });
}

for (const order of ['before', 'after']) {
  test(`identical typed replacement selection movement control (${order} native move to end never duplicates)`, async t => {
    const h = fixture(t);
    h.prompt.value = 'abcd';
    h.prompt.setSelectionRange(1, 2);
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.native({ ...snapshot('abcd', 2), selectionStart: 2, selectionEnd: 2 });
    if (order === 'before') webKey(h, 'insertText', 'y');
    h.emit('change', { ...h.nativeSnapshot(), composing: false });
    if (order === 'after') webKey(h, 'insertText', 'y');
    await h.flush();
    await h.flush();
    assert.deepEqual(h.nativeSnapshot(), { ...snapshot('aycd', 3), selectionStart: 2, selectionEnd: 2 });
    assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['aycd', 2, 2]);
  });
}

/** AppKit flushes its pending edit at the typing caret, then reports Left before the page can sync. */
function nativeLeft(h, text, caret, rev, edited = true) {
  const { mergeId } = h.nativeEventSnapshot();
  function emit(at, revision, nativeEdit) {
    const next = { text, selectionStart: at, selectionEnd: at, rev: revision, mergeId, ...(nativeEdit && { nativeEdit }) };
    h.native(next);
    h.emit('change', { ...next, composing: false });
  }
  if (edited) emit(caret, rev, true);
  emit(caret - 1, edited ? rev + 1 : rev, false);
}

for (const order of ['before', 'after']) {
  for (const [base, end, web, native, expected, caret, edited] of [
    ['abcd', 2, 'y', 'abcd', 'aybcd', 2, true],
    ['abcd', 3, 'y', 'abd', 'aybd', 2, true],
    ['abcd', 2, 'y', 'abcd', 'aycd', 2, false],
    ['a', 1, 'bc', 'aa', 'abca', 3, true],
  ]) {
    test(`native Left before sync with WebKit ${web} ${order} ${edited ? 'typing' : 'navigation only'} at [1,${end})`, async t => {
      const h = fixture(t);
      h.prompt.value = base;
      h.prompt.setSelectionRange(1, end);
      await installNativeComposer(h.host, false, h.ipc);
      await h.flush();
      const type = () => { for (const key of web) webKey(h, 'insertText', key); };
      if (order === 'before') type();
      nativeLeft(h, native, 2, 2, edited);
      if (order === 'after') type();
      await h.flush();
      await h.flush();
      const rev = edited ? 4 : 3;
      assert.deepEqual(h.nativeSnapshot(), { text: expected, selectionStart: caret, selectionEnd: caret, rev });
      assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], [expected, caret, caret]);
      assert.deepEqual(h.sent.map(state => state.baseRev), [0, rev - 1]);
    });
  }
}

test('native Left before sync retains the edit position while an accepted merge reply is held', async t => {
  const h = fixture(t), reply = Promise.withResolvers(), invoke = h.ipc.invoke;
  h.prompt.value = 'Xa';
  h.prompt.setSelectionRange(1, 1);
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (args.state?.baseRev === 1) await reply.promise;
    return result;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  webKey(h, 'insertText', 'a');
  await h.flush();
  assert.deepEqual(h.nativeSnapshot(), { text: 'Xaa', selectionStart: 2, selectionEnd: 2, rev: 2 });
  assert.ok(h.nativeEventSnapshot().mergeId);
  nativeLeft(h, 'Xaaa', 3, 3);
  webKey(h, 'insertText', 'b');
  reply.resolve();
  await h.flush();
  await h.flush();
  assert.deepEqual(h.nativeSnapshot(), { text: 'Xabaa', selectionStart: 3, selectionEnd: 3, rev: 5 });
  assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['Xabaa', 3, 3]);
  assert.deepEqual(h.sent.map(state => state.baseRev), [0, 1, 4]);
});

test('native Left before sync reported by a conflict before its change event keeps the pending edit', async t => {
  const h = fixture(t), invoke = h.ipc.invoke;
  h.prompt.value = 'abcd';
  h.prompt.setSelectionRange(1, 2);
  h.ipc.invoke = (command, args) => {
    if (args.state?.baseRev === 1) {
      // The pending edit reaches the page first. The refusal already sees the live caret after Left.
      h.emit('change', { ...snapshot('abcd', 2), selectionStart: 2, selectionEnd: 2, nativeEdit: true, composing: false });
      h.native({ ...snapshot('abcd', 3), selectionStart: 1, selectionEnd: 1 });
    }
    return invoke(command, args);
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  webKey(h, 'insertText', 'y');
  await h.flush();
  await h.flush();
  h.emit('change', { ...snapshot('abcd', 3), selectionStart: 1, selectionEnd: 1, composing: false });
  assert.deepEqual(h.nativeSnapshot(), { text: 'aybcd', selectionStart: 2, selectionEnd: 2, rev: 4 });
  assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['aybcd', 2, 2]);
  assert.deepEqual(h.sent.map(state => state.baseRev), [0, 1, 3]);
});

for (const ending of ['hide', 'submit']) {
  test(`native Left before sync keeps a pending identical replacement on ${ending}`, async t => {
    const h = fixture(t);
    h.prompt.value = 'abcd';
    h.prompt.setSelectionRange(1, 2);
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    webKey(h, 'insertText', 'y');
    nativeLeft(h, 'abcd', 2, 2);
    if (ending === 'hide') { h.cover(); h.mutate(); }
    else h.emit('action', { action: 'submit', ...h.nativeEventSnapshot() });
    await h.flush();
    if (ending === 'hide') {
      assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['aybcd', 2, 2]);
    } else {
      assert.deepEqual(h.actions.filter(([action]) => action === 'submit'), [['submit', 'aybcd']]);
      assert.equal(h.nativeSnapshot().text, '');
    }
  });
}

test('identical typed replacement selection movement control without nativeEdit keeps single copy', async t => {
  const h = fixture(t);
  h.prompt.value = 'abcd';
  h.prompt.setSelectionRange(1, 2);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  const syncs = h.sent.length;
  // Simple navigation to selection end without typing never duplicates.
  h.native({ ...snapshot('abcd', 2), selectionStart: 2, selectionEnd: 2 });
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  await h.flush();
  assert.equal(h.sent.length, syncs);
  assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['abcd', 2, 2]);
});

test('identical typed replacement selection movement control clears web same-value edit on caret move before typing', async t => {
  const h = fixture(t);
  h.prompt.value = 'abcd';
  h.prompt.setSelectionRange(1, 2);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  const syncs = h.sent.length;
  webKey(h, 'insertText', 'b');
  // Native moved caret to end without editing, then inserted X there.
  h.native({ ...snapshot('abcd', 2), selectionStart: 2, selectionEnd: 2 });
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  h.native({ ...snapshot('abXcd', 3), selectionStart: 3, selectionEnd: 3, nativeEdit: true });
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  await h.flush();
  assert.equal(h.sent.length, syncs);
  assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['abXcd', 3, 3]);
});

test('identical typed replacement ignores a cancelled beforeinput', async t => {
  const h = fixture(t);
  h.prompt.value = 'abcd';
  h.prompt.setSelectionRange(1, 2);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  const cancel = event => event.preventDefault();
  h.doc.addEventListener('beforeinput', cancel);
  assert.equal(webKey(h, 'insertText', 'b'), true);
  h.doc.removeEventListener('beforeinput', cancel);
  // Even if WebKit later collapses selection without an input event, it is not a replacement.
  h.prompt.setSelectionRange(2, 2);
  h.native({ ...snapshot('aXcd', 2), selectionStart: 2, selectionEnd: 2, nativeEdit: true });
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  await h.flush();
  assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['aXcd', 2, 2]);
});

for (const order of ['before', 'after']) {
  test(`identical typed replacement preserves Backspace (${order} native b)`, async t => {
    const h = fixture(t);
    h.prompt.value = 'abcd';
    h.prompt.setSelectionRange(1, 2);
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    const replacement = { ...snapshot('abcd', 2), selectionStart: 2, selectionEnd: 2, nativeEdit: true };
    h.native(replacement);
    if (order === 'before') webKey(h, 'deleteContentBackward');
    h.emit('change', { ...replacement, composing: false });
    if (order === 'after') webKey(h, 'deleteContentBackward');
    await h.flush();
    await h.flush();
    assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['abcd', 2, 2]);
    if (order === 'after') {
      webKey(h, 'deleteContentBackward');
      await h.flush();
      assert.deepEqual(h.nativeSnapshot(), { ...snapshot('bcd', 3), selectionStart: 1, selectionEnd: 1 });
      assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['bcd', 1, 1]);
    }
  });
}

for (const [end, nativeEdit, expected] of [
  ['blur', true, 'abbcd'],
  ['blur', false, 'abcd'],
  ['hide', true, 'abbcd'],
  ['hide', false, 'abcd'],
  ['submit', true, 'abbcd'],
  ['submit', false, 'abcd'],
]) {
  test(`identical typed replacement on ${end} (${nativeEdit ? 'with' : 'without'} nativeEdit)`, async t => {
    const h = fixture(t);
    h.prompt.value = 'abcd';
    h.prompt.setSelectionRange(1, 2);
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    webKey(h, 'insertText', 'b');
    const next = { ...snapshot('abcd', 2), selectionStart: 2, selectionEnd: 2, ...(nativeEdit ? { nativeEdit: true } : {}) };
    h.native(next);
    if (end === 'blur') {
      h.emit('blur', { ...next, reason: 'resign' });
      await h.flush();
      assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], [expected, expected.length - 2, expected.length - 2]);
    } else if (end === 'hide') {
      h.cover();
      h.mutate();
      await h.flush();
      assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], [expected, expected.length - 2, expected.length - 2]);
    } else {
      h.emit('change', { ...next, composing: false });
      h.emit('action', { action: 'submit', text: 'abcd', rev: 2 });
      assert.deepEqual(h.actions.filter(([action]) => action === 'submit'), [['submit', expected]]);
    }
  });
}

test('identical typed replacement preserves batched native b reported through rebase conflict', async t => {
  const h = fixture(t);
  h.prompt.value = 'abcd';
  h.prompt.setSelectionRange(1, 2);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  webKey(h, 'insertText', 'y');
  h.native({ ...snapshot('abcd', 2), selectionStart: 2, selectionEnd: 2, nativeEdit: true });
  await h.flush();
  await h.flush();
  assert.deepEqual(h.nativeSnapshot(), { ...snapshot('aybcd', 3), selectionStart: 3, selectionEnd: 3 });
  assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['aybcd', 3, 3]);
});

test('identical typed replacement preserves web b across native IME commit', async t => {
  const h = fixture(t);
  h.prompt.value = 'abcd';
  h.prompt.setSelectionRange(1, 2);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  webKey(h, 'insertText', 'b');
  h.native({ ...snapshot('axcd', 2), selectionStart: 2, selectionEnd: 2, nativeEdit: true });
  h.emit('change', { ...h.nativeSnapshot(), composing: true });
  h.native({ ...snapshot('a漢cd', 3), selectionStart: 2, selectionEnd: 2, nativeEdit: true });
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  await h.flush();
  await h.flush();
  assert.deepEqual(h.nativeSnapshot(), { ...snapshot('ab漢cd', 4), selectionStart: 3, selectionEnd: 3 });
  assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['ab漢cd', 3, 3]);
});

test('a Backspace WebKit delivers after the takeover deletes its own text, not the newest AppKit key', async t => {
  const h = fixture(t);
  h.prompt.value = 'ab';
  h.prompt.setSelectionRange(2, 2);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('abc', 2));
  h.emit('change', { ...snapshot('abc', 2), composing: false });
  webKey(h, 'deleteContentBackward');
  await h.flush();
  assert.deepEqual(h.nativeSnapshot(), snapshot('ac', 3));
  assert.equal(h.prompt.value, 'ac');
});

test('a page write keeps the AppKit keys typed after the text it was based on', async t => {
  const h = fixture(t);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('hello', 2));
  h.emit('change', { ...snapshot('hello', 2), composing: false });
  h.native(snapshot('hello world', 3));
  h.prompt.value = '';
  await h.flush();
  assert.deepEqual(h.nativeSnapshot(), { text: ' world', selectionStart: 6, selectionEnd: 6, rev: 4 });
  assert.equal(h.prompt.value, ' world');
  assert.ok(h.sent.every(state => !state.forceText));
});

test('keys WebKit delivered before a hide stay ahead of the AppKit keys typed after the takeover', async t => {
  const h = fixture(t);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  // Nothing is mirrored yet, so WebKit's caret is still its own.
  webKey(h, 'insertText', 'a');
  h.native(snapshot('b', 2));
  h.cover();
  h.mutate();
  await h.flush();
  assert.equal(h.hides(), 1);
  assert.equal(h.prompt.value, 'ab');
});

/** The prompt shows 'hello', WebKit's caret at its end when AppKit took over; AppKit holds ' world', not yet mirrored. */
async function helloWorld(t) {
  const h = fixture(t);
  h.prompt.value = 'hello';
  h.prompt.setSelectionRange(5, 5);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('hello', 2));
  h.emit('change', { ...snapshot('hello', 2), composing: false });
  h.native(snapshot('hello world', 3));
  return h;
}

for (const delivery of ['synced', 'hidden before the next frame']) {
  test(`a page write at the AppKit caret lands after AppKit's unmirrored keys (${delivery})`, async t => {
    const h = await helloWorld(t);
    pageAppend(h, ' file.txt');
    if (delivery !== 'synced') { h.cover(); h.mutate(); }
    await h.flush();
    assert.equal(h.prompt.value, 'hello world file.txt');
    if (delivery === 'synced') assert.deepEqual(h.nativeSnapshot(), snapshot('hello world file.txt', 4));
    assert.ok(h.sent.every(state => !state.forceText));
  });
}

test('a late WebKit key at the AppKit caret still lands before AppKit\'s unmirrored keys', async t => {
  const h = await helloWorld(t);
  webKey(h, 'insertText', '!');
  await h.flush();
  assert.deepEqual(h.nativeSnapshot(), { text: 'hello! world', selectionStart: 12, selectionEnd: 12, rev: 4 });
  assert.equal(h.prompt.value, 'hello! world');
});

test('the late-key window closes once WebKit stops delivering queued keys, so a later key is not put at a stale offset', async t => {
  const h = fixture(t);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('abc', 2));
  h.emit('change', { ...snapshot('abc', 2), composing: false });
  // Each queued key that still arrives keeps the window open.
  h.advance(LATE_KEY_MS - 1);
  webKey(h, 'insertText', 'x');
  await h.flush();
  assert.equal(h.prompt.value, 'xabc');
  h.advance(LATE_KEY_MS - 1);
  webKey(h, 'insertText', 'y');
  await h.flush();
  assert.equal(h.prompt.value, 'xyabc');
  h.advance(LATE_KEY_MS);
  webKey(h, 'insertText', 'z');
  await h.flush();
  assert.equal(h.prompt.value, 'xyabcz');
  assert.equal(h.nativeSnapshot().text, 'xyabcz');
});

for (const [inputType, expected] of [
  ['deleteWordBackward', 'one  threeX'],
  ['insertLineBreak', 'one two\n threeX'],
  ['insertParagraph', 'one two\n threeX'],
  ['deleteContentForward', 'one two three'],
  ['deleteWordForward', 'one two three'],
  // A line deletion needs layout to place: it is dropped rather than erasing AppKit's keys.
  ['deleteSoftLineBackward', 'one two threeX'],
]) {
  test(`a late ${inputType} edits WebKit's own text around its takeover caret, not AppKit's newer keys`, async t => {
    const h = fixture(t);
    h.prompt.value = 'one twoX';
    h.prompt.setSelectionRange(7, 7);
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    // AppKit typed ' three' at WebKit's caret, then moved its own caret back to 'one |two'.
    h.native({ ...snapshot('one two threeX', 2), selectionStart: 4, selectionEnd: 4 });
    h.emit('change', { ...h.nativeSnapshot(), composing: false });
    assert.equal(h.prompt.value, 'one two threeX');
    webKey(h, inputType);
    await h.flush();
    assert.equal(h.prompt.value, expected);
    assert.equal(h.nativeSnapshot().text, expected);
  });
}

test('a late Backspace deletes a whole ZWJ emoji, not one code point of it', async t => {
  const family = '👨‍👩‍👧';
  const h = fixture(t);
  h.prompt.value = `hi ${family}`;
  h.prompt.setSelectionRange(h.prompt.value.length, h.prompt.value.length);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot(`hi ${family} there`, 2));
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  webKey(h, 'deleteContentBackward');
  await h.flush();
  assert.equal(h.prompt.value, 'hi  there');
  assert.equal(h.nativeSnapshot().text, 'hi  there');
});

test('an AppKit change that meets a pending page write rebases the write at its revision and mirrors only accepted text', async t => {
  const h = fixture(t);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('hello', 2));
  h.emit('change', { ...snapshot('hello', 2), composing: false });
  h.actions.length = 0;
  const syncs = h.sent.length;
  pageAppend(h, ' file.txt');
  h.native(snapshot('hello world', 3));
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  assert.equal(h.prompt.value, 'hello file.txt');
  // AppKit takes another key before the rebase reaches it.
  h.native(snapshot('hello world!', 4));
  await h.flush();
  assert.deepEqual(h.sent.slice(syncs).map(({ baseRev, text }) => [baseRev, text]),
    [[3, 'hello world file.txt'], [4, 'hello world! file.txt']]);
  assert.equal(h.prompt.value, 'hello world! file.txt');
  assert.deepEqual(h.actions, [['input', 'hello world! file.txt']]);
});

for (const [during, expected] of [['a late WebKit key', 'hello!? world'], ['a page write', 'hello! world file.txt']]) {
  test(`${during} made while a rebase is in flight merges onto the text AppKit accepted in typing order`, async t => {
    const h = await helloWorld(t);
    const reply = Promise.withResolvers();
    const invoke = h.ipc.invoke;
    h.ipc.invoke = async (command, args) => {
      const result = await invoke(command, args);
      if (args.state?.text === 'hello! world' && args.state.baseRev === 3) await reply.promise;
      return result;
    };
    webKey(h, 'insertText', '!');
    h.emit('change', { ...h.nativeSnapshot(), composing: false });
    await h.flush();
    assert.equal(h.nativeSnapshot().text, 'hello! world');
    if (during === 'a page write') pageAppend(h, ' file.txt');
    else webKey(h, 'insertText', '?');
    reply.resolve();
    await new Promise(setImmediate); // Settle IPC and microtasks without advancing animation frames.
    assert.equal(h.prompt.value, expected);
    assert.equal(h.nativeSnapshot().text, expected, 'AppKit has the merge before another frame');
    await h.flush();
    await h.flush();
    assert.equal(h.prompt.value, expected);
    assert.equal(h.nativeSnapshot().text, expected);
  });
}

for (const delivery of ['still batched in AppKit', 'delivered before the next frame']) {
  test(`a whole-value append after the draft keeps the word being typed whole (AppKit change ${delivery})`, async t => {
    const h = fixture(t);
    h.prompt.value = 'hello wor';
    h.prompt.setSelectionRange(9, 9);
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.native(snapshot('hello world', 2));
    // main.ts "quote into composer": a value write that appends to the draft the page can see ('hello wor').
    h.prompt.value = h.prompt.value.trim() ? `${h.prompt.value.trimEnd()}\n\n> quote` : '> quote';
    if (delivery !== 'still batched in AppKit') h.emit('change', { ...h.nativeSnapshot(), composing: false });
    await h.flush();
    await h.flush();
    assert.equal(h.prompt.value, 'hello world\n\n> quote');
    assert.equal(h.nativeSnapshot().text, 'hello world\n\n> quote');
    assert.ok(h.sent.every(state => !state.forceText));
  });
}

/** 'one twoX' with WebKit's caret after 'two' when AppKit took over; AppKit typed ' three' there, then moved or selected. */
async function threeTyped(t, selectionStart, selectionEnd) {
  const h = fixture(t);
  h.prompt.value = 'one twoX';
  h.prompt.setSelectionRange(7, 7);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native({ ...snapshot('one two threeX', 2), selectionStart, selectionEnd });
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  assert.equal(h.prompt.value, 'one two threeX');
  return h;
}

for (const [inputType, data, transfer, expected] of [
  ['insertFromPaste', ' 2', null, 'one two 2 threeX'],
  ['insertFromPaste', null, ' 2\r\nb', 'one two 2\nb threeX'],
  ['insertReplacementText', ' 2', null, 'one two 2 threeX'],
]) {
  test(`a late ${inputType}${transfer ? ' carried in dataTransfer' : ''} lands at WebKit's takeover caret, before AppKit's newer keys`, async t => {
    const h = await threeTyped(t, 4, 4);
    webKey(h, inputType, data, transfer && { getData: type => type === 'text/plain' ? transfer : '' });
    await h.flush();
    assert.equal(h.prompt.value, expected);
    assert.equal(h.nativeSnapshot().text, expected);
  });
}

test('a late cut deletes the selection it copied from instead of being dropped', async t => {
  // The mirror put AppKit's selection ('three') in the textarea, so WebKit's queued cut copied that text.
  const h = await threeTyped(t, 8, 13);
  assert.equal(webKey(h, 'deleteByCut'), false, 'never cancelled: its text is already on the clipboard');
  await h.flush();
  assert.equal(h.prompt.value, 'one two X');
  assert.equal(h.nativeSnapshot().text, 'one two X');
});

test('a name inserted while the takeover is in flight goes after the keys AppKit took, not before them', async t => {
  const h = fixture(t);
  h.prompt.value = 'hello';
  h.prompt.setSelectionRange(5, 5);
  const shown = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (h.sent.length === 1) await shown.promise;
    return result;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  // AppKit has the keyboard and takes ' world' before its takeover reply arrives; then the page inserts a name.
  h.native(snapshot('hello world', 2));
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  pageAppend(h, ' file.txt');
  shown.resolve();
  await h.flush();
  await h.flush();
  assert.equal(h.prompt.value, 'hello world file.txt');
  assert.equal(h.nativeSnapshot().text, 'hello world file.txt');
  assert.ok(h.sent.every(state => !state.forceText));
});

test('a page insert over a stale record of AppKit\'s text omits baseRev and merges the refusal, AppKit\'s keys first', async t => {
  const h = fixture(t);
  h.host.submit = () => {}; // The send is refused, so the draft stays.
  h.prompt.value = 'draft';
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  // Return submits AppKit's text before its change arrives: the page's record (rev 1, 'draft') no longer matches the mirror.
  h.native(snapshot('draft!', 2));
  h.emit('action', { action: 'submit', text: 'draft!', rev: 2 });
  h.native(snapshot('draft!!', 3)); // AppKit takes another key; its change is still batched.
  const syncs = h.sent.length;
  pageAppend(h, ' file.txt');
  await h.flush();
  await h.flush();
  const writes = h.sent.slice(syncs).filter(state => state.text != null);
  assert.equal('baseRev' in writes[0], false, 'an unknown revision is omitted, so AppKit refuses and replies with its text');
  assert.deepEqual(writes.map(({ baseRev, text }) => [baseRev, text]), [[undefined, 'draft! file.txt'], [3, 'draft!! file.txt']]);
  assert.ok(h.sent.every(state => !state.forceText));
  assert.equal(h.prompt.value, 'draft!! file.txt');
  assert.equal(h.nativeSnapshot().text, 'draft!! file.txt');
});

test('each composer sync pass reads prompt geometry once', async t => {
  const h = fixture(t);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.rectReads(), h.frameRequests());

  h.resize({ ...rect, height: 70 });
  await h.flush();
  assert.equal(h.rectReads(), h.frameRequests());
});

test('a fresh welcome first paints the writable web prompt and then transfers its text and selection', async t => {
  const h = fixture(t);
  h.doc.activeElement = h.doc.body;
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.prompt.dataset.sessionId = 'pending-draft:1';
  h.prompt.focus();
  h.promptEvent('focusin');
  await h.flush();
  assert.equal(h.sent.length, 0);
  assert.equal(h.rectReads(), 0);
  assert.equal(control.active(), false);
  assert.equal(h.prompt.dataset.nativeInput, undefined);

  h.prompt.value = 'xk';
  h.prompt.setSelectionRange(0, 1);
  h.promptEvent('input');
  await h.flush();
  assert.equal(h.sent.length, 0);
  assert.equal(h.rectReads(), 0);
  h.advance(0);
  assert.equal(h.sent.length, 1);
  const { text, selectionStart, selectionEnd } = h.sent[0];
  assert.deepEqual({ text, selectionStart, selectionEnd }, { text: 'xk', selectionStart: 0, selectionEnd: 1 });
  await h.flush();
  assert.equal(h.prompt.dataset.nativeInput, '1');
});

test('leaving the fresh welcome cancels its timer and refocus activates on the next frame', async t => {
  const h = fixture(t);
  h.prompt.dataset.sessionId = 'pending-draft:1';
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.sent.length, 0);
  assert.equal(h.rectReads(), 0);

  h.doc.activeElement = h.doc.body;
  h.promptEvent('focusout', h.prompt, h.doc.body);
  h.prompt.focus();
  h.promptEvent('focusin', h.prompt, h.doc.body);
  h.advance(0);
  assert.equal(h.sent.length, 0);
  assert.equal(h.rectReads(), 0);
  await h.flush();
  assert.equal(h.sent.length, 1);
});

test('binding the deferred welcome to a real session activates immediately', async t => {
  const h = fixture(t);
  h.prompt.dataset.sessionId = 'pending-draft:1';
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.sent.length, 0);
  assert.equal(h.rectReads(), 0);

  h.prompt.dataset.sessionId = 'real-thread';
  h.mutate();
  assert.equal(h.sent.length, 1);
  h.advance(0);
  assert.equal(h.sent.length, 1);
  await h.flush();
  assert.equal(h.prompt.dataset.nativeInput, '1');
});

for (const delivery of ['observer', 'sync reply', 'Return', 'blur before observer', 'blur after observer', 'hide reply']) {
  test(`binding an in-flight activation preserves AppKit text through ${delivery}`, async t => {
    const h = fixture(t), held = Promise.withResolvers();
    h.prompt.dataset.sessionId = 'pending-draft:1';
    h.prompt.value = 'he';
    h.prompt.setSelectionRange(2, 2);
    const invoke = h.ipc.invoke;
    h.ipc.invoke = async (command, args) => {
      const result = await invoke(command, args);
      if (args.state?.activationId && args.state.text === 'he') await held.promise;
      return result;
    };
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.advance(0);
    assert.equal(h.nativeSnapshot().text, 'he');
    h.native(snapshot('hello', 4));
    if (delivery !== 'observer') h.emit('change', { ...h.nativeSnapshot(), composing: false });
    if (delivery === 'hide reply') {
      h.doc.activeElement = h.doc.body;
      h.promptEvent('focusout', h.prompt, h.doc.body);
    }
    h.prompt.dataset.sessionId = 'created';
    if (delivery === 'observer' || delivery === 'blur after observer') h.mutate();
    if (delivery === 'observer') h.emit('change', { ...h.nativeSnapshot(), composing: false });
    if (delivery === 'Return') h.emit('action', { action: 'submit', ...h.nativeSnapshot() });
    if (delivery.startsWith('blur')) h.emit('blur', { ...h.nativeSnapshot(), reason: 'window' });
    held.resolve();
    await h.flush();
    await h.flush();
    if (delivery === 'Return') {
      assert.deepEqual(h.actions.filter(([action]) => action === 'submit'), [['submit', 'hello']]);
      assert.equal(h.prompt.value, '');
      return;
    }
    assert.equal(h.prompt.value, 'hello');
    assert.equal(h.prompt.selectionStart, 5);
    assert.equal(h.nativeSnapshot().text, 'hello');
    assert.equal(h.hides(), Number(delivery === 'hide reply'));
  });
}

test('switching to an unrelated task during activation drops the old AppKit snapshot', async t => {
  const h = fixture(t), held = Promise.withResolvers();
  h.prompt.dataset.sessionId = 'existing';
  h.prompt.value = 'he';
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (args.state?.activationId) await held.promise;
    return result;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('hello', 4));
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  h.prompt.dataset.sessionId = 'other';
  h.prompt.value = 'other draft';
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  h.emit('action', { action: 'submit', ...h.nativeSnapshot() });
  h.mutate();
  held.resolve();
  await h.flush();
  assert.equal(h.prompt.value, 'other draft');
  assert.deepEqual(h.actions, []);
  assert.equal(h.hides(), 1);
});

test('focusing an existing thread activates in the next frame without a timer', async t => {
  const h = fixture(t);
  h.doc.activeElement = h.doc.body;
  h.prompt.dataset.sessionId = 'existing-thread';
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.sent.length, 0);
  h.prompt.focus();
  h.promptEvent('focusin');
  await h.flush();
  assert.equal(h.sent.length, 1);
  assert.equal(h.prompt.dataset.nativeInput, '1');
});

test('a fresh welcome that reuses an idle textarea defers even when focus stays in place', async t => {
  const h = fixture(t);
  h.prompt.dataset.sessionId = 'existing-thread';
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.advance(2000);
  await h.flush();
  assert.equal(control.active(), false);
  const syncs = h.sent.length;
  const reads = h.rectReads();

  h.prompt.dataset.sessionId = 'pending-draft:1';
  h.mutate();
  await h.flush();
  assert.equal(h.sent.length, syncs);
  assert.equal(h.prompt.dataset.nativeInput, undefined);
  assert.equal(h.rectReads(), reads);
  h.advance(0);
  await h.flush();
  assert.equal(h.sent.length, syncs + 1);
  assert.equal(h.prompt.dataset.nativeInput, '1');
});

test('Cmd+N keeps the old draft and follows the prompt when it is reused for the new task', async t => {
  const h = fixture(t);
  h.prompt.dataset.sessionId = 'old';
  h.prompt.value = 'old draft';
  h.host.newTask = () => {
    h.actions.push(['new-task', h.prompt.value]);
    h.prompt.dataset.sessionId = 'pending-draft:1';
    h.prompt.value = '';
    h.prompt.placeholder = 'New task';
    return Promise.resolve();
  };
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('', 2));
  h.emit('action', { action: 'new-task', rev: 2 });
  h.native(snapshot('first letter', 3));
  h.emit('change', { ...snapshot('first letter', 3), composing: false });
  await h.flush();
  assert.deepEqual(h.actions, [['new-task', 'old draft'], ['input', 'first letter']]);
  assert.equal(h.sent.at(-1).placeholder, 'New task');
  assert.equal(h.prompt.value, 'first letter');
  assert.equal(control.active(), true);
});

test('Cmd+N transfers native focus and early typing when a new draft replaces the prompt', async t => {
  const h = fixture(t);
  h.prompt.dataset.sessionId = 'old';
  h.prompt.value = 'old draft';
  h.host.newTask = () => { h.replacePrompt().dataset.sessionId = 'pending-draft:1'; return Promise.resolve(); };
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('', 2));
  h.emit('action', { action: 'new-task', rev: 2 });
  h.native(snapshot('xk', 3));
  h.emit('change', { ...snapshot('xk', 3), composing: false });
  await h.flush();
  assert.equal(h.hides(), 0);
  assert.equal(control.active(), true);
  assert.equal(h.prompt.value, 'old draft');
  assert.equal(h.prompt.dataset.nativeInput, undefined);
  assert.equal(h.host.prompt().value, 'xk');
  assert.equal(h.host.prompt().dataset.nativeInput, '1');
  assert.equal(h.appearanceReads(), 1);
  h.emit('blur', { ...h.nativeEventSnapshot(), activationId: h.sent[0].activationId, reason: 'resign' });
  assert.equal(control.active(), false);
  assert.equal(h.host.prompt().dataset.nativeInput, undefined);
  assert.equal(h.host.prompt().value, 'xk');
});

for (const outcome of ['opened', 'cancelled', 'detached', 'creation failed']) {
  test(`Cmd+N replays buffered Return only for a live new draft (${outcome})`, async t => {
    const h = fixture(t);
    const created = Promise.withResolvers();
    h.prompt.dataset.sessionId = 'old';
    h.prompt.value = 'old draft';
    h.host.newTask = () => created.promise;
    h.host.submit = steer => {
      const fresh = h.host.prompt();
      h.actions.push(['submit', fresh.value, steer]);
      fresh.value = '';
    };
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.native(snapshot('', 2));
    h.emit('action', { action: 'new-task', rev: 2 });
    h.native(snapshot('early draft', 3));
    h.emit('change', { ...h.nativeSnapshot(), composing: false });
    h.emit('action', { action: 'submit', text: 'early draft', steer: true, rev: 3 });
    if (outcome === 'cancelled') h.emit('action', { action: 'escape', rev: 3 });
    const fresh = h.replacePrompt();
    fresh.dataset.sessionId = outcome === 'creation failed' ? 'unrelated' : 'pending-draft:1';
    if (outcome === 'detached') { h.cover(); h.mutate(); }
    if (outcome === 'creation failed') await h.flush();
    created.resolve(outcome !== 'creation failed');
    await h.flush();
    assert.deepEqual(h.actions.filter(([action]) => action === 'submit'), outcome === 'opened'
      ? [['submit', 'early draft', true]] : []);
    assert.equal(h.prompt.value, 'old draft');
    assert.equal(fresh.value, outcome === 'cancelled' || outcome === 'detached' ? 'early draft' : '');
    if (outcome === 'opened') assert.equal(h.nativeSnapshot().text, '');
  });
}

for (const path of ['reused', 'replaced', 'hidden', 'batched']) {
  test(`Cmd+N merges early typing with a kept draft in a ${path} prompt`, async t => {
    const h = fixture(t);
    h.prompt.dataset.sessionId = 'old';
    h.prompt.value = 'old draft';
    h.host.newTask = () => {
      const fresh = path === 'reused' ? h.prompt : h.replacePrompt();
      fresh.dataset.sessionId = 'kept';
      fresh.value = 'kept draft';
      if (path === 'hidden') { h.cover(); h.mutate(); }
    };
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.native(snapshot('', 2));
    h.emit('action', { action: 'new-task', rev: 2 });
    h.native({ ...snapshot('kx', 3), selectionStart: 1, selectionEnd: 1 });
    if (path !== 'batched') h.emit('change', { ...h.nativeSnapshot(), composing: false });
    await h.flush();
    await h.flush();
    const fresh = h.host.prompt();
    assert.deepEqual([fresh.value, fresh.selectionStart, fresh.selectionEnd], ['kept draftkx', 11, 11]);
    if (path !== 'hidden') assert.deepEqual(h.nativeSnapshot(), {
      text: 'kept draftkx', selectionStart: 11, selectionEnd: 11, rev: 4,
    });
  });
}

for (const hidden of [false, true]) {
  test(`Cmd+N keeps the reopened draft selection ${hidden ? 'even if hidden before sync' : 'when AppKit has no new input'}`, async t => {
    const h = fixture(t);
    h.prompt.dataset.sessionId = 'old';
    h.host.newTask = () => {
      h.prompt.dataset.sessionId = 'kept';
      h.prompt.value = 'kept draft';
      h.prompt.setSelectionRange(1, 3);
    };
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.native(snapshot('', 2));
    h.emit('action', { action: 'new-task', rev: 2 });
    if (hidden) { await Promise.resolve(); h.cover(); h.mutate(); }
    await h.flush();
    if (!hidden) assert.deepEqual(h.nativeSnapshot(), {
      text: 'kept draft', selectionStart: 1, selectionEnd: 3, rev: 3,
    });
    assert.deepEqual([h.prompt.value, h.prompt.selectionStart, h.prompt.selectionEnd], ['kept draft', 1, 3]);
  });
}

test('appearance survives an idle park and is resampled after theme, resize and root theme mutation', async t => {
  const h = fixture(t);
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.appearanceReads(), 1);

  h.advance(2000);
  await h.flush();
  assert.equal(control.active(), false);
  h.promptEvent('focusin', h.prompt, h.doc.body);
  await h.flush();
  assert.equal(control.active(), true);
  assert.equal(h.appearanceReads(), 1);

  h.win.dispatchEvent(new Event('pandacode-theme-change'));
  await h.flush();
  assert.equal(h.appearanceReads(), 2);
  h.win.dispatchEvent(new Event('resize'));
  await h.flush();
  assert.equal(h.appearanceReads(), 3);

  h.advance(2000);
  await h.flush();
  assert.equal(control.active(), false);
  h.setTheme('dark');
  await h.flush();
  assert.equal(h.appearanceReads(), 3);
  h.promptEvent('pointerdown');
  await h.flush();
  assert.equal(h.appearanceReads(), 4);
  assert.equal(h.sent.at(-1).style.light, false);
});

test('an empty idle editor relinquishes AppKit after two seconds and preserves a late keystroke', async t => {
  const h = fixture(t);
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.advance(1900);
  h.emit('action', { action: 'key', key: 'ArrowUp', rev: 1 });
  h.advance(1999);
  assert.equal(h.hides(), 0);
  assert.equal(control.active(), true);
  h.native(snapshot('late', 2));
  h.advance(1);
  await h.flush();
  assert.equal(h.hides(), 1);
  assert.deepEqual(h.hideArgs, [{ release: true }]);
  assert.equal(control.active(), false);
  assert.equal(h.prompt.dataset.nativeInput, undefined);
  assert.equal(h.prompt.value, 'late');
});

test('an empty editor gives the web caret park control and does not reactivate on hide', async t => {
  const h = fixture(t);
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.emit('change', { ...snapshot('', 1), composing: true });
  h.advance(2000);
  assert.equal(h.hides(), 0);
  h.emit('change', { ...snapshot('', 1), composing: false });
  h.advance(2000);
  await h.flush();
  assert.equal(h.hides(), 1);
  assert.equal(control.active(), false);
  assert.deepEqual(h.actions.at(-1), ['park']);
});

test('deleting a draft and parking keeps the first Undo in AppKit', async t => {
  const h = fixture(t);
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    if (command !== 'native_composer_sync' || !args.state.undo) return invoke(command, args);
    assert.equal(args.state.undo, 'undo');
    h.native(snapshot('deleted draft', 4));
    return { rev: 4, active: true, snapshot: { ...h.nativeSnapshot(), composing: false } };
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.emit('change', { ...snapshot('deleted draft', 2), composing: false });
  h.native(snapshot('', 3));
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  h.advance(2000);
  await h.flush();
  assert.deepEqual(h.hideArgs, [{}]);
  const key = new Event('keydown', { cancelable: true });
  Object.defineProperties(key, { key: { value: 'z' }, metaKey: { value: true }, target: { value: h.prompt } });
  h.doc.dispatchEvent(key);
  await h.flush();
  assert.equal(key.defaultPrevented, true);
  assert.equal(h.prompt.value, 'deleted draft');
});

test('a composer mutation drops the paused prompt when its textarea is replaced', async t => {
  const h = fixture(t);
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.advance(2000);
  await h.flush();
  assert.equal(control.active(), false);

  h.replacePrompt();
  h.doc.activeElement = h.doc.body;
  h.mutate();
  await h.flush();
  // Reinsert and focus without a focusin event, which would clear the pause itself.
  h.replacePrompt(h.prompt);
  h.mutate();
  await h.flush();
  assert.equal(control.active(), true);
});

for (const [key, direction] of [['Tab', 'next'], ['ShiftTab', 'previous']]) {
  test(`native ${key} hides the overlay and moves focus to the ${direction} available control`, async t => {
    const h = fixture(t);
    const stop = (overrides = {}) => ({
      tabIndex: 0, matches: () => false, closest: () => null, getClientRects: () => [rect],
      focus(options) {
        assert.equal(h.hides(), 1);
        assert.equal(options.focusVisible, true);
        h.doc.activeElement = this;
      },
      ...overrides,
    });
    const previous = stop(), next = stop();
    h.doc.querySelectorAll = () => [
      previous, stop({ tabIndex: -1 }), h.prompt, stop({ matches: () => true }),
      stop({ closest: () => ({}) }), stop({ getClientRects: () => [] }), next,
    ];
    h.prompt.value = 'draft';
    const control = await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.emit('action', { action: 'key', key, rev: h.sent.length });
    await h.flush();
    assert.deepEqual(h.hideArgs, [{ forwardTab: direction === 'next' ? 'forward' : 'backward' }]);
    assert.equal(h.doc.activeElement, direction === 'next' ? next : previous);
    assert.equal(control.active(), false);
    assert.equal(h.prompt.dataset.nativeInput, undefined);
    assert.equal(h.prompt.value, 'draft');
    assert.deepEqual(h.keys, []);
  });
}

test('a forwarded native Tab leaves focus navigation to WebKit', async t => {
  const h = fixture(t);
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (command !== 'native_composer_hide') return result;
    assert.equal(args.forwardTab, 'forward');
    return { ...result, tabForwarded: true };
  };
  h.doc.querySelectorAll = () => assert.fail('WebKit owns the tab order');
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.emit('action', { action: 'key', key: 'Tab', rev: 1 });
  await h.flush();
  assert.equal(h.hides(), 1);
  assert.deepEqual(h.keys, []);
});

test('rapid native Tab then Shift+Tab navigate in order while the first hide is pending', async t => {
  const h = fixture(t);
  const hidden = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (command === 'native_composer_hide' && args.forwardTab === 'forward') await hidden.promise;
    return result;
  };
  const focused = [];
  const next = {
    tabIndex: 0, matches: () => false, closest: () => null, getClientRects: () => [rect],
    focus(options) { focused.push(['next', options]); h.doc.activeElement = this; },
  };
  const focus = h.prompt.focus.bind(h.prompt);
  h.prompt.focus = options => { focused.push(['prompt', options]); focus(); };
  h.doc.querySelectorAll = () => [h.prompt, next];
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  const rev = h.nativeSnapshot().rev;
  h.emit('action', { action: 'key', key: 'Tab', rev });
  await h.flush();
  h.emit('action', { action: 'key', key: 'ShiftTab', rev });
  assert.deepEqual(h.hideArgs, [{ forwardTab: 'forward' }]);
  assert.deepEqual(focused, []);
  hidden.resolve();
  await h.flush();
  assert.deepEqual(h.hideArgs, [{ forwardTab: 'forward' }, { forwardTab: 'backward' }]);
  assert.deepEqual(focused, [['next', { focusVisible: true }], ['prompt', { focusVisible: true }]]);
  assert.equal(h.doc.activeElement, h.prompt);
});

test('native Tab still forwards while the activation reply is pending', async t => {
  const h = fixture(t);
  const activation = Promise.withResolvers();
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (command === 'native_composer_sync') await activation.promise;
    else return { ...result, tabForwarded: true };
    return result;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.emit('action', { action: 'key', key: 'ShiftTab', rev: 1 });
  activation.resolve();
  await h.flush();
  assert.deepEqual(h.hideArgs, [{ forwardTab: 'backward', activationId: h.sent[0].activationId }]);
});

for (const [key, popup, ctrlKey, shiftKey] of [
  ['Tab', true, false, false], ['CtrlTab', false, true, false], ['CtrlShiftTab', false, true, true],
]) {
  test(`native ${key} dispatches a Tab keydown to the prompt`, async t => {
    const h = fixture(t);
    let keydown;
    h.prompt.addEventListener('keydown', event => {
      keydown = event;
      if (popup) event.preventDefault();
    });
    const control = await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    h.prompt.popup = popup;
    h.emit('action', { action: 'key', key, rev: 1 });
    await h.flush();
    assert.deepEqual(h.keys, ['Tab']);
    assert.equal(keydown.target, h.prompt);
    assert.equal(keydown.bubbles, true);
    assert.equal(keydown.cancelable, true);
    if (ctrlKey) assert.deepEqual([keydown.code, keydown.ctrlKey, keydown.shiftKey], ['Tab', ctrlKey, shiftKey]);
    assert.equal(h.doc.activeElement, h.prompt);
    assert.equal(control.active(), !popup);
    assert.equal(h.hides(), Number(popup));
  });
}

test('native Tab advances focus when the picker closes without consuming the event', async t => {
  const h = fixture(t);
  h.prompt.addEventListener('keydown', () => { h.prompt.popup = false; });
  const next = {
    tabIndex: 0, matches: () => false, closest: () => null, getClientRects: () => [rect],
    focus() { h.doc.activeElement = this; },
  };
  h.doc.querySelectorAll = () => [h.prompt, next];
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.prompt.popup = true;
  h.emit('action', { action: 'key', key: 'Tab', rev: 1 });
  await h.flush();
  assert.deepEqual(h.keys, ['Tab']);
  assert.deepEqual(h.hideArgs, [{ forwardTab: 'forward' }]);
  assert.equal(h.doc.activeElement, next);
  assert.equal(control.active(), false);
});

test('surface-changing root attributes are observed and invalidate cached appearance', async t => {
  const h = fixture(t);
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.appearanceReads(), 1);
  const options = h.rootObserverOptions();
  assert.equal(options?.attributes, true);
  const expected = ['data-streaming', 'data-theme', 'data-solid-surfaces', 'data-idle-shed', 'data-costly-paint', 'data-vsix', 'data-native-material'];
  for (const attr of expected) assert.ok(options?.attributeFilter?.includes(attr), `missing ${attr} in root attributeFilter`);

  let reads = h.appearanceReads();
  for (const attr of ['data-solid-surfaces', 'data-idle-shed', 'data-costly-paint', 'data-vsix', 'data-native-material']) {
    h.mutate([{ target: h.doc.documentElement, attributeName: attr }]);
    await h.flush();
    assert.equal(h.appearanceReads(), ++reads, `${attr} invalidates cached appearance`);
  }
});

for (const reduced of [false, true]) {
  test(`the flat-look fade switches the native colour once, to the final fill${reduced ? ' at once under reduced motion' : ', when it ends'}`, async t => {
    const h = fixture(t);
    h.reducedMotion.matches = reduced;
    const computed = globalThis.getComputedStyle;
    let fill = 'rgb(255, 255, 255)';
    Object.defineProperty(globalThis, 'getComputedStyle', { configurable: true,
      value: (element, pseudo) => ({ ...computed(element, pseudo), backgroundColor: fill }) });
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    assert.ok(h.rootObserverOptions().attributeFilter.includes('data-flat-fade'));
    const root = h.doc.documentElement, colours = () => h.sent.slice(1).map(state => state.style.bg.join());
    // A stream starts: the root flips and flat-look-fade.ts marks the fade. The fill eases toward black (reduced
    // motion swaps it at once), and anything else that resamples during the fade must not catch it on the way.
    root.dataset.streaming = '';
    h.mutate([{ target: root, attributeName: 'data-streaming' }]);
    root.dataset.flatFade = 'in';
    h.mutate([{ target: root, attributeName: 'data-flat-fade' }]);
    fill = reduced ? 'rgb(0, 0, 0)' : 'rgb(128, 128, 128)';
    await h.flush();
    h.advance(150);
    h.win.dispatchEvent(new Event('resize'));
    await h.flush();
    assert.deepEqual(colours(), reduced ? ['0,0,0,1'] : []);
    delete root.dataset.flatFade;
    fill = 'rgb(0, 0, 0)';
    h.mutate([{ target: root, attributeName: 'data-flat-fade' }]);
    await h.flush();
    h.advance(1_000);
    await h.flush();
    assert.deepEqual(colours(), ['0,0,0,1']);
  });
}

for (const reduced of [false, true]) {
  test(`the native colour fades with the page: the final fill and the fade's duration go at its start${reduced ? ' (duration 0 under reduced motion)' : ''}`, async t => {
    const h = fixture(t);
    h.reducedMotion.matches = reduced;
    const computed = globalThis.getComputedStyle;
    let fill = 'rgb(255, 255, 255)', running = [];
    Object.defineProperty(globalThis, 'getComputedStyle', { configurable: true,
      value: (element, pseudo) => ({ ...computed(element, pseudo), backgroundColor: fill }) });
    // WebKit lists a running CSS transition with its end keyframe; here the composer surface is the faded one.
    h.prompt.getAnimations = () => [];
    h.box.getAnimations = () => running;
    await installNativeComposer(h.host, false, h.ipc);
    await h.flush();
    const root = h.doc.documentElement;
    const updates = () => h.sent.slice(1).map(state => [state.style.bg.join(), state.fadeMs ?? 0]);
    root.dataset.streaming = '';
    h.mutate([{ target: root, attributeName: 'data-streaming' }]);
    root.dataset.flatFade = 'in';
    h.mutate([{ target: root, attributeName: 'data-flat-fade' }]);
    if (reduced) fill = 'rgb(0, 0, 0)'; // CSS turns the fade off, so the fill swaps at once.
    else running = [{ transitionProperty: 'background-color', effect: { getKeyframes: () => [
      { offset: 0, backgroundColor: 'rgb(255, 255, 255)' }, { offset: 1, backgroundColor: 'rgb(0, 0, 0)' }] } }];
    await h.flush();
    assert.deepEqual(updates(), [['0,0,0,1', reduced ? 0 : FLAT_FADE_MS]]);
    // A resample mid-fade and the fade's end send nothing more.
    if (!reduced) fill = 'rgb(128, 128, 128)';
    h.advance(150);
    h.win.dispatchEvent(new Event('resize'));
    await h.flush();
    delete root.dataset.flatFade;
    running = [];
    fill = 'rgb(0, 0, 0)';
    h.mutate([{ target: root, attributeName: 'data-flat-fade' }]);
    await h.flush();
    assert.deepEqual(updates(), [['0,0,0,1', reduced ? 0 : FLAT_FADE_MS]]);
  });
}

for (const cls of ['.design-studio-full', '.design-studio-entering']) {
  test(`startNativeComposer yields when Design Studio full view (${cls}) is active`, async t => {
    const h = fixture(t);
    let fullView = false;
    const invokes = [];
    h.win.__TAURI_INTERNALS__.invoke = async command => {
      invokes.push(command);
      if (command === 'native_composer_sync') return { rev: 1, active: true };
      if (command === 'native_composer_hide') return { text: '', rev: 1, selectionStart: 0, selectionEnd: 0 };
      return null;
    };
    h.doc.querySelector = selector => {
      if (selector === '#prompt') return h.prompt;
      if (fullView && selector.includes(cls)) return {};
      return null;
    };
    await startNativeComposer(() => {}, async () => false, () => {}, { sessionId: 's1', drafts: new Map() }, { ownsThread: () => false }, new Set(), () => {});
    await h.flush();
    assert.ok(invokes.includes('native_composer_sync'), 'activates normally when Design Studio full view is closed');

    invokes.length = 0;
    fullView = true;
    h.mutate([{ target: h.doc.body, type: 'childList' }]);
    await h.flush();
    assert.ok(invokes.includes('native_composer_hide'), `yields native composer when ${cls} is present`);
  });
}

/** AppKit owns 'go go' at rev 2, mirrored. `hold` keeps the next text sync's reply in flight after AppKit handled it. */
async function goGo(t) {
  const h = fixture(t);
  h.prompt.value = 'go go';
  h.prompt.setSelectionRange(5, 5);
  const held = Promise.withResolvers();
  let hold = false;
  const invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => {
    const result = await invoke(command, args);
    if (hold && args.state?.text != null) { hold = false; await held.promise; }
    return result;
  };
  await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  h.native(snapshot('go go', 2));
  h.emit('change', { ...h.nativeSnapshot(), composing: false });
  assert.equal(h.prompt.value, 'go go');
  return Object.assign(h, { hold: () => { hold = true; }, release: held.resolve });
}

test('Return before the frame keeps a page edit the mirror has not sent to AppKit yet', async t => {
  const h = await goGo(t);
  pageAppend(h, ' file.txt');
  // AppKit takes ' now' and Return before the scheduled frame rebases the page edit; its change is still batched.
  h.native(snapshot('go go now', 3));
  h.emit('action', { action: 'submit', text: 'go go now', rev: 3 });
  assert.deepEqual(h.actions.filter(([action]) => action === 'submit'), [['submit', 'go go now file.txt']]);
  await h.flush();
  assert.equal(h.prompt.value, '');
  assert.equal(h.sent.at(-1).forceText, true);
  assert.equal(h.sent.at(-1).text, '');
});

for (const outcome of ['accepted', 'accepted with a late WebKit key', 'refused', 'refused with a late WebKit key']) {
  test(`coalesced Return while a page-edit rebase is in flight (${outcome}) sends every repeated word once`, async t => {
    const h = await goGo(t);
    const accepted = outcome.startsWith('accepted'), lateKey = outcome.includes('WebKit');
    if (lateKey) webKey(h, 'insertText', ' go');
    else {
      pageAppend(h, ' go');
      h.prompt.setSelectionRange(8, 8);
    }
    // AppKit can batch several edits before returning a refusal for the write made against rev 2.
    if (!accepted) h.native({ ...snapshot(lateKey ? 'go go!!' : 'go go go!', 4), mergeId: 0 });
    h.hold();
    await h.flush();
    const rebase = h.sent.findLast(state => state.text != null);
    assert.equal(rebase.baseRev, 2);
    assert.equal(rebase.text, 'go go go');
    if (accepted) {
      assert.equal(h.nativeSnapshot().text, 'go go go');
      assert.equal(h.nativeEventSnapshot().mergeId, rebase.mergeId);
      h.native({ ...snapshot('go go go go', 4), mergeId: h.nativeEventSnapshot().mergeId });
      if (lateKey) webKey(h, 'insertText', '!');
    }
    h.emit('change', { ...h.nativeEventSnapshot(), composing: false });
    h.emit('action', { action: 'submit', ...h.nativeEventSnapshot() });
    const expected = accepted && !lateKey ? 'go go go go'
      : !accepted && lateKey ? 'go go go!!' : 'go go go! go';
    assert.deepEqual(h.actions.filter(([action]) => action === 'submit'), [['submit', expected]]);
    h.release();
    await h.flush();
    await h.flush();
    assert.equal(h.prompt.value, '', 'no stale echo of the sent text');
    // Typing after Return survives.
    h.native(snapshot('next', h.nativeSnapshot().rev + 1));
    h.emit('change', { ...h.nativeSnapshot(), composing: false });
    await h.flush();
    assert.equal(h.prompt.value, 'next');
  });
}

for (const end of ['sync reply', 'blur']) {
  test(`a merge AppKit applies after Return cannot bring the sent draft back through ${end}`, async t => {
    const h = await goGo(t);
    const apply = Promise.withResolvers(), reply = Promise.withResolvers(), committed = Promise.withResolvers();
    const invoke = h.ipc.invoke;
    h.ipc.invoke = async (command, args) => {
      if (args.state?.text !== 'go go file.txt') return invoke(command, args);
      await apply.promise;
      const result = await invoke(command, args);
      committed.resolve();
      await reply.promise;
      return result;
    };
    pageAppend(h, ' file.txt');
    await h.flush();
    assert.equal(h.nativeSnapshot().text, 'go go');
    h.emit('action', { action: 'submit', ...h.nativeEventSnapshot() });
    assert.deepEqual(h.actions.filter(([action]) => action === 'submit'), [['submit', 'go go file.txt']]);
    assert.equal(h.prompt.value, '');

    apply.resolve();
    await committed.promise;
    const sent = h.nativeEventSnapshot();
    assert.equal(sent.text, 'go go file.txt');
    h.native({ ...snapshot(sent.text + 'next', sent.rev + 1), mergeId: sent.mergeId });
    if (end === 'blur') h.emit('blur', { ...h.nativeEventSnapshot(), reason: 'window' });
    else h.emit('change', { ...h.nativeEventSnapshot(), composing: false });
    reply.resolve();
    await h.flush();
    await h.flush();
    assert.equal(h.prompt.value, 'next');
    assert.equal(h.prompt.selectionStart, 4);
    if (end === 'sync reply') assert.equal(h.nativeSnapshot().text, 'next');
  });
}

/** An active editor whose next sync (a resize) is held until `reply` resolves it with AppKit's resignation. */
async function heldResize(t) {
  const h = fixture(t);
  h.prompt.value = 'hello';
  h.prompt.setSelectionRange(5, 5);
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.prompt.dataset.nativeInput, '1');
  const activationId = h.sent[0].activationId;
  assert.ok(activationId);
  const held = Promise.withResolvers(), invoke = h.ipc.invoke;
  let holding = true;
  h.ipc.invoke = (command, args) => {
    if (command !== 'native_composer_sync' || !holding) return invoke(command, args);
    holding = false;
    h.sent.push(args.state);
    return held.promise;
  };
  h.resize({ ...rect, width: 260 });
  await h.flush();
  assert.equal(h.sent.at(-1).rect.width, 260);
  // AppKit took ' world', then resigned before the update: it answers with its final text.
  const final = { ...snapshot('hello world', 7), composing: false };
  h.native(final);
  const inputs = () => h.actions.filter(([action, text]) => action === 'input' && text.includes('world'));
  return { h, control, final, inputs, activationId, reply: () => held.resolve({ rev: 7, active: false, snapshot: final }) };
}

for (const order of ['reply before blur', 'blur before reply']) {
  test(`final AppKit keys in an inactive sync reply reach the page once (${order})`, async t => {
    const { h, control, final, inputs, activationId, reply } = await heldResize(t);
    if (order === 'reply before blur') { reply(); await new Promise(setImmediate); }
    h.emit('blur', { ...final, activationId, reason: 'resign' });
    if (order === 'blur before reply') { reply(); await new Promise(setImmediate); }
    await h.flush();
    assert.equal(h.prompt.value, 'hello world');
    assert.equal(h.prompt.selectionStart, 11);
    assert.equal(inputs().length, 1);
    assert.equal(control.active(), false);
    assert.equal(h.hides(), 0);
  });
}

test('WebKit edits after an inactive reply stay, and a stale blur cannot detach the next activation', async t => {
  const { h, control, final, inputs, activationId, reply } = await heldResize(t);
  reply();
  await new Promise(setImmediate);
  await h.flush();
  assert.equal(h.prompt.value, 'hello world');
  h.prompt.value = 'hello world!';
  h.prompt.setSelectionRange(12, 12);
  h.promptEvent('input');
  // Hold the refocus activation so the stale blur lands while it is in flight.
  const refocus = Promise.withResolvers(), invoke = h.ipc.invoke;
  h.ipc.invoke = async (command, args) => { const result = await invoke(command, args); await refocus.promise; return result; };
  h.promptEvent('focusin', h.prompt, h.doc.body);
  await h.flush();
  assert.equal(control.active(), true);
  const nextActivationId = h.sent.at(-1).activationId;
  assert.ok(nextActivationId && nextActivationId !== activationId);
  h.emit('blur', { ...final, activationId, reason: 'resign' });
  assert.equal(control.active(), true);
  refocus.resolve();
  await new Promise(setImmediate);
  await h.flush();
  assert.equal(h.nativeSnapshot().text, 'hello world!');
  assert.equal(control.active(), true);
  assert.equal(h.prompt.value, 'hello world!');
  assert.equal(inputs().filter(([, text]) => text === 'hello world').length, 1);
  h.emit('blur', { ...h.nativeEventSnapshot(), activationId, reason: 'window' });
  assert.equal(control.active(), true, 'a delayed blur stays stale after the takeover reply');
});

for (const delivery of ['tagged before reply', 'tagged after reply', 'untagged after reply']) {
  test(`a genuine blur detaches a refocus at the same revision (${delivery})`, async t => {
    const { h, control, final, activationId, reply } = await heldResize(t);
    reply();
    await h.flush();
    assert.equal(control.active(), false);

    // A park can leave no old blur to deliver. Refocus without a text or selection change keeps the revision.
    const invoke = h.ipc.invoke, refocus = Promise.withResolvers();
    h.ipc.invoke = (command, args) => {
      if (!args.state?.activationId) return invoke(command, args);
      h.sent.push(args.state);
      return refocus.promise;
    };
    const completeRefocus = () => refocus.resolve({ rev: final.rev, active: true });
    if (delivery.endsWith('after reply')) completeRefocus();
    h.promptEvent('focusin', h.prompt, h.doc.body);
    await h.flush();
    assert.equal(control.active(), true);
    if (delivery.endsWith('after reply')) assert.equal(h.prompt.dataset.nativeInput, '1');
    const nextActivationId = h.sent.at(-1).activationId;
    assert.ok(nextActivationId && nextActivationId !== activationId);

    const tag = delivery.startsWith('tagged') ? { activationId: nextActivationId } : {};
    h.emit('blur', { ...final, ...tag, reason: 'resign' });
    completeRefocus();
    await h.flush();
    assert.equal(control.active(), false);
    assert.equal(h.prompt.dataset.nativeInput, undefined);
    assert.equal(h.prompt.value, 'hello world');
  });
}

for (const order of ['before', 'after']) {
  test(`a delayed window blur after an inactive reply allows refocus (window focus ${order} blur delivery)`, async t => {
    const { h, control, final, activationId, reply } = await heldResize(t);
    h.doc.hasFocus = () => false;
    reply();
    await h.flush();
    const focusWindow = () => {
      h.doc.hasFocus = () => true;
      h.win.dispatchEvent(new Event('focus'));
    };
    if (order === 'before') focusWindow();
    h.emit('blur', { ...final, activationId, reason: 'window' });
    if (order === 'after') {
      await h.flush();
      assert.equal(control.active(), false);
      focusWindow();
    }
    await h.flush();
    assert.equal(control.active(), true);
    assert.equal(h.prompt.value, 'hello world');
  });
}

test('a refused activation never replays the snapshot it carries', async t => {
  const h = fixture(t);
  h.prompt.value = 'draft';
  const invoke = h.ipc.invoke;
  let refused = false;
  h.ipc.invoke = async (command, args) => {
    if (command !== 'native_composer_sync' || refused) return invoke(command, args);
    refused = true;
    h.sent.push(args.state);
    return { rev: 9, active: false, snapshot: { ...snapshot('previous thread', 9), composing: false } };
  };
  const control = await installNativeComposer(h.host, false, h.ipc);
  await h.flush();
  assert.equal(h.prompt.value, 'draft');
  assert.ok(!h.actions.some(([, text]) => text?.includes('previous thread')));
  assert.equal(control.active(), false);
});
