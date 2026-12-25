import { expect, test, type Locator, type Page } from '@playwright/test';
import { openInspectorTab } from './inspector-tab-helper';

// Line comments (docs/line-comments.md) in the browser preview. The Changes view uses the
// src/components/search.ts diff of "Make search feel instant": new lines 12, 13 and 15 are added,
// 14, 16 and 17 context; old lines 13 and 14 deleted. A turn's saved diff is the ?cards preview's
// "Turn cards" thread.

const mod = process.platform === 'darwin' ? 'Meta' : 'Control';
const SUMMARY = '\n\nEnd your reply with a numbered list: one short item responding to each comment, in the same order.';

const field = (thread: Locator) => thread.locator('.rc-field textarea');
const saved = (scope: Page | Locator) => scope.locator('.rc-thread[data-rc-id]');
const send = (page: Page) => page.locator('.cv-header [data-rc-send]');
const newNumber = (scope: Locator, line: number) => scope.locator(`[data-gutter] [data-column-number="${line}"]:not([data-line-type="change-deletion"])`);
/** New-side line numbers tinted as commented. */
const covered = (scope: Locator) => scope.locator('[data-gutter] [data-column-number]:not([data-line-type="change-deletion"])').evaluateAll(els =>
  els.filter(el => getComputedStyle(el).boxShadow.includes(', 0.12)')).map(el => Number((el as HTMLElement).dataset.columnNumber)));

/** Comments on new-side `line` (or `line`–`to`) of the diff in `scope` and returns its card. */
async function addComment(scope: Locator, line: number, text: string, to?: number): Promise<Locator> {
  await newNumber(scope, line).click();
  if (to) await newNumber(scope, to).click({ modifiers: ['Shift'] });
  const box = scope.locator('.rc-new .rc-field textarea');
  await expect(box).toBeFocused();
  await box.fill(text);
  await box.press(`${mod}+Enter`);
  await expect(scope.locator('.rc-new')).toHaveCount(0);
  const thread = scope.locator(`.rc-thread[data-rc-id][aria-label="Comment on ${to ? `lines ${line}–${to}` : `line ${line}`}"]`);
  await expect(field(thread)).toHaveValue(text);
  return thread;
}

async function showChanges(page: Page): Promise<Locator> {
  await openInspectorTab(page, 'Changes');
  await page.getByRole('tab', { name: /^Changes/ }).click();
  const file = page.locator('.cv-file[data-path="src/components/search.ts"]');
  await expect(file.locator('.diff-viewer[data-diff-state="ready"]')).toBeVisible();
  return file;
}
async function openChanges(page: Page): Promise<Locator> {
  await page.goto('/');
  await expect(page.locator('#inspector')).toBeVisible();
  return showChanges(page);
}
/** The agent edits the file (each pair replaced in the sample patch), and the view refreshes. */
const agentEdit = (page: Page, pairs: [string, string][]) => page.evaluate(edits => {
  (window as any).__previewAgentEdit((patch: string) => edits.reduce((text, [from, to]) => text.replace(from, to), patch));
  document.querySelector<HTMLElement>('#inspector-refresh')!.click();
}, pairs);

