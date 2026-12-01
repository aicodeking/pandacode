import { expect, type Locator, type Page } from '@playwright/test';
import { mkdirSync } from 'node:fs';
export const SHOTS = process.env.PANDAOS_SCREENSHOT_DIR;
export const BOAT_KEY = 'boat-live-key-7f3a91c2';
export const V0_2_0_SHA = '3756311ed30253e1b6a461bbedcc6e580317610a';
export const T3_SHA = '50bf8e0fdf8743b1e1c099e40506b86b0c71ba2f';
export async function expectT3Update(code: Locator) {
  await expect(code).toContainText(/if command -v t3-connect >\/dev\/null 2>&1; then\s+echo 't3-connect is already installed; skipping T3 pin\.';?\s+else\s+\(/);
  await containsAll(code, [
    `awk -v pre=github:AICodeKing/pandaos/ -v ok='release v0.2.0 ${T3_SHA}' -v to=${T3_SHA}`,
    'gsub(assignment, "", active) != 1',
    'nothing was changed.',
    'sudo install -m 0644 "$tmp" /etc/pandaos/flake.nix.new && sudo mv -f /etc/pandaos/flake.nix.new /etc/pandaos/flake.nix ) && '
      + 'sudo nix flake update pandaos --flake /etc/pandaos && sudo nixos-rebuild switch --flake /etc/pandaos#pandaos && { command -v t3-connect || false; }',
  ]);
}
export const PINNED_RUNBOOK = new RegExp(`^Read and follow https://raw\\.githubusercontent\\.com/AICodeKing/pandaos/${V0_2_0_SHA}/AGENT_SETUP\\.md `);
export const dialog = (page: Page) => page.getByRole('region', { name: 'Settings', exact: true });
export const panel = (page: Page) => dialog(page).getByRole('tabpanel', { name: 'PandaOS', exact: true });
export const hero = (page: Page) => panel(page).locator('.pandaos-hero');
export const fleet = (page: Page) => page.locator('.pandaos-fleet');
export const wizard = (page: Page) => page.locator('.pandaos-wizard');
export const stageTitle = (page: Page) => wizard(page).locator('#pandaos-stage-title');
export const pill = (page: Page) => wizard(page).locator('.pandaos-probe .pandaos-pill');
export const errorFor = (page: Page, key: string) => wizard(page).locator(`[data-error-for="${key}"]`);
export const guideStep = (page: Page, id: string) => wizard(page).locator(`.pandaos-guide-step[data-step-id="${id}"]`);
export const guideCode = (page: Page, id: string) => guideStep(page, id).locator('pre code');
export const toggleLabel = (page: Page, key: string) => wizard(page).locator(`label[for="pandaos-${key}"]`);
export const card = (page: Page, id: string) => fleet(page).locator(`.pandaos-target[data-target="${id}"]`);
export const stepIds = (page: Page) => wizard(page).locator('.pandaos-guide-step').evaluateAll(rows => rows.map(row => (row as HTMLElement).dataset.stepId));
export const pandaosCalls = (page: Page, command: string): Promise<any[]> => page.evaluate(name => ((window as any).__pandaosCalls ?? [])
  .filter((call: any) => call.command === name).map((call: any) => call.args), command);
export const calls = (page: Page, command: string): Promise<any[]> => page.evaluate(name => ((window as any).__calls ?? [])
  .filter((call: any) => call.command === name).map((call: any) => call.args), command);
export const activeFocusKey = (page: Page) => page.evaluate(() => (document.activeElement as HTMLElement | null)?.dataset?.focusKey ?? document.activeElement?.tagName);
export const clipboardWrites = (page: Page) => page.evaluate(() => (window as any).__clipboardWrites as string[]);
export async function shot(page: Page, name: string) {
  if (!SHOTS) return;
  mkdirSync(SHOTS, { recursive: true });
  await page.screenshot({ path: `${SHOTS}/${name}.png`, fullPage: false, animations: 'disabled' });
}
export async function recordCalls(page: Page, { keepFirstBoatDisconnect = false } = {}) {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    let body = source.replace(/switch\s*\(command\)\s*\{/, '(window.__calls ??= []).push({ command, args: structuredClone(args) });\n      switch (command) {');
    if (keepFirstBoatDisconnect) {
      const disconnect = /case ["']cloud_disconnect["']:/;
      expect(disconnect.test(body), 'preview cloud_disconnect case').toBe(true);
      body = body.replace(disconnect, label => label + " if (args.provider === 'boat' && window.__calls.filter(call => call.command === command).length === 1) { result = previewCloud.connections(); break; }");
    }
    await route.fulfill({ response, body });
  });
}
export async function stubClipboard(page: Page) {
  await page.addInitScript(() => {
    (window as any).__clipboardWrites = [];
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: {
      writeText: async (text: string) => { (window as any).__clipboardWrites.push(text); },
      readText: async () => (window as any).__clipboardWrites.at(-1) ?? '',
    } });
  });
}
export async function boot(page: Page, { theme = 'dark', scale = 1 }: { theme?: 'dark' | 'light'; scale?: number } = {}) {
  await page.addInitScript(({ theme, scale }) => {
    localStorage.setItem('pandacode.theme', theme);
    localStorage.setItem('pandacode.uiScale', String(scale));
  }, { theme, scale });
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeEnabled({ timeout: 10_000 });
  await expect(page.locator('.task-item.selected')).toHaveCount(1, { timeout: 10_000 });
}
export async function openPandaOs(page: Page, { loaded = true }: { loaded?: boolean } = {}) {
  const heading = dialog(page).getByRole('heading', { name: 'Settings', exact: true });
  const settings = page.getByRole('button', { name: 'Settings', exact: true });
  await expect(async () => {
    if (!await heading.isVisible()) {
      if (await settings.isVisible()) await settings.click({ timeout: 3_000 });
      else await page.keyboard.press('Meta+,');
    }
    await expect(heading).toBeVisible({ timeout: 3_000 });
  }).toPass({ intervals: [0, 250, 500], timeout: 20_000 });
  await dialog(page).getByRole('tab', { name: 'Connections', exact: true }).click();
  const pages = dialog(page).getByRole('tablist', { name: 'Connections', exact: true }).getByRole('tab');
  await expect(pages.first()).toHaveText('Cloud sandboxes');
  await dialog(page).getByRole('tab', { name: 'PandaOS', exact: true }).click();
  await expect(panel(page)).toBeVisible();
  await expect(hero(page)).toContainText('PandaOS');
  if (loaded) await expect(fleet(page).getByText(/saved setups yet|Remove/).first()).toBeVisible();
  return panel(page);
}
type Boot = { theme?: 'dark' | 'light'; scale?: number; width?: number; height?: number };
export async function start(page: Page, { width, height, ...options }: Boot = {}, targets?: Record<string, unknown>[]) {
  if (width && height) await page.setViewportSize({ width, height });
  await boot(page, options);
  if (targets) await seedTargets(page, targets);
  await openPandaOs(page);
}
type Seed = Record<string, unknown>;
export const seedTargets = (page: Page, targets: Seed[]) => page.evaluate(list => (window as any).__pandaosSeedTargets(list), targets);
export const connectSeed = (id: string, name: string, extra: Seed = {}): Seed =>
  ({ id, name, mode: 'connect', profile: 'headless', connectPandaCode: true, agentClis: ['codex'], ...extra });
