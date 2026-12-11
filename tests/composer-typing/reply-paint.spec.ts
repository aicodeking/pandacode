import { expect, test } from '@playwright/test';
import { openComposer } from './helpers';

const liveText = '#stream-region .live-text';

for (const following of [true, false]) {
  test(`a reply drains between keystrokes, ${following ? 'following the bottom' : 'keeping the reader’s place'}`, async ({ page }) => {
    // Keep native height animations off the virtual clock used for the typing deadlines.
    await page.emulateMedia({ reducedMotion: 'reduce' });
    const field = await openComposer(page);
    const emit = (text: string) => field.evaluate((prompt, text) => {
      (window as Window & { __previewEmit: (name: string, event: unknown) => void })
        .__previewEmit('agent-event', { sessionId: (prompt as HTMLElement).dataset.sessionId, kind: 'text', text });
    }, text);
    await emit('*Starting the reply.*' + '\n\nA paragraph to fill the transcript.'.repeat(19));
    await expect(page.locator(`${liveText} em`)).toHaveText('Starting the reply.');
    await expect(page.locator(`${liveText} p`)).toHaveCount(20);

    const scroller = page.locator('#transcript');
    const scroll = () => scroller.evaluate(async node => {
      const { isFollowingTranscript } = await import('/src/transcript-scroll.ts');
      return {
        top: node.scrollTop, gap: node.scrollHeight - node.scrollTop - node.clientHeight,
        following: isFollowingTranscript(node as HTMLElement),
      };
    });
    await expect.poll(() => scroller.evaluate(node => node.scrollHeight - node.clientHeight)).toBeGreaterThan(350);
    await page.clock.install();
    await scroller.evaluate((node, atBottom) => {
      if (atBottom) {
        node.scrollTop = node.scrollHeight;
        node.dispatchEvent(new WheelEvent('wheel', { deltaY: 350, bubbles: true }));
      } else {
        node.dispatchEvent(new WheelEvent('wheel', { deltaY: -350, bubbles: true }));
        node.scrollTop = Math.max(0, node.scrollTop - 350);
      }
    }, following);
    await expect.poll(async () => (await scroll()).following).toBe(following);
    if (following) await expect.poll(async () => (await scroll()).gap).toBeLessThanOrEqual(2);
    else await expect.poll(async () => (await scroll()).gap).toBeGreaterThan(100);
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
    // Let the wheel gesture settle before typing and reply growth overlap.
    await page.clock.runFor(160);
    const before = await scroll();
    expect(before.following).toBe(following);
    const intervals = [200, 275, 225, 280, 300];
    const painted = page.locator(`${liveText} strong`);
    for (const [index, interval] of intervals.entries()) {
      await field.press('a');
      expect(await field.inputValue()).toBe('a'.repeat(index + 1));
      await emit(`\n\nParagraph **token ${index}** of the streamed reply.`);
      await page.clock.runFor(19);
      expect(await painted.count()).toBe(index);
      await page.clock.runFor(interval - 19);
      expect(await painted.allTextContents()).toEqual(intervals.slice(0, index + 1).map((_, part) => `token ${part}`));
      await expect(field).toBeFocused();
      const position = await scroll();
      expect(position.following, JSON.stringify({ index, before, position })).toBe(following);
      if (following) expect(position.gap).toBeLessThanOrEqual(2);
      else expect(position.top).toBe(before.top);
    }
  });
}

test('stream work batches nested writes in one slot and paces requeued work between edits', async ({ page }) => {
  await page.clock.install();
  const field = await openComposer(page);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  await field.evaluate(async box => {
    const { cancelStreamWork, scheduleStreamWork } = await import('/src/stream-priority.ts');
    const write = (label: string) => { box.dataset.streamWrites = (box.dataset.streamWrites ?? '') + label; };
    const next = (count: number): void => {
      scheduleStreamWork('backlog', () => {
        write(String(count));
        if (count < 5) next(count + 1);
      });
    };
    box.dispatchEvent(new InputEvent('input', { bubbles: true }));
    next(1);
    scheduleStreamWork('first', () => {
      write('A');
      cancelStreamWork('cancel');
      scheduleStreamWork('replace', () => write('B'));
      scheduleStreamWork('nested', () => write('D'));
    });
    scheduleStreamWork('cancel', () => write('stale'));
    scheduleStreamWork('replace', () => write('stale'));
  });
  const writes = () => field.getAttribute('data-stream-writes');
  await page.clock.runFor(19);
  expect(await writes()).toBeNull();
  await page.clock.runFor(17);
  expect(await writes()).toBe('1ABD');
  await page.clock.runFor(214);
  expect(await writes()).toBe('1ABD2345');

  await field.evaluate(async box => {
    const { endTypingBurst, scheduleStreamWork } = await import('/src/stream-priority.ts');
    box.dispatchEvent(new InputEvent('input', { bubbles: true }));
    scheduleStreamWork('end', () => { box.dataset.streamWrites += 'C'; });
    endTypingBurst();
  });
  expect(await writes()).toBe('1ABD2345');
  await page.clock.runFor(18);
  expect(await writes()).toBe('1ABD2345C');
});

