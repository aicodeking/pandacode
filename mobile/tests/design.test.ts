/// <reference types="node" />
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';
import test from 'node:test';
import { runInNewContext } from 'node:vm';
import type { DesignComment, DesignComments, DesignList, DesignPreview, DesignPreviewPage } from '../src/connect/api/design.ts';
import { handlers as demoDesign } from '../src/demo/design.ts';
import type { DemoContext } from '../src/demo/index.ts';
import type { ConnectState } from '../src/store/index.ts';
import { artboardSubtitle, artboardTitle, commentAuthor, commentLabel, commentNumbers, commentSubtitle, draftWhere, isUnconfirmedPhonePin, isUnconfirmedPhoneReopen, MOVED_SINCE_COMMENT, onBoard, OUTSIDE_PREVIEW, pinPoint, resolvedHidden, setResolvedHidden, pinScrollOffset, tapToArtboard, threadOrder, UNCONFIRMED_PHONE_PIN, UNCONFIRMED_PHONE_REOPEN, pinnedComments } from '../src/ui/design/geometry.ts';
import { areaLabel, commentTarget, draftTarget, earlierReplies, elementAt, elementFor, friendlyTarget, liveAnchor, selectorKind, nextZoom, previewAspect, rememberAspect, rememberedAspect, replyAuthor, ZOOM_STEPS } from '../src/ui/design/target.ts';
import { threadsAfterWrite, withWritten } from '../src/ui/design/window.ts';
import * as commentWindow from '../src/ui/design/window.ts';

const NOW = new Date(2026, 10, 9, 14, 0).getTime();
// A 1024×2048 PNG rendered at 2 pixels per CSS pixel (a 512×1024 artboard), shown 256 points wide.
const SIZE = { width: 1024, height: 2048, scale: 2 };
const SHOWN = 256;

const comment = (extra: Partial<DesignComment> = {}): DesignComment => ({
  id: 'c', artboard: 'home.html', selector: 'body', bbox: { x: 92, y: 192, width: 16, height: 16 }, text: 'Hi', status: 'open', createdAt: 0, ...extra,
});

type LoadState<T> = { value?: T; loading?: boolean };

// Exercise the route's write gates in Node without loading React Native.
function writeControls(preview: LoadState<DesignPreview>, comments: LoadState<DesignComments>, ownTheme = true) {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const gates = source.match(/const activePreview = preview\.value;[\s\S]*?(?=  const staleAnchor)/)?.[0];
  assert.ok(gates, 'artboard write gates');
  return { ...runInNewContext(`${gates}\n({ canPin, canToggle, updateForPin, updateForStatus })`, {
    preview, comments, refreshed: undefined, ownWidth: true, ownTheme, canComment: true, canResolve: true, refreshing: false, statusError: '', draft: null,
    hasPinRevision: (value?: DesignPreview) => !!value?.checkoutId && !!value.renderRevision,
  }) };
}

const READY_PREVIEW: DesignPreview = { uri: 'data:image/png;base64,QUJD', scale: 1, checkoutId: 'checkout-1', renderRevision: 'render-1' };
const READY_COMMENTS: DesignComments = { comments: [comment()], truncated: false, checkout: 'checkout-1' };
const WRITABLE = { canPin: true, canToggle: true, updateForPin: false, updateForStatus: false };
const READ_ONLY = { ...WRITABLE, canPin: false, canToggle: false };

test('preview-only Retry and comment reloads both disable pinning and Resolve/Reopen', () => {
  const preview = { value: READY_PREVIEW };
  const comments = { value: READY_COMMENTS };
  assert.deepEqual(writeControls(preview, comments), WRITABLE);
  assert.deepEqual(writeControls({ loading: true }, comments), READ_ONLY, 'preview-only Retry after a failed first preview');
  assert.deepEqual(writeControls({ ...preview, loading: true }, comments), READ_ONLY, 'preview reload with an existing preview');
  assert.deepEqual(writeControls(preview, { ...comments, loading: true }), READ_ONLY, 'comments reload');
});

test('archived metadata from either host reply disables both writes and desktop update hints', async () => {
  // Stand in for Connect transport while exercising the actual API against paged host replies.
  const mocks: Record<string, string> = {
    '../client.ts': `export async function hostCall(_device, method, { sessionId, projectId, artboard, offset, afterIndex, limit, commentId, beforeReply, expectedCommentsModified }) {
      const archiveFlag = (source) => sessionId === source ? { archived: true } : sessionId === 'active' ? { archived: false } : {};
      if (method === 'design.list') return { artboards: [], open: {}, preview: true, ...archiveFlag('preview-archived') };
      if (method === 'design.comments') {
        if (projectId === 'paged') {
          (globalThis.__designCalls ??= []).push({ projectId,
            ...(artboard !== undefined ? { artboard } : {}), ...(afterIndex !== undefined ? { afterIndex } : {}),
            ...(limit !== undefined ? { limit } : {}), ...(commentId !== undefined ? { commentId } : {}),
            ...(beforeReply !== undefined ? { beforeReply } : {}),
            ...(expectedCommentsModified !== undefined ? { expectedCommentsModified } : {}) });
          const commentsModified = globalThis.__designRevision ?? 12;
          if (expectedCommentsModified !== undefined && expectedCommentsModified !== commentsModified) {
            throw new Error('Comments changed during download. Refresh comments.');
          }
          const threadPage = { commentsModified, hasMore: false, nextAfterIndex: null, truncated: true };
          if (commentId && beforeReply === 0) return { ...threadPage, comments: ${JSON.stringify([
            comment({ id: 'c1', index: 8, repliesTruncated: true, replyCount: 3, replyOffset: 0, nextBeforeReply: null }),
          ])} };
          if (commentId && beforeReply === 1) return { ...threadPage, comments: ${JSON.stringify([
            comment({ id: 'c1', index: 8, replies: [{ id: 'r0', author: 'agent', text: 'First', createdAt: 1 }], repliesTruncated: true, replyCount: 3, replyOffset: 0, nextBeforeReply: null }),
          ])} };
          if (commentId && beforeReply === 2) return { ...threadPage, comments: ${JSON.stringify([
            comment({ id: 'c1', index: 8, replies: [{ id: 'r1', author: 'user', text: 'Middle', createdAt: 2 }], repliesTruncated: true, replyCount: 3, replyOffset: 1, nextBeforeReply: 1 }),
          ])} };
          if (commentId) throw new Error('That comment is gone. Pull to refresh.');
          if (afterIndex === 2) return { commentsModified, hasMore: true, nextAfterIndex: 0, truncated: true, comments: ${JSON.stringify([comment({ id: 'c3', index: 0 })])} };
          if (afterIndex === 0) return { commentsModified, hasMore: false, nextAfterIndex: null, truncated: false, comments: ${JSON.stringify([comment({ id: 'c4', index: 6 })])} };
          if (afterIndex !== undefined) throw new Error('That comment cursor is no longer available. Refresh comments.');
          return { commentsModified, hasMore: true, nextAfterIndex: 2, truncated: true, comments: ${JSON.stringify([
            comment({ id: 'c1', index: 8, replies: [{ id: 'r2', author: 'user', text: 'Latest', createdAt: 3 }], repliesTruncated: true, replyCount: 3, replyOffset: 2, nextBeforeReply: 2 }),
            comment({ id: 'c2', index: 2 }),
          ])} };
        }
        if (sessionId === 'scoped' || projectId === 'scoped') {
          // Other boards exhaust the unfiltered response before this board's comments fit.
          const comments = artboard === 'home.html' ? ${JSON.stringify([comment({ index: 39 })])} : [];
          return { comments, truncated: true, checkout: 'checkout-1', commentsModified: 12 };
        }
        return { ...${JSON.stringify(READY_COMMENTS)}, truncated: undefined, ...archiveFlag('comments-archived') };
      }
      if (method !== 'design.preview') throw new Error('Unexpected host call: ' + method);
      if (sessionId?.startsWith('map-')) {
        const flags = { 'map-truncated': true, 'map-complete': false, 'map-invalid': 'true' };
        return offset === 0
          ? { mime: 'image/png', data: 'QUJD', total: 8, offset, done: false, elementsTruncated: flags[sessionId],
            elements: [{ tag: 'h2', label: 'Plans', id: 'plans', classes: ['title'], bbox: { x: 40, y: 700, width: 400, height: 48 } }] }
          : { mime: 'image/png', data: 'REVG', total: 8, offset, done: true, elementsTruncated: true };
      }
      return offset === 0
        ? { mime: 'image/png', data: 'QUJD', total: 8, offset, done: false, checkoutId: 'checkout-1', renderRevision: 'render-1', ...archiveFlag('preview-archived') }
        : { mime: 'image/png', data: 'REVG', total: 8, offset, done: true };
    }`,
    '../rpc.ts': 'export const registerMethods = names => names;',
  };
  const hooks = registerHooks({
    resolve(specifier, context, nextResolve) {
      const stub = context.parentURL?.endsWith('/src/connect/api/design.ts') ? mocks[specifier] : undefined;
      return stub ? { url: `data:text/javascript,${encodeURIComponent(stub)}`, shortCircuit: true } : nextResolve(specifier, context);
    },
  });
  try {
    const { listComments, listDesigns, previewArtboard } = await import('../src/connect/api/design.ts');
    for (const [sessionId, previewArchived, commentsArchived, controls] of [
      ['preview-archived', true, undefined, READ_ONLY],
      ['comments-archived', undefined, true, READ_ONLY],
      ['active', false, false, WRITABLE],
      ['legacy', undefined, undefined, WRITABLE],
    ] as const) {
      const target = { sessionId };
      const preview = await previewArtboard('studio', target, 'home.html');
      const comments = await listComments('studio', target, 'home.html');
      assert.equal(preview.archived, previewArchived);
      assert.equal(comments.archived, commentsArchived);
      assert.equal(comments.truncated, false, 'older hosts can omit the flag');
      assert.equal((await listDesigns('studio', target)).archived, previewArchived);
      assert.deepEqual(writeControls({ value: preview }, { value: comments }), controls, sessionId);
      if (previewArchived || commentsArchived) {
        assert.deepEqual(writeControls(
          { value: { ...preview, renderRevision: undefined } },
          { value: { ...comments, checkout: undefined } },
        ), READ_ONLY, 'archived replies without write revisions');
      }
    }
  } finally {
    hooks.deregister();
  }
});

test('preview hit-map truncation is preserved from page zero as a boolean only', async () => {
  const { previewArtboard } = await import('../src/connect/api/design.ts');
  for (const [sessionId, expected] of [['map-truncated', true], ['map-complete', false], ['map-legacy', undefined], ['map-invalid', undefined]] as const) {
    const preview = await previewArtboard('studio', { sessionId }, 'home.html');
    assert.equal(preview.elementsTruncated, expected, sessionId);
    assert.equal(preview.elements?.length, 1, 'truncation does not drop the returned targets');
  }
});

test('truncated hit maps keep saved anchors and a neutral hint even with a lone match', () => {
  const target = { tag: 'h2', label: 'Plans', id: 'plans', classes: ['title'], bbox: { x: 40, y: 700, width: 400, height: 48 } };
  for (const selector of ['h2', '.title', '#plans', 'h2.title']) {
    for (const bbox of [comment().bbox, target.bbox]) {
      const pin = comment({ selector, bbox, origin: 'desktop' });
      const anchor = liveAnchor(pin, [target], true);
      assert.deepEqual(anchor, { bbox, moved: false, unverified: true }, selector);
      assert.equal(commentSubtitle(pin, commentTarget(pin, [target], anchor), false, anchor.moved, anchor.unverified),
        `You · Anchor not verified on phone · ${selector === 'h2' || selector === 'h2.title' ? 'heading' : 'element'}`);
    }
  }
  assert.deepEqual(liveAnchor(comment(), [target], true), { bbox: comment().bbox, moved: false }, 'page pins need no map');
  const pin = comment({ selector: 'h2' });
  assert.equal(liveAnchor(pin, [target], false).target, target, 'a complete map still resolves a sole match');
  assert.equal(liveAnchor(pin, [target]).target, target, 'older callers retain their behavior');
});

test('segmented options expose disabled and busy states and prevent activation while unavailable', async () => {
  const { default: ts } = await import('typescript');
  const source = readFileSync(new URL('../src/ui/ds/Segmented.tsx', import.meta.url), 'utf8');
  const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } });
  const jsx = (type: unknown, props: unknown) => ({ type, props });
  const shared = (value: unknown) => ({ get: () => value, set: (next: unknown) => { value = next; } });
  const picks: string[] = [], haptics: string[] = [];
  const modules: Record<string, unknown> = {
    'react/jsx-runtime': { jsx, jsxs: jsx },
    react: { useEffect: () => {} },
    'react-native': { View: 'View', Text: 'Text', StyleSheet: { create: (styles: unknown) => styles } },
    'react-native-reanimated': { default: { View: 'Animated.View' }, useSharedValue: shared, useAnimatedStyle: (style: () => unknown) => style(), withSpring: (value: unknown) => value },
    '../theme.ts': { useColors: () => ({}) }, '../Icon.tsx': { Icon: 'Icon' }, './PressScale.tsx': { PressScale: 'PressScale' },
    './motion.ts': { haptic: (kind: string) => haptics.push(kind), springs: {} },
    './type.ts': { type: {}, geometry: { controlRadius: 8 } },
  };
  for (const [disabled, busy] of [[undefined, undefined], [true, false], [false, true], [true, true]] as const) {
    picks.length = haptics.length = 0;
    const states = JSON.parse(runInNewContext(`${outputText}
      const tree = exports.Segmented({ options: [{ value: 'a', label: 'A' }, { value: 'b', label: 'B' }], value: 'a',
        onChange, accessibilityLabel: 'View', disabled, busy });
      const radios = tree.props.children.props.children[1];
      radios[1].props.onPress();
      JSON.stringify(radios.map(radio => ({ disabled: radio.props.disabled, ...radio.props.accessibilityState })));`, {
      exports: {}, require: (name: string) => { assert.ok(name in modules, name); return modules[name]; },
      disabled, busy, onChange: (value: string) => picks.push(value),
    }));
    const unavailable = !!(disabled || busy);
    assert.deepEqual(states, [true, false].map(checked => ({ disabled: unavailable, checked, busy: !!busy })));
    assert.deepEqual(picks, unavailable ? [] : ['b']);
    assert.deepEqual(haptics, unavailable ? [] : ['selection']);
  }
  const route = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  for (const caption of ['Theme', 'Width']) {
    assert.match(route, new RegExp(`viewSwitch\\('${caption}', <Segmented[^>]*disabled=\\{switching\\}[^>]*busy=\\{switching\\}`));
  }
});

test('Connect requests just the displayed artboard and preserves truncation and checkout-wide pin numbers', async () => {
  const { listComments } = await import('../src/connect/api/design.ts');
  for (const target of [{ sessionId: 'scoped' }, { projectId: 'scoped' }]) {
    const result = await listComments('studio', target, 'home.html');
    assert.deepEqual(threadOrder(result.comments, 'home.html').map(c => c.number), [40]);
    assert.equal(result.truncated, true);
    assert.equal(result.hasMore, undefined, 'a legacy truncation flag is ambiguous');
    assert.equal(result.nextAfterIndex, undefined, 'there is no cursor to continue from');
    assert.equal(result.checkout, 'checkout-1');
    assert.equal(result.commentsModified, 12);
  }
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /listComments\(device, t, name\)/);
  assert.match(source, /!commentsCorrupt && !commentsTruncated && <Text[^>]*>\{canPin \? 'No comments yet/);
  assert.match(source, /<Banner visible=\{commentsTruncated\}[^>]*title="Some comments not shown"/);
});

test('a tap maps to the artboard’s CSS pixels and stays on it', () => {
  assert.deepEqual(tapToArtboard({ x: 50, y: 100 }, SIZE, SHOWN), { x: 100, y: 200 });
  assert.deepEqual(tapToArtboard({ x: 0, y: 0 }, SIZE, SHOWN), { x: 0, y: 0 });
  assert.deepEqual(tapToArtboard({ x: -5, y: 9999 }, SIZE, SHOWN), { x: 0, y: 1024 });
  assert.deepEqual(tapToArtboard({ x: 300, y: 10 }, SIZE, SHOWN), { x: 512, y: 20 });
  // Zoomed to twice the width, the same spot on the artboard is twice as far in.
  assert.deepEqual(tapToArtboard({ x: 100, y: 200 }, SIZE, SHOWN * 2), { x: 100, y: 200 });
  for (const bad of [0, -1, NaN]) assert.deepEqual(tapToArtboard({ x: 5, y: 5 }, SIZE, bad), { x: 0, y: 0 });
  assert.deepEqual(tapToArtboard({ x: 5, y: 5 }, { ...SIZE, scale: 0 }, SHOWN), { x: 0, y: 0 });
});

test('VoiceOver opens element choices and keeps a separate centre fallback', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const constants = source.match(/const PIN_CENTER_ACTION = [\s\S]*?const PIN_ACTIONS = .*\n/)?.[0];
  const handlers = source.match(/  const pinAtCenter = [\s\S]*?\n  };\n/)?.[0];
  assert.ok(constants && handlers, 'preview pin actions');
  assert.match(source, /accessibilityActions=\{canPin && !saving \? PIN_ACTIONS : undefined\} onAccessibilityAction=\{onPinAction\}/);
  const taps: { x: number; y: number }[] = [];
  let opened = 0;
  const run = (drawnWidth: number, drawnHeight: number) => runInNewContext(
    `${constants}${handlers.replace(/: AccessibilityActionEvent/, '')}\n({ PIN_ACTIONS, onPinAction })`,
    { drawnWidth, drawnHeight, tap: (at: { x: number; y: number }) => taps.push({ ...at }), openElementPicker: () => { opened++; } },
  ) as { PIN_ACTIONS: { name: string; label: string }[]; onPinAction: (e: { nativeEvent: { actionName: string } }) => void };
  const { PIN_ACTIONS, onPinAction } = run(SHOWN, SHOWN * 2);
  assert.deepEqual([...PIN_ACTIONS.map(a => a.name)], ['activate', 'pickElement', 'pinCenter']);
  assert.equal(PIN_ACTIONS[0].label, 'Choose element to comment on');
  onPinAction({ nativeEvent: { actionName: 'activate' } });
  onPinAction({ nativeEvent: { actionName: 'pickElement' } });
  onPinAction({ nativeEvent: { actionName: 'pinCenter' } });
  onPinAction({ nativeEvent: { actionName: 'escape' } });
  assert.equal(opened, 2);
  assert.deepEqual(taps, [{ x: 128, y: 256 }]);
  assert.deepEqual(tapToArtboard(taps[0], SIZE, SHOWN), { x: 256, y: 512 });
  run(SHOWN * 2, SHOWN * 4).onPinAction({ nativeEvent: { actionName: 'pinCenter' } });
  assert.deepEqual(tapToArtboard(taps[1], SIZE, SHOWN * 2), { x: 256, y: 512 });
});

