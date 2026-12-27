import test from 'node:test';
import assert from 'node:assert/strict';
import { syncCodeScrollIn } from '../src/clamp-inert.ts';

test('inner scrolls in a reply and its custom view share one clamp measurement until expanded', t => {
  const frames = [], attrs = new Set();
  let clamped = true, top = 150, reads = 0;
  class Root extends EventTarget {
    querySelectorAll(selector) { return selector.includes('button') ? this.controls : []; }
    addEventListener(type, listener, options) {
      if (type === 'scroll') assert.ok(options.capture && options.passive);
      super.addEventListener(type, listener, options);
    }
  }
  class Element extends Root {
    isConnected = true;
    matches(selector) {
      if (this === body) return selector === '.turn-card-reply-body' || (selector.includes('data-overflow') && clamped);
      return this === button && selector.includes('button');
    }
    getClientRects() { return [{}]; }
    getBoundingClientRect() {
      if (this === body) { reads++; return { top: 0, bottom: 100, left: 0, right: 200 }; }
      return { top, bottom: top + 20, left: 0, right: 40 };
    }
    hasAttribute(key) { return attrs.has(key); }
    setAttribute(key) { attrs.add(key); }
    removeAttribute(key) { attrs.delete(key); }
  }
  const body = new Element(), host = new Element(), shadow = new Root(), button = new Element();
  body.controls = [host]; host.parentNode = body; host.shadowRoot = shadow;
  shadow.host = host; shadow.controls = [button]; button.parentNode = shadow;
  for (const [key, value] of Object.entries({ Element, ShadowRoot: Root, document: {}, requestAnimationFrame: cb => frames.push(cb) })) {
    const previous = globalThis[key];
    globalThis[key] = value;
    t.after(() => { if (previous === undefined) delete globalThis[key]; else globalThis[key] = previous; });
  }
  const frame = () => { assert.equal(frames.length, 1); frames.shift()(); };
  syncCodeScrollIn(body, true); frame();
  assert.ok(attrs.has('inert'));
  top = 30;
  shadow.dispatchEvent(new Event('scroll'));
  shadow.dispatchEvent(new Event('scroll'));
  frame();
  assert.equal(reads, 2);
  assert.ok(!attrs.has('inert'));
  top = 150;
  body.dispatchEvent(new Event('scroll'));
  frame();
  assert.ok(attrs.has('inert'));
  clamped = false;
  syncCodeScrollIn(body, true); frame();
  assert.ok(!attrs.has('inert'));
  for (const root of [body, shadow]) root.dispatchEvent(new Event('scroll'));
  assert.equal(frames.length, 0);
});
