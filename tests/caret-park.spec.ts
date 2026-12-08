import { expect, test, type Locator, type Page } from '@playwright/test';

const caretVisible = (field: Locator) => field.evaluate(node => {
  const color = getComputedStyle(node).caretColor;
  return color !== 'transparent' && color !== 'rgba(0, 0, 0, 0)' && !node.hasAttribute('data-caret-quiet');
});

const adoptedPrompt = (page: Page) =>
  page.locator('#prompt').and(page.getByRole('textbox', { name: 'Message your coding agent', exact: true }));

test('the first typed key wakes an idle prompt without losing its character', async ({ page }) => {
  await page.clock.install();
  await page.goto('/');
  const prompt = adoptedPrompt(page);
  await expect(prompt).toBeEnabled({ timeout: 20_000 });
  await prompt.click();
  await page.clock.fastForward(2_300);
  await expect(prompt).toHaveAttribute('data-idle-ready', '1');
  await expect(prompt).not.toBeFocused();
  await expect(prompt).toHaveClass(/\bis-idle-parked\b/);
  await page.keyboard.press('x');
  await expect(prompt).toHaveValue('x');
  await expect(prompt).toBeFocused();
  await expect(prompt).not.toHaveAttribute('data-idle-ready');
  await expect(prompt).not.toHaveClass(/\bis-idle-parked\b/);
  expect(await caretVisible(prompt)).toBe(true);
});

test('Cmd+N opens a draft without refocusing the parked thread', async ({ page }) => {
  await page.clock.install();
  await page.addInitScript(() => localStorage.setItem('pandacode.openThread', 'session-1'));
  await page.goto('/');
  const prompt = adoptedPrompt(page);
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1', { timeout: 20_000 });
  await prompt.click();
  await page.clock.fastForward(2_300);
  await expect(prompt).toHaveAttribute('data-caret-park', 'idle');
  await expect(prompt).not.toBeFocused();
  await page.evaluate(() => {
    document.addEventListener('focusin', event => {
      const target = event.target as HTMLElement;
      if (target.id === 'prompt' && target.dataset.sessionId === 'session-1') {
        document.body.setAttribute('data-refocused-old-prompt', '');
      }
    }, true);
  });

  await page.keyboard.down('Meta');
  await expect(prompt).toHaveAttribute('data-caret-park', 'idle');
  await page.keyboard.press('KeyN');
  await page.keyboard.up('Meta');
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  await expect(prompt).toHaveAttribute('data-session-id', /^(?!pending-draft:|session-1$).+/);
  await expect(prompt).toBeFocused();
  expect(await page.locator('body').getAttribute('data-refocused-old-prompt')).toBeNull();

  await page.clock.fastForward(2_300);
  await expect(prompt).toHaveAttribute('data-caret-park', 'idle');
  await page.keyboard.down('Shift');
  await expect(prompt).toHaveAttribute('data-caret-park', 'idle');
  await page.keyboard.press('KeyA');
  await page.keyboard.up('Shift');
  await expect(prompt).toHaveValue('A');
  await expect(prompt).toBeFocused();
});

test('the parked composer keeps the keyboard focus ring and resumes for the emoji shortcut', async ({ page }) => {
  await page.clock.install();
  await page.goto('/');
  const prompt = adoptedPrompt(page);
  await expect(prompt).toBeEnabled({ timeout: 20_000 });
  await prompt.click();
  const input = page.locator('.composer-input');
  const focusLook = () => input.evaluate(node => {
    const { borderColor, boxShadow } = getComputedStyle(node);
    return { borderColor, boxShadow };
  });
  await expect.poll(() => input.evaluate(node => node.getAnimations().length)).toBe(0);
  const pointerFocus = await focusLook();
  await page.evaluate(() => { document.documentElement.dataset.keyboardFocus = ''; });
  await expect.poll(() => input.evaluate(node => node.getAnimations().length)).toBe(0);
  const focused = await focusLook();
  expect(focused.borderColor).not.toBe(pointerFocus.borderColor);
  await page.clock.fastForward(2_300);
  await expect(prompt).not.toBeFocused();
  await expect(prompt).toHaveAttribute('data-idle-ready', '1');
  expect(await focusLook()).toEqual(focused);
  await expect(input).toHaveCSS('transition-property', 'none');
  // The OS character viewer is outside the browser harness. Its shortcut must restore focus on keydown.
  const allowed = await page.evaluate(() => document.body.dispatchEvent(new KeyboardEvent('keydown', {
    key: ' ', code: 'Space', ctrlKey: true, metaKey: true, bubbles: true, cancelable: true,
  })));
  expect(allowed).toBe(true);
  await expect(prompt).toBeFocused();
  await page.keyboard.insertText('🐼');
  await expect(prompt).toHaveValue('🐼');
});