test('element picker targets are labelled, deduplicated, complete and retain the chosen selector fields', async () => {
  const { elementPinTargets } = await import('../src/ui/design/target.ts');
  const button = { tag: 'button', label: '  Start   free ', id: 'start', classes: ['cta', 'primary'], bbox: { x: 80, y: 140, width: 100, height: 40 } };
  const repeated = { ...button, id: 'start-footer', bbox: { ...button.bbox, y: 700 } };
  const targets = elementPinTargets([button, { ...button }, repeated, { tag: 'section', label: '', id: 'intro', bbox: button.bbox }]);
  assert.equal(targets.length, 3, 'duplicate map entries appear once, distinct elements remain selectable');
  assert.equal(new Set(targets.map(t => t.label)).size, 3, 'repeated labels are distinguishable');
  assert.match(targets[0].label, /Start free/);
  assert.match(targets[2].label, /section.*intro/);
  assert.deepEqual(targets[0].at, { x: 130, y: 160 });
  assert.deepEqual(targets[0].element, button, 'id, classes and box stay with the chosen target');
  assert.deepEqual(elementPinTargets(undefined), []);
  assert.equal(elementPinTargets(Array.from({ length: 2000 }, (_, i) => ({ ...button, id: `b${i}` }))).length, 2000, 'later elements remain reachable');
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /<Modal visible=\{elementPicker[^\n]*animationType=\{reduceMotion \? 'none' : 'slide'\}/);
  assert.match(source, /elementTargets\.map/);
  assert.match(source, /target: chosen\.element/);
  assert.match(source, /at: chosen\.at/);
  assert.match(source, /draft\.target/);
  assert.match(source, /onAccessibilityTap=\{openElementPicker\}/);
  const choose = source.match(/const chooseElement = \(chosen: ReturnType<typeof elementPinTargets>\[number\]\) => \{[\s\S]*?\n  \};/)?.[0];
  assert.ok(choose, 'the route starts the selected element pin');
  const revision = { checkoutId: 'checkout', modified: 4, renderRevision: 'render' };
  type PickerDraft = { at: { x: number; y: number }; target: typeof button; expected: typeof revision };
  let draft: PickerDraft | undefined;
  let closed = 0;
  const chooseAt = (allowed: boolean, saving: boolean) => runInNewContext(
    `${choose.replace('chosen: ReturnType<typeof elementPinTargets>[number]', 'chosen')}\nchooseElement(chosen)`,
    { chosen: targets[0], pinPreview: revision, canPin: allowed, saving, haptic: () => {},
      closeElementPicker: () => { closed++; }, setSelection: () => {}, setError: () => {},
      setDraft: (value: typeof draft) => { draft = value; } },
  );
  chooseAt(false, false);
  chooseAt(true, true);
  assert.equal(draft, undefined, 'permission and saving guards apply to picker pins too');
  chooseAt(true, false);
  const created = draft as PickerDraft | undefined;
  assert.ok(created);
  assert.equal(created.at, targets[0].at, 'CSS-pixel centre is independent of displayed zoom');
  assert.equal(created.target, button, 'chosen selector fields survive in the draft');
  assert.deepEqual(JSON.parse(JSON.stringify(created.expected)), revision);
  assert.equal(closed, 1);

});

test('element picker searches all deduplicated targets and pages through later elements', async () => {
  const { elementPinTargets, elementPinPage, ELEMENT_PIN_PAGE_SIZE } = await import('../src/ui/design/target.ts');
  const elements = Array.from({ length: 225 }, (_, i) => ({
    tag: i === 119 ? 'button' : 'div', label: i === 119 ? 'Save checkout' : `Item ${i + 1}`,
    id: `target-${i + 1}`, bbox: { x: 20, y: i * 30, width: 100, height: 20 },
  }));
  const targets = elementPinTargets([...elements, { ...elements[119] }]);
  const first = elementPinPage(targets);
  assert.equal(first.targets.length, ELEMENT_PIN_PAGE_SIZE);
  assert.equal(first.total, 225, 'dedupe happens before paging and counting');
  assert.equal(first.hasMore, true);
  assert.equal(first.summary, '225 elements. Showing 100.');
  const second = elementPinPage(targets, '', ELEMENT_PIN_PAGE_SIZE * 2);
  assert.equal(second.targets[119].element.id, 'target-120');
  assert.equal(second.targets.length, 200);
  const last = elementPinPage(targets, '', ELEMENT_PIN_PAGE_SIZE * 3);
  assert.equal(last.targets.length, 225);
  assert.equal(last.hasMore, false);
  for (const query of [' SAVE checkout ', 'BUTTON', 'target-120']) {
    const found = elementPinPage(targets, query);
    assert.equal(found.total, 1);
    assert.equal(found.targets[0].element.id, 'target-120');
    assert.equal(found.hasMore, false);
    assert.equal(found.summary, '1 element. Showing 1.');
  }
  assert.equal(elementPinPage(targets, 'missing').summary, '0 elements. Showing 0.');
  const long = elementPinTargets([{ ...elements[119], label: 'A'.repeat(80) + ' checkout' }]);
  assert.equal(elementPinPage(long, 'checkout').total, 1, 'search uses the full label, not its spoken abbreviation');
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /accessibilityLabel="Search elements"/);
  assert.match(source, /label="Show more"/);
  assert.match(source, /AccessibilityInfo\.announceForAccessibility\(elementPage\.summary\)/);
  assert.match(source, /setElementQuery\(value\); setElementLimit\(ELEMENT_PIN_PAGE_SIZE\)/, 'search restarts at the first page');
});

test('saved phone point pins stay at the draft centre while element pins keep desktop anchors', () => {
  const at = tapToArtboard({ x: 80, y: 100 }, SIZE, SHOWN);
  const box = { x: at.x - 12, y: at.y - 12, width: 24, height: 24 };
  const phone = comment({ connectAccess: 'control', bbox: box });
  for (const width of [SHOWN, SHOWN * 2, SHOWN * 3]) {
    const draft = pinPoint({ ...at, width: 0, height: 0 }, SIZE, width, 22);
    assert.deepEqual(pinPoint(box, SIZE, width, 22, phone), draft);
    assert.deepEqual(pinPoint(box, SIZE, width, 22, { ...phone, connectAccess: 'full' }), draft);
    assert.deepEqual(pinPoint(box, SIZE, width, 22, { ...phone, selector: '#save' }), pinPoint(box, SIZE, width, 22));
    assert.deepEqual(pinPoint(box, SIZE, width, 22, comment({ bbox: box, origin: 'desktop' })), pinPoint(box, SIZE, width, 22));
  }
  const otherBox = { ...box, width: 120 };
  assert.deepEqual(pinPoint(otherBox, SIZE, SHOWN, 22, phone), pinPoint(otherBox, SIZE, SHOWN, 22));
  assert.equal(pinPoint({ ...box, y: 5000 }, SIZE, SHOWN, 22, phone), null);
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /pinPoint\(anchors\.get\(c\.id\)\?\.bbox \?\? c\.bbox, size, drawnWidth, PIN_TARGET \/ 2 \/ pinchZoom, c\)/);
});

test('a comment’s pin sits at its box’s top-left, as on desktop, and only on the shown preview', () => {
  assert.deepEqual(pinPoint(comment().bbox, SIZE, SHOWN), { x: 46, y: 96 });
  assert.deepEqual(pinPoint(comment().bbox, SIZE, SHOWN * 2), { x: 92, y: 192 });
  // A box that starts off the board but reaches onto it pins at the board's edge, the disc kept inside.
  assert.deepEqual(pinPoint({ x: -10, y: 0, width: 40, height: 10 }, SIZE, SHOWN), { x: 0, y: 0 });
  assert.deepEqual(pinPoint({ x: -10, y: 0, width: 40, height: 10 }, SIZE, SHOWN, 11), { x: 11, y: 11 });
  assert.deepEqual(pinPoint({ x: 500, y: 1020, width: 40, height: 40 }, SIZE, SHOWN, 11), { x: 245, y: 501 });
  // The preview only shows the top of a tall artboard.
  assert.equal(pinPoint({ x: 10, y: 5000, width: 10, height: 10 }, SIZE, SHOWN), null);
  assert.equal(pinPoint({ x: -50, y: 10, width: 10, height: 10 }, SIZE, SHOWN), null);
  assert.equal(pinPoint(comment().bbox, SIZE, 0), null);
  // A tap round-trips to the same pin.
  const at = tapToArtboard({ x: 80, y: 40 }, SIZE, SHOWN);
  assert.deepEqual(pinPoint({ x: at.x, y: at.y, width: 0, height: 0 }, SIZE, SHOWN), { x: 80, y: 40 });
});

test('the thread lists one artboard, open first then oldest, with desktop’s stable thread-wide numbers', () => {
  // The host lists newest first; desktop numbers every comment, open or resolved, across every board in file (append) order.
  const list = [
    comment({ id: 'b', createdAt: 3 }),
    comment({ id: 'a', createdAt: 2 }),
    comment({ id: 'r', status: 'resolved', createdAt: 1 }),
    comment({ id: 'x', artboard: 'about.html', createdAt: 0 }),
  ];
  const before = JSON.stringify(list);
  assert.deepEqual([...commentNumbers(list)], [['x', 1], ['r', 2], ['a', 3], ['b', 4]]);
  assert.deepEqual(threadOrder(list, 'home.html').map(c => [c.id, c.number]), [['a', 3], ['b', 4], ['r', 2]]);
  assert.deepEqual(threadOrder(list, 'about.html').map(c => [c.id, c.number]), [['x', 1]]);
  // Resolving or reopening a comment never renumbers the others.
  const resolved = list.map(c => (c.id === 'a' ? { ...c, status: 'resolved' as const } : c));
  assert.deepEqual([...commentNumbers(resolved)], [...commentNumbers(list)]);
  assert.equal(JSON.stringify(list), before, 'threadOrder leaves its input alone');
  assert.deepEqual(threadOrder(list, 'none.html'), []);
});

test('titles, subtitles and where a pin is read plainly', () => {
  assert.equal(artboardTitle('home.html'), 'home');
  assert.equal(artboardTitle('home.html.bak'), 'home.html.bak');
  assert.equal(artboardSubtitle(2, NOW - 2 * 60_000, NOW), 'Edited 2 min ago · 2 open');
  assert.equal(artboardSubtitle(0, NOW - 3 * 3_600_000, NOW), 'Edited 3 h ago');
  assert.equal(artboardSubtitle(0, NOW - 10_000, NOW), 'Edited just now');
  // Hosts that don't send editedAt (their `modified` is a revision, not a time) show the open count alone.
  assert.equal(artboardSubtitle(1, undefined, NOW), '1 open');
  assert.equal(artboardSubtitle(0, undefined, NOW), 'No open comments');
  assert.equal(artboardSubtitle(0, Number.NaN, NOW), 'No open comments');
  assert.equal(commentLabel({ number: 2, text: 'Hi' }), 'Comment 2: Hi');
  assert.equal(commentLabel({ number: 3, text: 'Hi', status: 'resolved' }), 'Comment 3, resolved: Hi');
});

test('a phone pin below Full access reads as unconfirmed in the list, as on desktop', () => {
  assert.equal(UNCONFIRMED_PHONE_PIN, 'From phone · unconfirmed');
  for (const access of ['view', 'control'] as const) {
    assert.equal(isUnconfirmedPhonePin({ connectAccess: access }), true, access);
    assert.equal(commentSubtitle({ ...comment({ note: 'Fixed' }), connectAccess: access }, 'Page'), 'From phone · unconfirmed · Page');
  }
  // Full access phone pins read as Phone; computer comments name their origin, and origin-less ones came from the file.
  assert.equal(isUnconfirmedPhonePin({ connectAccess: 'full' }), false);
  assert.equal(isUnconfirmedPhonePin({}), false);
  assert.equal(commentSubtitle({ ...comment(), connectAccess: 'full' }, 'Page'), 'Phone · Page');
  assert.equal(commentSubtitle(comment({ origin: 'desktop' }), 'Page'), 'You · Page');
  assert.equal(commentSubtitle(comment({ origin: 'agent' }), 'Page'), 'Agent · Page');
  assert.equal(commentSubtitle(comment({ selector: 'nav', note: 'Done' }), commentTarget(comment({ selector: 'nav' }))), 'From file · navigation');
  assert.equal(commentAuthor({ connectAccess: 'view' }), '', 'the unconfirmed label stands in for the author');
  assert.equal(commentSubtitle(comment({ origin: 'agent' }), 'Page', true), `Agent · ${OUTSIDE_PREVIEW} · Page`);
  assert.equal(OUTSIDE_PREVIEW, 'Outside preview');
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /subtitle=\{commentSubtitle\(c, commentTarget\(c, targetElements, anchors\.get\(c\.id\)\), showPins && !pinAt\(c\), anchors\.get\(c\.id\)\?\.moved === true, anchors\.get\(c\.id\)\?\.unverified === true\)\}/, 'the comment list uses the labelled subtitle, naming the target and marking comments off the preview or moved');
});

test('an open comment a phone below Full access reopened reads as unconfirmed, beside the pin label', () => {
  assert.equal(UNCONFIRMED_PHONE_REOPEN, 'Reopened from phone · unconfirmed');
  for (const access of ['view', 'control'] as const) {
    assert.equal(isUnconfirmedPhoneReopen({ status: 'open', statusConnectAccess: access }), true, access);
    assert.equal(commentSubtitle({ ...comment({ status: 'open', origin: 'desktop' }), statusConnectAccess: access }, 'Page'), 'You · Reopened from phone · unconfirmed · Page');
    assert.equal(
      commentSubtitle({ ...comment({ status: 'open', note: 'Fixed' }), connectAccess: access, statusConnectAccess: access }, 'Page'),
      'From phone · unconfirmed · Reopened from phone · unconfirmed · Page',
    );
  }
  // Full access, a resolved comment, and no status provenance carry no reopen label.
  assert.equal(isUnconfirmedPhoneReopen({ status: 'open', statusConnectAccess: 'full' }), false);
  assert.equal(isUnconfirmedPhoneReopen({ status: 'resolved', statusConnectAccess: 'view' }), false);
  assert.equal(isUnconfirmedPhoneReopen({ status: 'open' }), false);
  assert.equal(commentSubtitle({ ...comment({ status: 'resolved', origin: 'agent' }), statusConnectAccess: 'control' }, 'Page'), 'Agent · Page');
});

test('the pin composer is titled New comment, naming the spot with exact coordinates only in the hint', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /<CardTitled title=\{staleAnchor \? 'Artboard updated' : 'New comment'\}>/);
  assert.doesNotMatch(source, /New comment at/);
  assert.match(source, /accessibilityHint=\{`Pinned at \$\{draftWhere\(draft\.at\)\}`\} style=\{\[type\.caption, styles\.hint, \{ color: colors\.muted \}\]\}>\{draftLabel\}<\/Text>/);
  assert.match(source, /draftTarget\(draft\.at, [^\n]*activePreview\?\.elements\)/);
  assert.equal(draftWhere({ x: 640, y: 233 }), 'x 640, y 233');
});