export const serverSeed = (id: string, name: string, host: string, extra: Seed = {}): Seed => ({ id, name, mode: 'install-remote', profile: 'server', host,
  sshUser: 'root', sshPort: 22, installMethod: 'kexec', domain: 'boat.example.com', acmeEmail: 'ops@example.com', ...extra });
export const emitPresence = (page: Page, devices: [string, string, string, { current?: boolean; host?: boolean; fingerprint?: string }?][]) =>
  page.evaluate(list => {
    (window as any).__previewEmit('remote://presence', list.map(([id, name, platform, flags = { host: true }]) => ({
      id, name, platform, fingerprint: 'a1b2c3d4e5f60718', online: true, lastSeen: Date.now(), ...flags,
    })));
  }, devices);
export async function startFailingLoad(page: Page, targets?: Seed[]) {
  await page.addInitScript(() => { (window as any).__pandaosLoadError = 'The settings folder is read-only.'; });
  await boot(page);
  if (targets) await seedTargets(page, targets);
  await openPandaOs(page, { loaded: false });
}
export const allowUnvalidatedNames = (page: Page) => page.route('**/src/preview-pandaos.ts*', async route => {
  const response = await route.fetch(), source = await response.text();
  const body = source.replace(/name: validateName\(str\(input\.name\), mode\),/, 'name: str(input.name),');
  expect(body).not.toBe(source);
  await route.fulfill({ response, body });
});
/** `pandaos_save_target` waits for `window.__pandaosSaveGate` (set by `gateSaves`) before it answers: a slow save. */
export const holdSaves = (page: Page) => page.route('**/src/preview-pandaos.ts*', async route => {
  const response = await route.fetch(), source = await response.text();
  const body = source.replace(/case ["']pandaos_save_target["']:\s*return saveTarget\(args\.target\)(?: as T)?;/,
    "case 'pandaos_save_target': { const error = await window.__pandaosSaveGate; if (error) throw new Error(error); return saveTarget(args.target); }");
  expect(body).not.toBe(source);
  await route.fulfill({ response, body });
});
export async function gateSaves(page: Page) {
  await page.evaluate(() => { const w = window as any; w.__pandaosSaveGate = new Promise(done => { w.__pandaosOpenSaves = done; }); });
  return (error?: string) => page.evaluate(error => { const w = window as any; w.__pandaosOpenSaves(error); w.__pandaosSaveGate = undefined; }, error);
}
export async function signInFromHero(page: Page) {
  await hero(page).getByRole('button', { name: 'Sign in with GitHub' }).click();
  await expect(hero(page)).toContainText('Signed in as @octocat', { timeout: 10_000 });
}
export async function watchLive(page: Page) {
  await page.evaluate(() => {
    const region = document.querySelector('.pandaos [data-region="live"]')!;
    const w = window as any; w.__liveNews = [];
    new MutationObserver(() => { if (region.textContent) w.__liveNews.push(region.textContent); })
      .observe(region, { childList: true, characterData: true, subtree: true });
  });
  return () => page.evaluate(() => (window as any).__liveNews as string[]);
}
export async function watchText(page: Page, selector: string, includeName = false) {
  await page.evaluate(({ selector, includeName }) => {
    const w = window as any; w.__seenText = [];
    const log = () => {
      const node = document.querySelector(selector), text = node?.textContent?.trim() ?? '';
      const value = includeName ? JSON.stringify([text, node?.getAttribute('aria-label') ?? text]) : text;
      if (w.__seenText.at(-1) !== value) w.__seenText.push(value);
    };
    new MutationObserver(log).observe(document.querySelector('.pandaos')!, { childList: true, characterData: true, subtree: true, attributes: true });
  }, { selector, includeName });
  return () => page.evaluate(() => (window as any).__seenText as string[]);
}
export async function expectCopyLabel(page: Page, selector: string, idleText: string, idleName = idleText) {
  const button = page.locator(selector), seen = await watchText(page, selector, true);
  await expect(button).toHaveText(idleText);
  await expect(button).toHaveAccessibleName(idleName);
  await button.click();
  await expect.poll(seen).toContain(JSON.stringify(['Copied', idleName.replace(/^Copy/, 'Copied')]));
  await expect(button).toHaveText(idleText);
  await expect(button).toHaveAccessibleName(idleName);
}
export async function chooseMode(page: Page, mode: string) {
  await wizard(page).locator(`[data-mode="${mode}"]`).click();
  await expect(wizard(page).locator(`[data-mode="${mode}"]`)).toHaveAttribute('aria-checked', 'true');
}
export async function continueTo(page: Page, title: string) {
  await wizard(page).locator('.pandaos-actions [data-action="next"]').click();
  await expect(stageTitle(page)).toHaveText(title);
}
export async function fill(page: Page, selector: string, value: string) {
  const input = wizard(page).locator(selector);
  await input.fill(value);
  await input.blur();
}
export async function configureRemote(page: Page, to?: 'Walkthrough' | 'Launch agent') {
  await walkTo(page, 'install-remote', to ?? 'Configure', async () => {
    for (const [id, value] of [['device', 'srv-01'], ['ssh-host', '203.0.113.10'], ['domain', 'boat.example.com'], ['email', 'ops@example.com']])
      await fill(page, `#pandaos-${id}`, value);
  });
}
export async function openSavedWalkthrough(page: Page, id: string, name: string) {
  await card(page, id).getByRole('button', { name: `Open in wizard: ${name}` }).click();
  await wizard(page).locator('.pandaos-step[data-step="2"]').click();
  await expect(stageTitle(page)).toHaveText('Walkthrough');
}
export async function expectLaunchThenReview(page: Page) {
  await expect(wizard(page).locator('.pandaos-summary')).toContainText('root@203.0.113.10:22');
  await openPrompt(page);
  await expect(wizard(page).locator('[data-launch-mode="ask"]')).toHaveAttribute('aria-pressed', 'true');
  await wizard(page).getByRole('button', { name: 'Review in chat' }).click();
  await expect(dialog(page)).toBeHidden();
  const prompt = page.locator('#prompt');
  await expect(prompt).toHaveValue(PINNED_RUNBOOK);
  await expect(prompt).not.toHaveValue(/\/main\/|pandaos\/v0\.2\.0\//);
  await expect(prompt).toHaveValue(/^7\. Network lockout: /m);
  await expect(prompt).toHaveValue(/- SSH target: root@203\.0\.113\.10 \(port 22\)/);
}
export const previewCall = (page: Page, command: string, args: Record<string, unknown>) => page.evaluate(async ({ command, args }) => {
  const preview = '/src/preview.ts';
  return (await import(preview)).invoke(command, args);
}, { command, args });
export async function pickLaunch(page: Page, harness: string, mode: string) {
  await wizard(page).locator(`[data-harness="${harness}"]`).click();
  await wizard(page).locator(`[data-launch-mode="${mode}"]`).click();
}
export const launchQuestion = (name: string, kind: 'connect' | 'boat' | 'full') => ({
  connect: `Runs sudo commands on the box; ${name} may run commands without prompting.`,
  boat: `Installs the boat CLI on this computer; ${name} may run commands without prompting.`,
  full: `Full access skips approval prompts while ${name} runs system commands.`,
})[kind];
export async function expectLaunchGate(page: Page, question: string, news: () => Promise<string[]>) {
  const group = wizard(page).getByRole('group', { name: question, exact: true });
  await expect(group).toBeVisible();
  await expect(group).toHaveAttribute('aria-labelledby', 'pandaos-launch-confirm-q');
  await expect(wizard(page).locator('.pandaos-launch-footer[data-confirming] #pandaos-launch-confirm-q')).toHaveText(question);
  await expect(group.getByRole('button')).toHaveText(['Cancel', 'Review in chat', 'Start anyway']);
  await expect(group.getByRole('button', { name: 'Cancel' })).toBeFocused();
  await expect.poll(async () => (await news()).join(' | ')).toContain(question);
  await expect(wizard(page).locator('.pandaos-launch-main [data-action="launch"]')).toBeHidden();
  expect([...await calls(page, 'chat_create'), ...await calls(page, 'send_message')]).toEqual([]);
  return group;
}
export const slotEm = (page: Page, key: string) => errorFor(page, key).evaluate(node =>
  Number((node.getBoundingClientRect().height / parseFloat(getComputedStyle(node).fontSize)).toFixed(2)));
export async function connectBoat(page: Page, host: string, path = '/api/v1') {
  await walkTo(page, 'boat-server', 'Configure', () => fill(page, '#pandaos-boat-url', `https://${host}${path}`));
  await wizard(page).locator('#pandaos-boat-key').fill(BOAT_KEY);
  await wizard(page).getByRole('button', { name: 'Connect boat server' }).click();
  await expect(wizard(page).getByText('boat is connected')).toBeVisible();
  await expect(hero(page)).toContainText(`boat server · Connected to ${host}`);
}
export async function connectThenRetarget(page: Page, url: string, connectedHost = 'boat.dev', connectedPath = '/api/v1') {
  await connectBoat(page, connectedHost, connectedPath);
  await hero(page).getByRole('button', { name: 'New setup wizard' }).click();
  await hero(page).getByRole('button', { name: 'Start fresh' }).click();
  await chooseMode(page, 'boat-server');
  await continueTo(page, 'Configure');
  await fill(page, '#pandaos-boat-url', url);
  await wizard(page).locator('#pandaos-boat-key').fill(BOAT_KEY);
}
/** Remove and Start anyway ignore a pointer click until their question has been open 500ms (a double-click guard). */
export const CONFIRM_ARM_MS = 500;
export async function clickWhenArmed(button: Locator, done: () => Promise<unknown>) {
  await expect(async () => {
    if (await button.isVisible()) await button.click({ timeout: 1_000 });
    await done();
  }).toPass({ intervals: [100], timeout: CONFIRM_ARM_MS * 10 });
}
export async function expectArmingIgnoresClick(page: Page, button: Locator, stillOpen: () => Promise<unknown>) {
  await expect(button).toHaveAttribute('aria-disabled', 'true');
  await expect(button).toHaveClass(/\bis-arming\b/);
  await button.click({ force: true });
  await settle(page, 2);
  await stillOpen();
  await expect(button).not.toHaveAttribute('aria-disabled', 'true', { timeout: CONFIRM_ARM_MS * 4 });
  await expect(button).not.toHaveClass(/\bis-arming\b/);
}
export const settle = (page: Page, frames = 8) => page.evaluate(count => new Promise<void>(done => {
  const tick = (left: number) => left > 0 ? requestAnimationFrame(() => tick(left - 1)) : done();
  tick(count);
}), frames);
export const notice = (scope: Locator, text: string | RegExp) => scope.locator('[data-notice]', { hasText: text });
export const liveLayer = (scope: Locator, cls: string) => scope.locator(`.${cls}.pandaos-layer:not([inert]):not([aria-hidden="true"])`);
export const XSS_NAME = 'foo" onclick="alert(1)';
export const XSS_TAG = '<img src=x onerror="window.__pandaosXss=1">';
export async function expectNoInjection(page: Page) {
  const found = await panel(page).locator('.pandaos').evaluate(root => ({
    handlers: [...root.querySelectorAll('*')].filter(el => [...el.attributes].some(attr => /^on/i.test(attr.name))).length,
    images: root.querySelectorAll('img').length, scripts: root.querySelectorAll('script').length, xss: Boolean((window as any).__pandaosXss),
  }));
  expect(found).toEqual({ handlers: 0, images: 0, scripts: 0, xss: false });
}
export const safetyGateCount = (page: Page) => page.locator('.pandaos-wizard details.pandaos-prompt pre code').evaluate(code => {
  const text = code.textContent ?? '', after = text.slice(text.indexOf('Hard safety gates'));
  return after.split('\n\n')[0].split('\n').filter(line => /^\d+\. /.test(line)).length;
});
export const GREETER_NOTE = 'Desktop greeter: --sudo-nopasswd (without --password-hash) leaves the local password unset on remote installs, '
  + 'so set one over SSH (sudo passwd panda) or set pandaos.desktop.autologinUser in extra.nix before signing in at the console.';
export const POSIX_HEALTHZ = ['url=https://api.boat.example.com/healthz', '--resolve "$host:$port:$ips"',
  "curl -q -sS --noproxy '*' --proto '=https' --tlsv1.2 --max-redirs 0 --globoff", '"$url" </dev/null) &&', '[ "$code" = 200 ] && echo OK'];
export const CURL = "curl -q --proto '=https' --tlsv1.2 --proto-redir '=https'", USB_ISO = 'pandaos-v0.2.0-headless-x86_64-linux.iso';
export const os = (page: Page, label: string) => wizard(page).locator('[data-seg="os"]', { hasText: label });
export const promptCode = (page: Page) => wizard(page).locator('details.pandaos-prompt pre code');
export async function openPrompt(page: Page) {
  await wizard(page).locator('details.pandaos-prompt summary').click();
  await expect(wizard(page).locator('details.pandaos-prompt')).toHaveAttribute('open', '');
}
export async function walkTo(page: Page, mode: string, to: 'Configure' | 'Walkthrough' | 'Launch agent', configure?: () => Promise<void>) {
  await chooseMode(page, mode);
  await continueTo(page, 'Configure');
  await configure?.();
  if (to !== 'Configure') await continueTo(page, 'Walkthrough');
  if (to === 'Launch agent') await continueTo(page, 'Launch agent');
}
export async function startWizard(...setup: Parameters<typeof walkTo>) {
  await start(setup[0]);
  await walkTo(...setup);
}
/** Freeze Date.now so slow CI frames cannot stretch clicks past the double-click window. */
export const quickClicks = (page: Page, selectors: string[]) => wizard(page).evaluate(async (_root, list) => {
  const realNow = Date.now, frozen = realNow();
  Date.now = () => frozen;
  try {
    for (const selector of list) {
      const el = document.querySelector<HTMLElement>(`.pandaos ${selector}`);
      if (!el) throw new Error(`missing ${selector}`);
      el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, detail: 1 }));
      await new Promise(resolve => requestAnimationFrame(() => resolve(undefined)));
    }
  } finally { Date.now = realNow; }
}, selectors);
const reEscape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
export const cardDiscard = (scope: Locator, kind: 'open' | 'launch', name: string) =>
  scope.getByRole('group', { name: new RegExp(`^Discard unsaved changes to .+ and ${kind} ${reEscape(name)}( \\(.+\\))?\\?$`) });