test('caret stays visible and focused when a draft has been idle', async ({ page }) => {
  await page.clock.install();
  await page.goto('/');
  const prompt = adoptedPrompt(page);
  await expect(prompt).toBeEnabled({ timeout: 20_000 });
  await prompt.fill('Draft in progress');
  await page.clock.fastForward(2_300);
  await expect(prompt).not.toHaveAttribute('data-idle-ready');
  await expect(prompt).toBeFocused();
  expect(await caretVisible(prompt)).toBe(true);
  await prompt.press('a');
  await expect(prompt).toHaveValue('Draft in progressa');
});

for (const clearOn of ['keydown', 'keyup'] as const) {
  test(`an asynchronous Enter clear after ${clearOn} arms idle parking without input`, async ({ page }) => {
    await page.clock.install();
    await page.route('**/caret-test', route => route.fulfill({
      contentType: 'text/html',
      body: '<div class="composer-box"><textarea id="prompt"></textarea></div>',
    }));
    await page.goto('/caret-test');
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 500));
    await page.evaluate(async type => {
      const { installCaretPark } = await import('/src/caret-park.ts');
      const field = document.querySelector('textarea')!;
      // Isolate the key fallback from native selection notifications.
      document.addEventListener('selectionchange', event => event.stopImmediatePropagation(), true);
      installCaretPark({
        prompt: () => field, ownedElsewhere: () => false, dictating: () => false,
        typed() {}, pasteAttachments: () => false, flushDraft() {},
      });
      field.addEventListener('keydown', event => {
        if (event.key === 'Enter') event.preventDefault();
      });
      field.addEventListener(type, async event => {
        if (event.key !== 'Enter') return;
        if (type === 'keydown') await Promise.resolve();
        else await new Promise(resolve => setTimeout(resolve, 25));
        field.value = '';
      });
    }, clearOn);
    const field = page.locator('#prompt');
    await field.fill('replay:seed');
    await field.evaluate(node => {
      node.addEventListener('input', () => node.setAttribute('data-unexpected-input', ''));
    });
    await page.keyboard.down('Enter');
    if (clearOn === 'keyup') {
      // Let the keydown fallback expire while the draft still has text.
      await page.clock.runFor(100);
      await expect(field).toHaveValue('replay:seed');
      await page.keyboard.up('Enter');
      await page.clock.runFor(50);
    } else {
      // Keep Enter held so keyup can't arm the timer for this case.
      await page.clock.runFor(50);
    }
    await expect(field).toHaveValue('');
    await expect(field).toBeFocused();
    await expect(field).not.toHaveAttribute('data-unexpected-input');
    await page.clock.runFor(2_000);
    await expect(field).not.toBeFocused();
    await expect(field).toHaveAttribute('data-idle-ready', '1');
    await expect(page.locator('.composer-box')).toHaveClass(/\bis-idle-parked\b/);
  });
}

test('hiding the document still preserves the parked selection', async ({ page }) => {
  await page.route('**/caret-test', route => route.fulfill({ contentType: 'text/html', body: '<textarea>draft</textarea>' }));
  await page.goto('/caret-test');
  await page.evaluate(async () => {
    const { installCaretPark } = await import('/src/caret-park.ts');
    const field = document.querySelector('textarea')!;
    const caret = installCaretPark({
      prompt: () => field, ownedElsewhere: () => false, dictating: () => false,
      typed() {}, pasteAttachments: () => false, flushDraft() {},
    });
    field.focus();
    field.setSelectionRange(1, 4, 'backward');
    document.addEventListener('visibilitychange', () => {
      field.dataset.parkReason = caret.parked();
    });
  });
  const field = page.locator('textarea');
  await field.evaluate(node => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true });
    document.dispatchEvent(new Event('visibilitychange'));
    node.setSelectionRange(0, 0);
  });
  await expect(field).not.toBeFocused();
  await expect(field).toHaveAttribute('data-park-reason', 'away');
  await field.evaluate(() => {
    delete (document as { hidden?: boolean }).hidden;
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(field).toBeFocused();
  expect(await field.evaluate(node => [node.selectionStart, node.selectionEnd, node.selectionDirection])).toEqual([1, 4, 'backward']);
});