test('the composer names the element under a pin like desktop, else the page area', () => {
  const page = { width: 1280, height: 900 };
  const elements = [
    { tag: 'main', label: '', bbox: { x: 0, y: 0, width: 1280, height: 900 } },
    { tag: 'h1', label: '  Ship   faster ', bbox: { x: 600, y: 400, width: 200, height: 80 } },
    { tag: 'div', label: '.intro', bbox: { x: 0, y: 600, width: 400, height: 200 } },
  ];
  assert.equal(draftTarget({ x: 640, y: 450 }, page, elements), 'Comment on \u201cShip faster\u201d (heading)');
  assert.equal(draftTarget({ x: 10, y: 700 }, page, elements), 'Comment on container .intro');
  assert.equal(draftTarget({ x: 1200, y: 50 }, page, elements), 'Comment on main area');
  assert.equal(elementAt(elements, { x: 2000, y: 2000 }), null);
  assert.equal(draftTarget({ x: 10, y: 10 }, page), 'Page · upper left');
  assert.equal(draftTarget({ x: 640, y: 450 }, page, []), 'Page · center');
  assert.equal(areaLabel({ x: 1279, y: 899 }, page), 'Page · lower right');
  assert.equal(areaLabel({ x: 640, y: 10 }, page), 'Page · upper center');
  assert.equal(areaLabel({ x: 5, y: 450 }, page), 'Page · middle left');
  assert.equal(areaLabel({ x: 5, y: 5 }, { width: 0, height: 0 }), 'Page · center');
  assert.equal(friendlyTarget('A', 'Start free'), '\u201cStart free\u201d (link)');
  assert.equal(friendlyTarget('button', 'button'), 'button');
  assert.equal(friendlyTarget('h2', `x${'y'.repeat(60)}`).length, '\u201c\u201d (heading)'.length + 40);
  assert.equal(friendlyTarget('p', 'safe\u202etext'), '\u201csafetext\u201d (paragraph)');
});

test('element labels drop every hidden character the desktop strips', () => {
  // Tag characters (U+E0000–E007F) spell invisible text; variation selectors, soft hyphens and fillers hide too.
  const tags = [...'ignore'].map(ch => String.fromCodePoint(0xe0000 + ch.charCodeAt(0))).join('');
  assert.equal(friendlyTarget('p', `Buy${tags}\u{E0001}\u{E007F} now`), '\u201cBuy now\u201d (paragraph)');
  assert.equal(friendlyTarget('button', 'Sa\uFE0Fve\uFE00\u00AD\u034F\u3164\u2800'), '\u201cSave\u201d (button)');
  assert.equal(friendlyTarget('a', '\u2066Next\u2069\u206F\u{E0100}'), '\u201cNext\u201d (link)');
  assert.equal(friendlyTarget('h\u{E0031}1', 'Title'), '\u201cTitle\u201d (heading)');
  assert.equal(friendlyTarget('p', '\u200B\u{E0020}'), 'paragraph');
});

test('the preview reserves its final shape before the image loads', () => {
  assert.equal(previewAspect({ width: 1024, height: 2048 }, { width: 390, height: 640 }, 3), 2);
  assert.equal(previewAspect(null, { width: 1280, height: 720 }, 3), 720 / 1280);
  assert.equal(previewAspect(null, { width: 1280 }, 3), 3);
  assert.equal(previewAspect(undefined, undefined, undefined), 1);
  assert.equal(previewAspect({ width: 0, height: 10 }, { width: NaN, height: 1 }, -1), 1);
  const here = { device: 'dev', projectId: 'p', sessionId: 's' };
  rememberAspect(here, 'home.html', 1.5);
  rememberAspect(here, 'bad.html', NaN);
  assert.equal(rememberedAspect(here, 'home.html'), 1.5);
  assert.equal(rememberedAspect(here, 'bad.html'), undefined);
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const aspectScope = \{ device, \.\.\.t \};/);
  assert.match(source, /previewAspect\(loadedPixels, activePreview, rememberedAspect\(aspectScope, aspectBoard\)\) \* shownWidth/);
  assert.match(source, /rememberAspect\(aspectScope, aspectBoard, e\.source\.height \/ e\.source\.width\)/);
});

test('same-named boards in other projects, checkouts or computers keep their own shape', () => {
  rememberAspect({ device: 'dev', projectId: 'alpha' }, 'home.html', 2);
  rememberAspect({ device: 'dev', projectId: 'beta' }, 'home.html', 0.5);
  assert.equal(rememberedAspect({ device: 'dev', projectId: 'alpha' }, 'home.html'), 2);
  assert.equal(rememberedAspect({ device: 'dev', projectId: 'beta' }, 'home.html'), 0.5);
  assert.equal(rememberedAspect({ device: 'dev', projectId: 'gamma' }, 'home.html'), undefined);
  assert.equal(rememberedAspect({ device: 'dev', projectId: 'alpha', sessionId: 'task' }, 'home.html'), undefined);
  assert.equal(rememberedAspect({ device: 'other', projectId: 'alpha' }, 'home.html'), undefined);
  // A slash can't splice one place's key into another's.
  rememberAspect({ device: 'dev', projectId: 'a/b' }, 'home.html', 3);
  assert.equal(rememberedAspect({ device: 'dev', projectId: 'a' }, 'b/home.html'), undefined);
});

test('the comment row a pin selected is visibly marked, in theme colours', () => {
  const source = readFileSync(new URL('../src/ui/design/CommentRow.tsx', import.meta.url), 'utf8');
  assert.match(source, /selected && \[styles\.selectedRow, \{ backgroundColor: colors\.tintFill, borderColor: colors\.tint \}\]/);
  assert.match(source, /accessibilityState=\{\{ selected \}\}/);
  assert.match(readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8'), /<CommentRow comment=\{c\}[^>]*selected=\{c\.id === selected\}/);
  const style = source.match(/selectedRow: \{[^}]*\}/)?.[0] ?? '';
  assert.ok(style, 'selected row style');
  assert.doesNotMatch(style, /#[0-9a-f]{3,8}\b|rgba?\(/i, 'no literal colours');
});

test('replies the host marks untrusted read From file', async () => {
  const { cleanComment } = await import('../src/connect/api/design.ts');
  const reply = { id: 'r', author: 'agent' as const, text: 'Done', createdAt: 5 };
  const raw = { ...comment(), replies: [reply, { id: 'x', author: 'robot', text: 'no', createdAt: 1 }, null, { ...reply, createdAt: NaN }], repliesTrusted: false } as unknown as DesignComment;
  const cleaned = cleanComment(raw);
  assert.deepEqual(cleaned, { ...comment(), replies: [reply], repliesTrusted: false });
  assert.deepEqual(cleanComment({ ...comment(), replies: 'nope', repliesTrusted: 'false' } as unknown as DesignComment), comment());
  assert.equal(replyAuthor(reply, cleaned), 'From file');
  assert.equal(replyAuthor({ author: 'user' }, cleaned), 'From file');
  assert.equal(replyAuthor(reply, { repliesTrusted: true }), 'Agent');
  assert.equal(replyAuthor({ author: 'user' }, {}), 'You');
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /\{replyAuthor\(reply, c\)\}/);
});

test('phone reply access survives cleaning and takes precedence over thread trust', async () => {
  const { cleanComment } = await import('../src/connect/api/design.ts');
  const reply = { id: 'phone', author: 'user' as const, text: 'Looks good', createdAt: 5 };
  for (const connectAccess of ['full', 'control', 'view'] as const) {
    for (const repliesTrusted of [true, false, undefined]) {
      const raw = { ...comment(), replies: [{ ...reply, connectAccess }], repliesTrusted };
      const cleaned = cleanComment(raw);
      assert.deepEqual(cleaned.replies, raw.replies);
      assert.equal(replyAuthor(cleaned.replies![0], cleaned), connectAccess === 'full' ? 'Phone' : 'From phone · unconfirmed');
    }
  }
  for (const connectAccess of ['admin', '', null, 3, {}, ['full']]) {
    const cleaned = cleanComment({ ...comment(), replies: [{ ...reply, connectAccess }], repliesTrusted: false } as unknown as DesignComment);
    assert.deepEqual(cleaned.replies, [reply], 'unknown access is dropped, while the reply survives');
    assert.equal(replyAuthor(cleaned.replies![0], cleaned), 'From file');
  }
});

test('demo replies show Full and unconfirmed phone labels alongside untrusted file replies', () => {
  const ctx = {
    host: { now: () => NOW }, deviceId: 'demo',
    state: { tasks: { demo: { tasks: [], projects: [{ id: 'phone-reply-labels' }] } } },
  } as unknown as DemoContext;
  const result = demoDesign['design.comments'](ctx, { projectId: 'phone-reply-labels' }) as DesignComments;
  const labels = result.comments.flatMap(c => (c.replies ?? []).map(reply => replyAuthor(reply, c)));
  for (const label of ['Phone', 'From phone · unconfirmed', 'From file']) assert.ok(labels.includes(label), label);
});

test('a preview page’s size and hit map are validated', async () => {
  const { cleanElements } = await import('../src/connect/api/design.ts');
  const good = { tag: 'h1', label: 'Hi', bbox: { x: 1, y: 2, width: 3, height: 4 } };
  assert.deepEqual(cleanElements([good, { ...good, tag: '' }, { ...good, bbox: { x: 1, y: 2, width: -3, height: 4 } }, { ...good, label: 7 }, 'x']), [good]);
  assert.equal(cleanElements('nope'), undefined);
  assert.equal(cleanElements([]), undefined);
});

test('Android zoom cycles 1×, 2×, 3× and taps still land on the same artboard spot', () => {
  assert.deepEqual([nextZoom(1), nextZoom(2), nextZoom(3), nextZoom(7)], [2, 3, 1, 1]);
  for (const step of ZOOM_STEPS) assert.deepEqual(tapToArtboard({ x: 50 * step, y: 100 * step }, SIZE, SHOWN * step), { x: 100, y: 200 });
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const zoom = PINCH_ZOOM \? 1 : stepZoom;/);
  assert.match(source, /setStepZoom\(nextZoom\)/);
  assert.doesNotMatch(source, /TOGGLE_ZOOM/);
});

test('Android preview height is bounded by the fitted image and half the window', async () => {
  const { androidPreviewHeight } = await import('../src/ui/design/target.ts');
  assert.equal(androidPreviewHeight(200, 800), 200, 'a short board fits at 1×');
  assert.equal(androidPreviewHeight(600, 800), 400, 'a tall board scrolls inside the preview');
  assert.equal(androidPreviewHeight(600, 400), 200, 'landscape leaves room for the zoom control');
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /androidPreviewHeight\(shownHeight, windowHeight\)/, 'only the fitted height determines the viewport, even at 3×');
  assert.match(source, /pinchZoom, \{ width: shownWidth, height: viewportHeight \}/, 'pin jumps use the bounded viewport');
});