export async function expectSingleDiscardQuestion(box: Locator) {
  const layer = liveLayer(box, 'pandaos-card-confirm');
  await expect(layer).toHaveAttribute('aria-labelledby', 'pandaos-discard-question');
  await expect(layer.locator('.pandaos-target-note.pandaos-confirm-q#pandaos-discard-question')).toHaveText(/^Discard unsaved changes to .+ and (open|launch) .+\?$/);
  await expect(layer.locator('.pandaos-confirm-q')).toHaveCount(1);
  await expect(box.getByText('Discard unsaved changes?', { exact: true })).toHaveCount(0);
  expect(await box.evaluate(() => document.querySelectorAll('[id="pandaos-discard-question"]').length), 'one #pandaos-discard-question').toBe(1);
}
export const SSH_ERRORS: [string, string, string, string, string, string][] = [
  ['bad_host.example', '9lives', '0', 'Use a host name or an IP address.', 'Use a Unix user like root.', 'Use 1–65535.'],
  ["box'1;rm-rf.example.com", 'root user;', '70000', 'No spaces, quotes or shell symbols.', 'No spaces, quotes or shell symbols.', 'Use 1–65535.'],
];
export const sshErrorLines = (page: Page) => wizard(page).locator('.pandaos-ssh-grid .pandaos-field-error').evaluateAll(nodes => nodes.map(node => `${node.id || node.getAttribute('data-error-for')} `
  + `"${node.textContent}" ${node.getBoundingClientRect().width.toFixed(1)}px wide: ${(node.getBoundingClientRect().height / parseFloat(getComputedStyle(node).lineHeight)).toFixed(2)} lines`));