test('activity resets the idle timer and parking an empty prompt skips the draft flush', async ({ page }) => {
  await page.clock.install();
  await page.route('**/caret-test', route => route.fulfill({
    contentType: 'text/html',
    body: '<div id="composer-area" style="padding:16px"><div class="composer-box" id="composer" tabindex="-1"><textarea id="prompt"></textarea><input aria-label="Other"></div></div>',
  }));
  await page.goto('/caret-test');
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 500));
  await page.evaluate(async () => {
    const { installCaretPark } = await import('/src/caret-park.ts');
    const field = document.querySelector('textarea')!;
    const caret = installCaretPark({
      prompt: () => field, ownedElsewhere: () => false, dictating: () => false,
      typed() {}, pasteAttachments: () => false, flushDraft() { field.dataset.draftFlushed = '1'; },
    });
    field.addEventListener('check-park', () => { field.dataset.parkReason = caret.parked(); });
    field.focus();
  });
  const field = page.locator('#prompt');
  for (const event of ['keydown', 'beforeinput', 'input', 'pointerdown', 'selectionchange', 'focusin']) {
    await page.clock.runFor(1_500);
    await expect(field).toBeFocused();
    await field.dispatchEvent(event, { bubbles: true });
  }
  await field.dispatchEvent('compositionstart');
  await page.clock.runFor(5_000);
  await expect(field).toBeFocused();
  await field.dispatchEvent('compositionend');
  await page.clock.runFor(1_900);
  await expect(field).toBeFocused();
  await page.clock.runFor(200);
  await expect(field).not.toBeFocused();
  await field.dispatchEvent('check-park');
  await expect(field).toHaveAttribute('data-park-reason', 'idle');
  await expect(field).not.toHaveAttribute('data-draft-flushed');
  const box = page.locator('.composer-box');
  await expect(box).toHaveClass(/\bis-idle-parked\b/);
  await page.locator('#composer-area').click({ position: { x: 4, y: 4 } });
  await expect(field).toBeFocused();
  await expect(box).not.toHaveClass(/\bis-idle-parked\b/);
  await page.clock.runFor(2_300);
  await expect(field).toHaveAttribute('data-idle-ready', '1');
  await box.evaluate(node => (node as HTMLElement).focus());
  await expect(field).toBeFocused();
  for (const name of ['beforeinput', 'input']) {
    await page.clock.runFor(2_300);
    await expect(field).toHaveAttribute('data-idle-ready', '1');
    await page.locator('body').dispatchEvent(name, { bubbles: true });
    await expect(field).toBeFocused();
  }
  await page.clock.runFor(2_300);
  await expect(field).toHaveAttribute('data-idle-ready', '1');
  const other = page.getByRole('textbox', { name: 'Other' });
  await other.click();
  await expect(other).toBeFocused();
  await expect(field).not.toHaveAttribute('data-idle-ready');
  await expect(box).not.toHaveClass(/\bis-idle-parked\b/);
});

for (const entry of ['dictation', 'popup', 'beforeinput', 'composition'] as const) {
  test(`caret stays visible and hiding does not park during ${entry}`, async ({ page }) => {
    await page.clock.install();
    await page.route('**/caret-test', route => route.fulfill({ contentType: 'text/html', body: '<form><textarea id="prompt"></textarea></form>' }));
    await page.goto('/caret-test');
    await page.evaluate(async () => {
      const { installCaretPark } = await import('/src/caret-park.ts');
      const field = document.querySelector('textarea')!;
      installCaretPark({
        prompt: () => field, ownedElsewhere: () => false, dictating: () => field.closest('form')!.hasAttribute('data-voice-recording'),
        typed() {}, pasteAttachments: () => false, flushDraft() {},
      });
      field.focus();
    });
    const field = page.locator('#prompt');
    if (entry === 'beforeinput') {
      await page.evaluate(() => {
        const node = document.querySelector('#prompt')!;
        node.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, cancelable: true }));
        window.dispatchEvent(new Event('blur'));
        Object.defineProperty(document, 'hidden', { configurable: true, value: true });
        document.dispatchEvent(new Event('visibilitychange'));
      });
    } else {
      await field.evaluate((node, mode) => {
        if (mode === 'dictation') node.closest('form')!.setAttribute('data-voice-recording', '');
        if (mode === 'popup') node.setAttribute('aria-expanded', 'true');
        if (mode === 'composition') node.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
      }, entry);
      await page.clock.fastForward(5_000);
      await page.evaluate(() => {
        window.dispatchEvent(new Event('blur'));
        Object.defineProperty(document, 'hidden', { configurable: true, value: true });
        document.dispatchEvent(new Event('visibilitychange'));
      });
    }
    expect(await caretVisible(field)).toBe(true);
    await expect(field).not.toHaveAttribute('data-idle-ready');
    await expect(field).toBeFocused();
  });
}