test('a selected pin grows, takes the accent ring and draws above the rest', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const sizes = source.match(/const PIN_SIZE = (\d+);[\s\S]*?const SELECTED_PIN_SIZE = (\d+);/);
  assert.ok(sizes && Number(sizes[2]) > Number(sizes[1]), 'the selected pin is larger');
  assert.match(source, /const pinSize = \(selected\?: boolean\) => \(selected \? SELECTED_PIN_SIZE : PIN_SIZE\);/);
  assert.match(source, /const tone = pinLook\(colors, kind, selected\);/, 'pin colours come from the theme via pinLook, not literals');
  assert.match(source, /backgroundColor: tone\.fill, borderColor: tone\.ring/);
  assert.match(source, /const showPins = ownWidth && ownTheme && !checkoutMismatch && !refreshing && !!size;/);
  assert.match(source, /\{pinOrder\.map\(/);
  assert.match(source, /onPress=\{\(\) => select\(c\)\}/, 'choosing a comment scrolls its pin into view');
});

test('a pin is a 44-point button that selects its comment row, and taps off every pin still draft', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const PIN_TARGET = 44;/);
  assert.match(source, /<Pressable onPress=\{onPress\} hitSlop=\{Math\.max\(0, \(PIN_TARGET - size\) \/ 2\)\}/);
  assert.match(source, /groupPins\(pinnedComments\(thread\), pinAt, selected, PIN_TARGET, pinchZoom\)/);
  assert.match(source, /onScroll=\{trackPinch\} onScrollEndDrag=\{trackPinch\}/);
  assert.match(source, /accessibilityRole="button" accessibilityLabel=\{stale \? `\$\{label\}, \$\{unverified \? UNVERIFIED_ANCHOR : MOVED_SINCE_COMMENT\}` : label\}/);
  assert.match(source, /label=\{pinGroupLabel\(group\.comments\)\}/);
  assert.match(source, /onPress=\{\(\) => grouped \? setPinPicker\(c\.id\) : selectFromPin\(c\)\}/);
  assert.match(source, /const selectFromPin = [\s\S]*?setSelection\(\{ id: comment\.id \}\)[\s\S]*?measureLayout\(listRef\.current[\s\S]*?pageScroll\.current\?\.scrollTo/);
  // Pins sit beside the preview's Pressable (not inside it), and the draft pin lets taps through.
  assert.match(source, /<\/Pressable>\s*\{pinOrder\.map\(/);
  assert.match(source, /if \(!onPress\) return <View pointerEvents="none"/);
  assert.match(source, /<Pin at=\{draftPin\} zoom=\{pinchZoom\} number="\+" kind="draft" selected \/>/);
  assert.match(source, /kind=\{group\.kind\}/);
  assert.match(source, /pickedGroup\?\.comments\.map\(c =>/);
  assert.match(source, /closePinPicker\(\); selectFromPin\(c\);/);
});

test('selecting a comment centres its pin in the preview, kept inside the content', () => {
  const view = { width: 300, height: 600 };
  // Unzoomed and fitting: nothing to scroll.
  assert.deepEqual(pinScrollOffset({ x: 280, y: 590 }, 1, view, view), { x: 0, y: 0 });
  // Pinch-zoomed 2×: the pin's zoomed spot is centred.
  assert.deepEqual(pinScrollOffset({ x: 200, y: 400 }, 2, view, view), { x: 250, y: 500 });
  // Near the edges the offset stops at the content's bounds.
  assert.deepEqual(pinScrollOffset({ x: 10, y: 10 }, 2, view, view), { x: 0, y: 0 });
  assert.deepEqual(pinScrollOffset({ x: 299, y: 599 }, 2, view, view), { x: 300, y: 600 });
  // Android's toggle draws larger content inside the same viewport; its two scroll axes use these offsets.
  assert.deepEqual(pinScrollOffset({ x: 500, y: 900 }, 1, { width: 300, height: 400 }, { width: 600, height: 1200 }), { x: 300, y: 700 });
  for (const bad of [0, NaN, Infinity]) assert.deepEqual(pinScrollOffset({ x: 200, y: 400 }, bad, view, view), { x: 0, y: 0 });
});

test('the demo answers every design method', async () => {
  const task = { sessionId: 's1', title: 't', status: 'idle', projectId: 'app', projectName: 'app', provider: 'claude', model: 'default', effort: null, mode: 'ask', pinned: false, updatedAt: 0, lastPromptAt: null };
  const state = {
    devices: [{ id: 'studio', name: 'Mac Studio', platform: 'macos', publicKey: 'k', host: true, online: true, lastSeen: 0 }],
    tasks: { studio: { tasks: [task, { ...task, sessionId: 'archived', archived: true }], projects: [{ id: 'app', name: 'app', repo: null }], loadedAt: 0 } },
    messages: {}, live: {}, outdated: {}, sent: {}, bots: {},
  } as unknown as ConnectState;
  const host: DemoContext['host'] = { get: () => state, set: () => undefined, later: () => undefined, now: () => NOW };
  const ctx: DemoContext = { host, state, deviceId: 'studio', reply: () => undefined };
  const call = async (method: string, params: object = {}): Promise<any> => demoDesign[method](ctx, params);
  const at = { projectId: 'app' };

  const list = await call('design.list', at);
  assert.deepEqual(list.artboards.map((a: { name: string }) => a.name), ['home.html', 'settings.html']);
  assert.equal(list.open['home.html'], 2);
  assert.equal(list.preview, true);
  assert.ok(list.artboards.every((a: { editedAt?: number }) => typeof a.editedAt === 'number' && a.editedAt < NOW), 'the demo sends edit times');
  await assert.rejects(call('design.list', {}), /Choose a project/);
  await assert.rejects(call('design.list', { projectId: 'gone' }), /no longer exists/);

  assert.match((await call('design.read', { sessionId: 's1', name: 'home' })).text, /<title>Home/);
  await assert.rejects(call('design.read', { ...at, name: 'nope' }), /No artboard named nope.html/);
  const page = await call('design.preview', { ...at, name: 'home.html' });
  assert.equal(page.mime, 'image/svg+xml');
  assert.ok(page.done && page.total === page.data.length && page.scale === 1);
  const before = await call('design.comments', { ...at, artboard: 'home' });
  assert.ok(page.checkoutId && page.renderRevision);
  assert.equal(page.checkoutId, before.checkout);
  const add = { ...at, artboard: 'home', x: 40, y: 50, text: '  Bigger  ', expectedCheckout: page.checkoutId, expectedRenderRevision: page.renderRevision };
  await assert.rejects(call('design.comment', { ...add, expectedCheckout: undefined }), /checkout/i);
  await assert.rejects(call('design.comment', { ...add, expectedRenderRevision: undefined }), /preview changed/i);
  await assert.rejects(call('design.comment', { ...add, expectedRenderRevision: 'old-preview' }), /preview changed/i);
  for (const coordinates of [{ x: -1 }, { y: -1 }, { x: 391 }, { y: 641 }, { x: NaN }, { y: Infinity }, { x: '40' }, { y: null }]) {
    await assert.rejects(call('design.comment', { ...add, ...coordinates }), /outside the artboard preview/i);
  }
  assert.deepEqual(await call('design.comments', { ...at, artboard: 'home' }), before);

  const { comment: made } = await call('design.comment', add);
  assert.deepEqual([made.artboard, made.text, made.status, made.bbox.x + made.bbox.width / 2], ['home.html', 'Bigger', 'open', 40]);
  await assert.rejects(call('design.comment', { ...add, text: ' ' }), /Write a comment/);
  const home = (await call('design.comments', { ...at, artboard: 'home.html' })).comments;
  assert.ok(home.some((c: DesignComment) => c.id === made.id) && home.every((c: DesignComment) => c.artboard === 'home.html'));

  const resolve = { ...at, commentId: made.id, expectedCheckout: page.checkoutId };
  await assert.rejects(call('design.resolve', { ...resolve, expectedCheckout: undefined }), /checkout/i);
  assert.equal((await call('design.resolve', resolve)).comment.status, 'resolved');
  assert.equal((await call('design.list', at)).open['home.html'], 2);
  assert.equal((await call('design.resolve', { ...resolve, status: 'open' })).comment.status, 'open');
  await assert.rejects(call('design.resolve', { ...resolve, commentId: 'gone' }), /no longer exists/);
  const { comment: edge } = await call('design.comment', { ...add, x: 390, y: 640 });
  assert.deepEqual([edge.bbox.x + edge.bbox.width / 2, edge.bbox.y + edge.bbox.height / 2], [390, 640]);

  const archived = { sessionId: 'archived' };
  assert.equal((await call('design.list', archived)).archived, true);
  assert.equal((await call('design.preview', { ...archived, name: 'home.html' })).archived, true);
  const archivedComments = await call('design.comments', archived);
  assert.equal(archivedComments.archived, true);
  await assert.rejects(call('design.comment', { ...add, ...archived }), /archived/i);
  await assert.rejects(call('design.resolve', { ...resolve, ...archived }), /archived/i);
  assert.deepEqual(await call('design.comments', archived), archivedComments);
});

test('demo pins and revisions are isolated across projects and task worktrees', () => {
  const deviceId = 'design-isolation';
  const state = {
    tasks: { [deviceId]: {
      projects: [{ id: 'web' }, { id: 'relay' }],
      tasks: [{ sessionId: 'main', projectId: 'web' }, { sessionId: 'docs', projectId: 'web' }],
    } },
    pulls: {}, live: {},
  } as unknown as ConnectState;
  const host: DemoContext['host'] = { get: () => state, set: () => undefined, later: () => undefined, now: () => NOW };
  const ctx: DemoContext = { host, state, deviceId, reply: () => undefined };
  const web = { projectId: 'web' };
  const relay = { projectId: 'relay' };
  const main = { sessionId: 'main' };
  const worktree = { sessionId: 'docs' };
  const name = 'home.html';
  const comments = (target: { projectId: string } | { sessionId: string }) =>
    demoDesign['design.comments'](ctx, target) as DesignComments;
  const preview = (target: Parameters<typeof comments>[0]) =>
    demoDesign['design.preview'](ctx, { ...target, name }) as DesignPreviewPage;
  const open = (target: Parameters<typeof comments>[0]) =>
    (demoDesign['design.list'](ctx, target) as DesignList).open[name];

  const relayBefore = comments(relay);
  const worktreeBefore = comments(worktree);
  const { checkoutId, renderRevision } = preview(web);
  const params = { artboard: name, x: 40, y: 50, text: 'Only on the web checkout', expectedCheckout: checkoutId, expectedRenderRevision: renderRevision };
  const { comment: added } = demoDesign['design.comment'](ctx, { ...web, ...params }) as { comment: DesignComment };
  const afterAdd = comments(web);
  // The list gives each comment its comments.json position (three seeded before it); the add reply does not.
  assert.deepEqual(afterAdd.comments.at(-1), { ...added, index: 3 });
  assert.deepEqual(afterAdd.comments.map(c => c.index), [0, 1, 2, 3]);
  assert.equal(afterAdd.comments.find(c => c.id === 'demo-c2')?.noteTrusted, false);
  assert.equal(afterAdd.commentsModified, 1);
  assert.deepEqual(comments(relay), relayBefore);
  assert.deepEqual(comments(worktree), worktreeBefore);
  assert.deepEqual(comments(main), afterAdd);
  assert.equal(open(web), open(relay) + 1);
  assert.equal(open(web), open(worktree) + 1);

  for (const [target, snapshot] of [[relay, relayBefore], [worktree, worktreeBefore]] as const) {
    const otherPreview = preview(target);
    assert.equal(otherPreview.checkoutId, snapshot.checkout);
    assert.notEqual(otherPreview.checkoutId, checkoutId);
    assert.notEqual(otherPreview.renderRevision, renderRevision);
    assert.throws(() => demoDesign['design.comment'](ctx, { ...target, ...params }), /checkout changed/i);
    assert.throws(() => demoDesign['design.comment'](ctx, { ...target, ...params, expectedCheckout: otherPreview.checkoutId }), /preview changed/i);
  }

  demoDesign['design.resolve'](ctx, { ...main, commentId: added.id, expectedCheckout: checkoutId, expectedCommentsModified: afterAdd.commentsModified });
  const afterResolve = comments(web);
  assert.equal(afterResolve.comments.at(-1)?.status, 'resolved');
  assert.equal(afterResolve.commentsModified, 2);
  assert.deepEqual(comments(relay), relayBefore);
  assert.deepEqual(comments(worktree), worktreeBefore);

  const worktreePreview = preview(worktree);
  demoDesign['design.comment'](ctx, { ...worktree, ...params, expectedCheckout: worktreePreview.checkoutId, expectedRenderRevision: worktreePreview.renderRevision });
  assert.equal(comments(worktree).commentsModified, 1);
  assert.deepEqual(comments(web), afterResolve);
  assert.deepEqual(comments(relay), relayBefore);
});

test('numbers follow the host’s comments.json index across boards when it sends one', () => {
  // Listed open-first, newest-first; the file order (index) disagrees with createdAt, as after a reorder.
  const list = [
    comment({ id: 'b', createdAt: 30, index: 0 }),
    comment({ id: 'x', artboard: 'about.html', createdAt: 20, index: 3 }),
    comment({ id: 'a', createdAt: 10, index: 2 }),
    comment({ id: 'r', status: 'resolved', createdAt: 5, index: 1 }),
  ];
  assert.deepEqual([...commentNumbers(list)], [['b', 1], ['r', 2], ['a', 3], ['x', 4]]);
  assert.deepEqual(threadOrder(list, 'home.html').map(c => [c.id, c.number]), [['a', 3], ['b', 1], ['r', 2]]);
  // The same comments, file reordered: numbers move with the file, not with createdAt.
  const reordered = list.map(c => ({ ...c, index: { b: 3, x: 0, a: 1, r: 2 }[c.id] }));
  assert.deepEqual([...commentNumbers(reordered)], [['x', 1], ['a', 2], ['r', 3], ['b', 4]]);
});

test('truncated comment lists keep the numbers from the full host file', () => {
  const list = [comment({ id: 'newest', index: 99 }), comment({ id: 'earlier', index: 89 })];
  assert.deepEqual([...commentNumbers(list)], [['earlier', 90], ['newest', 100]]);
});

test('overlapping pins group by their drawn point and open groups draw above resolved groups', async () => {
  const { groupPins, pinGroupLabel } = await import('../src/ui/design/geometry.ts');
  const list = threadOrder([
    comment({ id: 'open', index: 89 }),
    comment({ id: 'resolved', index: 99, status: 'resolved' }),
    comment({ id: 'resolved-alone', status: 'resolved', bbox: { x: 200, y: 200, width: 16, height: 16 } }),
    comment({ id: 'outside', bbox: { x: 600, y: 600, width: 16, height: 16 } }),
  ], 'home.html');
  const groups = groupPins(list, c => pinPoint(c.bbox, SIZE, SHOWN), 'resolved', 44);
  assert.deepEqual(groups.map(g => g.comments.map(c => c.id)), [['resolved-alone'], ['open', 'resolved']]);
  assert.equal(groups[0].kind, 'resolved');
  assert.equal(groups[1].kind, 'open');
  assert.equal(groups[1].selected, true);
  assert.equal(pinGroupLabel(groups[1].comments), '2 comments: 90, 100');
  assert.deepEqual(groupPins(list.filter(c => c.status === 'open'), c => pinPoint(c.bbox, SIZE, SHOWN), null, 44)
    .map(g => g.comments.map(c => c.id)), [['open']]);
});

test('nearby pins cluster at the fitted preview size and separate when zoomed', async () => {
  const { groupPins } = await import('../src/ui/design/geometry.ts');
  const list = threadOrder([
    comment({ id: 'first', index: 4 }),
    comment({ id: 'second', index: 7, bbox: { x: 172, y: 272, width: 16, height: 16 } }),
  ], 'home.html');
  const members = (width: number, pinch = 1) =>
    groupPins(list, c => pinPoint(c.bbox, SIZE, width), null, 44, pinch).map(g => g.comments.map(c => c.number));

  assert.deepEqual(members(SHOWN), [[5, 8]], 'their 44-point tap areas overlap on the fitted preview');
  assert.deepEqual(members(SHOWN * 1.1), [[5], [8]], '44 points of separation is enough');
  assert.deepEqual(members(SHOWN * 2), [[5], [8]], 'Android draws a wider preview');
  assert.deepEqual(members(SHOWN, 2), [[5], [8]], 'iOS scales the drawn preview');
});

test('a cluster names its count and comment numbers and uses a distinct count badge', async () => {
  const { pinGroupLabel } = await import('../src/ui/design/geometry.ts');
  const members = threadOrder([comment({ id: 'one', index: 0 }), comment({ id: 'three', index: 2 })], 'home.html');
  assert.equal(pinGroupLabel(members), '2 comments: 1, 3');
  assert.equal(pinGroupLabel(members.slice(0, 1)), 'Comment 1: Hi', 'single pins keep their comment label');
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /grouped && styles\.clusterPin/, 'clusters have their own badge shape');
  assert.match(source, /\{grouped \? `\$\{number\}\+` : number\}/, 'a count never reads as a single comment number');
});

test('a chain of overlapping tap areas has a stable anchor and member order', async () => {
  const { groupPins, pinGroupLabel } = await import('../src/ui/design/geometry.ts');
  const list = threadOrder([
    comment({ id: 'first', index: 4, status: 'resolved' }),
    comment({ id: 'last', index: 7, bbox: { x: 252, y: 192, width: 16, height: 16 } }),
    comment({ id: 'bridge', index: 9, bbox: { x: 172, y: 192, width: 16, height: 16 } }),
  ], 'home.html');
  const points = (c: DesignComment) => pinPoint(c.bbox, SIZE, SHOWN);
  const groups = groupPins(list, points, null, 44);
  assert.equal(groups.length, 1);
  assert.deepEqual(groups[0].at, { x: 46, y: 96 });
  assert.equal(pinGroupLabel(groups[0].comments), '3 comments: 5, 8, 10');
  assert.deepEqual(groupPins([...list].reverse(), points, 'last', 44), [{ ...groups[0], selected: true }]);
});

test('editing and sending replies affects only the draft for that comment', async () => {
  const { updateReplyDraft, hasReplyDraft } = await import('../src/ui/design/reply.ts');
  const first = updateReplyDraft(new Map(), 'first', { text: 'First draft' });
  const both = updateReplyDraft(first, 'second', { text: 'Second draft' });
  assert.equal(both.get('first')?.text, 'First draft');
  assert.equal(both.get('second')?.text, 'Second draft');
  assert.equal(first.has('second'), false);
  const remaining = updateReplyDraft(both, 'first');
  assert.equal(remaining.has('first'), false);
  assert.equal(remaining.get('second')?.text, 'Second draft');
  assert.equal(hasReplyDraft(remaining), true);
  assert.equal(hasReplyDraft(updateReplyDraft(remaining, 'second', { text: '   ' })), false);
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /useDiscardGuard\(hasReplyDraft\(replyDrafts\)/);
  assert.match(source, /value=\{replyDrafts\.get\(c\.id\)\?\.text/);
});

test('host comment note trust keeps booleans and drops malformed values', async () => {
  const { cleanComment } = await import('../src/connect/api/design.ts');
  const raw = comment({ note: 'A file note' });
  for (const noteTrusted of [true, false]) {
    assert.deepEqual(cleanComment({ ...raw, noteTrusted }), { ...raw, noteTrusted });
  }
  assert.deepEqual(cleanComment({ ...raw, noteTrusted: 'true' } as unknown as DesignComment), raw);
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const author = source.match(/author=\{([^}]+)\} text=\{c\.note\}/)?.[1];
  assert.ok(author);
  const noteLabel = (c: DesignComment) => runInNewContext(author, { c });
  assert.equal(noteLabel(cleanComment(raw)), 'Note · unverified');
  assert.equal(noteLabel(cleanComment({ ...raw, noteTrusted: true })), 'Agent note');
  assert.equal(noteLabel(cleanComment({ ...raw, noteTrusted: false })), 'From file');
  assert.equal(noteLabel(cleanComment({ ...raw, noteTrusted: 'true' } as unknown as DesignComment)), 'Note · unverified');
});

test('numbers fall back to oldest first for hosts without index, after any indexed comments', () => {
  const old = [comment({ id: 'b', createdAt: 3 }), comment({ id: 'a', createdAt: 2 }), comment({ id: 'c', createdAt: 9 })];
  assert.deepEqual([...commentNumbers(old)], [['a', 1], ['b', 2], ['c', 3]]);
  const mixed = [comment({ id: 'n', createdAt: 1 }), comment({ id: 'i', createdAt: 5, index: 4 })];
  assert.deepEqual([...commentNumbers(mixed)], [['i', 5], ['n', 2]]);
  const withResolved = [comment({ id: 'r', status: 'resolved', createdAt: 1 }), comment({ id: 'o', createdAt: 2 })];
  assert.deepEqual([...commentNumbers(withResolved)], [['r', 1], ['o', 2]]);
});

test('host comment index is kept only as a non-negative integer', async () => {
  const { cleanComment } = await import('../src/connect/api/design.ts');
  assert.deepEqual(cleanComment({ ...comment(), index: 0 }), { ...comment(), index: 0 });
  assert.deepEqual(cleanComment({ ...comment(), index: 7 }), { ...comment(), index: 7 });
  for (const index of [-1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, '2', null]) {
    assert.deepEqual(cleanComment({ ...comment(), index } as unknown as DesignComment), comment(), String(index));
  }
});

test('host comments keep only known access and origin values', async () => {
  const { cleanComment } = await import('../src/connect/api/design.ts');
  const raw = { ...comment(), connectAccess: 'full', statusConnectAccess: 'view', origin: 'agent' } as DesignComment;
  assert.deepEqual(cleanComment(raw), raw);
  const odd = { ...comment(), connectAccess: 'admin', statusConnectAccess: 3, origin: 'phone' } as unknown as DesignComment;
  assert.deepEqual(cleanComment(odd), comment());
});

test('pins take the accent like desktop, resolved pins stay grey and the draft pin is hollow', async () => {
  const { pinLook } = await import('../src/ui/design/pins.ts');
  const { contrast, paletteFor } = await import('../src/ui/ds/palette.ts');
  for (const scheme of ['light', 'dark'] as const) for (const increase of [false, true]) {
    const colors = paletteFor(scheme, increase);
    const open = pinLook(colors, 'open');
    assert.equal(open.fill, colors.tint);
    assert.ok([colors.onTint, colors.page, colors.text].includes(open.text), "digits use a theme tone");
    assert.notEqual(open.fill, colors.orange);
    assert.ok(contrast(open.text, open.fill) >= 3, `${scheme}${increase ? ' increased' : ''} digits on the accent pin`);
    // Selected, the ring must not vanish into the accent fill.
    assert.notEqual(pinLook(colors, 'open', true).ring, colors.tint);
    const resolved = pinLook(colors, 'resolved');
    assert.equal(resolved.fill, colors.faint);
    assert.notEqual(resolved.fill, open.fill);
    assert.equal(pinLook(colors, 'resolved', true).ring, colors.tint);
    assert.ok(contrast(resolved.text, resolved.fill) >= 3, `${scheme}${increase ? ' increased' : ''} digits on the resolved pin`);
    const draft = pinLook(colors, 'draft', true);
    assert.equal(draft.fill, colors.page);
    assert.equal(draft.text, colors.tint);
    assert.notEqual(draft.fill, open.fill);
  }
});

test('resolved pins keep their number, replies read as messages, and resolved comments can be hidden per board', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /number=\{grouped \? group\.comments\.length : c\.number\}/);
  assert.doesNotMatch(source, /'✓'/);
  assert.match(source, /<CommentRow comment=\{c\}/);
  assert.match(source, /author=\{c\.noteTrusted === true [^}]+\} text=\{c\.note\}/);
  assert.match(source, /<Message key=\{reply\.id\} author=\{replyAuthor\(reply, c\)\} at=\{reply\.createdAt\} text=\{reply\.text\} \/>/);
  assert.match(source, /const thread = hideResolved \? allThread\.filter\(c => c\.status === 'open'\) : allThread;/);
  assert.match(source, /useState\(\(\) => resolvedHidden\(key\)\)/);
  assert.equal(resolvedHidden('board-a'), false, 'resolved comments show by default');
  setResolvedHidden('board-a', true);
  assert.equal(resolvedHidden('board-a'), true);
  assert.equal(resolvedHidden('board-b'), false, 'remembered per board');
  setResolvedHidden('board-a', false);
  assert.equal(resolvedHidden('board-a'), false);
});

