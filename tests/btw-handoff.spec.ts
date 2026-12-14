import { expect, test, type Page } from '@playwright/test';

const prompt = (page: Page) => page.locator('#prompt');
const side = (page: Page) => page.getByRole('textbox', { name: 'Message the side thread' });
const send = (page: Page) => page.getByRole('button', { name: 'Send to side thread', exact: true });
const retry = (page: Page) => page.getByRole('button', { name: 'Retry loading response', exact: true });
const log = (page: Page) => page.getByRole('log', { name: 'Side thread conversation' });
const task = (page: Page, id: string) => page.locator(`.task-item[data-id="${id}"]`);
const openFull = (page: Page) => page.getByRole('button', { name: 'Open side thread as a full thread' }).click();
const reply = 'The completed side response.';

test.beforeEach(async ({ page }) => {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `
      if (command === 'set_visible_session' && window.__holdVisible && !document.hidden) {
        window.__holdVisible = false;
        await new Promise(resolve => { window.__releaseVisible = resolve; });
      }
      if (command === 'get_messages') {
        window.__historyReads?.push(args.sessionId);
        if (args.sessionId === window.__holdHistory) await new Promise(resolve => { window.__releaseHistory = resolve; });
        if (args.sessionId === window.__failHistory) throw new Error('Saved history unavailable.');
        if (args.sessionId === window.__sideId && window.__liveSide) {
          return { messages: messages[args.sessionId], hasOlder: false, ...window.__liveSide };
        }
      }
      if (command === 'queue_add') {
        (window.__handoffQueues ??= []).push(args);
        if (window.__rejectQueues) {
          await new Promise((_, reject) => (window.__queueRejections ??= []).push(() => reject(new Error('Queue rejected.'))));
        }
      }
      if (command === 'steer_task' && window.__rejectSteers) {
        await new Promise((_, reject) => { window.__rejectSteer = () => reject(new Error('Steer rejected.')); });
      }
      if (command === 'send_message') {
        if (window.__rejectSideSends) {
          await new Promise((_, reject) => (window.__sideSendRejections ??= []).push(() => reject(new Error('Side send rejected.'))));
        }
        (window.__handoffSends ??= []).push(args.text);
        window.__sideId = args.sessionId;
        if (window.__holdSend) {
          window.__holdSend = false;
          const accepted = await new Promise(resolve => { window.__releaseSend = resolve; });
          if (!accepted) throw new Error('Side send rejected.');
        }
        const task = session(args.sessionId);
        task.status = 'running'; task.draft = false;
        (messages[args.sessionId] ??= []).push({ id: ++id, sessionId: args.sessionId, role: 'user', content: args.text, createdAt: Date.now() });
        return;
      }
      switch (command) {`);
    await route.fulfill({ response, body: body + `
      window.__sideDelta = (text, liveOffset, liveMsgSeq = 1) =>
        emit('agent-event', { sessionId: window.__sideId, kind: 'text', text, liveOffset, liveMsgSeq });
      window.__finishSide = (text, failHistory) => {
        const sessionId = window.__sideId;
        emit('agent-event', { sessionId, kind: 'text', text });
        session(sessionId).status = 'idle';
        messages[sessionId].push({ id: ++id, sessionId, role: 'assistant', content: text, createdAt: Date.now() });
        if (failHistory) window.__failHistory = sessionId;
        emit('agent-event', { sessionId, kind: 'done', text: '' });
      };
    ` });
  });
  await page.goto('/');
  await expect(prompt(page)).toBeEnabled({ timeout: 20_000 });
});

async function startSide(page: Page, text = 'first question') {
  await prompt(page).fill('/btw ' + text);
  await prompt(page).press('Enter');
  await expect(page.getByRole('button', { name: 'Stop side thread' })).toBeVisible({ timeout: 10_000 });
  await expect.poll(() => sends(page)).toContainEqual(expect.stringMatching(new RegExp('^' + text)));
}

const finishSide = (page: Page, failHistory = false) => page.evaluate(({ text, failHistory }) => (window as any).__finishSide(text, failHistory), { text: reply, failHistory });
const sends = (page: Page) => page.evaluate(() => ((window as any).__handoffSends ?? []) as string[]);
const sideId = (page: Page) => page.evaluate(() => (window as any).__sideId as string);
const holdSend = (page: Page) => page.evaluate(() => { (window as any).__holdSend = true; delete (window as any).__releaseSend; });
const waitForSend = (page: Page) => page.waitForFunction(() => typeof (window as any).__releaseSend === 'function');
const releaseSend = (page: Page, accepted: boolean) => page.evaluate(ok => (window as any).__releaseSend(ok), accepted);