test('a line number starts a comment; leaving the field or Escape with text saves it, left empty or with × it goes', async ({ page }) => {
  const file = await openChanges(page);
  await expect(send(page)).toBeHidden();
  await newNumber(file, 12).click();
  const box = file.getByRole('textbox', { name: 'Comment on line 12' });
  await expect(box).toBeFocused();
  await expect(box).toHaveAttribute('aria-description', /, Escape or leaving the field saves it; left empty, it is discarded\. Discard comment throws it away\./);
  await expect(box).toHaveAttribute('placeholder', 'Add a comment…');
  await expect(file.locator('.rc-new').getByRole('button')).toHaveAccessibleName('Discard comment');
  await box.fill('Build the index lazily.');
  await box.press(`${mod}+Enter`);
  await expect(file.locator('.rc-new')).toHaveCount(0);
  await expect(field(saved(file))).toHaveValue('Build the index lazily.');
  await expect.poll(() => covered(file)).toEqual([12]);
  await expect(send(page)).toHaveText('Add 1 to message');
  await expect(send(page)).toHaveAttribute('aria-label', "Add 1 comment on Changes to the message (not sent; they're cleared here)");
  await expect(page.locator('.rc-announcer')).toHaveText('Comment added on line 12');

  // Escape saves what was typed, like leaving the field, and goes back to the line number; so does clicking elsewhere.
  await newNumber(file, 15).click();
  await file.getByRole('textbox', { name: 'Comment on line 15' }).fill('Kept by Escape.');
  await file.getByRole('textbox', { name: 'Comment on line 15' }).press('Escape');
  await expect(file.locator('.rc-new')).toHaveCount(0);
  await expect(newNumber(file, 15)).toBeFocused();
  await expect(saved(file)).toHaveCount(2);
  await expect(field(file.locator('.rc-thread[aria-label="Comment on line 15"]'))).toHaveValue('Kept by Escape.');
  await newNumber(file, 17).click();
  await file.getByRole('textbox', { name: 'Comment on line 17' }).fill('Blur saves this.');
  await page.locator('#prompt').click();
  await expect(saved(file)).toHaveCount(3);
  // Left empty, or with ×, a new comment goes.
  await newNumber(file, 16).click();
  await page.locator('#prompt').click();
  await expect(file.locator('.rc-new')).toHaveCount(0);
  // Tab from a new comment reaches its ×, which discards it and goes back to the line number.
  await newNumber(file, 16).click();
  await file.getByRole('textbox', { name: 'Comment on line 16' }).fill('never mind');
  await page.keyboard.press('Tab');
  const discard = file.getByRole('button', { name: 'Discard comment' });
  await expect(discard).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(file.locator('.rc-new')).toHaveCount(0);
  await expect(newNumber(file, 16)).toBeFocused();
  await expect(saved(file)).toHaveCount(3);
  // Only the unstaged diffs it lists count: Staged hides the button, and the comments stay.
  await page.locator('.cv-scope').click();
  await page.getByRole('menuitemradio', { name: 'Staged', exact: true }).click();
  await expect(send(page)).toBeHidden();
  await page.locator('.cv-scope').click();
  await page.getByRole('menuitemradio', { name: 'All changes' }).click();
  await expect(send(page)).toHaveText('Add 3 to message');
});

test('clicking a comment edits it; Escape saves the edit like leaving; emptied and left, or with ×, it is deleted', async ({ page }) => {
  const file = await openChanges(page);
  const thread = await addComment(file, 12, 'Build the index once.', 14);
  await expect.poll(() => covered(file)).toEqual([12, 13, 14]);
  const box = field(thread);
  await expect(box).toHaveAttribute('aria-description', /, Escape or leaving the field saves it; emptied, it is deleted\. Delete comment deletes it\./);
  await box.click();
  await box.fill('Escape keeps this.');
  await box.press('Escape');
  await expect(box).toHaveValue('Escape keeps this.');
  await expect(newNumber(file, 14)).toBeFocused();
  // Saved with Cmd/Ctrl+Enter, focus goes back to its line number too.
  await box.click();
  await box.fill('Build the index before the listener.');
  await box.press(`${mod}+Enter`);
  await expect(field(thread)).toHaveValue('Build the index before the listener.');
  await expect(newNumber(file, 14)).toBeFocused();
  // Tabbed out of, an edit is saved and its card stays, focus on its ×.
  await box.click();
  await box.fill('Edited, then Tab.');
  await page.keyboard.press('Tab');
  await expect(thread.getByRole('button', { name: 'Delete comment' })).toBeFocused();
  await expect(box).toHaveValue('Edited, then Tab.');
  // Deleting one comment keeps the other's field focused, with its text.
  const other = await addComment(file, 16, 'Second.');
  await field(other).click();
  await field(other).pressSequentially(' More');
  await thread.getByRole('button', { name: 'Delete comment' }).click();
  await expect(saved(file)).toHaveCount(1);
  await expect(field(other)).toBeFocused();
  await expect(field(other)).toHaveValue('Second. More');
  await expect(page.locator('.rc-announcer')).toHaveText('Comment deleted');
  // Emptied and left from the keyboard, it is deleted and focus goes back to its line number.
  await field(other).fill('');
  await field(other).press(`${mod}+Enter`);
  await expect(saved(file)).toHaveCount(0);
  await expect(newNumber(file, 16)).toBeFocused();
  await expect(send(page)).toBeHidden();
});