test('the theme and width switch re-requests the preview under its own key and keeps pins to the board’s width', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /previewArtboard\(device, t, name, previewOptions\(themeChoice, widthChoice\)\), \[keyAndView\]\)/);
  assert.match(source, /useLoad\(supported \? loadPreview : null, keyAndView\)/);
  assert.match(source, /if \(!preview\.loading\) setThemeChoice\(v\)/, 'no new render while one is loading');
  assert.match(source, /if \(!preview\.loading\) setWidthChoice\(v\)/);
  assert.match(source, /const showPins = ownWidth && /);
  assert.match(source, /const canPin = canComment && ownWidth && /);
  for (const preset of ['390', '768', '1280']) assert.match(source, new RegExp(`value: '${preset}'`));
});

test('the theme and width switches are captioned, show busy while a render loads, and hide on an unreadable board', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /viewSwitch\('Theme', <Segmented options=\{THEME_OPTIONS\}/, 'Theme caption');
  assert.match(source, /viewSwitch\('Width', <Segmented options=\{WIDTH_OPTIONS\}/, 'Width caption');
  assert.match(source, /const switching = preview\.loading;/);
  assert.match(source, /pointerEvents=\{switching \? 'none' : 'auto'\}\s*accessibilityState=\{\{ busy: switching, disabled: switching \}\}/);
  assert.match(source, /\[styles\.switch, switching && styles\.busySwitch\]/);
  assert.match(source, /const viewControls = unreadable \? null : \(/);
  // Run the route's own rule: hidden only while the "Artboard unreadable" banner stands in for the preview.
  const rule = source.match(/const unreadable = [^;]+;/)?.[0];
  assert.ok(rule, 'unreadable rule');
  const unreadable = (preview: { value?: DesignPreview; error?: string }, boardError?: string) =>
    runInNewContext(`const activePreview = preview.value;\n${rule}\nunreadable`, { preview, boardError }) as boolean;
  assert.equal(unreadable({}, 'Couldn’t parse home.html'), true, 'banner shows: switches hidden');
  assert.equal(unreadable({}, undefined), false, 'loading a readable board');
  assert.equal(unreadable({ value: READY_PREVIEW }, 'Couldn’t parse home.html'), false, 'a preview rendered after all');
  assert.equal(unreadable({ error: 'Render failed' }, 'Couldn’t parse home.html'), false, 'No preview banner keeps the switches');
  // The banner and the hidden switches share one condition order.
  assert.match(source, /\) : preview\.error \? \([\s\S]*?\) : boardError \? \(\s*<Banner visible tone="warning" title="Artboard unreadable"/);
});

test('reply times tick once a minute while mounted and stop on unmount', async () => {
  const effects: (() => (() => void) | void)[] = [];
  const store = globalThis as unknown as Record<string, unknown>;
  const state = { value: 0 };
  store.__nowReact = {
    useState: (init: () => number) => { state.value = init(); return [state.value, (next: number) => { state.value = next; }]; },
    useEffect: (fn: () => (() => void) | void) => { effects.push(fn); },
  };
  const hooks = registerHooks({
    resolve(specifier, context, nextResolve) {
      if (specifier === 'react' && context.parentURL?.endsWith('/src/ui/design/now.ts')) {
        return { url: `data:text/javascript,${encodeURIComponent('const r = globalThis.__nowReact; export const useState = r.useState; export const useEffect = r.useEffect;')}`, shortCircuit: true };
      }
      return nextResolve(specifier, context);
    },
  });
  const realSetInterval = globalThis.setInterval;
  const realClearInterval = globalThis.clearInterval;
  const realNow = Date.now;
  const timers = new Map<number, { fn: () => void; ms: number }>();
  try {
    globalThis.setInterval = ((fn: () => void, ms: number) => { timers.set(1, { fn, ms }); return 1; }) as unknown as typeof setInterval;
    globalThis.clearInterval = ((id: number) => { timers.delete(id); }) as unknown as typeof clearInterval;
    Date.now = () => NOW;
    const { NOW_TICK_MS, useNow } = await import('../src/ui/design/now.ts');
    assert.equal(useNow(), NOW);
    assert.equal(effects.length, 1);
    const cleanup = effects[0]();
    assert.equal(timers.get(1)?.ms, NOW_TICK_MS);
    assert.equal(NOW_TICK_MS, 60_000);
    Date.now = () => NOW + 5 * 60_000;
    timers.get(1)?.fn();
    assert.equal(state.value, NOW + 5 * 60_000, 'a tick moves now on');
    assert.ok(cleanup);
    cleanup();
    assert.equal(timers.size, 0, 'the timer is cleared on unmount');
  } finally {
    globalThis.setInterval = realSetInterval;
    globalThis.clearInterval = realClearInterval;
    Date.now = realNow;
    delete store.__nowReact;
    hooks.deregister();
  }
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /function Message\([^)]*\) \{\s*const colors = useColors\(\);\s*\/\/[^\n]*\n\s*const now = useNow\(\);/);
  assert.doesNotMatch(source, /useState\(Date\.now\)/);
});

test('the demo preview names a tapped link like the host’s hit map does', () => {
  const state = { tasks: { demo: { tasks: [], projects: [{ id: 'web' }] } } };
  const ctx = { host: { now: () => NOW } as never, deviceId: 'demo', state: state as never, reply: () => undefined } as unknown as DemoContext;
  const preview = demoDesign['design.preview'](ctx, { projectId: 'web', name: 'home.html', offset: 0 }) as DesignPreviewPage;
  const elements = preview.elements as { tag: string; label: string; bbox: { x: number; y: number; width: number; height: number } }[];
  const link = elements.find(e => e.tag === 'a');
  assert.ok(link, 'the demo hit map includes a link');
  const at = { x: link.bbox.x + link.bbox.width / 2, y: link.bbox.y + link.bbox.height / 2 };
  assert.equal(draftTarget(at, { width: preview.width ?? 0, height: preview.height ?? 0 }, elements), `Comment on “${link.label}” (link)`);
});

