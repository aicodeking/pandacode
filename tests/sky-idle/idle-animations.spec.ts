import { expect, test, type Page } from '@playwright/test';

/** The first row's status slot. A sidebar redraw replaces the row at any time, so every sample looks the slot up again in
 *  the page, in the same task that reads its style: a detached node has no computed style to speak of. */
const SLOT = '#navigation .task-item.task-oneline>.task-line>.task-indicator';
async function openSidebar(page: Page): Promise<{ reducedMotion: boolean }> {
  await page.goto('/');
  await expect(page.locator(SLOT).first()).toBeAttached({ timeout: 15_000 });
  return { reducedMotion: await page.evaluate(() => matchMedia('(prefers-reduced-motion: reduce)').matches) };
}

/** A running row's ::before, read once `<html>` carries neither data-streaming nor data-idle-shed, in the task that saw
 *  it. The class goes on in that task too. A redraw that leaves no row for a moment is waited out. */
const atRest = (page: Page) => page.evaluate(slot => new Promise<{ content: string; animation: string }>(resolve => {
  const root = document.documentElement;
  const read = (): boolean => {
    const node = document.querySelector(slot);
    if (!node || root.hasAttribute('data-streaming') || root.hasAttribute('data-idle-shed')) return false;
    node.classList.add('running');
    const style = getComputedStyle(node, '::before');
    resolve({ content: style.content, animation: style.animationName });
    node.classList.remove('running');
    return true;
  };
  if (read()) return;
  const observer = new MutationObserver(() => { if (read()) observer.disconnect(); });
  observer.observe(root, { attributes: true, attributeFilter: ['data-streaming', 'data-idle-shed'], childList: true, subtree: true });
}), SLOT);

// 0.3.188–0.3.198 idled at ~78 wakeups/s on macOS 26: a sidebar row's running pulse lived on a ::before that the
// streaming rule removes with content:none, and WebKit kept ticking that animation after the run ended (zero pixels
// changed). Proven on the ADEMark VM: removing the animation with the pseudo dropped A6 from 42.9/15.2/19.2 to
// 1.4/0.0/1.8 wakeups/s (app/GPU/WebContent). Newer WebKit cancels it, so the guard is on the style itself.
test('a streaming row drops its pulse with its ::before, and an idle workspace runs no timed animation', async ({ page }) => {
  const { reducedMotion } = await openSidebar(page);
  // At rest the pulse is on the ::before (unless the user reduced motion). Read in the same task that sees the page at
  // rest: a run the preview starts holds data-streaming for STREAMING_OFF_HOLD_MS after it ends.
  expect(await atRest(page)).toEqual({ content: '""', animation: reducedMotion ? 'none' : 'state-pulse' });
  // Streaming removes that pseudo: its animation must go with it, in the same style.
  const streaming = await page.evaluate(slot => {
    const node = document.querySelector(slot);
    if (!node) throw new Error('No connected task indicator');
    const had = document.documentElement.hasAttribute('data-streaming');
    node.classList.add('running');
    document.documentElement.setAttribute('data-streaming', '');
    const style = getComputedStyle(node, '::before');
    const read = { content: style.content, animation: style.animationName };
    document.documentElement.toggleAttribute('data-streaming', had);
    node.classList.remove('running');
    return read;
  }, SLOT);
  expect(streaming).toEqual({ content: 'none', animation: 'none' });
  // Idle: nothing runs on the document timeline (scroll-driven fades follow their scroller and never tick at rest).
  await page.mouse.move(1, 1);
  await expect.poll(() => page.evaluate(() => document.getAnimations()
    .filter(animation => animation.playState === 'running' && animation.timeline === document.timeline)
    .map(animation => (animation as CSSAnimation).animationName ?? (animation as CSSTransition).transitionProperty ?? animation.id)), { timeout: 10_000 }).toEqual([]);
});

// An idle shed (html[data-idle-shed]) during a stream stops the slot's pulse too, and the ::before stays gone with its
// animation; the pulse comes back as soon as the shed lifts.
test('a streaming row under an idle shed runs no pulse, and lifting the shed restores it', async ({ page }) => {
  const { reducedMotion } = await openSidebar(page);
  // One synchronous task: page-state.ts cannot change the attributes between the writes and the reads.
  const read = await page.evaluate(slot => {
    const node = document.querySelector(slot);
    if (!node) throw new Error('No connected task indicator');
    const root = document.documentElement, had = { streaming: root.hasAttribute('data-streaming'), shed: root.hasAttribute('data-idle-shed') };
    node.classList.add('running');
    root.setAttribute('data-streaming', '');
    root.setAttribute('data-idle-shed', '');
    const before = getComputedStyle(node, '::before');
    const shed = { dot: getComputedStyle(node).animationName, before: { content: before.content, animation: before.animationName } };
    root.removeAttribute('data-idle-shed');
    const lifted = getComputedStyle(node).animationName;
    root.toggleAttribute('data-streaming', had.streaming);
    root.toggleAttribute('data-idle-shed', had.shed);
    node.classList.remove('running');
    return { shed, lifted };
  }, SLOT);
  expect(read.shed).toEqual({ dot: 'none', before: { content: 'none', animation: 'none' } });
  expect(read.lifted).toBe(reducedMotion ? 'none' : 'state-pulse');
});