const setHidden = (page: Page, hidden: boolean) => page.evaluate(value => {
  Object.defineProperty(document, 'hidden', { configurable: true, value });
  document.dispatchEvent(new Event('visibilitychange'));
}, hidden);

for (const view of ['main pane', '/btw panel', 'tile'] as const) {
  test(`visibility restore fills in a paused reply in the ${view}`, async ({ page }) => {
    const mainId = (await prompt(page).getAttribute('data-session-id'))!;
    await startSide(page);
    const id = await sideId(page);
    let output = log(page);
    if (view === 'main pane') {
      await openFull(page);
      await expect(prompt(page)).toHaveAttribute('data-session-id', id);
      output = page.locator('#stream-region');
    } else if (view === 'tile') {
      await task(page, id).click({ modifiers: ['Meta'] });
      await expect(prompt(page)).toHaveAttribute('data-session-id', id);
      await page.locator(`.thread-tile[data-tile="${mainId}"] .thread-tile-title`).click();
      await expect(prompt(page)).toHaveAttribute('data-session-id', mainId);
      await page.getByRole('button', { name: 'Close side thread panel' }).click();
      await expect(side(page)).toBeHidden();
      output = page.locator(`.thread-tile[data-tile="${id}"] .thread-mirror`);
    }
    await page.evaluate(() => (window as any).__sideDelta('before 🐼', 0));
    await expect(output.getByText('before 🐼', { exact: true })).toBeVisible();
    await setHidden(page, true);
    await page.evaluate(() => {
      const w = window as any;
      // Hidden output reached the backend cursor and was flushed without a desktop delta.
      w.__liveSide = { liveText: 'before 🐼 and after', liveMsgSeq: 1 };
      w.__historyReads = [];
      w.__holdVisible = true;
    });
    await setHidden(page, false);
    await page.waitForFunction(() => typeof (window as any).__releaseVisible === 'function');
    expect(await page.evaluate(() => (window as any).__historyReads)).toEqual([]);
    await page.evaluate(() => (window as any).__releaseVisible());
    await expect(output.getByText('before 🐼 and after', { exact: true })).toBeVisible();
    expect(await page.evaluate(() => (window as any).__historyReads)).toEqual([id]);
  });
}

test('visibility restore preserves newer deltas and skips idle history reads', async ({ page }) => {
  await startSide(page);
  const id = await sideId(page);
  await page.evaluate(() => (window as any).__sideDelta('before 🐼', 0));
  await expect(log(page).getByText('before 🐼', { exact: true })).toBeVisible();
  await setHidden(page, true);
  await page.evaluate(id => {
    const w = window as any;
    w.__holdHistory = id;
    w.__liveSide = { liveText: 'before 🐼', liveMsgSeq: 1 };
  }, id);
  await setHidden(page, false);
  await page.waitForFunction(() => typeof (window as any).__releaseHistory === 'function');
  await page.evaluate(() => (window as any).__sideDelta(' newer', 'before 🐼'.length));
  const newer = log(page).getByText('before 🐼 newer', { exact: true });
  await expect(newer).toBeVisible();
  await page.evaluate(async () => {
    const w = window as any;
    delete w.__holdHistory;
    w.__releaseHistory();
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    delete w.__liveSide;
  });
  await expect(newer).toBeVisible();

  await finishSide(page);
  await expect(log(page).getByText(reply, { exact: true })).toBeVisible();
  await setHidden(page, true);
  await page.evaluate(() => { (window as any).__historyReads = []; });
  await setHidden(page, false);
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(resolve)));
  expect(await page.evaluate(() => (window as any).__historyReads)).toEqual([]);
});

test('reopened running side thread reconciles its UTF-16 snapshot, overlap and gaps', async ({ page }) => {
  await startSide(page);
  await page.evaluate(() => (window as any).__sideDelta('one 🐼', 0));
  await expect(log(page).getByText('one 🐼', { exact: true })).toBeVisible();
  await page.getByRole('button', { name: 'Close side thread panel' }).click();
  await expect(side(page)).toBeHidden();
  await page.evaluate(() => { (window as any).__liveSide = { liveText: 'one 🐼 two', liveMsgSeq: 1 }; });
  await prompt(page).fill('/btw ');
  await prompt(page).press('Enter');
  await expect(log(page).getByText('one 🐼 two', { exact: true })).toBeVisible();
  await page.evaluate(() => {
    const w = window as any;
    w.__sideDelta(' two three', 'one 🐼'.length);
  });
  await expect(log(page).getByText('one 🐼 two three', { exact: true })).toBeVisible();
  await page.evaluate(() => {
    const w = window as any;
    w.__liveSide.liveText += ' three four five';
    w.__sideDelta(' five', 'one 🐼 two three four'.length);
  });
  await expect(log(page).getByText('one 🐼 two three four five', { exact: true })).toBeVisible();
  await page.evaluate(() => {
    const w = window as any;
    w.__sideDelta('New message', 0, 2);
    w.__sideDelta(' stale', 'one 🐼 two three four five'.length);
  });
  await expect(log(page).getByText('New message', { exact: true })).toBeVisible();
});