/** Scrolls phase heading `index` to the top as a user scroll would (then 1px more), never through a pill. */
export const scrollToPhase = (page: Page, index: number) => wizard(page).locator(`h5#pandaos-phase-${index}`).evaluate(node => {
  node.scrollIntoView({ block: 'start' });
  let scroller: HTMLElement = document.scrollingElement as HTMLElement;
  for (let at = node.parentElement; at; at = at.parentElement) {
    if (/(auto|scroll)/.test(getComputedStyle(at).overflowY) && at.scrollHeight > at.clientHeight) { scroller = at; break; }
  }
  scroller.scrollBy(0, 1);
});
/** open_external_url is recorded in `window.__openUrls` and fails while `__openUrlFail` is set (no browser available). */
export const recordOpenUrls = (page: Page) => page.route('**/src/preview.ts*', async route => {
  const response = await route.fetch(), source = await response.text();
  const body = source.replace(/switch\s*\(command\)\s*\{/, "if (command === 'open_external_url') { (window.__openUrls ??= []).push(args.url); if (window.__openUrlFail) throw new Error('No browser'); }\n      switch (command) {");
  await route.fulfill({ response, body });
});
export async function expectPsHttpsGet(code: Locator) {
  await expect(code).toContainText('try { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 -bor [Net.SecurityProtocolType]::Tls13 } '
    + 'catch { [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 }');
  for (const text of ['$get = { param($u, $o)', '$h.AllowAutoRedirect = $false', "if ($uri.Scheme -ne 'https') { throw \"Refusing non-HTTPS URL: $uri\" }"]) await expect(code).toContainText(text);
  await expect(code).toContainText('& $get ');
  await expect(code).not.toContainText('Invoke-WebRequest');
}
export async function expectAttestedDd(page: Page, gates: string[]) {
  const flash = guideStep(page, 'flash');
  const attest = `gh attestation verify "$stage/verified.iso" --repo AICodeKing/pandaos --signer-workflow 'aicodeking/pandaos/.github/workflows/release.yml' --source-ref 'refs/tags/v0.2.0' --source-digest ${V0_2_0_SHA}`;
  const chain = ['disk=/dev/disk/by-id/usb-REPLACE_ME', 'identity=$(disk_identity)', 'cp -- "$iso" "$stage/verified.iso"', attest, ...gates].map(reEscape).join('[\\s\\S]*');
  await expect(guideCode(page, 'flash')).toContainText(new RegExp(chain));
  await expect(flash).toContainText('attests a private staged ISO copy, then verifies a root-owned copy and uses open file descriptors for the ISO and USB disk. It checks the original disk identity again and requires zero mounted volumes before writing.');
}
export async function expectPosixBoatAccount(code: Locator, endpoint: string, action: 'login' | 'verify') {
  await containsAll(code, [
    'unset key BOAT_API_KEY BOAT_API_URL BOAT_URL',
    'dir="$HOME/.config/boat/servers"',
    "curl -q -s --noproxy '*' --proto '=https' --tlsv1.2 --max-redirs 0",
    `url=${endpoint}`, '--resolve "$host:$port:$ips"', '-K - "$url"',
    '[ "$code" = 200 ] || { echo "Expected HTTP 200 from the authenticated /v1/me with zero redirects;',
  ]);
  if (action === 'login') await expect(code).toContainText(/NR != 1[\s\S]*\[ "\$code" = 200 \][\s\S]*chmod 600 "\$tmp"[\s\S]*mv -f "\$tmp" "\$config"/);
  else await containsAll(code, ['BOAT_JSON_PREFIX=', `' "$config" 2>/dev/null)`, 'Verified Boat account at %s (HTTP 200).']);
}
export const mockPandaOs = (page: Page, command: string, injected: string, module = 'preview-pandaos') => page.route(`**/src/${module}.ts*`, async route => {
  const response = await route.fetch(), source = await response.text();
  const label = new RegExp(`case ["']${command}["']:|if \\(command === ["']${command}["']\\) \\{`);
  const body = source.replace(label, match => `${match} ${injected}`);
  expect(body).not.toBe(source);
  await route.fulfill({ response, body });
});
export async function containsAll(scope: Locator, texts: (string | RegExp)[]) {
  for (const text of texts) await expect(scope).toContainText(text);
}
export async function expectPill(page: Page, tone: string, text: string) {
  await expect(pill(page)).toHaveAttribute('data-tone', tone);
  await expect(pill(page)).toContainText(text);
}
/** `field` holds focus, is aria-invalid and described by `error`, which reads `text` (a field-tied error, never a banner). */
export async function expectFieldError(field: Locator, error: Locator, text: string | RegExp) {
  await expect(field).toBeFocused();
  await expect(field).toHaveAttribute('aria-invalid', 'true');
  await expect(field).toHaveAttribute('aria-describedby', new RegExp(`\\b${await error.getAttribute('id')}\\b`));
  await expect(error).toHaveText(text);
}
export async function expectRemoteValidation(page: Page) {
  const hostInput = wizard(page).locator('#pandaos-ssh-host');
  await hostInput.pressSequentially('box;');
  await expect(errorFor(page, 'sshHost')).toHaveText('');
  await expect(hostInput).toHaveAttribute('aria-invalid', 'false');
  await hostInput.blur();
  await expect(errorFor(page, 'sshHost')).toHaveText('No spaces, quotes or shell symbols.');
  // A port with a stray letter is never read as 22: it stays as typed and shows the port error.
  await fill(page, '#pandaos-ssh-port', '22a');
  await expect(wizard(page).locator('#pandaos-ssh-port')).toHaveValue('22a');
  await expect(errorFor(page, 'sshPort')).toHaveText('Use 1–65535.');
  await expect(wizard(page).locator('#pandaos-ssh-port')).toHaveAttribute('aria-invalid', 'true');
  await fill(page, '#pandaos-ssh-port', '22');
  await expect(errorFor(page, 'sshPort')).toHaveText('');
  await fill(page, '#pandaos-ssh-host', '-oProxyCommand=x');
  await expect(errorFor(page, 'sshHost')).toHaveText('The host can’t start with “-”.');
  for (const domain of ['localhost', 'Boat.Example.com']) {
    await fill(page, '#pandaos-domain', domain);
    await expect(errorFor(page, 'domain')).toHaveText('Use lowercase letters, digits, dots and dashes (for example boat.example.com).');
  }
  await fill(page, '#pandaos-email', 'ops.example.com');
  await expect(errorFor(page, 'acmeEmail')).toHaveText('Enter an email like ops@example.com (lowercase domain).');
  await wizard(page).locator('.pandaos-actions [data-action="next"]').click();
  const error = wizard(page).locator('.pandaos-wizard-footer + .pandaos-wizard-error').getByRole('alert');
  await expect(error).toHaveText('Fix the highlighted fields to continue.');
  await expect(stageTitle(page)).toHaveText('Configure');
  await wizard(page).getByRole('button', { name: 'Test SSH reachability' }).click();
  await expect(hostInput).toBeFocused();
  expect(await pandaosCalls(page, 'pandaos_probe_ssh')).toHaveLength(0);
}
export async function expectSshProbeTones(page: Page) {
  const probe = wizard(page).getByRole('button', { name: 'Test SSH reachability' });
  const port = wizard(page).locator('#pandaos-ssh-port'), host = wizard(page).locator('#pandaos-ssh-host');
  await probe.click();
  await expectPill(page, 'success', 'SSH-2.0-OpenSSH_9.9');
  await port.fill('80');
  await expect(port).toBeFocused();
  expect(await pill(page).count()).toBe(0);
  await probe.click();
  await expectPill(page, 'warn', 'not with an SSH greeting');
  await host.fill('unreachable.test');
  await expect(host).toBeFocused();
  expect(await pill(page).count()).toBe(0);
  await port.fill('22');
  await probe.click();
  await expectPill(page, 'danger', 'unreachable.test:22 did not answer within 3 seconds');
  expect(await pandaosCalls(page, 'pandaos_probe_ssh')).toEqual([{ host: '203.0.113.10', port: 22 }, { host: '203.0.113.10', port: 80 }, { host: 'unreachable.test', port: 22 }]);
  await port.fill('2222');
  await probe.click();
  await expect(probe).toHaveAttribute('aria-busy', 'true');
  await page.waitForFunction(() => typeof (window as any).__releaseOldSsh === 'function');
  await port.fill('22');
  expect(await pill(page).count()).toBe(0);
  await probe.click();
  await expectPill(page, 'danger', 'unreachable.test:22 did not answer within 3 seconds');
  await page.evaluate(() => (window as any).__releaseOldSsh({
    reachable: true, latencyMs: 12, banner: 'stale SSH response', sshInstalled: true, error: null,
  }));
  await page.waitForFunction(() => (window as any).__oldSshDelivered === true);
  await expectPill(page, 'danger', 'unreachable.test:22 did not answer within 3 seconds');
}
export async function expectBoatFieldErrors(page: Page, url: Locator, key: Locator) {
  await wizard(page).getByRole('button', { name: 'Connect boat server' }).click();
  await expectFieldError(key, wizard(page).locator('#pandaos-boat-key-error'), 'Paste the API key first.');
  await expect(wizard(page).getByRole('alert')).toHaveCount(0);
  await key.fill(BOAT_KEY);
  await expect(key).toHaveAttribute('aria-invalid', 'false');
  await expect(wizard(page).locator('#pandaos-boat-key-error')).toHaveText('');
  // Plain http passes /healthz on localhost but never connects: the error sits under the URL field.
  await fill(page, '#pandaos-boat-url', 'http://localhost:8080/api/v1');
  await expect(errorFor(page, 'boatApiUrl')).toHaveText('');
  await wizard(page).getByRole('button', { name: 'Connect boat server' }).click();
  await expectFieldError(url, wizard(page).locator('#pandaos-boat-url-error'), 'Check /healthz works on localhost, but connecting boat in PandaCode requires an https:// URL.');
  expect(await calls(page, 'cloud_connect')).toHaveLength(0);
  await fill(page, '#pandaos-boat-url', 'http://api.boat.example.com/api/v1');
  await expect(errorFor(page, 'boatApiUrl')).toHaveText('Use https:// (plain http only for localhost).');
  await fill(page, '#pandaos-boat-url', 'https://api.boat.example.com/api/v1');
  await expect(url).toHaveAttribute('aria-invalid', 'false');
  await expect(key).toHaveValue(BOAT_KEY);
}
export async function expectPosixBoatCli(page: Page, cli: Locator, release: string) {
  await expect(cli).toContainText('command -v gh >/dev/null || { echo "Install GitHub CLI (gh) first to verify boat." >&2; false; }');
  await expect(cli).toContainText(`tmp="$(mktemp -d)"\n  trap 'rm -rf "$tmp"' EXIT\n  ${CURL} -fsSL -o "$tmp/$asset" "${release}/$asset"`);
  await expect(cli).toContainText(`${CURL} -fsSL -o "$tmp/boat_SHA256SUMS" "${release}/boat_SHA256SUMS"`);
  await expect(cli).toContainText('grep " $asset\\$" boat_SHA256SUMS | if command -v sha256sum >/dev/null; then sha256sum -c -; else shasum -a 256 -c; fi');
  await expect(cli).toContainText(`gh attestation verify "$tmp/$asset" --repo AICodeKing/pandaos --signer-workflow 'aicodeking/pandaos/.github/workflows/release.yml' --source-ref 'refs/tags/v0.2.0' --source-digest ${V0_2_0_SHA}`);
  // One command per line: under `set -e` a failure inside an `&&` list would not stop the script before the echo.
  await expect(cli).toContainText('mkdir -p "$HOME/.local/bin"\n  chmod 0755 "$tmp/$asset"\n  mv -f "$tmp/$asset" "$HOME/.local/bin/boat"\n  echo "boat installed to $HOME/.local/bin/boat"');
  await expect(cli).not.toContainText('" && chmod');
  for (const gone of ['install.sh', 'BOAT_INSTALL_DIR', 'raw.githubusercontent.com']) await expect(cli).not.toContainText(gone);
  await expect(cli).not.toContainText('$(command -v boat)');
  await expect(guideStep(page, 'boat-cli')).toContainText('runs gh attestation verify on it, and only then installs it to ~/.local/bin/boat.');
  for (const [id, kind] of [['guest-images', 'slim for headless VMs'], ['guest-images-full', 'full for browser-desktop VMs']]) {
    const step = guideStep(page, id);
    await expect(step.locator('.pandaos-guide-title strong')).toHaveText(`Choose ${kind}`);
    await containsAll(step, ['slim for headless VMs or full for browser-desktop VMs (about 5 GB)',
      'Importing full into the default ID replaces slim.', '--id ubuntu-24.04-full']);
  }
  const images = guideCode(page, 'guest-images');
  // A set -eu subshell in a temp dir: every file must have its own SUMS line (never --ignore-missing), all three attest.
  await containsAll(images, [`(\n  set -eu\n  command -v gh >/dev/null ||`, `${CURL} -fLO "$base/boat-guest-vmlinux"`,
    'grep -q " $f\\$" boat_guest_SHA256SUMS || { echo "$f is not listed in boat_guest_SHA256SUMS" >&2; false; }',
    '  for f in boat_guest_SHA256SUMS boat-guest-vmlinux boat-guest-rootfs-slim.ext4.zst; do\n    gh attestation verify "$f" --repo AICodeKing/pandaos',
    'sudo boat-admin images import boat-guest-vmlinux boat-guest-rootfs-slim.ext4.zst\n  sudo boat-admin images list\n)']);
  await expect(images).not.toContainText('--ignore-missing');
}
export async function expectWindowsBoatCli(cli: Locator, release: string) {
  await expectPsHttpsGet(cli);
  await containsAll(cli, [`& $get "${release}/$asset" $file\n    & $get '${release}/boat_SHA256SUMS' $sums`,
    'if ($actual -ne $expected) { throw "SHA-256 mismatch for $asset (expected $expected, got $actual)" }',
    `gh attestation verify $file --repo AICodeKing/pandaos --signer-workflow 'aicodeking/pandaos/.github/workflows/release.yml' --source-ref 'refs/tags/v0.2.0' --source-digest ${V0_2_0_SHA}; if ($LASTEXITCODE -ne 0) { throw 'boat attestation failed' }`,
    "$dir = Join-Path $env:LOCALAPPDATA 'boat\\bin'", "Move-Item -Force $file (Join-Path $dir 'boat.exe')",
    '} finally { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmp }']);
  for (const gone of ['install.ps1', 'BOAT_INSTALL_DIR', 'ExecutionPolicy Bypass']) await expect(cli).not.toContainText(gone);
}
export async function discardAndOpenWorkbench(page: Page, box: Locator) {
  await box.getByRole('button', { name: 'Open in wizard: workbench' }).click();
  await expect(box).toHaveAttribute('data-confirming', 'discard');
  await expect(cardDiscard(box, 'open', 'workbench')).toBeVisible();
  await expectSingleDiscardQuestion(box);
  await expect(hero(page).locator('[data-region-confirm="discard"]')).toHaveCount(0);
  await box.getByRole('button', { name: 'Discard & open' }).click();
  await expect(box).not.toHaveAttribute('data-confirming', /.*/);
  await expect(wizard(page).locator('#pandaos-device')).toHaveValue('workbench');
}
export async function heroStartFreshGuard(page: Page, box: Locator) {
  await box.getByRole('button', { name: 'Open in wizard: workbench' }).click();
  await fill(page, '#pandaos-device', 'workbench-2');
  await expect(hero(page).getByRole('button', { name: 'Edit configuration' })).toBeVisible();
  await hero(page).getByRole('button', { name: 'Start a new setup' }).click();
  await expect(hero(page).locator('[data-region-confirm="discard"]')).toContainText('Discard unsaved changes to workbench-2 and start a new setup?');
  await expect(hero(page).getByRole('button', { name: 'Keep editing' })).toBeFocused();
  await hero(page).getByRole('button', { name: 'Keep editing' }).click();
  await expect(hero(page).locator('[data-region-confirm="discard"]')).toHaveCount(0);
  await expect(wizard(page).locator('#pandaos-device')).toHaveValue('workbench-2');
  await hero(page).getByRole('button', { name: 'Start a new setup' }).click();
  await hero(page).getByRole('button', { name: 'Start fresh' }).click();
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await expect(wizard(page).locator('[data-mode][aria-checked="true"]')).toHaveCount(0);
  expect(await pandaosCalls(page, 'pandaos_save_target')).toHaveLength(0);
}
export async function keepEditingOnCard(page: Page, box: Locator, confirm: Locator, action: string, label: string, confirmText: string) {
  await box.getByRole('button', { name: label }).click();
  await expect(confirm).toHaveAccessibleName(`Discard unsaved changes to workbench-unsaved and ${action} workbench?`);
  await expectSingleDiscardQuestion(box);
  await expect(confirm.getByRole('button', { name: confirmText })).toBeVisible();
  await expect(confirm.getByRole('button', { name: 'Keep editing' })).toBeFocused();
  await confirm.getByRole('button', { name: 'Keep editing' }).click();
  await expect(confirm).toHaveCount(0);
  await expect(wizard(page).locator('#pandaos-device')).toHaveValue('workbench-unsaved');
  expect(await activeFocusKey(page)).toBe(`${action}-target-seed-1`);
}
export async function hostileDevice(page: Page, first: Locator) {
  await signInFromHero(page);
  await emitPresence(page, [['dev-evil', XSS_NAME, `PandaOS ${XSS_TAG}`]]);
  const device = fleet(page).locator('.pandaos-device[data-device="dev-evil"]');
  await expect(device.locator('strong')).toHaveText(XSS_NAME);
  await expect(device.getByRole('button', { name: `Manage in Remote access: ${XSS_NAME}`, exact: true })).toBeVisible();
  await expect(first.locator('.pandaos-status')).toHaveText('Online');
}
export async function openWorkbenchDetected(page: Page, box: Locator) {
  await box.getByRole('button', { name: 'Open in wizard: workbench' }).click();
  await expect(stageTitle(page)).toHaveText('Configure');
  await expect(wizard(page).locator('#pandaos-device')).toHaveValue('workbench');
  await expect(wizard(page).locator('[data-cli="codex"]')).toHaveAttribute('aria-pressed', 'true');
  await continueTo(page, 'Walkthrough');
  await expectBoxConnectSteps(page, true, ['local-connect']);
  await expect(guideStep(page, 'panda-connect').locator('code')).toHaveText('sudo panda-connect sign-in --device-name workbench');
  await expect(guideStep(page, 'agent-clis').locator('.pandaos-check')).toBeChecked();
  await expect(guideStep(page, 'agent-sign-in').locator('.pandaos-detected')).toHaveCount(0);
}
async function expectBoxConnectSteps(page: Page, confirmed: boolean, extra: string[] = []) {
  for (const id of ['panda-connect', 'panda-connect-verify', ...extra]) {
    const step = guideStep(page, id), check = step.getByRole('checkbox');
    await expect(check).toBeChecked({ checked: confirmed });
    await expect(check).toHaveJSProperty('disabled', confirmed);
    await expect(step.locator('.pandaos-detected')).toHaveText(confirmed ? ['Detected'] : []);
  }
}
export async function expectDeviceBinding(page: Page, mode: string) {
  const many = mode === 'connect';
  await start(page, { width: 540, height: 900, scale: many ? 1.6 : 1 });
  await signInFromHero(page);
  const id = 'box-selected-' + 'abcd0123'.repeat(12), fingerprint = 'ab12cd34'.repeat(16);
  const devices: Parameters<typeof emitPresence>[1] = [[id, 'pandaos', 'Linux', { host: true, fingerprint }]];
  if (many) devices.unshift(...Array.from({ length: 7 }, (_, index): (typeof devices)[number] => ['box-' + index, 'pandaos', 'Linux']));
  await emitPresence(page, devices);
  await expect(fleet(page).locator('.pandaos-device')).toHaveCount(devices.length);
  await walkTo(page, mode, 'Walkthrough', mode === 'install-remote' ? async () => {
    await fill(page, '#pandaos-ssh-host', '203.0.113.10');
    await fill(page, '#pandaos-domain', 'boat.example.com');
  } : undefined);
  const bindings = wizard(page).locator('[data-action="bind-device"]');
  const lastSaved = async () => (await pandaosCalls(page, 'pandaos_save_target')).at(-1)?.target;
  await expect(bindings).toHaveCount(devices.length);
  const row = wizard(page).getByRole('list', { name: 'Matching boxes' }).locator('li').filter({ hasText: id });
  await expect(row.locator('code')).toHaveText([id, fingerprint]);
  for (const code of await row.locator('code').all()) {
    await expect(code).toHaveCSS('overflow-wrap', 'anywhere');
    const style = await code.evaluate(el => {
      const css = getComputedStyle(el), range = document.createRange();
      range.selectNodeContents(el);
      return { nowrap: css.whiteSpace, clamp: css.webkitLineClamp, lines: range.getClientRects().length };
    });
    expect(style).toMatchObject({ nowrap: 'normal', clamp: expect.not.stringMatching(/^\d+$/) });
    expect(style.lines).toBeGreaterThan(1);
  }
  await expect(wizard(page).getByText('Run this on the box to compare the full device ID before confirming.')).toBeVisible();
  const command = wizard(page).locator('small > code.pandaos-device-id:not(.pandaos-device-chooser *)');
  await expect(command).toHaveText(`sudo awk -F'"' '$2 == "deviceId" { print $4; exit }' /var/lib/agent/.local/share/ai.pandacode.desktop/remote.json`);
  await expectBoxConnectSteps(page, false);
  expect((await lastSaved())?.remoteDeviceId).toBe('');
  const selected = bindings.and(wizard(page).getByRole('button', { name: 'Confirm this box, pandaos, device ' + id, exact: true }));
  if (many) await expect(bindings.last()).toHaveAttribute('data-device-id', id);
  await selected.click();
  await expectBoxConnectSteps(page, true);
  await expect(bindings).toHaveCount(0);
  if (many) {
    const copy = guideStep(page, 'panda-connect-verify').locator('[data-copy]');
    await expect(copy).toBeFocused();
    expect(await copy.evaluate(el => {
      const box = el.getBoundingClientRect(), pane = el.closest('.settings-content')!.getBoundingClientRect();
      const rail = el.closest('.pandaos-stage')!.querySelector('.pandaos-guide-bar')!.getBoundingClientRect();
      return { above: Math.max(0, Math.max(pane.top, rail.bottom) - box.top), below: Math.max(0, box.bottom - pane.bottom) };
    }), 'focus clipped by the sticky phase rail or Settings pane').toEqual({ above: 0, below: 0 });
  }
  expect((await lastSaved())?.remoteDeviceId).toBe(id);
  await wizard(page).locator('[data-step="1"]').click();
  await fill(page, '#pandaos-device', 'renamed-box');
  await continueTo(page, 'Walkthrough');
  await expectBoxConnectSteps(page, false);
  expect(await lastSaved()).toMatchObject({ name: 'renamed-box', remoteDeviceId: '' });
}
export async function removeWorkbench(page: Page, box: Locator) {
  await box.getByRole('button', { name: 'Remove workbench' }).click();
  await expect(box).toHaveAttribute('data-confirming', 'remove');
  await expect(box).toContainText('Remove workbench?');
  await expect(box.getByRole('button', { name: 'Cancel' })).toBeFocused();
  await box.getByRole('button', { name: 'Cancel' }).click();
  await expect(box.getByRole('button', { name: 'Remove workbench' })).toBeFocused();
  expect(await pandaosCalls(page, 'pandaos_delete_target')).toHaveLength(0);
  await box.getByRole('button', { name: 'Remove workbench' }).click();
  await clickWhenArmed(box.getByRole('button', { name: 'Remove setup' }), () => expect(fleet(page).locator('.pandaos-target')).toHaveCount(0, { timeout: 2_000 }));
  await expect(fleet(page)).toContainText('No saved setups yet.');
  expect(await pandaosCalls(page, 'pandaos_delete_target')).toEqual([{ id: 'seed-1' }]);
}
export async function keyboardRemovesAtOnce(page: Page, deletes: () => Promise<any[]>) {
  const other = card(page, 'dflt-2');
  await other.getByRole('button', { name: 'Remove pandaos-2', exact: true }).focus();
  await page.keyboard.press('Enter');
  await expect(other.getByRole('button', { name: 'Cancel' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(other).not.toHaveAttribute('data-confirming', /.*/);
  expect(await activeFocusKey(page)).toBe('remove-dflt-2');
  await page.keyboard.press('Enter');
  await other.getByRole('button', { name: 'Remove setup' }).focus();
  await page.keyboard.press('Enter');
  await expect(other).toHaveCount(0);
  expect(await deletes()).toEqual([{ id: 'dflt-1' }, { id: 'dflt-2' }]);
}
export async function ownCardReloads(page: Page, a: Locator, question: (box: Locator) => Locator) {
  await fill(page, '#pandaos-domain', 'boat2.example.com');
  for (const [label, text] of [['Open in wizard: srv-01', 'reload it?'], ['Launch agent: srv-01', 'launch its saved copy?']]) {
    await a.getByRole('button', { name: label }).click();
    await expect(question(a)).toHaveText(`Discard unsaved changes to srv-01 and ${text}`);
    await a.getByRole('button', { name: 'Keep editing' }).click();
  }
}
export async function expectProbeInvalidation(page: Page) {
  await mockPandaOs(page, 'pandaos_probe_boat', `
    if (args.apiUrl.includes('/slow/')) {
      const result = await new Promise(resolve => { window.__finishOldProbe = resolve; });
      requestAnimationFrame(() => { window.__oldProbeDelivered = true; });
      return result;
    }
  `);
  await start(page);
  await walkTo(page, 'boat-server', 'Configure');
  const url = wizard(page).locator('#pandaos-boat-url');
  const probe = wizard(page).getByRole('button', { name: 'Check /healthz' });
  await url.fill('https://boat.example.com/api/v1');
  await probe.click();
  await expect(pill(page)).toHaveText(/HTTP 200/);
  await url.selectText();
  await page.keyboard.insertText('https://u');
  await expect(url).toHaveValue('https://u');
  await expect(pill(page)).toHaveCount(0);
  await url.fill('https://unreachable.test/api/v1');
  await expect(pill(page)).toHaveCount(0);
  await url.press('Tab');
  await expect(pill(page)).toHaveCount(0);
  await url.fill('https://boat.example.com/slow/api/v1');
  await probe.click();
  await expect(pill(page)).toHaveText(/Checking/);
  await url.fill('https://unreachable.test/api/v1');
  await url.press('Tab');
  await probe.click();
  await expect(pill(page)).toHaveText(/Could not reach/);
  await page.evaluate(() => (window as any).__finishOldProbe({
    reachable: true, statusCode: 200, latencyMs: 42, error: null, healthUrl: 'https://boat.example.com/slow/healthz',
  }));
  await page.waitForFunction(() => (window as any).__oldProbeDelivered === true);
  await expect(pill(page)).toHaveText(/Could not reach/);
}
export async function expectRemoteEndpointAlignment(page: Page) {
  await start(page);
  await configureRemote(page, 'Walkthrough');
  const step = guideStep(page, 'boat-connect');
  const url = step.locator('#pandaos-boat-url-inline');
  const key = step.locator('#pandaos-boat-key');
  const connect = step.getByRole('button', { name: 'Connect boat server' });
  const check = step.locator('.pandaos-check');
  const expected = 'https://api.boat.example.com/api/v1';
  const other = 'https://api.boat.example.com/team-b/api/v1';
  await expect(url).toHaveValue(expected);
  await url.fill(other);
  await key.fill(BOAT_KEY);
  await connect.click();
  await expect(step.getByText('Connected to a different endpoint')).toBeVisible();
  await expect(step).toContainText(`(${other}) — this setup expects ${expected}`);
  await expect(step.getByText('boat is connected', { exact: true })).toHaveCount(0);
  await expect(check).not.toBeChecked();
  await url.fill(expected);
  await key.fill(BOAT_KEY);
  await connect.click();
  await step.getByRole('button', { name: 'Replace connection', exact: true }).click();
  await expect(step.getByText('boat is connected', { exact: true })).toBeVisible();
  await expect(check).toBeChecked();
}
export async function expectLiveAndFailedSaveFocus(page: Page) {
  await mockPandaOs(page, 'pandaos_save_target', "if (window.__rejectSave) throw new Error('Test save failed');");
  await start(page, {}, [connectSeed('focus-box', 'focus-box')]);
  await signInFromHero(page);
  await walkTo(page, 'connect', 'Walkthrough', () => toggleLabel(page, 't3Connect').click());
  const pre = wizard(page).locator('pre[tabindex="0"]').first();
  await expect(pre).toHaveAttribute('data-focus-key', /^code-/);
  const key = await pre.getAttribute('data-focus-key');
  const code = wizard(page).locator(`[data-focus-key="${key}"]`);
  const saved = card(page, 'focus-box');
  const status = saved.locator('.pandaos-status');
  await code.focus();
  await emitPresence(page, [['remote-focus', 'focus-box', 'PandaOS (Linux)']]);
  await expect(status).toHaveText('Online');
  await expect(code).toBeFocused();
  await continueTo(page, 'Launch agent');
  const summary = wizard(page).locator('summary[data-focus-key="launch-prompt-summary"]');
  await emitPresence(page, []);
  await expect(status).toHaveCount(0);
  await summary.focus();
  await emitPresence(page, [['remote-focus', 'focus-box', 'PandaOS (Linux)']]);
  await expect(status).toHaveText('Online');
  await expect(summary).toBeFocused();
  await wizard(page).locator('[data-launch-mode="auto"]').click();
  const launch = wizard(page).locator('button[data-action="launch"]');
  const remove = saved.getByRole('group', { name: 'Remove focus-box?' });
  await saved.getByRole('button', { name: 'Remove focus-box', exact: true }).click();
  await expect(remove).toBeVisible();
  await launch.press('Enter');
  const startAnyway = wizard(page).getByRole('button', { name: 'Start anyway' });
  await expect(startAnyway).toBeVisible();
  await expect(remove).toHaveCount(0);
  await page.keyboard.press('Escape');
  await expect(startAnyway).toHaveCount(0);
  await expect(launch).toBeFocused();
  await launch.press('Enter');
  await page.evaluate(() => { (window as any).__rejectSave = true; });
  await startAnyway.press('Enter');
  await expect(wizard(page).locator('[data-wizard-error]')).toContainText('Test save failed');
  await expect(launch).toBeFocused();
}
export async function expectSlowAutosaveFocus(page: Page, leaveWizard = false) {
  await holdSaves(page);
  await startWizard(page, 'connect', 'Configure');
  await fill(page, '#pandaos-device', 'slow-autosave');
  const release = await gateSaves(page);
  const next = wizard(page).locator('.pandaos-configure-footer [data-action="next"]');
  const back = wizard(page).getByRole('button', { name: 'Back', exact: true });
  await next.press('Enter');
  await expect(next).toHaveAttribute('aria-busy', 'true');
  await expect(next).toBeFocused();
  await expect(next).toBeDisabled();
  await expect(next).toHaveText('Saving…');
  await expect.poll(() => pandaosCalls(page, 'pandaos_save_target')).toMatchObject([{ target: { name: 'slow-autosave' } }]);
  if (leaveWizard) {
    const tab = dialog(page).getByRole('tab', { name: 'PandaOS', exact: true });
    await tab.focus();
    await expect(tab).toBeFocused();
    await release();
    await expect(stageTitle(page)).toHaveText('Walkthrough');
    await expect(tab).toBeFocused();
    return;
  }
  await expect(back).toBeEnabled();
  await back.click();
  const choose = wizard(page).locator('[data-step="0"]'), mode = wizard(page).locator('[data-mode="connect"]');
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await expect(choose).toHaveAttribute('aria-current', 'step');
  await expect(stageTitle(page)).toBeFocused();
  await mode.focus();
  await release();
  await expect(fleet(page).getByText('slow-autosave', { exact: true })).toBeVisible();
  await expect(choose).toHaveAttribute('aria-current', 'step');
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await expect(mode).toBeFocused();
}