test('a comment’s text wraps in full instead of the one-line Row title', () => {
  const row = readFileSync(new URL('../src/ui/design/CommentRow.tsx', import.meta.url), 'utf8');
  assert.match(row, /\{`\$\{comment\.number\}\. \$\{comment\.text\}`\}/);
  assert.doesNotMatch(row, /numberOfLines/, 'nothing in the comment row is cut to a line count');
  assert.doesNotMatch(row, /import \{[^}]*\bRow\b[^}]*\}/, 'not the one-line ds Row');
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.doesNotMatch(source, /<Row title=\{`\$\{c\.number\}/);
});

test('resolved comments read muted with a visible Resolved label', async () => {
  const row = readFileSync(new URL('../src/ui/design/CommentRow.tsx', import.meta.url), 'utf8');
  assert.match(row, /const ink = resolved \? colors\.muted : colors\.text;/);
  assert.match(row, /\{resolved && \([\s\S]*?\{RESOLVED_LABEL\}/);
  assert.match(row, /export const RESOLVED_LABEL = 'Resolved';/);
  assert.doesNotMatch(row, /#[0-9a-f]{3,8}\b|rgba?\(/i, 'no literal colours');
});

test('Resolve is its own accessible button naming the comment, and an action on the row', () => {
  const row = readFileSync(new URL('../src/ui/design/CommentRow.tsx', import.meta.url), 'utf8');
  // The button is a sibling of the pressable body, not inside it.
  assert.match(row, /<\/PressScale>\s*\{\(onReply \|\| status\) && \(\s*<View style=\{styles\.actions\}>[\s\S]*?\{status && <Button /);
  assert.match(row, /accessibilityLabel=\{actionLabel\}/);
  assert.match(row, /accessibilityActions=\{canAct \? \[\{ name: STATUS_ACTION, label: actionLabel \}\] : undefined\}/);
  const label = row.match(/export const statusActionLabel = [\s\S]*?;\n/)?.[0];
  assert.ok(label, 'status label');
  const statusActionLabel = runInNewContext(`${label.replace(/: Pick<[^)]*\)/, ')').replace('export ', '')}\nstatusActionLabel`) as (c: { status: string; number: number }) => string;
  assert.equal(statusActionLabel({ status: 'open', number: 3 }), 'Resolve comment 3');
  assert.equal(statusActionLabel({ status: 'resolved', number: 12 }), 'Reopen comment 12');
});

test('reply text drops hidden characters but keeps line breaks and tabs', async () => {
  const { replyText } = await import('../src/ui/design/reply.ts');
  assert.equal(replyText('  Looks​ good‮\r\nsecond\tline  '), 'Looks good\nsecond\tline');
  assert.equal(replyText('a\rb'), 'a\nb');
  assert.equal(replyText('​⁠ \n'), '');
  assert.equal(replyText('x\u0007y'), 'xy');
});

test('the reply box shows for Control/Full phones only, and older hosts get the update hint', async () => {
  const { replyMode, isOutdatedError, REPLY_UPDATE_HINT } = await import('../src/ui/design/reply.ts');
  const base = { selected: true, archived: false, served: true, allowed: true, canResolve: true };
  assert.equal(replyMode(base), 'open');
  assert.equal(replyMode({ ...base, selected: false }), 'hidden', 'only under the selected comment');
  assert.equal(replyMode({ ...base, allowed: false, canResolve: false }), 'hidden', 'View phones');
  assert.equal(replyMode({ ...base, archived: true }), 'hidden', 'archived tasks are read-only');
  assert.equal(replyMode({ ...base, served: false, allowed: false }), 'update', 'older host, phone with Control');
  assert.equal(replyMode({ ...base, served: false, allowed: false, canResolve: false }), 'hidden', 'older host, View phone');
  assert.equal(replyMode({ ...base, served: false, archived: true }), 'hidden');
  assert.match(REPLY_UPDATE_HINT, /^Update PandaCode on desktop/);
  assert.ok(isOutdatedError(new Error('Update PandaCode on Mac Studio to use this.')));
  assert.ok(isOutdatedError(new Error('Unknown method.')));
  assert.ok(!isOutdatedError(new Error('The comments changed. Refresh and try again.')));
  assert.ok(!isOutdatedError('Update PandaCode on Mac to use this.'));
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /useHostAllows\(device, 'design\.reply'\)/);
  assert.match(source, /useHostSupports\(device, 'design\.reply'\)/);
  assert.match(source, /if \(isOutdatedError\(e\)\) setReplyOutdated\(true\)/);
  assert.match(source, /c\.id === selected && selection\?\.replying && replyShown === 'open' && \(\s*<>\s*<ReplyBox /);
  assert.match(source, /c\.id === selected && replyShown === 'update' && <Text[^>]*>\{REPLY_UPDATE_HINT\}/);
  // One write at a time: the reply locks Resolve and the composer through `busy`, and the box locks while it posts.
  assert.match(source, /setBusy\(`reply:\$\{comment\.id\}`\)/);
  assert.match(source, /const canSendReply = replyShown === 'open' && currentComments && !!checkout && !busy;/);
  assert.match(source, /pending=\{busy === `reply:\$\{c\.id\}`\}/);
  const box = readFileSync(new URL('../src/ui/design/ReplyBox.tsx', import.meta.url), 'utf8');
  assert.match(box, /maxLength=\{MAX_COMMENT_BYTES\}/);
  assert.match(box, /const \{ body, limit \} = replyLimit\(value\);/, 'the box counts the same cleaned text the send path validates');
  assert.match(box, /editable=\{!pending\}/);
  assert.match(box, /disabled=\{disabled \|\| !body \|\| limit\.over\}/);
  assert.match(box, /\{!!error && <Text/);
});

test('the dedicated Reply action focuses an editor after the note and replies, as on desktop', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const row = readFileSync(new URL('../src/ui/design/CommentRow.tsx', import.meta.url), 'utf8');
  const box = readFileSync(new URL('../src/ui/design/ReplyBox.tsx', import.meta.url), 'utf8');
  assert.match(row, /<Button label="Reply"[^>]*onPress=\{onReply\}/);
  assert.match(source, /onPress=\{\(\) => select\(c\)\}\s+onReply=\{replyShown === 'open' \? \(\) => openReply\(c\) : undefined\}/);
  assert.match(source, /<CommentRow [\s\S]*?\{c\.note \? <Message[\s\S]*?\{c\.replies\?\.map\([\s\S]*?<ReplyBox /);
  assert.doesNotMatch(source, /<CommentRow [\s\S]*?<ReplyBox [\s\S]*?\{c\.note \? <Message/, 'the box never sits above the conversation');
  assert.match(source, /replyInput\.current\?\.focus\(\)/, 'Reply can refocus an open draft');
  assert.match(box, /<TextInput ref=\{inputRef\} autoFocus/, 'opening a reply focuses the new input');
});

test('at a width preset the screen says to switch Width to Board, with a one-tap switch back', async () => {
  const { showWidthPinHint, WIDTH_PIN_HINT } = await import('../src/ui/design/reply.ts');
  assert.equal(WIDTH_PIN_HINT, 'Switch Width to Board to place a pin.');
  assert.equal(showWidthPinHint({ ownWidth: false, canComment: true, archived: false }), true);
  assert.equal(showWidthPinHint({ ownWidth: true, canComment: true, archived: false }), false);
  assert.equal(showWidthPinHint({ ownWidth: false, canComment: false, archived: false }), false, 'View phones can’t pin anyway');
  assert.equal(showWidthPinHint({ ownWidth: false, canComment: true, archived: true }), false);
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /\{WIDTH_PIN_HINT\}[\s\S]*?label: 'Use Board width'[\s\S]*?setWidthChoice\('board'\)/);
  assert.match(source, /\{overrideNotice && \(overrideNotice\.action \? \(/, 'one combined notice under the preview');
  const composerBlock = source.match(/const composer = draft && \(([\s\S]*?)\n  \);/)?.[1] ?? '';
  assert.ok(composerBlock);
  assert.doesNotMatch(composerBlock, /overrideNotice|widthPinHint|themePinHint/, 'never duplicated inside the composer');
});

test('the demo answers design.reply with checkout, revision and text checks', async () => {
  const task = { sessionId: 's1', title: 't', status: 'idle', projectId: 'app', projectName: 'app', provider: 'claude', model: 'default', effort: null, mode: 'ask', pinned: false, updatedAt: 0, lastPromptAt: null };
  const state = {
    tasks: { 'reply-demo': { tasks: [task, { ...task, sessionId: 'archived', archived: true }], projects: [{ id: 'app', name: 'app', repo: null }], loadedAt: 0 } },
    messages: {}, live: {}, outdated: {}, sent: {}, bots: {},
  } as unknown as ConnectState;
  const host: DemoContext['host'] = { get: () => state, set: () => undefined, later: () => undefined, now: () => NOW };
  const ctx: DemoContext = { host, state, deviceId: 'reply-demo', reply: () => undefined };
  const call = async (method: string, params: object = {}): Promise<any> => demoDesign[method](ctx, params);
  const at = { projectId: 'app' };
  const before = await call('design.comments', at);
  const send = { ...at, commentId: 'demo-c1', text: '  On it​\nsoon ', expectedCheckout: before.checkout, expectedCommentsModified: before.commentsModified };
  await assert.rejects(call('design.reply', { ...send, expectedCheckout: 'old' }), /checkout/i);
  await assert.rejects(call('design.reply', { ...send, expectedCommentsModified: 99 }), /comments changed/i);
  await assert.rejects(call('design.reply', { ...send, expectedCommentsModified: undefined }), /revision/i);
  await assert.rejects(call('design.reply', { ...send, commentId: 'gone' }), /no longer exists/);
  await assert.rejects(call('design.reply', { ...send, text: ' ​ ' }), /Write a reply/);
  await assert.rejects(call('design.reply', { ...send, text: '😀'.repeat(1001) }), /byte limit/);
  await assert.rejects(call('design.reply', { ...send, sessionId: 'archived' }), /archived/i);
  const { comment } = await call('design.reply', send);
  assert.deepEqual(comment.replies.at(-1), { id: 'demo-reply-1', author: 'user', text: 'On it\nsoon', createdAt: NOW, connectAccess: 'full' });
  const after = await call('design.comments', at);
  assert.equal(after.commentsModified, before.commentsModified + 1);
  assert.equal(after.comments.find((c: DesignComment) => c.id === 'demo-c1').replies.length, 1);
  await assert.rejects(call('design.reply', send), /comments changed/i, 'the old revision is stale now');
});

test('a comment row names its target like desktop, never with a selector or coordinates', () => {
  const heading = { tag: 'h2', label: 'Plans that grow with you', bbox: { x: 40, y: 600, width: 400, height: 48 } };
  const section = { tag: 'section', label: '', bbox: { x: 0, y: 560, width: 1280, height: 600 } };
  const idOnly = { tag: 'div', label: '#thread-title', bbox: { x: 600, y: 50, width: 180, height: 48 } };
  const elements = [section, heading, idOnly];
  // Geometric overlap alone cannot verify the structural selector's identity.
  const onHeading = comment({ selector: 'main > section:nth-of-type(2) > h2', bbox: { x: 42, y: 602, width: 398, height: 46 } });
  assert.equal(elementFor(elements, onHeading.bbox), heading);
  assert.equal(commentTarget(onHeading, elements), 'heading', 'structural selectors cannot verify the target identity');
  assert.equal(commentTarget(comment({ selector: 'main > section', bbox: section.bbox }), elements), 'section');
  // A label that is only an id or class gives just the role.
  assert.equal(commentTarget(comment({ selector: '#thread-title', bbox: idOnly.bbox }), elements), 'container');
  // A point-sized box takes the smallest element under it.
  assert.equal(commentTarget(comment({ selector: 'h2', bbox: { x: 100, y: 620, width: 0, height: 0 } }), elements), '\u201cPlans that grow with you\u201d (heading)');
  // A box no element matches closely (or no hit map) falls back to the selector's element kind.
  const loose = comment({ selector: 'header > button.cta:nth-of-type(2)', bbox: { x: 1000, y: 2000, width: 80, height: 30 } });
  assert.equal(elementFor(elements, loose.bbox), null);
  assert.equal(commentTarget(loose, elements), 'button');
  assert.equal(commentTarget(loose), 'button');
  assert.equal(selectorKind('div.hero > h1'), 'heading');
  assert.equal(selectorKind('main section'), 'section');
  assert.equal(selectorKind('#thread-title'), 'element');
  assert.equal(selectorKind('.card:nth-child(3)'), 'element');
  assert.equal(selectorKind('x-price-tag'), 'x price tag');
  assert.equal(commentTarget(comment({ selector: 'body' }), elements), 'Page');
  // Neither the visible subtitle nor the row's accessibility label (number, text, subtitle) carries a selector or coordinates.
  for (const c of [onHeading, loose, comment({ selector: '#thread-title', bbox: { x: 690, y: 74, width: 0, height: 0 } })]) {
    const subtitle = commentSubtitle({ ...c, origin: 'desktop' }, commentTarget(c));
    assert.doesNotMatch(subtitle, /[#>]|nth|\.cta|\bx \d|\by \d/, subtitle);
  }
  assert.equal(commentSubtitle(comment({ origin: 'desktop', selector: '#thread-title', bbox: { x: 690, y: 74, width: 0, height: 0 } }), commentTarget(comment({ selector: '#thread-title' }))), 'You · element');
  const row = readFileSync(new URL('../src/ui/design/CommentRow.tsx', import.meta.url), 'utf8');
  assert.match(row, /accessibilityLabel=\{`\$\{commentLabel\(comment\)\}\. \$\{subtitle\}`\}/, 'the row reads its number, text and the friendly subtitle only');
});

test('only open comments draw pins on the preview; resolved ones stay listed', () => {
  const list = threadOrder([
    comment({ id: 'open' }),
    comment({ id: 'resolved', status: 'resolved', bbox: { x: 200, y: 200, width: 16, height: 16 } }),
    comment({ id: 'other-board', artboard: 'about.html' }),
  ], 'home.html');
  assert.deepEqual(list.map(c => c.id), ['open', 'resolved'], 'the list keeps resolved comments');
  assert.deepEqual(pinnedComments(list).map(c => c.id), ['open']);
  assert.deepEqual(pinnedComments(list.filter(c => c.status === 'resolved')), []);
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const thread = hideResolved \? allThread\.filter\(c => c\.status === 'open'\) : allThread;/, 'the list filter is unchanged');
  assert.match(source, /groupPins\(pinnedComments\(thread\),/);
});

test('the reply box has Cancel, which closes at once when empty and asks before discarding typed text', async () => {
  const { replyCancelAction, REPLY_DISCARD_MESSAGE } = await import('../src/ui/design/reply.ts');
  assert.equal(replyCancelAction(undefined), 'close');
  assert.equal(replyCancelAction({ text: '  \u200b ' }), 'close');
  assert.equal(replyCancelAction({ text: 'Looks good' }), 'confirm');
  assert.equal(REPLY_DISCARD_MESSAGE, 'Your reply isn\u2019t posted.');
  const box = readFileSync(new URL('../src/ui/design/ReplyBox.tsx', import.meta.url), 'utf8');
  assert.match(box, /<Button label="Cancel"[^>]*disabled=\{pending\} onPress=\{onCancel\}/);
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /onCancel=\{\(\) => cancelReply\(c\)\}/);
  const cancel = source.match(/const cancelReply = [\s\S]*?\n  \};/)?.[0] ?? '';
  assert.match(cancel, /Alert\.alert\(DISCARD_TITLE, REPLY_DISCARD_MESSAGE, \[/);
  assert.match(cancel, /\{ text: 'Keep Editing', style: 'cancel' \}/, 'keeping the draft is the default');
  assert.match(cancel, /style: 'destructive', onPress: \(\) => \{ setReplyDrafts\(drafts => updateReplyDraft\(drafts, comment\.id\)\); close\(\); \}/);
  // Closing without discarding keeps the comment selected and its draft in replyDrafts.
  assert.match(cancel, /current\?\.id === comment\.id \? \{ id: comment\.id \} : current/);
});

test('a pin follows its verified element or stays put with an unverified hint', () => {
  const moved = { tag: 'h2', label: 'Plans that grow with you', bbox: { x: 40, y: 700, width: 400, height: 48 } };
  const section = { tag: 'section', label: '', bbox: { x: 0, y: 560, width: 1280, height: 600 } };
  const idOnly = { tag: 'div', label: '#thread-title', bbox: { x: 600, y: 50, width: 180, height: 48 } };
  const elements = [section, moved, idOnly];
  // The element moved down the page since the comment: the pin follows it and reports the verified movement.
  const onHeading = comment({ selector: 'h2', bbox: { x: 40, y: 100, width: 400, height: 48 } });
  assert.deepEqual(liveAnchor(onHeading, elements), { bbox: moved.bbox, target: moved, moved: true });
  // An unmoved element anchors at its own box, found by the selector's id name.
  const onId = comment({ selector: '#thread-title', bbox: { x: 600, y: 50, width: 180, height: 48 } });
  assert.deepEqual(liveAnchor(onId, elements), { bbox: idOnly.bbox, target: idOnly, moved: false });
  // A class name in the selector matches the hit map's .class label.
  const titled = { tag: 'h2', label: '.title', bbox: { x: 40, y: 700, width: 400, height: 48 } };
  const byClass = comment({ selector: 'h2.title', bbox: { x: 40, y: 100, width: 400, height: 48 } });
  assert.deepEqual(liveAnchor(byClass, [section, titled]), { bbox: titled.bbox, target: titled, moved: true });
  // The hit map cannot verify this structural selector: the stored box stays with a neutral hint.
  const gone = comment({ selector: 'footer > p', bbox: { x: 10, y: 900, width: 100, height: 20 } });
  assert.deepEqual(liveAnchor(gone, elements), { bbox: gone.bbox, moved: false, unverified: true });
  // Several candidates and none covers the stored box: ambiguous, so the pin stays put and is marked.
  const twins = [
    { tag: 'h2', label: 'First', bbox: { x: 0, y: 0, width: 10, height: 10 } },
    { tag: 'h2', label: 'Second', bbox: { x: 500, y: 500, width: 10, height: 10 } },
  ];
  const ambiguous = comment({ selector: 'h2', bbox: { x: 100, y: 100, width: 10, height: 10 } });
  assert.deepEqual(liveAnchor(ambiguous, twins), { bbox: ambiguous.bbox, moved: false, unverified: true });
  // The candidate still covering the stored box is the same element: no stale mark.
  const settled = comment({ selector: 'h2', bbox: { x: 500, y: 500, width: 10, height: 10 } });
  assert.deepEqual(liveAnchor(settled, twins), { bbox: twins[1].bbox, target: twins[1], moved: false });
  // Page pins keep the stored spot; missing hit maps report unverified, never movement.
  const pagePin = comment({ selector: 'body' });
  assert.deepEqual(liveAnchor(pagePin, elements), { bbox: pagePin.bbox, moved: false });
  assert.deepEqual(liveAnchor(onHeading, undefined), { bbox: onHeading.bbox, moved: false, unverified: true }, 'no hit map is not proof of a move');
  // A selector with no tag or name to match on can't be resolved.
  const structural = comment({ selector: ':nth-child(2)' });
  assert.deepEqual(liveAnchor(structural, elements), { bbox: structural.bbox, moved: false, unverified: true });
});

test('a moved pin and its row say Moved since comment', () => {
  assert.equal(MOVED_SINCE_COMMENT, 'Moved since comment');
  assert.equal(commentSubtitle(comment({ origin: 'desktop' }), 'heading', false, true), 'You · Moved since comment · heading');
  assert.equal(commentSubtitle(comment({ origin: 'desktop' }), 'heading', true, true), `You · ${OUTSIDE_PREVIEW} · Moved since comment · heading`);
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const anchors = new Map\(allThread\.map\(c => \[c\.id, liveAnchor\(c, targetElements, activePreview\?\.elementsTruncated\)\]\)\);/);
  assert.match(source, /pinPoint\(anchors\.get\(c\.id\)\?\.bbox \?\? c\.bbox, size, drawnWidth/, 'pins sit at the live anchor');
  assert.match(source, /const stale = unverified \|\| group\.comments\.some\(member => anchors\.get\(member\.id\)\?\.moved === true\);/);
  assert.match(source, /stalePin: \{ borderStyle: 'dashed'/);
});

test('the reply send path validates the same cleaned text the box counts', async () => {
  const { commentLimit, replyLimit } = await import('../src/connect/api/design.ts');
  // 3,500 letters plus 100 hearts: the hearts' variation selectors never reach the host, so the cleaned reply
  // fits with 200 bytes left even though the raw text is over the limit (the old send path silently refused it).
  const raw = `${'a'.repeat(3500)}${'❤️'.repeat(100)}`;
  assert.equal(commentLimit(raw).over, true, 'the raw text is over the byte limit');
  const { body, limit } = replyLimit(raw);
  assert.equal(body, `${'a'.repeat(3500)}${'❤'.repeat(100)}`);
  assert.equal(limit.over, false);
  assert.equal(limit.remaining, 200);
  assert.equal(limit.hint, '200 bytes left');
  assert.equal(replyLimit('​ ⁠ ').body, '', 'a hidden-only reply is empty');
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const \{ body, limit \} = replyLimit\(raw\);/);
  assert.match(source, /if \(limit\.over\) \{\s*haptic\('error'\);\s*setReplyDrafts\(drafts => updateReplyDraft\(drafts, comment\.id, \{ text: raw, error: limit\.hint/,
    'an over-limit reply shows the error instead of silently refusing');
});

test('host reply truncation and counts survive cleaning, and paged listings merge without duplicates', async () => {
  const { cleanComment, mergeCommentPages } = await import('../src/connect/api/design.ts');
  const reply = { id: 'r1', author: 'user' as const, text: 'Latest', createdAt: 9 };
  const raw = { ...comment(), replies: [reply], repliesTruncated: true, replyCount: 4, replyOffset: 3, nextBeforeReply: 3 };
  assert.deepEqual(cleanComment(raw), raw);
  assert.equal(earlierReplies(cleanComment(raw)), 3);
  assert.equal(earlierReplies({ replies: [reply] }), 0, 'an untruncated thread shows everything');
  assert.equal(earlierReplies({ repliesTruncated: true }), 0, 'no count, no claim');
  assert.equal(earlierReplies({ replies: [reply], repliesTruncated: true, replyCount: 1 }), 0, 'a short count never goes negative');
  for (const bad of [{ repliesTruncated: 'true' }, { replyCount: -1 }, { replyCount: 1.5 }, { replyCount: '4' }, { replyCount: null }, { replyOffset: 101 }, { nextBeforeReply: -1 }]) {
    assert.deepEqual(cleanComment({ ...comment(), ...bad } as unknown as DesignComment), comment(), JSON.stringify(bad));
  }
  const page1 = [comment({ id: 'a', index: 0 }), comment({ id: 'b', index: 1 })];
  const page2 = [comment({ id: 'b', index: 1 }), comment({ id: 'c', index: 2 })];
  assert.deepEqual(mergeCommentPages([page1, page2]).map(c => c.id), ['a', 'b', 'c'], 'a repeated comment joins once');
  assert.deepEqual(mergeCommentPages([[], []]), []);
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /mergeCommentPages\(\[commentSnapshot\.comments, extraPage\?\.comments \?\? \[\]\]\)/);
  assert.match(source, /label="Load more comments"[\s\S]*?onPress=\{\(\) => void loadMore\(\)\}/);
  assert.match(source, /listingPage\?\.hasMore \? listingPage\.nextAfterIndex/);
  assert.match(source, /listComments\(device, t, name, \{ afterIndex: moreAfter, expectedCommentsModified: commentsModified \}\)/);
  assert.match(source, /listReplies\(device, t, name, comment\.id, beforeReply, commentsModified\)/);
  assert.match(source, /\[\.\.\.\(page\.replies \?\? \[\]\), \.\.\.\(previous\?\.replies \?\? \[\]\)\]/, 'newly fetched older replies are prepended');
  assert.match(source, /commentsTruncated = commentSnapshot\?\.hasMore === undefined && commentSnapshot\?\.truncated === true/);
});

test('a reply keeps the loaded window and retains slices only on a verified unchanged revision', async () => {
  const { cleanComment } = await import('../src/connect/api/design.ts');
  const reply = (id: string, text: string, createdAt: number) => ({ id, author: 'user' as const, text, createdAt });
  // Page 2 holds the comment being answered; its thread had the two earlier reply pages fetched, down to the first reply.
  const fetched = comment({ id: 'c3', index: 2, replies: [reply('r0', 'First', 1), reply('r1', 'Second', 2), reply('r2', 'Third', 3)], repliesTruncated: true, replyCount: 5, replyOffset: 0, nextBeforeReply: null });
  const threads = new Map([['c3', fetched], ['c4', comment({ id: 'c4', replies: [reply('r9', 'Other', 1)] })]]);
  const page2 = [comment({ id: 'c3', index: 2, replies: [reply('r3', 'Latest', 4)], repliesTruncated: true, replyCount: 4, replyOffset: 3, nextBeforeReply: 3 }), comment({ id: 'c4', index: 3 })];
  // The host's answer: the comment it saved, its replies the bounded newest slice, and no listing index.
  const written = cleanComment(comment({ id: 'c3', replies: [reply('r3', 'Latest', 4), reply('r4', 'Mine', 5)], repliesTruncated: true, replyCount: 5, replyOffset: 3, nextBeforeReply: 3 }));
  assert.equal('index' in written, false);
  const pages = withWritten(page2, written);
  assert.deepEqual(pages.map(c => c.id), ['c3', 'c4'], 'the later page stays, in order');
  assert.equal(pages[0].index, 2, 'a write response carries no index, so the loaded one keeps the pin’s number');
  assert.deepEqual(pages[0].replies?.map(r => r.id), ['r3', 'r4'], 'the bounded slice replaces the loaded replies');
  const revision = { checkout: 'checkout-1', commentsModified: 12 };
  const kept = threadsAfterWrite(threads, written, revision, revision);
  const changed = threadsAfterWrite(threads, written, revision, { ...revision, commentsModified: 13 });
  assert.equal(changed.size, 0, 'even matching offsets in other threads cannot verify replies across revisions');
  assert.equal(threadsAfterWrite(threads, written, revision, { ...revision, checkout: 'checkout-2' }).size, 0);
  assert.equal(threadsAfterWrite(threads, written, {}, {}).size, 0, 'older hosts cannot verify slice revisions');
  assert.deepEqual([...threads.keys()], ['c3', 'c4'], 'discarding does not mutate the original cache');
  assert.deepEqual([...kept.keys()], ['c3', 'c4'], 'the fetched replies end where the written slice begins, so they stay');
  assert.deepEqual([...(kept.get('c3')?.replies ?? []), ...(pages[0].replies ?? [])].map(r => r.id), ['r0', 'r1', 'r2', 'r3', 'r4'], 'the thread reads whole, each reply once');
  // A gap would open (the slice now starts past the fetched replies): the entry goes, so the row offers to load them again.
  assert.deepEqual([...threadsAfterWrite(threads, { ...written, replyOffset: 4 }, revision, revision).keys()], ['c4']);
  // A whole-thread answer (a host that does not bound replies) carries what the entry holds: no reply twice.
  assert.deepEqual([...threadsAfterWrite(threads, cleanComment(comment({ id: 'c3', replies: [reply('r0', 'First', 1)] })), revision, revision).keys()], ['c4']);
  // A comment on another page, or not in the window: the pages come back as they were, and other threads are untouched.
  const elsewhere = [comment({ id: 'c9', index: 9 })];
  assert.deepEqual(withWritten(elsewhere, written), elsewhere);
  assert.notEqual(withWritten(elsewhere, written), elsewhere, 'a fresh array, so the state changes');
  assert.deepEqual(withWritten([], written), []);
  assert.deepEqual(withWritten([comment({ id: 'c3' })], cleanComment(comment({ id: 'c3', status: 'resolved' }))), [comment({ id: 'c3', status: 'resolved' })], 'no loaded index, none added');
  // The screen refreshes the first page through this path after a reply or a resolve, never through the plain reload.
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /const written = await replyToComment\([^)]*\);\s*haptic\('success'\);\s*setReplyDrafts\(drafts => updateReplyDraft\(drafts, comment\.id\)\);\s*await refreshAfterWrite\(written\);/);
  assert.match(source, /const written = await setCommentStatus\([^)]*\);\s*haptic\('success'\);\s*await refreshAfterWrite\(written\);/);
  assert.equal([...source.matchAll(/await refreshAfterWrite\(written\)/g)].length, 2, 'both write paths keep the window');
  assert.match(source, /rebuildCommentWindow\(loadedComments\.length, options => listComments\(device, t, name, options\)\)/);
  assert.match(source, /setRefreshed\(\{ under: comments\.value, page \}\);\s*setExtraPages\(undefined\);\s*setEarlierPages\(previous => previous\?\.snapshot !== standsOn \? previous\s*: \{ snapshot: page, threads: threadsAfterWrite\(previous\.threads, written, standsOn, page\) \}\);\s*\} catch \{\s*await reloadComments\(\);/);
  // The refreshed page stands in for useLoad's until a reload replaces it; a plain reload drops it with the pages.
  assert.match(source, /const commentSnapshot = comments\.value && refreshed\?\.under === comments\.value \? refreshed\.page : comments\.value/);
  const reload = source.match(/const reloadComments = async \(\) => \{[\s\S]*?\n  \};/)?.[0];
  assert.match(reload ?? '', /setExtraPages\(undefined\);\s*setEarlierPages\(undefined\);\s*setRefreshed\(undefined\);/);
});

test('resolving the last loaded comment rebuilds continuation under the refreshed revision', async () => {
  const { mergeCommentPages } = await import('../src/connect/api/design.ts');
  const all = [8, 2, 7, 0, 6, 3].map((index, i) => comment({ id: `c${i + 1}`, index, createdAt: 6 - i }));
  const first: DesignComments = { comments: all.slice(0, 2), commentsModified: 12, truncated: true, hasMore: true, nextAfterIndex: 2 };
  let extra: { snapshot: DesignComments; page: DesignComments } | undefined = {
    snapshot: first, page: { ...first, comments: all.slice(2, 4), nextAfterIndex: 0 },
  };
  const written = { ...all[3], status: 'resolved' as const };
  const sorted = [...all.slice(0, 3), ...all.slice(4), written];
  const calls: Record<string, unknown>[] = [];
  const loadPage = async (_device: string, _target: unknown, _name: string, options: { afterIndex?: number; expectedCommentsModified?: number } = {}): Promise<DesignComments> => {
    calls.push({ ...options });
    assert.ok(options.expectedCommentsModified === undefined || options.expectedCommentsModified === 13);
    const start = options.afterIndex === undefined ? 0 : sorted.findIndex(c => c.index === options.afterIndex) + 1;
    const comments = sorted.slice(start, start + 2);
    const hasMore = start + comments.length < sorted.length;
    return { comments, commentsModified: 13, truncated: hasMore, hasMore, nextAfterIndex: hasMore ? comments.at(-1)!.index : null };
  };
  let refreshed: { under: DesignComments; page: DesignComments } | undefined;
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const refresh = source.match(/const refreshAfterWrite = async \(written: DesignComment\) => \{[\s\S]*?\n  \};/)?.[0];
  assert.ok(refresh, 'the route’s write refresh');
  await runInNewContext(`${refresh.replace('written: DesignComment', 'written')}\nrefreshAfterWrite(written)`, {
    ...commentWindow, mergeCommentPages, written, commentLoad: { current: 1 }, commentSnapshot: first,
    comments: { value: first }, loadedComments: all.slice(0, 4), device: 'studio', t: {}, name: 'home.html',
    listComments: loadPage,
    listReplies: async (_device: string, _target: unknown, _name: string, id: string, _before: unknown, revision: number) => {
      assert.equal(revision, 13);
      return sorted.find(c => c.id === id);
    },
    setRefreshed: (value: typeof refreshed) => { refreshed = value; },
    setExtraPages: (value: typeof extra | ((previous: typeof extra) => typeof extra)) => { extra = typeof value === 'function' ? value(extra) : value; },
    setEarlierPages: () => {},
    reloadComments: () => assert.fail('a successful rebuild does not need a fallback reload'),
  });
  assert.ok(refreshed);
  const listing = extra?.snapshot === refreshed.page ? extra.page : refreshed.page;
  assert.equal(refreshed.page.commentsModified, 13);
  assert.equal(listing.nextAfterIndex, 6, 'the new cursor follows c5, not the now-resolved c4');
  assert.deepEqual(calls, [{}, { afterIndex: 2, expectedCommentsModified: 13 }], 'rebuild starts at the beginning and uses only fresh cursors');
  const remaining = await loadPage('studio', {}, 'home.html', { afterIndex: listing.nextAfterIndex!, expectedCommentsModified: listing.commentsModified });
  const loaded = mergeCommentPages([refreshed.page.comments, extra?.page.comments ?? [], remaining.comments]);
  assert.deepEqual(loaded.map(c => c.id).sort(), sorted.map(c => c.id).sort(), 'Load more still reaches every unread comment');
  assert.equal(loaded.filter(c => c.id === written.id).length, 1, 'the retained written comment joins its later listing once');
});

test('pins match the hit map’s id and class fields, never its accessible labels, with label-only hit maps as the fallback', async () => {
  const { cleanElements } = await import('../src/connect/api/design.ts');
  // As the host sends it once hit_map.rs carries selector fields: the label is the accessible text; the id and classes are their own fields.
  const box = { x: 540, y: 340, width: 200, height: 48 };
  const startFree = { tag: 'a', label: 'Start free', bbox: box, id: 'start-free', classes: ['cta', 'cta--primary'] };
  const cleaned = cleanElements([startFree, { ...startFree, id: '', classes: [] }, { ...startFree, id: 7, classes: 'btn  primary' }, { ...startFree, id: 'a b', classes: [null, 'x y', 3] }])!;
  assert.deepEqual(cleaned[0], startFree);
  assert.deepEqual(cleaned.slice(1).map(e => [e.id, e.classes]), [[undefined, undefined], [undefined, ['btn', 'primary']], [undefined, ['x', 'y']]], 'only well-formed names survive');
  assert.equal(cleanElements([{ ...startFree, label: 7 }]), undefined, 'the label is still required');

  const heading = { tag: 'h2', label: 'Plans that grow with you', bbox: { x: 40, y: 700, width: 400, height: 48 }, id: 'plans', classes: ['title', 'lg'] };
  const card = { tag: 'div', label: 'Plans that grow with you', bbox: { x: 20, y: 680, width: 440, height: 100 }, id: 'plans-card', classes: ['card'] };
  const elements = [startFree, heading, card];
  // The reported case: a `#start-free` pin whose label reads "Start free" was marked stale; the id field anchors it.
  const onId = comment({ selector: '#start-free', bbox: { x: 0, y: 0, width: 10, height: 10 } });
  assert.deepEqual(liveAnchor(onId, elements), { bbox: startFree.bbox, target: startFree, moved: true });
  assert.deepEqual(liveAnchor(comment({ selector: 'a#start-free', bbox: startFree.bbox }), elements), { bbox: startFree.bbox, target: startFree, moved: false });
  // An id names one element: a changed tag doesn't make the pin stale, and a container's id is not the heading's.
  assert.deepEqual(liveAnchor(comment({ selector: 'button#start-free' }), elements), { bbox: startFree.bbox, target: startFree, moved: true });
  assert.deepEqual(liveAnchor(comment({ selector: 'div#plans-card' }), elements), { bbox: card.bbox, target: card, moved: true });
  assert.deepEqual(liveAnchor(comment({ selector: '#plans' }), elements), { bbox: heading.bbox, target: heading, moved: true });
  // Classes match the classes field, every one the selector names, with the tag.
  assert.deepEqual(liveAnchor(comment({ selector: 'h2.title.lg', bbox: { x: 0, y: 0, width: 5, height: 5 } }), elements), { bbox: heading.bbox, target: heading, moved: true });
  assert.deepEqual(liveAnchor(comment({ selector: '.card', bbox: heading.bbox }), elements), { bbox: card.bbox, target: card, moved: true }, 'the only candidate is the anchor, box or not');
  // A class the element lost, or an id gone from the hit map: no match, so the pin stays put, marked. An id that is
  // present wins over its classes: the element may have lost them, but it is still the one the pin names.
  assert.deepEqual(liveAnchor(comment({ selector: 'h2.title.md' }), elements), { bbox: comment().bbox, moved: false, unverified: true });
  assert.deepEqual(liveAnchor(comment({ selector: '#plans-card.card.tight' }), elements), { bbox: card.bbox, target: card, moved: true });
  assert.deepEqual(liveAnchor(comment({ selector: '#gone' }), elements), { bbox: comment().bbox, moved: false, unverified: true });
  // With fields, a label that reads like a selector is just text: it matches nothing.
  const looksLikeSelector = [{ tag: 'div', label: '#thread-title', bbox: box, id: 'thread-title' }];
  assert.deepEqual(liveAnchor(comment({ selector: '#thread-title', bbox: box }), looksLikeSelector), { bbox: box, target: looksLikeSelector[0], moved: false }, 'the id field matches');
  assert.deepEqual(liveAnchor(comment({ selector: '#other', bbox: box }), [{ ...looksLikeSelector[0], id: undefined, classes: [] }]), { bbox: box, moved: false, unverified: true });
  // An older host's hit map carries no fields: labels that read as the selector still match, as before.
  const older = [{ tag: 'div', label: '#thread-title', bbox: box }, { tag: 'h2', label: '.title', bbox: heading.bbox }];
  assert.deepEqual(liveAnchor(comment({ selector: '#thread-title', bbox: box }), older), { bbox: box, target: older[0], moved: false });
  assert.deepEqual(liveAnchor(comment({ selector: 'h2.title', bbox: { x: 0, y: 0, width: 5, height: 5 } }), older), { bbox: heading.bbox, target: older[1], moved: true });
  // Either way, an id pin whose element moved follows it, and a page pin never moves.
  assert.deepEqual(liveAnchor(comment({ selector: '#start-free', bbox: { x: 0, y: 0, width: 10, height: 10 } }), [startFree]), { bbox: startFree.bbox, target: startFree, moved: true });
  assert.deepEqual(liveAnchor(comment({ selector: 'body', bbox: box }), elements), { bbox: box, moved: false });
});