async function startHeldFromPanel(page: Page) {
  await prompt(page).fill('/btw ');
  await prompt(page).press('Enter');
  await expect(side(page)).toBeFocused();
  await holdSend(page);
  await side(page).fill('first question');
  await side(page).press('Enter');
  await waitForSend(page);
}

test('a failed handoff blocks side sends and preserves the draft and Retry', async ({ page }) => {
  await startSide(page);
  await side(page).fill('second question');
  await finishSide(page, true);
  await expect(retry(page)).toBeVisible();
  await expect(log(page).getByText(reply)).toBeVisible();
  await side(page).press('Enter');
  await expect(side(page)).toHaveValue('second question');
  await expect(send(page)).toBeDisabled();
  // HTMLElement.click also verifies the disabled button cannot submit the form.
  await send(page).evaluate((button: HTMLButtonElement) => button.click());
  await expect(side(page)).toHaveValue('second question');
  await expect(retry(page)).toBeVisible();
  await prompt(page).fill('/btw a question from the main composer');
  await prompt(page).press('Enter');
  await expect(page.getByText('Wait for the side thread’s saved response or use Retry loading response.')).toBeVisible();
  await expect(prompt(page)).toHaveValue('/btw a question from the main composer');
  await expect(retry(page)).toBeVisible();
  expect(await sends(page)).toHaveLength(1);

  await page.evaluate(() => { (window as any).__failHistory = undefined; });
  await retry(page).click();
  await expect(retry(page)).toBeHidden();
  await expect(log(page).getByText(reply)).toBeVisible();
  await expect(side(page)).toBeFocused();
  await page.keyboard.type(' recovered');
  await expect(side(page)).toHaveValue('second question recovered');
  await send(page).click();
  await expect.poll(() => sends(page)).toEqual([expect.stringMatching(/^first question/), expect.stringMatching(/^second question/)]);
});

for (const outcome of ['success', 'failure', 'newer focus']) {
  test(`Retry stays mounted during loading and respects ${outcome}`, async ({ page }) => {
    await startSide(page);
    await side(page).fill('preserved draft');
    await finishSide(page, true);
    await expect(retry(page)).toBeVisible();
    await retry(page).focus();
    const original = await retry(page).elementHandle();
    await page.evaluate(() => {
      const w = window as any;
      w.__holdHistory = w.__sideId;
      delete w.__releaseHistory;
    });
    await retry(page).press('Enter');
    await page.waitForFunction(() => typeof (window as any).__releaseHistory === 'function');
    await expect(retry(page)).toBeDisabled();
    await expect(retry(page)).toHaveAttribute('aria-busy', 'true');
    expect(await original!.evaluate(button => button.isConnected)).toBe(true);
    if (outcome === 'newer focus') await prompt(page).focus();
    await page.evaluate(success => {
      const w = window as any;
      if (success) w.__failHistory = undefined;
      w.__holdHistory = undefined;
      w.__releaseHistory();
    }, outcome !== 'failure');
    if (outcome === 'failure') {
      await expect(retry(page)).toBeEnabled();
      await expect(retry(page)).toBeFocused();
      expect(await original!.evaluate(button => button.isConnected)).toBe(true);
    } else {
      await expect(retry(page)).toBeHidden();
      await expect(outcome === 'newer focus' ? prompt(page) : side(page)).toBeFocused();
      await page.keyboard.type(' typed');
      await expect(side(page)).toHaveValue(outcome === 'newer focus' ? 'preserved draft' : 'preserved draft typed');
    }
  });
}