test('continuous typing releases a stream slot at the 100 ms hold ceiling', async ({ page }) => {
  await page.clock.install();
  const field = await openComposer(page);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  const type = () => field.evaluate(box => { box.dispatchEvent(new InputEvent('input', { bubbles: true })); });
  await type();
  await field.evaluate(async box => {
    const { scheduleStreamWork, typingQuietWait } = await import('/src/stream-priority.ts');
    scheduleStreamWork(box, () => { box.dataset.streamQuietWait = String(typingQuietWait()); });
  });
  for (let i = 0; i < 9; i++) {
    await page.clock.runFor(10);
    await type();
  }
  await page.clock.runFor(9);
  expect(await field.getAttribute('data-stream-quiet-wait')).toBeNull();
  await type();
  await page.clock.runFor(17);
  expect(Number(await field.getAttribute('data-stream-quiet-wait'))).toBeGreaterThan(0);
});

test('passive writes run in FIFO order on separate frames after input', async ({ page }) => {
  await page.clock.install();
  const field = await openComposer(page);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  const quiet = await field.evaluate(async node => {
    const { afterTypingQuiet, typingQuietWait } = await import('/src/stream-priority.ts');
    const box = node as HTMLTextAreaElement;
    box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Shift', bubbles: true }));
    const modifier = typingQuietWait();
    box.dispatchEvent(new KeyboardEvent('keydown', { key: 'Backspace', bubbles: true }));
    const edit = typingQuietWait();
    box.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, inputType: 'deleteContentBackward' }));
    box.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'deleteContentBackward' }));
    const sameStroke = typingQuietWait();
    let frame = 0;
    const writes: [string, number][] = [];
    const countFrame = () => {
      frame++;
      if (writes.length < 3) requestAnimationFrame(countFrame);
    };
    requestAnimationFrame(countFrame);
    for (const label of ['first', 'second', 'third']) afterTypingQuiet(() => {
      writes.push([label, frame]);
      box.dataset.writes = JSON.stringify(writes);
    });
    return { modifier, edit, sameStroke };
  });
  expect(quiet).toEqual({ modifier: 0, edit: 20, sameStroke: 20 });
  await page.clock.runFor(10);
  const beforeInputWait = await field.evaluate(async box => {
    const { typingQuietWait } = await import('/src/stream-priority.ts');
    box.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, inputType: 'insertCompositionText' }));
    return typingQuietWait();
  });
  expect(beforeInputWait).toBe(20);
  await page.clock.runFor(19);
  expect(await field.getAttribute('data-writes')).toBeNull();
  const readWrites = async (): Promise<[string, number][]> => JSON.parse(await field.getAttribute('data-writes') ?? '[]');
  await page.clock.runFor(64);
  const writes = await readWrites();
  expect(writes.map(([label]) => label)).toEqual(['first', 'second', 'third']);
  expect(writes.map(([, frame]) => frame)).toEqual([writes[0][1], writes[0][1] + 1, writes[0][1] + 2]);

  await page.clock.runFor(500);
  await field.evaluate(async box => {
    const { afterTypingQuiet } = await import('/src/stream-priority.ts');
    let frame = 0;
    const writes: number[] = [];
    const countFrame = () => {
      frame++;
      if (writes.length < 3) requestAnimationFrame(countFrame);
    };
    requestAnimationFrame(countFrame);
    for (let i = 0; i < 3; i++) afterTypingQuiet(() => {
      writes.push(frame);
      box.dataset.idleWrites = JSON.stringify(writes);
    });
  });
  await page.clock.runFor(64);
  expect(JSON.parse(await field.getAttribute('data-idle-writes') ?? '[]')).toEqual([1, 2, 3]);
});

test('a burst of multiline edits measures after paint and keeps the selection on shrink', async ({ page }) => {
  await page.clock.install();
  const field = await openComposer(page);
  await field.fill('one\ntwo\nthree\nfour');
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  await page.clock.runFor(48);
  const fitted = await field.evaluate(node => {
    const box = node as HTMLTextAreaElement;
    const reads = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollHeight')!.get!;
    box.dataset.resizeReads = '0';
    Object.defineProperty(box, 'scrollHeight', {
      configurable: true,
      get() { box.dataset.resizeReads = String(Number(box.dataset.resizeReads) + 1); return reads.call(box); },
    });
    const height = box.style.height;
    for (const part of ['\nfive', ' and', ' more']) {
      box.value += part;
      box.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText', data: part }));
    }
    return { height, duringInput: box.style.height, reads: box.dataset.resizeReads };
  });
  expect(fitted).toEqual({ height: fitted.height, duringInput: fitted.height, reads: '0' });
  await page.clock.runFor(48);
  expect(await field.evaluate(node => parseFloat((node as HTMLElement).style.height))).toBeGreaterThan(parseFloat(fitted.height));
  await expect(field).toHaveAttribute('data-resize-reads', '1');

  await field.evaluate(node => {
    const box = node as HTMLTextAreaElement;
    box.setRangeText('second', 4, box.value.length, 'select');
    box.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertReplacementText' }));
  });
  await page.clock.runFor(48);
  const shrunk = await field.evaluate(node => {
    const box = node as HTMLTextAreaElement;
    return { height: parseFloat(box.style.height), selection: box.value.slice(box.selectionStart, box.selectionEnd), focused: document.activeElement === box };
  });
  expect(shrunk.height).toBeLessThan(parseFloat(fitted.height));
  expect(shrunk.selection).toBe('second');
  expect(shrunk.focused).toBe(true);
});