test('Connect follows opaque list and reply cursors and echoes the first page revision', async () => {
  const store = globalThis as unknown as Record<string, unknown>;
  store.__designCalls = [];
  const calls = store.__designCalls as Record<string, unknown>[];
  const { listComments, listReplies } = await import('../src/connect/api/design.ts');
  const target = { projectId: 'paged' };
  const board = { projectId: 'paged', artboard: 'home.html' };
  const first = await listComments('studio', target, 'home.html', { limit: 2 });
  assert.deepEqual(calls[0], { ...board, limit: 2 });
  assert.deepEqual(first.comments.map(c => c.index), [8, 2]);
  assert.equal(first.hasMore, true);
  assert.equal(first.nextAfterIndex, 2, 'the cursor follows the host sort, even when the first index is higher');
  const revision = { expectedCommentsModified: first.commentsModified };
  const second = await listComments('studio', target, 'home.html', { afterIndex: first.nextAfterIndex!, ...revision });
  const last = await listComments('studio', target, 'home.html', { afterIndex: second.nextAfterIndex!, ...revision });
  assert.deepEqual(calls.slice(1, 3), [{ ...board, afterIndex: 2, ...revision }, { ...board, afterIndex: 0, ...revision }]);
  assert.equal(second.hasMore, true);
  assert.equal(last.hasMore, false);
  assert.equal(last.nextAfterIndex, null);

  const thread = first.comments[0];
  const middle = await listReplies('studio', target, 'home.html', thread.id, thread.nextBeforeReply!, first.commentsModified);
  assert.equal(middle?.replyOffset, 1);
  const oldest = await listReplies('studio', target, 'home.html', thread.id, middle?.nextBeforeReply!, first.commentsModified);
  assert.deepEqual(calls.slice(3), [
    { ...board, commentId: 'c1', beforeReply: 2, ...revision },
    { ...board, commentId: 'c1', beforeReply: 1, ...revision },
  ]);
  assert.deepEqual([...(oldest?.replies ?? []), ...(middle?.replies ?? []), ...(thread.replies ?? [])].map(r => r.id), ['r0', 'r1', 'r2']);
  assert.equal(oldest?.replyCount, 3);
  assert.equal(oldest?.repliesTruncated, true, 'a thread page can omit newer replies with no earlier pages left');
  assert.equal(oldest?.nextBeforeReply, null);
  assert.equal((await listReplies('studio', target, 'home.html', thread.id, 0))?.replyOffset, 0);
  await assert.rejects(listReplies('studio', target, 'home.html', 'gone'), /That comment is gone/);
  delete store.__designCalls;
});

test('a changed comment revision rejects both continuation modes and reloads without a cursor', async () => {
  const store = globalThis as unknown as Record<string, unknown>;
  store.__designCalls = [];
  const calls = store.__designCalls as Record<string, unknown>[];
  const { listComments, listReplies } = await import('../src/connect/api/design.ts');
  const target = { projectId: 'paged' };
  const first = await listComments('studio', target, 'home.html');
  const failure = /Comments changed during download\. Refresh comments\./;
  store.__designRevision = 13;
  try {
    await assert.rejects(listComments('studio', target, 'home.html', {
      afterIndex: first.nextAfterIndex!, expectedCommentsModified: first.commentsModified,
    }), failure);
    await assert.rejects(listReplies('studio', target, 'home.html', 'c1', 2, first.commentsModified), failure);
    const refreshed = await listComments('studio', target, 'home.html');
    assert.equal(refreshed.commentsModified, 13);
    assert.deepEqual(calls.at(-1), { projectId: 'paged', artboard: 'home.html' });
  } finally {
    delete store.__designRevision;
    delete store.__designCalls;
  }
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /if \(message === COMMENTS_CHANGED_DURING_DOWNLOAD\) await reloadComments\(\);\s*setMoreError\(message\)/);
  assert.equal([...source.matchAll(/await showPageError\(e\)/g)].length, 2, 'both paging paths reset and show the host message');
});


test('structural selectors never silently anchor to a matching last step', () => {
  const elements = [
    { tag: 'button', label: 'First', id: 'first', classes: ['action'], bbox: { x: 10, y: 10, width: 80, height: 40 } },
    { tag: 'button', label: 'Second', id: 'second', classes: ['action'], bbox: { x: 110, y: 10, width: 80, height: 40 } },
  ];
  for (const selector of ['button:nth-of-type(2)', 'main > button', 'main button', 'button + button', 'button ~ button',
    'body > main > #second', 'button.action:first-child', 'button[data-action="save"]', ':is(button)', '#second, #first']) {
    const pin = comment({ selector, bbox: elements[0].bbox });
    assert.deepEqual(liveAnchor(pin, elements), { bbox: pin.bbox, moved: false, unverified: true }, selector);
    assert.equal(liveAnchor(pin, undefined).unverified, true, `no hit map can verify ${selector}`);
  }
  assert.deepEqual(liveAnchor(comment({ selector: 'button#second.action' }), elements), { bbox: elements[1].bbox, target: elements[1], moved: true });
});

test('pin navigation reveals the comment row top regardless of discussion height and respects Reduce Motion', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  // The measured view contains only the comment row; notes, replies and reply input follow it.
  assert.match(source, /<View key=\{c.id\}>\s*<View collapsable=\{false\} ref=\{row =>[^\n]+\n\s*<CommentRow[\s\S]*?\/>\s*<\/View>\s*\{c.note/);
  const select = source.match(/const selectFromPin = \(comment: DesignComment\) => \{([\s\S]*?)\n  \};/)?.[1];
  assert.ok(select);
  for (const reduceMotion of [true, false]) {
    for (const rowHeight of [100, 5000]) {
      let offset: { y: number; animated: boolean } | undefined;
      const row = { measureLayout: (_parent: unknown, callback: (x: number, y: number, w: number, h: number) => void) => callback(0, 25, 300, rowHeight) };
      runInNewContext(`(() => { ${select} })()`, {
        comment: { id: 'c' }, haptic: () => {}, setSelection: () => {},
        rowRefs: { current: new Map([['c', row]]) }, listRef: { current: {} }, listTop: { current: 500 },
        pageScroll: { current: { scrollTo: (value: typeof offset) => { offset = value; } } },
        geometry: { sectionGap: 10 }, windowHeight: 800, headerHeight: 80, hasGlass: true, reduceMotion,
      });
      assert.equal(offset?.y, 435, 'comment starts below the header with a small inset');
      assert.equal(offset?.animated, !reduceMotion);
    }
  }
  assert.doesNotMatch(source, /animated: true/);
  assert.match(source, /animationType=\{reduceMotion \? 'none' : 'slide'\}/);
});

test('Design follows OS Reduce Motion changes and ignores a superseded initial query', async () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const effect = source.match(/useEffect\(\(\) => \{([\s\S]*?)\n  \}, \[\]\);/)?.[1];
  assert.ok(effect);
  for (const change of [undefined, false, true]) {
    let listener: ((value: boolean) => void) | undefined;
    let resolveQuery!: (value: boolean) => void;
    let reduced: boolean | undefined;
    let removed = false;
    const cleanup = runInNewContext(`(() => { ${effect} })()`, {
      AccessibilityInfo: {
        addEventListener: (event: string, callback: typeof listener) => {
          assert.equal(event, 'reduceMotionChanged'); listener = callback;
          return { remove: () => { removed = true; } };
        },
        isReduceMotionEnabled: () => new Promise<boolean>(resolve => { resolveQuery = resolve; }),
      },
      setReduceMotion: (value: boolean) => { reduced = value; },
    });
    if (change !== undefined) listener!(change);
    resolveQuery(true);
    await Promise.resolve();
    assert.equal(reduced, change ?? true);
    listener!(!reduced);
    assert.equal(reduced, !(change ?? true));
    cleanup();
    assert.equal(removed, true);
  }
});


