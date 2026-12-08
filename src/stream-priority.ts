/* Give edits time to echo before starting passive writes. */
const TYPING_PROTECT_MS = 20;
const TYPING_SESSION_MS = 400;
const STREAM_TYPING_PACE_MS = 33;
const STREAM_TYPING_MAX_HOLD_MS = 100;
let quietAt = -Infinity;
let lastTypingAt = -Infinity;
let typingEpoch = 0;
let lastStreamDrainAt = -Infinity;
let streamQueuedAt = -Infinity;
type Wake = { at: number; cancel: () => void };
const queue = new Map<unknown, { write: () => void; due: number }>();
const streamQueue = new Map<unknown, () => void>();
const typingStartListeners = new Set<() => void>();
let wake: Wake | undefined;
let streamWake: (() => void) | undefined;
let streamWakeDue = false;
let drainingStream = false;
let postPaintStream = false;

/** Subscribe to typing-start notifications invoked inside noteTyping. Returns an unsubscribe function. */
export function onTypingStart(listener: () => void): () => void {
  typingStartListeners.add(listener);
  return () => { typingStartListeners.delete(listener); };
}

function noteTyping(event: Event): void {
  const target = event.composedPath()[0];
  if (!(target instanceof HTMLElement)) return;
  if (target.localName === 'textarea' || target.localName === 'input' || target.isContentEditable) {
    const now = performance.now();
    if (!typingRecently(now)) lastStreamDrainAt = -Infinity;
    lastTypingAt = now;
    quietAt = now + TYPING_PROTECT_MS;
    postPaintStream = true;
    typingEpoch++;
    for (const listener of typingStartListeners) listener();
    if (!streamWakeDue || streamWait(now) > 0) {
      stopStreamWake();
      armStream();
    }
  }
}

if (typeof document !== 'undefined' && typeof document.addEventListener === 'function') {
  const capture = { capture: true, passive: true };
  document.addEventListener('keydown', event => {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    const { key } = event;
    if (key.length === 1 || key === 'Backspace' || key === 'Delete' || key === 'Enter' || key === 'Dead' || key === 'Process') noteTyping(event);
  }, capture);
  document.addEventListener('beforeinput', noteTyping, capture);
  document.addEventListener('input', noteTyping, capture);
  document.addEventListener('visibilitychange', () => {
    stopWake();
    stopStreamWake();
    arm();
    armStream();
  });
}

/** A send or thread switch presents immediately and lets due passive writes use the next paint. */
export function endTypingBurst(): void {
  quietAt = -Infinity;
  lastTypingAt = -Infinity;
  lastStreamDrainAt = -Infinity;
  postPaintStream = false;
  stopStreamWake();
  arm();
  armStream();
}

export function typingQuietWait(now = performance.now()): number {
  return Math.max(0, Math.ceil(quietAt - now));
}

export function typingRecently(now = performance.now()): boolean {
  return now - lastTypingAt < TYPING_SESSION_MS;
}

export function typingSessionWait(now = performance.now()): number {
  return Math.max(0, Math.ceil(lastTypingAt + TYPING_SESSION_MS - now));
}

function stopWake(): void {
  wake?.cancel();
  wake = undefined;
}

function afterFrame(write: () => void): () => void {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const post = () => { timer = setTimeout(write, 0); };
  const frame = typeof requestAnimationFrame === 'function' && !(typeof document !== 'undefined' && document.hidden)
    ? requestAnimationFrame(post) : undefined;
  if (frame === undefined) post();
  return () => {
    if (timer !== undefined) clearTimeout(timer);
    else if (frame !== undefined) cancelAnimationFrame(frame);
  };
}

function arm(): void {
  if (!queue.size) { stopWake(); return; }
  if (wake?.at === -Infinity) return; // A post-paint wake is already in flight.
  let due = Infinity;
  for (const item of queue.values()) due = Math.min(due, item.due);
  const at = Math.max(due, quietAt);
  if (wake && wake.at <= at) return;
  stopWake();
  const now = performance.now();
  if (at > now) {
    const timer = setTimeout(() => { wake = undefined; arm(); }, Math.ceil(at - now));
    wake = { at, cancel: () => clearTimeout(timer) };
    return;
  }
  wake = { at: -Infinity, cancel: afterFrame(drain) };
}