test('ordinary edits and canceled keystrokes leave no caret frame pending', async ({ page }) => {
  await page.route('**/caret-test', route => route.fulfill({ contentType: 'text/html', body: '<textarea id="prompt"></textarea>' }));
  await page.goto('/caret-test');
  await page.evaluate(async () => {
    const { installCaretPark } = await import('/src/caret-park.ts');
    const field = document.querySelector('textarea')!;
    const requestFrame = window.requestAnimationFrame;
    let frames = 0;
    window.requestAnimationFrame = callback => {
      field.dataset.caretFrames = String(++frames);
      return requestFrame(callback);
    };
    installCaretPark({
      prompt: () => field, ownedElsewhere: () => false, dictating: () => false,
      typed() {}, pasteAttachments: () => false, flushDraft() {},
    });
    field.addEventListener('beforeinput', event => {
      if (event.data === 'b') event.preventDefault();
    });
    field.focus();
  });
  const field = page.locator('#prompt');
  await page.keyboard.press('a');
  await expect(field).toHaveValue('a');
  await page.keyboard.press('Backspace');
  await page.keyboard.press('b');
  await expect(field).toHaveValue('');
  await expect(field).not.toHaveAttribute('data-caret-frames');
  await field.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(field).toHaveAttribute('data-idle-ready', '1');
  await expect(field).not.toBeFocused();
});

test('unmatched beforeinput clears on the next animation frame so hiding can park again', async ({ page }) => {
  await page.route('**/caret-test', route => route.fulfill({ contentType: 'text/html', body: '<textarea id="prompt">hello</textarea>' }));
  await page.goto('/caret-test');
  await page.evaluate(async () => {
    const { installCaretPark } = await import('/src/caret-park.ts');
    const field = document.querySelector('textarea')!;
    installCaretPark({
      prompt: () => field, ownedElsewhere: () => false, dictating: () => false,
      typed() {}, pasteAttachments: () => false, flushDraft() {},
    });
    field.focus();
    field.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, cancelable: true }));
  });
  const field = page.locator('#prompt');
  // Wait for the next-frame fallback to clear pendingInput when no matching input event arrives.
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(field).toHaveAttribute('data-idle-ready', '1');
  await expect(field).not.toBeFocused();
});

for (const reason of ['disconnect', 'blur'] as const) {
  test(`composing resets when the composing element ${reason}s without compositionend`, async ({ page }) => {
    await page.route('**/caret-test', route => route.fulfill({
      contentType: 'text/html',
      body: '<input id="other"><textarea id="prompt">hello</textarea>',
    }));
    await page.goto('/caret-test');
    await page.evaluate(async () => {
      const { installCaretPark } = await import('/src/caret-park.ts');
      const field = document.querySelector<HTMLTextAreaElement>('#prompt')!;
      installCaretPark({
        prompt: () => field, ownedElsewhere: () => false, dictating: () => false,
        typed() {}, pasteAttachments: () => false, flushDraft() {},
      });
    });
    await page.evaluate(mode => {
      const other = document.querySelector<HTMLInputElement>('#other')!;
      const field = document.querySelector<HTMLTextAreaElement>('#prompt')!;
      other.focus();
      other.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
      if (mode === 'disconnect') other.remove();
      else other.blur();
      field.focus();
      Object.defineProperty(document, 'hidden', { configurable: true, value: true });
      document.dispatchEvent(new Event('visibilitychange'));
    }, reason);
    const field = page.locator('#prompt');
    await expect(field).toHaveAttribute('data-idle-ready', '1');
    await expect(field).not.toBeFocused();
  });
}
