import { expect, type Page } from '@playwright/test';

/* Boot opens the first thread without waiting for `list_providers` (native --version probes take seconds). Until the
 * list answers, names and labels come from the last launch's list, nothing says a CLI is missing, and Send stays usable;
 * once it answers, the labels follow it. */

export const PROVIDERS_DELAY = 3_000;
export const previewBody = (source: string) => source + '\nwindow.__pandacodePreviewUrl = import.meta.url; window.__bootEmit = emit;\n';
export type OpenThreadWindow = Window & { __holdOpenThread?: string | true; __releaseOpenThread?: () => void };
export const holdOpenThread = (source: string) => source.replace(/case ["']open_thread["']\s*:\s*\{/, `$&
  if (window.__holdOpenThread === true || window.__holdOpenThread === args.sessionId) {
    await new Promise(resolve => { window.__releaseOpenThread = resolve; });
  }`);
export type SavedHarness = { provider: string; model: string };
export type BootWindow = Window & { __providersAnswered?: number; __providersAsked?: number; __installNotes?: string[]; __firstMessageAt?: number; __drafts?: number; __releaseProviders?: () => void; __holdRefresh?: boolean; __releaseRefresh?: () => void; __holdExplicit?: boolean; __releaseExplicit?: () => void; __failExplicit?: boolean; __holdConfigure?: boolean; __releaseConfigure?: (error?: string) => void; __holdDraft?: boolean; __releaseDraft?: (error?: string) => void; __holdImageImport?: boolean; __releaseImageImport?: (error?: string) => void; __holdAgent?: boolean; __configured?: { sessionId: string; provider: string }[]; __discarded?: string[]; __teamConfigured?: { sessionId: string; lead: string; auto: boolean }[]; __teamStarted?: { sessionId: string; text: string }[]; __bootEmit?: (name: string, payload: unknown) => void; __modeUpdates?: { sessionId: string; mode: string }[]; __boardStarted?: { sessionId: string; provider: string; model: string }[]; __effortCalls?: { sessionId: string; reasoningEffort: string | null }[]; __speedCalls?: { sessionId: string; tier: string | null }[]; __connectionAssigns?: { sessionId: string; connectionId: string | null }[]; __getMessagesCalls?: string[]; __sent?: { sessionId: string; text: string }[]; __sentHarnesses?: SavedHarness[]; __refreshedHarnesses?: string[]; __cloudConnected?: boolean };

/** list_providers answers PROVIDERS_DELAY after it is asked (with `held`, only once the test calls
 *  window.__releaseProviders()); the page records when, and any install note it shows. With `__holdDraft` set,
 *  create_session waits for window.__releaseDraft(); configure_session calls are recorded in `__configured`, sends in
 *  `__sent`. With `__cloudConnected` set, every cloud platform reports connected (so Deploy offers them all). */
export async function slowProviders(page: Page, lastLaunch?: unknown, held = false): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /case ["']list_providers["']\s*:/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `$&
      if (args.force && window.__refreshedHarnesses) {
        if (window.__holdRefresh) {
          window.__holdRefresh = false;
          await new Promise(resolve => { window.__releaseRefresh = resolve; });
        }
        result = listPreviewProviders(true).filter(provider => window.__refreshedHarnesses.includes(provider.id));
        break;
      }
      if (!args.deviceId) {
        window.__providersAsked = performance.now();
        await new Promise(resolve => ${held} ? (window.__releaseProviders = resolve) : setTimeout(resolve, ${PROVIDERS_DELAY}));
        window.__providersAnswered = performance.now();
      }`).replace(/case ["']create_session["']\s*:\s*\{/, '$& window.__drafts = (window.__drafts ?? 0) + 1; if (window.__holdDraft) { const error = await new Promise(resolve => { window.__releaseDraft = resolve; }); if (error) throw new Error(error); }')
      .replace(/case ["']import_prompt_image["']\s*:\s*\{/, '$& if (window.__holdImageImport) { const error = await new Promise(resolve => { window.__releaseImageImport = resolve; }); if (error) throw new Error(error); }')
      .replace(/case ["']configure_session["']\s*:\s*\{/, `$&
        (window.__configured ??= []).push({ sessionId: args.sessionId, provider: args.provider });
        if (args.provider === "codex" && window.__holdExplicit) {
          await new Promise(resolve => { window.__releaseExplicit = resolve; });
          if (window.__failExplicit) throw new Error("Explicit save failed");
        }
        if (window.__holdConfigure) {
          window.__holdConfigure = false;
          const error = await new Promise(resolve => { window.__releaseConfigure = resolve; });
          if (error) throw new Error(error);
        }`)
      .replace(/case ["']set_reasoning_effort["']\s*:\s*\{/, `$&
        (window.__effortCalls ??= []).push({ sessionId: args.sessionId, reasoningEffort: args.reasoningEffort ?? null });`)
      .replace(/case ["']set_task_preference["']\s*:\s*\{/, `$&
        if (args.request?.action === "speed") (window.__speedCalls ??= []).push({ sessionId: args.sessionId, tier: args.request.tier ?? null });`)
      .replace(/case ["']connection_assign["']\s*:\s*\{/, `$&
        (window.__connectionAssigns ??= []).push({ sessionId: args.sessionId, connectionId: args.connectionId ?? null });`)
      .replace(/case ["']get_messages["']\s*:\s*\{/, `$&
        (window.__getMessagesCalls ??= []).push(args.sessionId);`)
      .replace(/case ["']send_message["']\s*:\s*\{/, `$&
        (window.__sent ??= []).push({ sessionId: args.sessionId, text: args.text });
        window.__sentImageIds = args.imageIds;
        { const { provider, model } = session(args.sessionId); (window.__sentHarnesses ??= []).push({ provider, model }); }
        if (window.__holdAgent) { session(args.sessionId).status = 'running'; break; }`)
      .replace(/case ["']discard_draft["']\s*:\s*\{/, `$&
        (window.__discarded ??= []).push(args.sessionId);`)
      .replace(/case ["']architect_configure["']\s*:/, `$&
        (window.__teamConfigured ??= []).push({ sessionId: args.sessionId, lead: args.architect?.provider ?? session(args.sessionId).provider, auto: Boolean(args.config?.auto) });`)
      .replace(/case ["']architect_start["']\s*:/, `$&
        (window.__teamStarted ??= []).push({ sessionId: args.sessionId, text: args.text });`)
      .replace(/case ["']update_session["']\s*:\s*\{/, `$&
        if (args.mode) (window.__modeUpdates ??= []).push({ sessionId: args.sessionId, mode: args.mode });`)
      .replace(/case ["']start_task["']\s*:\s*\{/, `$&
        { const { provider, model } = session(args.sessionId); (window.__boardStarted ??= []).push({ sessionId: args.sessionId, provider, model }); }`)
      .replace(/case ["']cloud_connections["']\s*:\s*result\s*=\s*previewCloud\.connections\(\)\s*;/, '$& if (window.__cloudConnected) result = result.map(item => ({ ...item, connected: true }));');
    await route.fulfill({ response, body: previewBody(holdOpenThread(body)) });
  });
  await page.addInitScript(saved => {
    if (saved) localStorage.setItem('pandacode.providerCatalog', JSON.stringify(saved));
    const w = window as BootWindow;
    w.__installNotes = [];
    new MutationObserver(() => {
      if (w.__firstMessageAt === undefined && document.querySelector('#transcript .message')) w.__firstMessageAt = performance.now();
      const toast = document.querySelector('#toast')?.textContent ?? '';
      if (/install|agent CLIs/i.test(toast)) w.__installNotes!.push(toast);
    }).observe(document, { subtree: true, childList: true, characterData: true });
  }, lastLaunch);
}
export const answered = (page: Page) => page.evaluate(() => (window as BootWindow).__providersAnswered ?? null);
/** The transcript painted while list_providers was still out (timed in the page, so a slow machine cannot fake it). */
export async function paintedBeforeProviders(page: Page, timeout = 10_000): Promise<void> {
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout });
  const { painted, asked, answer } = await page.evaluate(() => { const w = window as BootWindow; return { painted: w.__firstMessageAt, asked: w.__providersAsked, answer: w.__providersAnswered }; });
  expect(asked, 'list_providers was asked').toBeDefined();
  expect(painted).toBeDefined();
  if (answer !== undefined) expect(painted!).toBeLessThan(answer);
}

export const release = (page: Page) => page.evaluate(() => (window as BootWindow).__releaseProviders?.());
export async function threadPainted(page: Page): Promise<void> {
  await expect(page.locator('#transcript .agent-message .message-meta strong').first()).toHaveText('Claude Code', { timeout: 10_000 });
}
export const sent = (page: Page) => page.evaluate(() => (window as BootWindow).__sent ?? []);
export const sentHarnesses = (page: Page) => page.evaluate(() => (window as BootWindow).__sentHarnesses ?? []);
export async function deployToVercel(page: Page): Promise<void> {
  await page.getByRole('button', { name: 'Deploy', exact: true }).click();
  await page.getByRole('menu', { name: 'Deploy' }).getByRole('menuitem', { name: 'Deploy to Vercel' }).click();
}

/** A provisional draft whose correction is held before the native save. */
export async function heldCorrection(page: Page, { deploy = false, openPicker = true } = {}): Promise<string> {
  await slowProviders(page, [{ id: 'antigravity', name: 'Antigravity', installed: true, models: [] }], true);
  await page.addInitScript(() => { (window as BootWindow).__cloudConnected = true; });
  await page.goto('/');
  await paintedBeforeProviders(page, 25_000);
  await page.evaluate(() => { const w = window as BootWindow; w.__holdDraft = true; w.__holdConfigure = true; });
  await page.waitForTimeout(PROVIDERS_DELAY + 300);
  if (deploy) await deployToVercel(page);
  else await page.locator('.sidebar-actions .new-task-button').click();
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft), { timeout: 10_000 }).toBe('function');
  if (!deploy) {
    await page.evaluate(() => (window as BootWindow).__releaseDraft!());
    await expect(page.locator('.new-task-welcome')).toBeVisible();
    if (openPicker) {
      await page.locator('#model-picker-trigger').click();
      await expect(page.locator('.model-menu')).toBeVisible({ timeout: 10_000 });
    }
  }
  await release(page);
  await expect.poll(() => answered(page)).not.toBeNull();
  if (deploy) await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseConfigure), { timeout: 10_000 }).toBe('function');
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  return (await page.locator('#prompt').getAttribute('data-session-id'))!;
}

/* Launch, first word and thread switching: the composer takes the keyboard on the first painted
 * frame, the open Claude thread's agent is pre-warmed before the first keystroke (a slash command cancels it), the native side hears
 * which thread is on screen, the effort picked last for a harness carries into new tasks, and ⌘N with the last
 * launch's list naming the default harness never waits for list_providers. */
export type HintWindow = Window & { __previewHints?: { prewarm?: string[]; prewarmRemainingMs?: number; cancelled?: number; visible?: string | null; visibleGeneration?: number } };
export const hints = (page: Page) => page.evaluate(() => ({ prewarm: [], cancelled: 0, visible: null, ...(window as HintWindow).__previewHints }));
export const enableClaudeWarmup = (page: Page) => page.addInitScript(() => localStorage.setItem('pandacode.prewarmClaude', '1'));

/* Single-request boot and thread open (Wave 2): boot reads the lists, queues and the last thread in one request
 * (bootstrap_state), and a thread opens with one (open_thread) instead of get_messages, get_task and architect_get. */
export type CallWindow = Window & { __appCalls?: string[] };
export type BootstrapWindow = BootWindow & { __releaseBootstrap?: () => void; __pandacodePreviewUrl: string; __removeBootTeam: () => void };
/** Records every command the app sends (not the preview's own nested reads), and '|painted|' once a message shows. */
export async function recordCalls(page: Page, openThread?: string, delayListeners = false): Promise<void> {
  await page.route('**/src/bridge.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    // Served transpiled: no type arguments.
    const marker = 'if (preview) return (await previewImport()).invoke(command, args);';
    expect(source).toContain(marker);
    let body = source.replace(marker, `if (preview) { (window.__appCalls ??= []).push(command); return (await previewImport()).invoke(command, args); }`);
    if (delayListeners) {
      const listen = 'if (preview) return (await previewImport()).listen(name, callback);';
      expect(body).toContain(listen);
      body = body.replace(listen, `if (preview) {
        const mock = await previewImport();
        if (['architect-event', 'sessions-changed', 'queue-changed'].includes(name)) await new Promise(resolve => setTimeout(resolve, 100));
        return mock.listen(name, callback);
      }`);
    }
    await route.fulfill({ response, body });
  });
  await page.addInitScript(id => {
    if (id && !sessionStorage.getItem('seeded')) { localStorage.setItem('pandacode.openThread', id); sessionStorage.setItem('seeded', '1'); }
    const w = window as CallWindow;
    const observer = new MutationObserver(() => {
      if (!document.querySelector('#transcript .message')) return;
      (w.__appCalls ??= []).push('|painted|'); observer.disconnect();
    });
    observer.observe(document, { subtree: true, childList: true });
  }, openThread ?? '');
}

/* ⌘N draws the empty draft and focuses its prompt on the first frame, while create_session is still out; what is typed
 * meanwhile moves to the created draft, and a send made meanwhile goes from it. */
export async function heldNewTask(page: Page, url = '/'): Promise<void> {
  await slowProviders(page, undefined, true);
  await page.goto(url);
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseProviders), { timeout: 10_000 }).toBe('function');
  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await page.evaluate(() => { (window as BootWindow).__holdDraft = true; });
}
export const promptSession = (page: Page) => page.locator('#prompt').getAttribute('data-session-id');

export async function startHeldDraft(page: Page): Promise<void> {
  await page.keyboard.press('ControlOrMeta+n');
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft)).toBe('function');
}