function drain(): void {
  wake = undefined;
  const now = performance.now();
  if (!typingQuietWait(now)) {
    for (const [key, { due, write }] of queue) {
      if (due > now) continue;
      queue.delete(key);
      try { write(); } finally { arm(); }
      return;
    }
  }
  arm();
}

/** Replace a pending write for this key in place. Delayed writes wait until they are ready. */
export function schedulePassiveWork(key: unknown, write: () => void, delay = 0): void {
  queue.set(key, { write, due: performance.now() + (Number.isFinite(delay) ? Math.max(0, delay) : 0) });
  arm();
}

export function cancelPassiveWork(key: unknown): void {
  if (queue.delete(key)) arm();
}

/** Schedule a passive write with a minimum delay. Returns a cancel function for replaced or detached work. */
export function afterTypingQuiet(write: () => void, delay = 0): () => void {
  const key = Symbol();
  schedulePassiveWork(key, write, delay);
  return () => cancelPassiveWork(key);
}

/** A scheduled stream slot may start even during continuous typing. An async render keeps
 * its permission only while the same typing epoch is active. */
export function streamPaintGuard(): (() => boolean) | undefined {
  if (!drainingStream && typingQuietWait() > 0) return;
  const epoch = typingEpoch;
  return () => epoch === typingEpoch || !typingRecently();
}

function stopStreamWake(): void {
  streamWake?.();
  streamWake = undefined;
  streamWakeDue = false;
}

function streamWait(now: number): number {
  if (!typingRecently(now)) return 0;
  const due = Math.max(quietAt, lastStreamDrainAt + STREAM_TYPING_PACE_MS);
  // A continuous sequence of edits can keep moving quietAt. Cap the time a reply waits for a frame.
  const deadline = Math.max(streamQueuedAt, lastStreamDrainAt) + STREAM_TYPING_MAX_HOLD_MS;
  return Math.max(0, Math.ceil(Math.min(due, deadline) - now));
}

function armStream(): void {
  if (drainingStream) return;
  if (!streamQueue.size) { stopStreamWake(); return; }
  if (streamWake) return;
  const wait = streamWait(performance.now());
  if (wait > 0) {
    const timer = setTimeout(() => { streamWake = undefined; armStream(); }, wait);
    streamWake = () => clearTimeout(timer);
    return;
  }
  streamWakeDue = true;
  if ((!postPaintStream || !typingRecently()) && typeof requestAnimationFrame === 'function' && !(typeof document !== 'undefined' && document.hidden)) {
    const frame = requestAnimationFrame(drainStream);
    streamWake = () => cancelAnimationFrame(frame);
  } else {
    streamWake = afterFrame(drainStream);
  }
}

function drainStream(): void {
  streamWake = undefined;
  streamWakeDue = false;
  if (!streamQueue.size) { streamQueuedAt = -Infinity; return; }
  const now = performance.now();
  if (streamWait(now) > 0) { armStream(); return; }
  postPaintStream = false;
  lastStreamDrainAt = now;
  drainingStream = true;
  try {
    const ran = new Set<unknown>();
    // Map iteration includes new keys enqueued by the presenter in this frame.
    for (const [key, write] of streamQueue) {
      if (ran.has(key)) continue;
      ran.add(key);
      streamQueue.delete(key);
      write();
    }
  } finally {
    drainingStream = false;
    streamQueuedAt = streamQueue.size ? now : -Infinity;
    armStream();
  }
}

/** Coalesce stream writes by key and present the queued batch in the next allowed frame. */
export function scheduleStreamWork(key: unknown, write: () => void): void {
  if (!streamQueue.size) streamQueuedAt = performance.now();
  streamQueue.set(key, write);
  armStream();
}

export function cancelStreamWork(key: unknown): void {
  if (streamQueue.delete(key)) {
    if (!streamQueue.size) streamQueuedAt = -Infinity;
    armStream();
  }
}