for (const withTile of [false, true]) {
  test(`closing the last ${withTile ? 'tile' : 'side panel'} releases a queued follow-up after a failed handoff`, async ({ page }) => {
    await startSide(page);
    await side(page).fill('queued follow-up');
    await side(page).press('Enter');
    await expect(page.locator('.btw-above').getByText('queued follow-up')).toBeVisible();

    const mainId = await prompt(page).getAttribute('data-session-id');
    const sideId = await page.evaluate(() => (window as any).__sideId as string);
    const sideTile = page.locator(`.thread-tile[data-tile="${sideId}"]`);
    if (withTile) {
      await page.locator(`.task-item[data-id="${sideId}"]`).click({ modifiers: ['Meta'] });
      await expect(prompt(page)).toHaveAttribute('data-session-id', sideId);
      await page.locator(`.thread-tile[data-tile="${mainId}"] .thread-tile-title`).click();
      await expect(prompt(page)).toHaveAttribute('data-session-id', mainId!);
      await expect(side(page)).toBeVisible();
    }

    await finishSide(page, true);
    await expect(retry(page)).toBeVisible();
    expect(await sends(page)).toHaveLength(1);
    await page.getByRole('button', { name: 'Close side thread panel' }).click();
    await expect(side(page)).toBeHidden();
    if (withTile) {
      await expect(sideTile.locator('.tile-handoff-error')).toContainText('Saved history unavailable.');
      expect(await sends(page)).toHaveLength(1);
      await sideTile.getByRole('button', { name: 'Close view' }).click();
      await expect(sideTile).toHaveCount(0);
    }
    await expect.poll(() => sends(page)).toEqual([expect.stringMatching(/^first question/), expect.stringMatching(/^queued follow-up/)]);
  });
}

test('stale side Enter during a thread switch keeps the draft on its rendered thread', async ({ page }) => {
  const firstMain = (await prompt(page).getAttribute('data-session-id'))!;
  await startSide(page);
  await task(page, 'session-2').click();
  await expect(prompt(page)).toBeEnabled();
  await startSide(page, 'other question');
  await side(page).fill('draft for the other side');

  // Deliver Enter in the same task as the switch, before the deferred inspector paint.
  const duringSwitch = await side(page).evaluate((field: HTMLTextAreaElement, id) => {
    document.querySelector<HTMLElement>(`.task-item[data-id="${id}"]`)!.click();
    const selected = document.querySelector<HTMLElement>('#prompt')!.dataset.sessionId;
    const shown = document.querySelector('.btw-head strong')!.textContent;
    field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    return { selected, shown, value: field.value };
  }, firstMain);
  expect(duringSwitch).toEqual({ selected: firstMain, shown: 'other question', value: 'draft for the other side' });
  await expect(page.locator('.btw-head strong')).toHaveText('first question');
  expect(await page.evaluate(() => (window as any).__handoffQueues ?? [])).toEqual([]);
  await task(page, 'session-2').click();
  await expect(side(page)).toHaveValue('draft for the other side');
});

test('a rejected linked send restores into the full composer and preserves its selection', async ({ page }) => {
  await startSide(page);
  await finishSide(page);
  await expect(send(page)).toBeEnabled();
  await holdSend(page);
  await side(page).fill('rejected question');
  await send(page).click();
  await waitForSend(page);
  await openFull(page);
  await expect(prompt(page)).toHaveAttribute('data-session-id', await sideId(page));
  await prompt(page).fill('newer words');
  await prompt(page).evaluate((field: HTMLTextAreaElement) => field.setSelectionRange(6, 11, 'backward'));
  await releaseSend(page, false);
  await expect(page.getByText('Side send rejected.', { exact: true })).toBeVisible();
  await expect(prompt(page)).toHaveValue('rejected question\nnewer words');
  expect(await prompt(page).evaluate((field: HTMLTextAreaElement) => [
    field.value.slice(field.selectionStart, field.selectionEnd), field.selectionDirection,
  ])).toEqual(['words', 'backward']);
  await prompt(page).press('X');
  await expect(prompt(page)).toHaveValue('rejected question\nnewer X');
});

test('rejected panel and full-view queues restore in original submission order', async ({ page }) => {
  await startSide(page);
  await page.evaluate(() => { (window as any).__rejectQueues = true; });
  await side(page).fill('first');
  await side(page).press('Enter');
  await page.waitForFunction(() => (window as any).__queueRejections?.length === 1);
  await openFull(page);
  await expect(prompt(page)).toHaveAttribute('data-session-id', await sideId(page));
  await prompt(page).fill('second');
  await prompt(page).press('Enter');
  await page.waitForFunction(() => (window as any).__queueRejections?.length === 2);
  await prompt(page).fill('newer words');
  await page.evaluate(() => (window as any).__queueRejections[0]());
  await expect(prompt(page)).toHaveValue('first\nnewer words');
  await page.evaluate(() => (window as any).__queueRejections[1]());
  await expect(prompt(page)).toHaveValue('first\nsecond\nnewer words');
});