test('Send flushes the draft and ends typing protection before submit returns', async ({ page }) => {
  await page.clock.install();
  const field = await openComposer(page);
  // The token saver loads after first paint. A send that beats it waits for its context and clears the composer
  // at once (src/main.ts dispatchDraft, waitsForContext), so the flush would find no draft left to write.
  await expect(page.locator('#composer .composer-saver-button')).toBeAttached();
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  await field.evaluate(async box => {
    const { afterTypingQuiet } = await import('/src/stream-priority.ts');
    box.dispatchEvent(new KeyboardEvent('keydown', { key: 'a', bubbles: true }));
    afterTypingQuiet(() => { box.dataset.passiveWrite = 'yes'; });
  });
  await page.clock.runFor(96);
  expect(await field.getAttribute('data-passive-write')).toBe('yes');
  const stored = await field.evaluate(async node => {
    const { schedulePassiveWork, cancelPassiveWork, typingQuietWait, typingRecently } = await import('/src/stream-priority.ts');
    const box = node as HTMLTextAreaElement;
    // The send redraws the composer, so later reads use this element rather than the current #prompt.
    (window as unknown as { __sentBox: HTMLElement }).__sentBox = box;
    const key = 'pandacode.draft:' + box.dataset.sessionId;
    box.value = 'Send this saved draft';
    box.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertText' }));
    const before = localStorage.getItem(key);
    const quietBefore = typingQuietWait();
    const write = (label: string) => () => { box.dataset.writes = (box.dataset.writes ?? '') + label; };
    schedulePassiveWork('delayed-test', write(' delayed'), 50);
    schedulePassiveWork('send-test', write('stale'));
    schedulePassiveWork('send-test', write('latest'));
    schedulePassiveWork('cancel-test', write(' cancelled'));
    cancelPassiveWork('cancel-test');
    box.form!.requestSubmit();
    return { before, after: JSON.parse(localStorage.getItem(key) ?? '{}').text, quietBefore, quietAfter: typingQuietWait(), typingAfter: typingRecently(), writes: box.dataset.writes };
  });
  expect(stored).toEqual({ before: null, after: 'Send this saved draft', quietBefore: 20, quietAfter: 0, typingAfter: false, writes: undefined });
  const writes = () => page.evaluate(() => (window as unknown as { __sentBox: HTMLElement }).__sentBox.dataset.writes);
  await page.clock.runFor(32);
  expect(await writes()).toBe('latest');
  await page.clock.runFor(40);
  expect(await writes()).toBe('latest delayed');
  await page.clock.resume();
  await expect(page.locator('#transcript .user-message').last()).toContainText('Send this saved draft');
});

/* Stream navigation (src/main.ts scheduleStreamNavigation) waits for a typing pause, except for an approval or agent
 * question coming or going: the sidebar says a thread needs you while the reader keeps typing. */
test('an approval badge reaches the sidebar while the reader keeps typing', async ({ page }) => {
  const field = await openComposer(page);
  await expect(page.locator('#navigation .task-item[data-id="session-2"]')).toBeVisible();
  await page.evaluate(() => {
    const w = window as unknown as { __badgeAt?: number; __lastKeyAt?: number };
    document.addEventListener('keydown', () => { w.__lastKeyAt = performance.now(); }, true);
    new MutationObserver(() => {
      const row = document.querySelector('#navigation .task-item[data-id="session-2"]');
      if (w.__badgeAt === undefined && row?.textContent?.includes('Approval')) w.__badgeAt = performance.now();
    }).observe(document.querySelector('#navigation')!, { subtree: true, childList: true, characterData: true, attributes: true });
  });
  const typing = field.pressSequentially('steady typing keeps going', { delay: 40 });
  await page.waitForTimeout(200);
  await page.evaluate(() => (window as unknown as { __previewEmit: (name: string, event: unknown) => void }).__previewEmit('agent-event', { sessionId: 'session-2', kind: 'approval', requestId: 'badge', text: 'Run npm test?' }));
  await typing;
  const { badgeAt, lastKeyAt } = await page.evaluate(() => { const w = window as unknown as { __badgeAt?: number; __lastKeyAt?: number }; return { badgeAt: w.__badgeAt, lastKeyAt: w.__lastKeyAt }; });
  expect(badgeAt, 'the badge drew').toBeDefined();
  expect(badgeAt!, 'before typing paused').toBeLessThan(lastKeyAt!);
});