test('a range by pointer: Shift-click extends a comment, and across deleted and added lines it covers the new-side lines', async ({ page }) => {
  const file = await openChanges(page);
  await newNumber(file, 12).click();
  await file.getByRole('textbox', { name: 'Comment on line 12' }).fill('Started on one line.');
  await newNumber(file, 14).click({ modifiers: ['Shift'] });
  const range = file.getByRole('textbox', { name: 'Comment on lines 12–14' });
  await expect(range).toBeFocused();
  await expect(range).toHaveValue('Started on one line.');
  await range.press(`${mod}+Enter`);
  await expect(saved(file)).toHaveCount(1);
  // Added 15 up to deleted 13: the rows are deleted 13 and 14 and added 15.
  await newNumber(file, 15).click();
  await file.locator('[data-column-number="13"][data-line-type="change-deletion"]').click({ modifiers: ['Shift'] });
  await expect(file.getByRole('textbox', { name: 'Comment on line 15' })).toBeFocused();
});

test('a diff takes a comment from the keyboard alone', async ({ page }) => {
  const file = await openChanges(page);
  const stop = file.locator('[data-column-number][tabindex="0"]');
  await expect(stop).toHaveCount(0);
  // Focus entering the diff (its content strip) puts one on the line numbers, and Tab reaches it
  // (retried: the app may still move focus to the composer as it settles).
  await expect(async () => {
    await file.locator('.diff-viewer-content').focus();
    await page.keyboard.press('Tab');
    await expect(stop).toBeFocused({ timeout: 1000 });
  }).toPass();
  await expect(stop).toHaveAccessibleName('Line 12, add comment');
  await expect(stop).toHaveAccessibleDescription('Enter to comment, Shift+Arrow for a range');
  // Pressed on the stop itself, in case the settling app took focus again.
  await stop.press('ArrowDown');
  await expect(file.locator('[data-column-number="13"][data-line-type="change-addition"]')).toBeFocused();
  await page.keyboard.press('Shift+ArrowDown');
  await page.keyboard.press('Enter');
  await expect(file.getByRole('textbox', { name: 'Comment on lines 13–14' })).toBeFocused();
  await page.keyboard.type('From the keyboard.');
  await page.keyboard.press(`${mod}+Enter`);
  await expect(field(saved(file))).toHaveValue('From the keyboard.');
  const context14 = file.locator('[data-column-number="14"][data-line-type="context"]');
  await expect(context14).toBeFocused();
  await expect(context14).toHaveAccessibleName('Line 14, commented, add comment');
  // A deleted line names its side; Escape closes an empty new comment and returns to the number.
  await page.keyboard.press('ArrowDown');
  const deleted13 = file.locator('[data-column-number="13"][data-line-type="change-deletion"]');
  await expect(deleted13).toHaveAccessibleName('Deleted line 13, add comment');
  await page.keyboard.press('Enter');
  await expect(file.getByRole('textbox', { name: 'Comment on line 13' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(file.locator('.rc-new')).toHaveCount(0);
  await expect(deleted13).toBeFocused();
});

test('a focused line number keeps focus when a redraw replaces its row, unless focus had left it', async ({ page }) => {
  const file = await openChanges(page);
  const number = newNumber(file, 13);
  // Wrap, clicked from script (which moves no focus), redraws the diff as highlighting landing does:
  // pierre replaces the rows, and the viewer's onPostRender runs. Resolves two frames later.
  const redraw = () => file.evaluate(async el => {
    const row = () => el.querySelector('diffs-container')!.shadowRoot!.querySelector('[data-gutter] [data-column-number="13"]');
    const old = row();
    el.querySelector<HTMLElement>('.diff-viewer-wrap')!.click();
    const replaced = !old!.isConnected && row() !== old;
    await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    return replaced;
  });
  // Retried: the app may still move focus to the composer as it settles.
  await expect(async () => {
    await file.locator('.diff-viewer-content').focus();
    await page.keyboard.press('Tab');
    await page.keyboard.press('Home');
    await page.keyboard.press('ArrowDown');
    await expect(number).toBeFocused({ timeout: 1000 });
  }).toPass();
  expect(await redraw()).toBe(true);
  await expect(number).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect(newNumber(file, 14)).toBeFocused();
  // Moved elsewhere, or dropped, focus stays where the user left it.
  await page.locator('#prompt').focus();
  expect(await redraw()).toBe(true);
  await expect(page.locator('#prompt')).toBeFocused();
  await newNumber(file, 14).focus();
  await newNumber(file, 14).evaluate((el: HTMLElement) => el.blur());
  expect(await redraw()).toBe(true);
  expect(await page.evaluate(() => document.activeElement === document.body)).toBe(true);
});

test('Add to message puts the comments after the draft without sending it, and clears them', async ({ page }) => {
  const file = await openChanges(page);
  await addComment(file, 12, 'Build the index once.', 14);
  const prompt = page.locator('#prompt');
  // Only the comments' own thread's composer takes them: with another's shown, nothing is added or cleared.
  const thread = await prompt.getAttribute('data-session-id');
  await prompt.evaluate((el: HTMLTextAreaElement) => { el.dataset.sessionId = 'another-thread'; });
  await send(page).click();
  await expect(page.locator('#toast')).toContainText('There is no composer to add the comments to.');
  await expect(prompt).toHaveValue('');
  await expect(saved(file)).toHaveCount(1);
  await prompt.evaluate((el: HTMLTextAreaElement, id) => { el.dataset.sessionId = id!; }, thread);
  await file.locator('[data-column-number="13"][data-line-type="change-deletion"]').click();
  await file.getByRole('textbox', { name: 'Comment on line 13' }).fill('Was this needed?');
  await prompt.fill('Please look at these:');
  await newNumber(file, 16).click();
  await file.getByRole('textbox', { name: 'Comment on line 16' }).fill('Typed, never left.');
  const sent = page.locator('#transcript article.message.user-message');
  const before = await sent.count();
  // Pressing it from a field saves that field first, so it is included.
  await send(page).click();
  await expect(prompt).toBeFocused();
  await expect(prompt).toHaveValue('Please look at these:\n\n1. src/components/search.ts, lines 12–14\n   Build the index once.\n   Written on:\n      const index = createSearchIndex(items);\n\n      input.addEventListener("input", () => {\n\n'
    + '2. src/components/search.ts, line 13 (deleted lines)\n   Was this needed?\n   Written on:\n      const index = createSearchIndex(items);\n\n'
    + '3. src/components/search.ts, line 16\n   Typed, never left.\n   Written on:\n      });' + SUMMARY);
  await expect(file.locator('.rc-thread')).toHaveCount(0);
  await expect(send(page)).toBeHidden();
  await expect(sent).toHaveCount(before);
  await expect(page.locator('.rc-announcer')).toHaveText('Added 3 comments to the message');
});

test('unsent comments survive a reload, text still being typed included; sent ones do not come back', async ({ page }) => {
  test.setTimeout(40_000);
  const back = await openChanges(page);
  await addComment(back, 12, 'Mine.');
  // Text being typed when the page goes comes back saved.
  await newNumber(back, 15).click();
  await back.getByRole('textbox', { name: 'Comment on line 15' }).fill('Typed before the reload.');
  await page.reload();
  await expect(page.locator('#inspector')).toBeVisible();
  const reloaded = await showChanges(page);
  await expect(saved(reloaded)).toHaveCount(2);
  await expect(field(reloaded.locator('.rc-thread[aria-label="Comment on line 15"]'))).toHaveValue('Typed before the reload.');
  await send(page).click();
  await page.reload();
  await expect(page.locator('#inspector')).toBeVisible();
  await showChanges(page);
  await expect(page.locator('.rc-thread')).toHaveCount(0);
});

test('a Changes comment follows its code, and is Outdated once its line changes; one being written survives the refetch', async ({ page }) => {
  const file = await openChanges(page);
  await addComment(file, 15, 'Rename it.');
  await newNumber(file, 17).click();
  await file.getByRole('textbox', { name: 'Comment on line 17' }).fill('Survives a refetch.');
  // Two lines added above the hunk: its line moves down by two.
  await agentEdit(page, [['@@ -12,5 +12,6 @@', '@@ -14,5 +14,6 @@']]);
  // Typing goes on while the new diff replaces the old one: no key is lost, and the new field (a new
  // comment stays on its lines) has focus.
  await page.keyboard.type(' Still typing.');
  await expect(file.locator('[data-column-number="19"][data-line-type="context"]')).toBeVisible();
  await expect(file.locator('.cv-diff')).toHaveCount(1);
  const writing = field(file.locator('.rc-new[aria-label="New comment on line 17"]'));
  await expect(writing).toHaveValue('Survives a refetch. Still typing.');
  await expect(writing).toBeFocused();
  await file.locator('.rc-new').getByRole('button', { name: 'Discard comment' }).click();
  await expect(file.locator('.rc-new')).toHaveCount(0);
  const moved = file.locator('.rc-thread[data-rc-id][aria-label="Comment on line 17"]');
  await expect(moved).toHaveAttribute('data-status', 'open');
  await expect.poll(() => covered(file)).toEqual([17]);
  // Its line is rewritten: Outdated, and the message quotes the code it was written on.
  await agentEdit(page, [['@@ -12,5 +12,6 @@', '@@ -14,5 +14,6 @@'], ['renderResults(', 'renderOthers(']]);
  await expect(file.getByText('renderOthers')).toBeVisible();
  const outdated = file.locator('.rc-thread[data-rc-id]');
  await expect(outdated).toHaveAttribute('data-status', 'outdated');
  await expect(outdated.locator('.rc-badge')).toHaveText('Outdated · line 17');
  await expect(outdated.locator('.rc-badge')).toHaveAttribute('title', /added with the code it was written on/);
  await expect(outdated).toHaveAttribute('aria-description', /no longer in this diff; it is added with the code it was written on/);
  await expect.poll(() => covered(file)).toEqual([]);
  // Its line back as it was: open and tinted again.
  await agentEdit(page, [['@@ -12,5 +12,6 @@', '@@ -14,5 +14,6 @@']]);
  await expect(moved).toHaveAttribute('data-status', 'open');
  await expect.poll(() => covered(file)).toEqual([17]);
  await agentEdit(page, [['@@ -12,5 +12,6 @@', '@@ -14,5 +14,6 @@'], ['renderResults(', 'renderOthers(']]);
  await expect(outdated).toHaveAttribute('data-status', 'outdated');
  await send(page).click();
  await expect(page.locator('#prompt')).toHaveValue('1. src/components/search.ts, line 17 (no longer in the diff as written)\n   Rename it.\n   Written on:\n      renderResults(index.search(input.value));' + SUMMARY);
});

/** Shows `name` (a scope, or with Branch vs base a commit's label) in the Changes view's scope menu. */
async function showScope(page: Page, name: string | RegExp): Promise<void> {
  await page.locator('.cv-scope').click();
  await page.getByRole('menuitemradio', { name, exact: typeof name === 'string' }).click();
  await page.keyboard.press('Escape');
}
const compared = (page: Page) => page.locator('.cv-file[data-path="src/components/search.ts"] .diff-viewer[data-diff-state="ready"]');

test('Branch vs base takes comments of its own (kept apart from the working tree\'s, never Outdated by it), and Add covers them with a note', async ({ page }) => {
  const file = await openChanges(page);
  await addComment(file, 15, 'Rename it.');
  await showScope(page, 'Branch vs base');
  await expect(page.locator('.cv-scope-label')).toHaveText('vs main');
  // The working tree's comment is not here: not drawn, not counted.
  const diff = compared(page);
  await expect(diff).toBeVisible();
  await expect(diff.locator('.rc-thread')).toHaveCount(0);
  await expect(send(page)).toBeHidden();
  const note = await addComment(diff, 2, 'Why a flag?');
  await expect(note).toHaveAttribute('data-status', 'open');
  await expect.poll(() => covered(diff)).toEqual([2]);
  await expect(send(page)).toHaveText(/Add 1/);
  // Back in the working tree, only its own comment is drawn, once and not Outdated, and Add counts only it.
  await showScope(page, 'All changes');
  await expect(file.locator('.rc-thread[data-rc-id]')).toHaveCount(1);
  await expect(file.locator('.rc-thread[data-rc-id]')).toHaveAttribute('data-status', 'open');
  await expect.poll(() => covered(file)).toEqual([15]);
  await expect(send(page)).toHaveText(/Add 1/);
  // And back in the compare: its own comment, once, still open.
  await showScope(page, 'Branch vs base');
  await expect(diff.locator('.rc-thread[data-rc-id]')).toHaveCount(1);
  await expect(diff.locator('.rc-thread[data-rc-id]')).toHaveAttribute('data-status', 'open');
  await expect.poll(() => covered(diff)).toEqual([2]);
  await send(page).click();
  await expect(page.locator('#prompt')).toHaveValue('1. src/components/search.ts, line 2 (compared with main)\n   Why a flag?\n   Written on:\n      export const indexed = true;' + SUMMARY);
  // The working tree's comment is still there.
  await showScope(page, 'All changes');
  await expect(file.locator('.rc-thread[data-rc-id]')).toHaveCount(1);
  await expect(send(page)).toHaveText(/Add 1/);
});

test('one commit of Branch vs base takes comments on its snapshot, named by its short hash', async ({ page }) => {
  await openChanges(page);
  await showScope(page, 'Branch vs base');
  await page.locator('.cv-scope').click();
  await page.getByRole('menuitemradio', { name: /^aaaaaaa / }).click();
  await page.keyboard.press('Escape');
  await expect(page.locator('.cv-scope-label')).toHaveText('main · aaaaaaa');
  const diff = compared(page);
  await expect(diff).toBeVisible();
  await addComment(diff, 2, 'In this commit.');
  await page.locator('.cv-scope').click();
  await page.getByRole('menuitemradio', { name: /^All commits/ }).click();
  await page.keyboard.press('Escape');
  await expect(compared(page).locator('.rc-thread')).toHaveCount(0);
  await expect(send(page)).toBeHidden();
  await page.locator('.cv-scope').click();
  await page.getByRole('menuitemradio', { name: /^aaaaaaa / }).click();
  await page.keyboard.press('Escape');
  await expect(compared(page).locator('.rc-thread[data-rc-id]')).toHaveCount(1);
  await send(page).click();
  await expect(page.locator('#prompt')).toHaveValue('1. src/components/search.ts, line 2 (in commit aaaaaaa)\n   In this commit.\n   Written on:\n      export const indexed = true;' + SUMMARY);
});

test("a turn's saved diff takes comments on its snapshot, and each Add to message adds only its own", async ({ page }) => {
  await page.goto('/?cards');
  await page.locator('.task-item', { hasText: 'Turn cards' }).click();
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Turn cards');
  const openDiff = async () => {
    await page.getByRole('log', { name: 'Conversation', exact: true }).locator('.turn-card-foot-open').last().click();
    const review = page.locator('.change-review-dialog');
    await expect(review.locator('.change-review-viewer .diff-viewer[data-diff-state="ready"]')).toBeVisible();
    return review;
  };
  let review = await openDiff();
  await expect(review.locator('.rc-send')).toBeHidden();
  await addComment(review, 2, 'Why lower-case here?');
  // Heard in the dialog by its status (the rest of the page is inert under it), not the shared live region.
  await expect(review.locator('.rc-send-status[role="status"]')).toHaveText('Comment added on line 2');
  await expect(review.locator('.rc-announcer')).toHaveCount(0);
  // Comments read unified rows: Split shows the diff without them, and Unified brings them back.
  await review.getByRole('button', { name: 'Split diff' }).click();
  await expect(review.locator('.diff-viewer[data-diff-layout="split"]')).toBeVisible();
  await expect(review.locator('.rc-split-note')).toHaveText('Comments are hidden in Split. Switch to Unified to add or review them.');
  await expect(saved(review)).toHaveCount(0);
  // Its Add stays in place, disabled, and says why.
  const add = review.locator('.rc-send');
  await expect(add).toBeVisible();
  await expect(add).toBeDisabled();
  await expect(add).toHaveAttribute('aria-label', 'Comments are hidden in Split. Switch to Unified to add them.');
  await expect(add).toHaveAttribute('title', 'Comments are hidden in Split. Switch to Unified to add them.');
  await review.locator('[data-gutter] [data-column-number="3"]').first().click();
  await expect(review.locator('.rc-new')).toHaveCount(0);
  await expect(review.locator('[data-column-number][tabindex="0"]')).toHaveCount(0);
  await review.getByRole('button', { name: 'Unified diff' }).click();
  await expect(saved(review)).toHaveCount(1);
  await expect(review.locator('.rc-split-note')).toBeHidden();
  await expect(add).toBeEnabled();
  await expect(add).toHaveText('Add 1 to message');
  await expect(add).toHaveAttribute('aria-label', "Add 1 comment on this turn's diff to the message (not sent; they're cleared here)");
  // A fixed snapshot: closed and opened again, the comment is on the line it was written on.
  await page.keyboard.press('Escape');
  await expect(review).toBeHidden();

  // The Changes view's button leaves the saved diff's comment out.
  const file = await showChanges(page);
  await addComment(file, 12, 'Live one.');
  await expect(send(page)).toHaveText('Add 1 to message');
  await send(page).click();
  await expect(page.locator('#prompt')).toHaveValue('1. src/components/search.ts, line 12\n   Live one.\n   Written on:\n      const index = createSearchIndex(items);' + SUMMARY);

  review = await openDiff();
  await expect(saved(review)).toHaveCount(1);
  await expect(review.locator('.rc-badge')).toHaveCount(0);
  await expect.poll(() => covered(review)).toEqual([2]);
  await page.locator('#prompt').evaluate((el: HTMLTextAreaElement) => { el.value = 'Before:'; el.dispatchEvent(new Event('input', { bubbles: true })); });
  await expect(review.locator('.rc-send')).toHaveAttribute('aria-label', "Add 1 comment on this turn's diff to the message (not sent; they're cleared here)");
  // The live region still says what the Changes view's Add did; the dialog's leaves it alone.
  const announcer = page.locator('.rc-announcer');
  await announcer.evaluate(el => { el.textContent = ''; });
  await review.locator('.rc-send').click();
  // The dialog stays open, and its status (its live region, the only one saying it) says where the
  // comments went; each names its turn and quotes the snapshot's code.
  await expect(review.locator('.rc-thread')).toHaveCount(0);
  await expect(review.locator('.diff-viewer-content')).toBeFocused();
  const status = review.locator('.change-review-summary .rc-send-status[role="status"]');
  await expect(status).toHaveText('Added 1 comment to the message');
  await expect(status).toBeVisible();
  await expect(page.locator('#toast')).toBeHidden();
  await page.waitForTimeout(100);
  await expect(announcer).toHaveText('');
  const value = await page.locator('#prompt').inputValue();
  expect(value).toMatch(/^Before:\n\n1\. src\/components\/search\.ts, line 2 \(in the saved diff of the turn from [^)]+\)\n {3}Why lower-case here\?\n {3}Written on:\n {6}const normalized = query\.trim\(\)\.toLowerCase\(\);\n\nEnd your reply/);
});

test('a New task takes no line comments until its first message is sent', async ({ page }) => {
  await page.goto('/');
  await page.locator('.new-task-button').click();
  const file = await showChanges(page);
  await newNumber(file, 12).click();
  await expect(file.locator('.rc-new')).toHaveCount(0);
  // Its first message makes it a thread: the Changes view is drawn again and takes comments.
  await page.locator('#prompt').fill('Make search instant.');
  await page.locator('#prompt').press('Enter');
  await expect(send(page)).toHaveCount(1);
  await addComment(await showChanges(page), 12, 'Now it takes one.');
});