test('a slash picker selection during the first side send saves one draft', async ({ page }) => {
  await startHeldFromPanel(page);
  await side(page).fill('/ren');
  await page.getByRole('option', { name: /\/rename/ }).click();
  await expect(side(page)).toHaveValue('/rename ');
  await releaseSend(page, true);
  await finishSide(page);
  await expect(send(page)).toBeEnabled();
  await expect(side(page)).toHaveValue('/rename ');
});

test('opening the full thread during the first send carries the follow-up draft', async ({ page }) => {
  await startHeldFromPanel(page);
  await side(page).fill('follow-up typed during the first send');
  await openFull(page);
  await expect(prompt(page)).toHaveAttribute('data-session-id', await sideId(page));
  await releaseSend(page, true);
  await finishSide(page);
  await expect(prompt(page)).toBeEnabled();
  await expect(prompt(page)).toHaveValue('follow-up typed during the first send');
});

test('main Send queues during response history loading and disables with a Retry reason on failure', async ({ page }) => {
  await startSide(page);
  await openFull(page);
  await expect(prompt(page)).toHaveAttribute('data-session-id', await sideId(page));
  await page.evaluate(() => { (window as any).__holdHistory = (window as any).__sideId; });
  await finishSide(page);
  await page.waitForFunction(() => typeof (window as any).__releaseHistory === 'function');
  const mainSend = page.getByRole('button', { name: 'Send message', exact: true });
  await prompt(page).fill('queued by clicking Send');
  await mainSend.click();
  await expect.poll(() => page.evaluate(() => ((window as any).__handoffQueues ?? []).map((entry: { text: string }) => entry.text)))
    .toEqual(['queued by clicking Send']);

  await page.evaluate(() => {
    const w = window as any;
    w.__failHistory = w.__sideId; w.__holdHistory = undefined; w.__releaseHistory();
  });
  await expect(retry(page)).toBeVisible();
  await expect(prompt(page)).toBeDisabled();
  await expect(mainSend).toBeDisabled();
  await expect(mainSend).toHaveAccessibleDescription(/Retry loading response/);
  await page.evaluate(() => { (window as any).__failHistory = undefined; });
  await retry(page).click();
  await expect(retry(page)).toBeHidden();
  await expect.poll(() => sends(page)).toContainEqual(expect.stringMatching(/^queued by clicking Send/));
});


for (const surface of ['full view', 'panel']) {
  test(`rejected ${surface} steer fallback keeps duplicate drafts in submission order`, async ({ page }) => {
    await startSide(page);
    await page.evaluate(() => { const w = window as any; w.__rejectQueues = true; w.__rejectSteers = true; });
    for (const text of ['same', 'middle']) {
      await side(page).fill(text);
      await side(page).press('Enter');
    }
    await page.waitForFunction(() => (window as any).__queueRejections?.length === 2);
    if (surface === 'full view') {
      await openFull(page);
      await expect(prompt(page)).toHaveAttribute('data-session-id', await sideId(page));
    }
    const composer = surface === 'full view' ? prompt(page) : side(page);
    const original = surface === 'panel' ? '  /btw same  ' : 'same';
    await composer.fill(original);
    await composer.press('Meta+Enter');
    await page.waitForFunction(() => typeof (window as any).__rejectSteer === 'function');
    await page.evaluate(() => (window as any).__rejectSteer());
    await page.waitForFunction(() => (window as any).__queueRejections?.length === 3);
    await page.evaluate(() => (window as any).__queueRejections[2]());
    await expect(composer).toHaveValue(original);
    await page.evaluate(() => (window as any).__queueRejections[1]());
    await expect(composer).toHaveValue('middle\n' + original);
    await page.evaluate(() => (window as any).__queueRejections[0]());
    await expect(composer).toHaveValue('same\nmiddle\n' + original);
  });
}

test('rejected main-composer /btw sends restore in submission order before newer words', async ({ page }) => {
  await startSide(page);
  await finishSide(page);
  await expect(send(page)).toBeEnabled();
  await page.evaluate(() => { (window as any).__rejectSideSends = true; });
  for (const text of ['/btw first', '/btw second']) {
    await prompt(page).fill(text);
    await prompt(page).press('Enter');
    await expect(prompt(page)).toHaveValue('');
  }
  await prompt(page).fill('newer words');
  await page.waitForFunction(() => (window as any).__sideSendRejections?.length === 1);
  await page.evaluate(() => (window as any).__sideSendRejections[0]());
  await expect(prompt(page)).toHaveValue('/btw first\nnewer words');
  await page.waitForFunction(() => (window as any).__sideSendRejections?.length === 2);
  await page.evaluate(() => (window as any).__sideSendRejections[1]());
  await expect(prompt(page)).toHaveValue('/btw first\n/btw second\nnewer words');
});