test('post-write refresh retains only a comment verified at the refreshed revision', async () => {
  const { verifiedCommentWindow } = await import('../src/ui/design/window.ts');
  const stale = comment({ id: 'written', text: 'Old acknowledgement' });
  const fresh = { ...stale, text: 'Desktop changed this', index: 12 };
  const page: DesignComments = { checkout: 'checkout', commentsModified: 42, comments: [comment({ id: 'other' })], truncated: false, hasMore: false, nextAfterIndex: null };
  let calls = 0;
  const fetch = async (revision: number) => { calls++; assert.equal(revision, 42); return fresh; };
  assert.deepEqual((await verifiedCommentWindow(page, stale.id, fetch)).comments, page.comments, 'complete list proves deletion; never resurrect the acknowledgement');
  assert.equal(calls, 0);
  assert.deepEqual((await verifiedCommentWindow({ ...page, truncated: true }, stale.id, fetch)).comments, page.comments, 'truncated replies do not make a complete listing partial');
  assert.deepEqual((await verifiedCommentWindow({ ...page, hasMore: undefined, truncated: true }, stale.id, fetch)).comments, page.comments, 'legacy truncation cannot verify single-thread paging support');
  assert.equal(calls, 0);
  const partial = { ...page, hasMore: true, nextAfterIndex: 7, truncated: true };
  const retained = await verifiedCommentWindow(partial, stale.id, fetch);
  assert.deepEqual(retained.comments, [...page.comments, fresh]);
  assert.equal(retained.nextAfterIndex, 7, 'single-thread verification never moves the listing cursor');
  assert.equal(calls, 1);
  assert.deepEqual((await verifiedCommentWindow(partial, stale.id, async () => undefined)).comments, page.comments, 'missing single thread is dropped');
  assert.deepEqual((await verifiedCommentWindow({ ...partial, commentsModified: undefined }, stale.id, fetch)).comments, page.comments, 'without a revision retention cannot be verified');
  const present = { ...partial, comments: [fresh] };
  assert.deepEqual((await verifiedCommentWindow(present, stale.id, fetch)).comments, [fresh], 'fresh pages win over the write acknowledgement');
  await assert.rejects(verifiedCommentWindow(partial, stale.id, async () => { throw new Error('Comments changed during download. Refresh comments.'); }), /Comments changed/);
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const refresh = source.match(/const refreshAfterWrite = async \(written: DesignComment\) => \{[\s\S]*?\n  \};/)?.[0] ?? '';
  assert.match(refresh, /verifiedCommentWindow/);
  assert.match(refresh, /listReplies\(device, t, name, written\.id, undefined, revision\)/);
  assert.doesNotMatch(refresh, /withWritten/);
});


test('live target labels follow the verified pin even when another element occupies its saved box', () => {
  const saved = { x: 20, y: 20, width: 200, height: 40 };
  const replacement = { tag: 'button', label: 'Delete account', id: 'delete', bbox: saved };
  const target = { tag: 'a', label: 'Start free', id: 'start', bbox: { ...saved, y: 300 } };
  const nested = { tag: 'span', label: 'Wrong nested label', bbox: target.bbox };
  const pin = comment({ selector: '#start', bbox: saved });
  const elements = [replacement, nested, target];
  const anchor = liveAnchor(pin, elements);
  assert.equal(anchor.target, target);
  assert.deepEqual(anchor.bbox, target.bbox);
  assert.equal(commentTarget(pin, elements, anchor), '“Start free” (link)');
  assert.equal(commentTarget(pin, elements), '“Start free” (link)');
  assert.equal(commentTarget(comment({ selector: '#gone', bbox: saved }), elements), 'element', 'a replacement at the saved box does not name a missing anchor');
});

test('unverifiable anchors use a neutral hint while verified movement is reported separately', () => {
  const target = { tag: 'button', label: 'Save', id: 'save', bbox: { x: 10, y: 10, width: 80, height: 40 } };
  for (const selector of ['main > button', 'button:nth-of-type(1)', '#missing']) {
    const pin = comment({ selector, bbox: target.bbox, origin: 'desktop' });
    const anchor = liveAnchor(pin, [target]);
    assert.equal(anchor.moved, false, selector);
    assert.equal(anchor.unverified, true, selector);
    assert.deepEqual(anchor.bbox, pin.bbox);
    assert.equal(commentSubtitle(pin, 'button', false, anchor.moved, anchor.unverified), 'You · Anchor not verified on phone · button');
  }
  const pin = comment({ selector: '#save', bbox: { ...target.bbox, y: 400 } });
  assert.equal(liveAnchor(pin, [target]).moved, true, 'verified changed coordinates confirm movement');
  assert.equal(liveAnchor({ ...pin, bbox: target.bbox }, [target]).moved, false);
  assert.equal(liveAnchor(pin).unverified, true, 'no hit map cannot verify an element');
  assert.equal(liveAnchor(comment(), [target]).unverified, undefined, 'page coordinates need no selector verification');
});

test('coordinate pins require Board theme and offer a switch back from either theme override', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const ownTheme = source.match(/const ownTheme = [^;]+;/)?.[0];
  const hint = source.match(/const themePinHint = [^;]+;/)?.[0];
  assert.ok(ownTheme);
  assert.ok(hint);
  for (const themeChoice of ['board', 'light', 'dark']) {
    const boardTheme = runInNewContext(`${ownTheme} ownTheme`, { themeChoice });
    assert.equal(boardTheme, themeChoice === 'board');
    assert.equal(writeControls({ value: READY_PREVIEW }, { value: READY_COMMENTS }, boardTheme).canPin, boardTheme);
    for (const canComment of [false, true]) for (const archived of [false, true]) {
      assert.equal(runInNewContext(`${hint} themePinHint`, { ownTheme: boardTheme, canComment, archived }), !boardTheme && canComment && !archived);
    }
  }
  assert.match(source, /Switch Theme to Board to place a pin\./);
  assert.match(source, /label: 'Use Board theme'[\s\S]*?setThemeChoice\('board'\)/);
  assert.match(source, /const showPins = ownWidth && ownTheme && /, 'saved body coordinates are hidden in alternate themes');
});

test('N20: a stem route lists its board\'s comments ignoring case; a .html route stays exact', () => {
  const list = [comment({ id: 'a', artboard: 'home.html', index: 0 }), comment({ id: 'b', artboard: 'about.html', index: 1 })];
  assert.deepEqual(threadOrder(list, 'home').map(c => c.id), ['a']);
  assert.deepEqual(threadOrder(list, 'Home').map(c => c.id), ['a']);
  assert.deepEqual(threadOrder(list, 'Home.html').map(c => c.id), []);
  assert.equal(onBoard('home.html', 'home.html'), true);
});

test('N21: cluster pin modal traps VoiceOver focus and closes on escape like the element picker', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(source, /<Modal visible=\{elementPicker[^\n]*onRequestClose=\{closeElementPicker\}>\s*<SafeAreaView[^>]*accessibilityViewIsModal onAccessibilityEscape=\{closeElementPicker\}>/);
  assert.match(source, /<Modal visible=\{!!pickedGroup\}[^\n]*onRequestClose=\{closePinPicker\}>\s*<SafeAreaView[^>]*accessibilityViewIsModal onAccessibilityEscape=\{closePinPicker\}>\s*<ScrollView[^>]*>\s*<CardTitled title="Comments at this spot">/);
});

test('N21: CommentRow exposes the pin hint only when the comment actually draws a pin', async () => {
  const { default: ts } = await import('typescript');
  const rowSource = readFileSync(new URL('../src/ui/design/CommentRow.tsx', import.meta.url), 'utf8');
  const { outputText } = ts.transpileModule(rowSource, { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } });
  const jsx = (type: unknown, props: Record<string, unknown>) => ({ type, props });
  const modules: Record<string, unknown> = {
    'react/jsx-runtime': { jsx, jsxs: jsx },
    'react-native': { StyleSheet: { create: (s: unknown) => s, hairlineWidth: 0.5 }, Text: 'Text', View: 'View' },
    '../ds/index.ts': { Button: 'Button', geometry: { rowHeightSubtitle: 56, innerRadius: 10, chipRadius: 999, hairline: 0.5 }, PressScale: 'PressScale', type: { body: {}, caption: {}, subhead: {} } },
    '../theme.ts': { useColors: () => ({ muted: '#666', text: '#111', tintFill: '#eef', tint: '#06f', cardInner: '#f5f5f5', border: '#ddd' }) },
    './geometry.ts': { commentLabel },
  };
  const renderHint = (status: 'open' | 'resolved', pinned?: boolean) => runInNewContext(`${outputText}
    const tree = exports.CommentRow({ comment: { ...baseComment, status, number: 2 }, subtitle: 'You · Page', selected: false,
      ...(pinned !== undefined ? { pinned } : {}), onPress: () => {} });
    const pressable = Array.isArray(tree.props.children) ? tree.props.children[0] : tree.props.children;
    pressable.props.accessibilityHint;`, {
    exports: {},
    require: (name: string) => { assert.ok(name in modules, name); return modules[name]; },
    baseComment: comment(), status, pinned,
  });
  assert.equal(renderHint('open', true), 'Shows its pin on the preview');
  assert.equal(renderHint('open', false), undefined, 'outside preview or pins hidden');
  assert.equal(renderHint('open', undefined), undefined, 'default is unpinned');
  assert.equal(renderHint('resolved', false), undefined);
  assert.equal(renderHint('resolved', true), undefined, 'resolved comments never draw a pin');

  const routeSource = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  assert.match(routeSource, /<CommentRow comment=\{c\}[\s\S]*?pinned=\{c\.status === 'open' && !!pinAt\(c\)\} onPress=\{\(\) => select\(c\)\}/);
  const isPinned = (c: DesignComment, showPins: boolean) =>
    c.status === 'open' && !!(showPins ? pinPoint(c.bbox, SIZE, SHOWN, 22, c) : null);
  assert.equal(isPinned(comment({ status: 'open' }), true), true);
  assert.equal(isPinned(comment({ status: 'resolved' }), true), false);
  assert.equal(isPinned(comment({ status: 'open', bbox: { x: 10, y: 5000, width: 10, height: 10 } }), true), false);
  assert.equal(isPinned(comment({ status: 'open' }), false), false);
});

test('N21: Theme and Width overrides show one combined notice and are not duplicated in the composer', async () => {
  const { default: ts } = await import('typescript');
  const { WIDTH_PIN_HINT, showWidthPinHint } = await import('../src/ui/design/reply.ts');
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const fnBlock = source.match(/type PinOverrideReset = [\s\S]*?\n\}\n/)?.[0];
  const resetBlock = source.match(/const resetBoardView = \(reset: PinOverrideReset\) => \{[\s\S]*?\n  \};/)?.[0];
  assert.ok(fnBlock && resetBlock, 'combined override notice helpers');
  const { outputText } = ts.transpileModule(`${fnBlock}\n${resetBlock}\nexport { pinOverrideNotice, resetBoardView };`, {
    compilerOptions: { module: ts.ModuleKind.CommonJS },
  });
  let theme = 'dark', width = '390', haptics = 0;
  const mod: {
    pinOverrideNotice?: (args: { ownTheme: boolean; ownWidth: boolean; widthPinHint: boolean; themePinHint: boolean }) =>
      { text: string; action?: { label: string; hint: string; reset: 'theme' | 'width' | 'both' } } | null;
    resetBoardView?: (reset: 'theme' | 'width' | 'both') => void;
  } = {};
  runInNewContext(outputText, {
    exports: mod, WIDTH_PIN_HINT,
    haptic: () => { haptics++; },
    setThemeChoice: (next: string) => { theme = next; },
    setWidthChoice: (next: string) => { width = next; },
  });
  const notice = (ownTheme: boolean, ownWidth: boolean, canComment: boolean, archived = false) => mod.pinOverrideNotice!({
    ownTheme, ownWidth,
    widthPinHint: showWidthPinHint({ ownWidth, canComment, archived }),
    themePinHint: !ownTheme && canComment && !archived,
  });

  assert.equal(notice(true, true, true), null);
  assert.deepEqual(JSON.parse(JSON.stringify(notice(false, true, false))), { text: 'Pins show in the board’s own theme.' });
  assert.deepEqual(JSON.parse(JSON.stringify(notice(true, false, false))), { text: 'Pins show at the board’s own width.' });
  assert.deepEqual(JSON.parse(JSON.stringify(notice(false, false, false))), { text: 'Pins show in the board’s own theme and width.' });
  assert.deepEqual(JSON.parse(JSON.stringify(notice(false, false, true, true))), { text: 'Pins show in the board’s own theme and width.' });

  const themeOnly = notice(false, true, true);
  assert.equal(themeOnly?.text, 'Pins show in the board’s own theme. Switch Theme to Board to place a pin.');
  assert.equal(themeOnly?.action?.label, 'Use Board theme');
  assert.equal(themeOnly?.action?.reset, 'theme');

  const widthOnly = notice(true, false, true);
  assert.equal(widthOnly?.text, 'Pins show at the board’s own width. Switch Width to Board to place a pin.');
  assert.equal(widthOnly?.action?.label, 'Use Board width');
  assert.equal(widthOnly?.action?.reset, 'width');

  const both = notice(false, false, true);
  assert.equal(both?.text, 'Pins show in the board’s own theme and width. Switch Theme and Width to Board to place a pin.');
  assert.equal(both?.action?.label, 'Use Board theme and width');
  assert.equal(both?.action?.reset, 'both');

  mod.resetBoardView!('theme');
  assert.deepEqual([theme, width, haptics], ['board', '390', 1]);
  theme = 'light';
  mod.resetBoardView!('width');
  assert.deepEqual([theme, width, haptics], ['light', 'board', 2]);
  width = '768';
  mod.resetBoardView!('both');
  assert.deepEqual([theme, width, haptics], ['board', 'board', 3]);
});

test('N21: initial comments show a loading row, a comments-specific failure with Retry, and an explanatory truncation body', () => {
  const source = readFileSync(new URL('../src/app/design.tsx', import.meta.url), 'utf8');
  const gates = source.match(/const activePreview = preview\.value;[\s\S]*?(?=  const staleAnchor)/)?.[0];
  assert.ok(gates);
  const evalGates = (preview: { value?: DesignPreview; error?: string; loading?: boolean }, comments: { value?: DesignComments; error?: string; loading?: boolean }) =>
    runInNewContext(`${gates}\n({ showRefreshError, canPin, canToggle })`, {
      preview, comments, refreshed: undefined, ownWidth: true, ownTheme: true, canComment: true, canResolve: true, refreshing: false, statusError: '', draft: null,
      hasPinRevision: (value?: DesignPreview) => !!value?.checkoutId && !!value.renderRevision,
    }) as { showRefreshError: boolean; canPin: boolean; canToggle: boolean };

  // Initial comments failure while preview succeeded: do not claim "Couldn't refresh the artboard"; show comments-specific error instead.
  assert.deepEqual(JSON.parse(JSON.stringify(evalGates({ value: READY_PREVIEW }, { error: 'Timed out' }))), {
    showRefreshError: false, canPin: false, canToggle: false,
  });
  // Refresh failures after initial load still raise showRefreshError.
  assert.equal(evalGates({ value: READY_PREVIEW }, { value: READY_COMMENTS, error: 'Timed out' }).showRefreshError, true);
  assert.equal(evalGates({ value: READY_PREVIEW, error: 'Timed out' }, { value: READY_COMMENTS }).showRefreshError, true);

  assert.match(source, /\) : comments\.error \? \(\s*<Banner visible tone="danger" title="Couldn’t load the comments" body=\{comments\.error\}\s*action=\{\{ label: 'Retry', onPress: \(\) => void reloadComments\(\), loading: comments\.loading \}\} \/>/);
  assert.doesNotMatch(source, /!activePreview && comments\.error/, 'comments failure shows even when the preview rendered');
  assert.match(source, /\) : comments\.loading \? \(\s*<View style=\{styles\.loadingComments\} accessible accessibilityLabel="Loading comments">[\s\S]*?<ActivityIndicator size="small"[\s\S]*?Loading comments…/);
  assert.match(source, /<Banner visible=\{commentsTruncated\} tone="warning" title="Some comments not shown"\s*body="Older comments or replies were left out to fit the response\. Open Design Studio on desktop to read all comments, or update PandaCode on desktop to load more here\." \/>/);
});
