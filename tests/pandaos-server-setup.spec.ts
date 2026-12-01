import { expect, test, type Locator, type Page } from '@playwright/test';
import { clipboardWrites, connectSeed, panel, start, stubClipboard } from './pandaos-test-helpers';

/* Set up this server (src/pandaos-server-setup.ts) in the Connect to PandaOS dialog: PandaCode adds its own SSH key with
 * the password typed once (never saved), turns on the server's own relay with sudo, and after the browser approval
 * grants this computer Control with root's `panda-connect grant … control`, all without a terminal. The native commands
 * are mocked by src/preview-relay-setup.ts (`__setupPassword`, `__setupRelay`, `__setupRelayHold`, `__setupKeysOnly`,
 * `__setupHostSeen`, `__setupHostOffline`…), and calls are recorded in `__relayCalls`. */
test.describe.configure({ timeout: 60_000 });

/** src/preview-relay-setup.ts PREVIEW_SETUP_PASSWORD and PREVIEW_SETUP_PUBLIC_KEY. */
const PASSWORD = 'preview-inert-password';
const PUBLIC_KEY = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFBhbmRhQ29kZS1rZXktZm9yLXRlc3RzLW9ubHkwMDAw pandacode-pandaos';
/** src/preview-remote.ts: this computer's device id. */
const relayDialog = (page: Page) => page.getByRole('dialog', { name: 'Connect to PandaOS' });
const live = (page: Page) => relayDialog(page).locator('[data-relay-live]');
const step = (box: Locator, id: string) => box.locator(`[data-setup-step="${id}"]`);
const relayCalls = (page: Page, command: string): Promise<any[]> => page.evaluate(name => ((window as any).__relayCalls ?? [])
  .filter((call: any) => call.command === name).map((call: any) => call.args), command);

async function openSetup(page: Page, hooks: Record<string, unknown> = {}, theme: 'dark' | 'light' = 'dark'): Promise<Locator> {
  await start(page, { theme }, [connectSeed('relay-box', 'relay-box')]);
  await page.evaluate(values => Object.assign(window as any, values), hooks);
  await panel(page).locator('.pandaos-relay-card').getByRole('button', { name: /^Connect to (another )?PandaOS$/ }).click();
  const box = relayDialog(page);
  await expect(box).toBeVisible();
  await box.getByLabel('Host').fill('box.example');
  await box.getByRole('button', { name: 'Set up this server…' }).click();
  await expect(box.getByRole('heading', { name: 'Set up this server' })).toBeFocused();
  return box;
}

test('sets up the server, connects and grants Control without a terminal; the password is typed once and never kept', async ({ page }) => {
  const box = await openSetup(page, { __relayGranted: false, __setupRelayHold: true });
  const password = box.getByLabel('Password for panda on the server');
  await expect(password).toHaveAttribute('type', 'password');
  await expect(password).toHaveAttribute('autocomplete', 'off');
  await expect(password).toHaveValue('');
  await expect(box.getByRole('list', { name: 'Setup steps' }).getByRole('listitem')).toHaveCount(3);
  // No password yet: the server asks for one, and the field takes focus.
  await box.getByRole('button', { name: 'Set up server' }).click();
  await expect(box.getByRole('alert')).toContainText('Enter your password for the server');
  await expect(password).toBeFocused();
  await expect(password).toHaveAttribute('aria-invalid', 'true');
  // A wrong one is refused, and forgotten.
  await password.fill('not-the-password');
  await box.getByRole('button', { name: 'Set up server again' }).click();
  await expect(box.getByRole('alert')).toContainText('The server didn’t accept that password');
  await expect(password).toBeFocused();
  await expect(password).toHaveValue('');
  // The right one: the key goes on, then the relay is checked and turned on while the server rebuilds.
  await password.fill(PASSWORD);
  await box.getByRole('button', { name: 'Set up server again' }).click();
  await expect(step(box, 'key')).toHaveAttribute('data-state', 'done');
  await expect(step(box, 'check')).toHaveAttribute('data-state', 'done');
  await expect(step(box, 'relay')).toHaveAttribute('data-state', 'running');
  await expect(box.locator('.pandaos-setup')).toHaveAttribute('aria-busy', 'true');
  await expect(box.getByRole('button', { name: 'Setting up…' })).toBeDisabled();
  await expect(live(page)).toContainText('Step 1/3');
  await page.evaluate(() => (window as any).__setupRelayRelease());
  await expect(box.locator('[data-setup-ready]')).toContainText('The server now runs its own relay, and PandaCode’s key is on it');
  await expect(box.getByRole('button', { name: 'Continue' })).toBeFocused();
  await expect(live(page)).toHaveText('The server now runs its own relay. Choose Continue to connect this computer.');
  const installs = await relayCalls(page, 'remote_relay_setup_install');
  expect(installs.map(call => call.password)).toEqual([null, 'not-the-password', PASSWORD]);
  expect((await relayCalls(page, 'remote_relay_setup_relay')).map(call => call.sudoPassword)).toEqual([PASSWORD]);
  // Continue → the usual switch and browser approval (the page grants nothing).
  await box.getByRole('button', { name: 'Continue' }).click();
  await box.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(box.getByRole('heading', { name: 'Connected to box.example' })).toBeVisible({ timeout: 10_000 });
  // Grant Control from here: the password from setup is reused, so no field.
  const grant = box.locator('[data-setup-grant]');
  await expect(grant.getByRole('heading', { name: 'Grant access from here' })).toBeVisible();
  // Control is chosen until Full is picked; each is explained.
  await expect(grant.getByRole('radio', { name: 'Control' })).toBeChecked();
  await expect(grant.getByRole('radio', { name: 'Full' })).not.toBeChecked();
  await expect(grant.getByRole('group', { name: 'Access to give this computer' })).toContainText('start new tasks on the server');
  await expect(grant).toContainText('sudo panda-connect grant dev-this control');
  await expect(grant.locator('input[type="password"]')).toHaveCount(0);
  // The server's host has never seen this computer (nothing reached it over the relay yet): Grant Control reaches it
  // first (`hostId`, the host the relay named), so the grant finds this computer on record.
  expect(await page.evaluate(() => (window as any).__setupHostSeen)).toBeFalsy();
  await grant.getByRole('button', { name: 'Grant Control' }).click();
  await expect(grant.locator('[data-setup-granted]')).toBeFocused();
  await expect(grant).toContainText('Home NAS gave this computer Control');
  await expect(live(page)).toContainText('Control granted.');
  expect(await page.evaluate(() => (window as any).__setupHostSeen)).toBe(true);
  expect(await relayCalls(page, 'remote_relay_setup_grant')).toEqual([{ endpoint: { kind: 'ssh', host: 'box.example', user: 'panda', port: 22 }, deviceId: 'dev-this', hostId: 'dev-nas', level: 'control', sudoPassword: PASSWORD }]);
  // The password was never written to the page or to storage.
  expect(await page.content()).not.toContain(PASSWORD);
  expect(await page.evaluate(() => JSON.stringify({ ...localStorage, ...sessionStorage }))).not.toContain(PASSWORD);
  // Closing forgets it: setting up again asks for it again.
  await box.getByRole('button', { name: 'Done' }).click();
  await expect(box).toBeHidden();
});

test('an unknown host key is checked in the dialog first, then the setup goes on by itself', async ({ page }) => {
  const box = await openSetup(page, { __relayHostKey: 'unknown', __setupKeyWorks: true });
  await box.getByRole('button', { name: 'Set up server' }).click();
  await expect(box.getByRole('heading', { name: 'Check the server’s SSH key' })).toBeVisible();
  // From the setup, trusting the key continues the setup: the button says so, never "connect".
  await expect(box.getByRole('button', { name: 'Trust and connect' })).toHaveCount(0);
  await box.getByRole('button', { name: 'Trust and continue' }).click();
  await expect(box.getByRole('heading', { name: 'Set up this server' })).toBeVisible();
  // This computer's own SSH key already worked: no password needed for the key; sudo still needs one.
  await expect(box.getByRole('alert')).toContainText('sudo needs your password');
  await expect(step(box, 'key')).toHaveAttribute('data-state', 'done');
  await expect(box.getByLabel('Password for panda on the server')).toBeFocused();
  expect((await relayCalls(page, 'remote_relay_setup_install')).length).toBe(2);
  expect(await relayCalls(page, 'remote_relay_host_key_trust')).toHaveLength(1);
});

test('clear errors: a keys-only server, a PandaCode without own-relay support, no sudo, and Skip', async ({ page }) => {
  await stubClipboard(page);
  const box = await openSetup(page, { __setupKeysOnly: true });
  await box.getByLabel('Password for panda on the server').fill(PASSWORD);
  await box.getByRole('button', { name: 'Set up server' }).click();
  // PandaOS takes no password over SSH: PandaCode's key, ready to paste on the server's console.
  await expect(box.getByRole('alert')).toContainText('This server accepts SSH keys only');
  await expect(box.locator('[data-setup-manual-key]')).toContainText(PUBLIC_KEY);
  await expect(box.getByRole('heading', { name: 'This server accepts SSH keys only' })).toBeFocused();
  // Said once (the heading), with the installer route that avoids the console step.
  const alert = box.getByRole('alert');
  await expect(alert).toContainText('panda-install --ssh-key');
  expect((await alert.innerText()).match(/keys only|never a password|never takes a password/gi) ?? []).toHaveLength(1);
  await box.getByRole('button', { name: 'Copy the add-key command' }).click();
  await expect.poll(() => clipboardWrites(page)).toContainEqual(expect.stringContaining(`echo "${PUBLIC_KEY}" >> ~/.ssh/authorized_keys`));
  // Once the key is there, the server's PandaCode turns out to be too old: the newer-PandaCode guidance.
  await page.evaluate(() => { const w = window as any; w.__setupKeysOnly = false; w.__setupKeyWorks = true; w.__setupRelay = 'unsupported'; });
  await box.getByRole('button', { name: 'Set up server again' }).click();
  await expect(box.getByRole('alert')).toContainText('The server’s PandaCode needs a newer build');
  await expect(box.getByRole('alert')).toContainText('--device-json');
  await expect(box.getByRole('link', { name: 'How to run a newer PandaCode on the server' })).toBeVisible();
  await expect(step(box, 'check')).toHaveAttribute('data-state', 'failed');
  await expect(box.getByRole('alert')).not.toContainText('own_relay_unsupported');
  // A user without sudo rights.
  await page.evaluate(() => { const w = window as any; w.__setupRelay = undefined; w.__setupNoSudo = true; });
  await box.getByLabel('Password for panda on the server').fill(PASSWORD);
  await box.getByRole('button', { name: 'Set up server again' }).click();
  await expect(box.getByRole('alert')).toContainText('This user can’t run root commands on the server');
  // Skip goes straight on to connecting.
  await box.getByRole('button', { name: 'Skip: it’s already set up' }).click();
  await expect(box.getByRole('heading', { name: /^Switch (away from PandaCode Connect|to another PandaOS relay)\?$/ })).toBeFocused();
});

test('a failed SSH sign-in offers Set up this server, and Grant Control says when the server has not seen this computer', async ({ page }) => {
  const box = await openSetup(page, { __relayGranted: false, __setupHostOffline: true });
  await box.getByRole('button', { name: 'Back' }).click();
  await page.evaluate(() => { (window as any).__relayStartError = 'SSH could not open the tunnel: panda@box: Permission denied (publickey).'; });
  await box.getByRole('button', { name: 'Continue' }).click();
  await box.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(box.getByRole('alert')).toContainText('SSH couldn’t sign in to the server');
  await expect(box.getByRole('alert')).toContainText('Choose Set up this server');
  await box.getByRole('button', { name: 'Set up this server' }).click();
  await expect(box.getByRole('heading', { name: 'Set up this server' })).toBeFocused();
  await box.getByRole('button', { name: 'Skip: it’s already set up' }).click();
  await box.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(box.getByRole('heading', { name: 'Connected to box.example' })).toBeVisible({ timeout: 10_000 });
  // No password typed in this dialog: Grant Control asks for it (for sudo only).
  const grant = box.locator('[data-setup-grant]');
  const password = grant.getByLabel('Your password on the server (for sudo)');
  await expect(password).toHaveAttribute('type', 'password');
  await expect(password).toHaveAttribute('autocomplete', 'off');
  await password.fill(PASSWORD);
  await grant.getByRole('button', { name: 'Grant Control' }).click();
  await expect(grant.getByRole('alert')).toContainText('The server hasn’t seen this computer yet');
  await expect(grant.getByRole('heading', { name: 'The server hasn’t seen this computer yet' })).toBeFocused();
  // The grant command is above the error, and the hint says so (no UI that does not exist).
  await expect(grant.getByRole('alert')).toContainText('run the grant command on the server');
  await expect(grant).not.toContainText('Settings → Remote access');
  await expect(grant).not.toContainText('Setting up the server didn’t finish');
  // Once the host answers over the relay, the same button reaches it and grants.
  await page.evaluate(() => { (window as any).__setupHostOffline = undefined; });
  await grant.getByRole('button', { name: 'Grant Control' }).click();
  await expect(grant.locator('[data-setup-granted]')).toBeFocused();
  expect(await page.evaluate(() => (window as any).__setupGranted)).toBe('dev-this');
});

test('Grant Control against a host that has never seen this computer and is not named by the relay says so, never a generic failure', async ({ page }) => {
  const box = await openSetup(page, { __relayGranted: false, __relayServerHost: null, __setupKeyWorks: true });
  await box.getByRole('button', { name: 'Skip: it’s already set up' }).click();
  await box.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(box.getByRole('heading', { name: /^Connected to / })).toBeVisible({ timeout: 10_000 });
  const grant = box.locator('[data-setup-grant]');
  await grant.getByLabel('Your password on the server (for sudo)').fill(PASSWORD);
  await grant.getByRole('button', { name: 'Grant Control' }).click();
  await expect(grant.getByRole('heading', { name: 'The server hasn’t seen this computer yet' })).toBeFocused();
  expect((await relayCalls(page, 'remote_relay_setup_grant')).map(call => call.hostId)).toEqual([null]);
  expect(await page.evaluate(() => (window as any).__setupGranted)).toBeUndefined();
  // Once the host has seen it (chosen under Run on, say), Grant Control grants.
  await page.evaluate(() => { (window as any).__setupHostSeen = true; });
  await grant.getByRole('button', { name: 'Grant Control' }).click();
  await expect(grant.locator('[data-setup-granted]')).toBeFocused();
});

test('Grant Full from the Done step: the choice reaches the server, and nothing then says to grant Full elsewhere', async ({ page }) => {
  const box = await openSetup(page, { __relayGranted: false, __setupKeyWorks: true });
  await box.getByLabel('Password for panda on the server').fill(PASSWORD);
  await box.getByRole('button', { name: 'Set up server' }).click();
  await box.getByRole('button', { name: 'Continue' }).click();
  await box.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(box.getByRole('heading', { name: 'Connected to box.example' })).toBeVisible({ timeout: 10_000 });
  const grant = box.locator('[data-setup-grant]');
  await expect(box.locator('[data-relay-full]')).toBeVisible();
  // Choosing Full (by keyboard) renames the button and the command, and keeps focus on the choice.
  await grant.getByRole('radio', { name: 'Control' }).focus();
  await page.keyboard.press('ArrowDown');
  await expect(grant.getByRole('radio', { name: 'Full' })).toBeChecked();
  await expect(grant.getByRole('radio', { name: 'Full' })).toBeFocused();
  await expect(grant.locator('[data-setup-grant-command]')).toHaveText('sudo panda-connect grant dev-this full');
  await expect(live(page)).toContainText('Full chosen.');
  await grant.getByRole('button', { name: 'Grant Full' }).click();
  await expect(box.locator('[data-setup-granted]')).toBeFocused();
  await expect(box.locator('[data-setup-granted]')).toContainText('gave this computer Full: it can start new tasks there');
  await expect(live(page)).toContainText('Full granted.');
  expect((await relayCalls(page, 'remote_relay_setup_grant')).map(call => call.level)).toEqual(['full']);
  expect(await page.evaluate(() => (window as any).__setupGrantedLevel)).toBe('full');
  // Full was granted here: no step says to give Full on the server any more; Run on is next.
  await expect(box.locator('[data-relay-full]')).toHaveCount(0);
  await expect(box.locator('[data-relay-next]')).not.toContainText('Once it has Full');
  await expect(box.getByRole('heading', { name: 'Next: start a task on Home NAS' })).toBeVisible();
  await expect(box.locator('[data-relay-run-on]')).toContainText('To start a task there, choose Home NAS under Run on');
});

test('a note from own-relay on (the SSH user was not added) shows at the setup step', async ({ page }) => {
  const note = 'alice is not a connect user and was not added: to let alice pair devices over SSH, add "alice" to services.panda-relay.connectUsers in your configuration, then: sudo nixos-rebuild switch --flake /etc/pandaos#pandaos';
  const box = await openSetup(page, { __setupKeyWorks: true, __setupRelay: 'already-on', __setupRelayWarnings: [note] });
  await box.getByLabel('Password for panda on the server').fill(PASSWORD);
  await box.getByRole('button', { name: 'Set up server' }).click();
  await expect(box.locator('[data-setup-ready]')).toContainText('The server already runs its own relay');
  const warning = box.locator('[data-setup-warnings]');
  await expect(warning).toContainText('Note from the server');
  await expect(warning).toContainText('alice is not a connect user and was not added');
  await expect(warning).toContainText('connecting as this SSH user is refused');
  await expect(live(page)).toContainText('Note from the server: alice is not a connect user');
});

test('the setup password field says PandaOS’s SSH takes keys only by default and the password is for sudo', async ({ page }) => {
  const box = await openSetup(page);
  await expect(box.getByLabel('Password for panda on the server')).toHaveAccessibleDescription(/^For sudo, to turn on the relay\. PandaOS’s SSH accepts keys only by default/);
});

test('the setup intro is honest that a keys-only server needs one console paste', async ({ page }) => {
  const box = await openSetup(page);
  const intro = box.locator('.pandaos-setup > p').first();
  await expect(intro).not.toContainText('You don’t need a terminal');
  await expect(intro).toContainText('it first needs one command pasted on its console');
});

/** Layout, not just roles: the box of each element, as the user sees it. */
const boxOf = async (locator: Locator) => { const b = await locator.boundingBox(); if (!b) throw new Error('not visible'); return b; };

for (const theme of ['light', 'dark'] as const) {
  test(`the Done step's Grant level radios are laid out like the other PandaOS radio cards (${theme})`, async ({ page }) => {
    const box = await openSetup(page, { __relayGranted: false, __setupKeyWorks: true }, theme);
    await box.getByLabel('Password for panda on the server').fill(PASSWORD);
    await box.getByRole('button', { name: 'Set up server' }).click();
    await box.getByRole('button', { name: 'Continue' }).click();
    await box.getByRole('button', { name: 'Switch and open browser' }).click();
    await expect(box.getByRole('heading', { name: 'Connected to box.example' })).toBeVisible({ timeout: 10_000 });
    const levels = box.locator('[data-setup-levels]');
    await expect(levels).toBeVisible();
    // No default fieldset frame: the cards carry the borders.
    const frame = await levels.evaluate(el => { const s = getComputedStyle(el); return { border: s.borderTopWidth, padding: s.paddingTop, legend: getComputedStyle(el.querySelector('legend')!).fontSize, small: getComputedStyle(el.querySelector('small')!).fontSize }; });
    expect(frame.border).toBe('0px');
    expect(frame.padding).toBe('0px');
    expect(frame.legend).toBe(frame.small);
    for (const name of ['Control', 'Full'] as const) {
      const radio = levels.getByRole('radio', { name });
      const card = levels.locator(`.pandaos-setup-level:has(input[value="${name.toLowerCase()}"])`);
      const label = card.locator('label');
      const means = card.locator('small');
      const [r, l, m, c] = await Promise.all([boxOf(radio), boxOf(label), boxOf(means), boxOf(card)]);
      // A 16px radio, as in How PandaCode reaches your server, not a stretched control.
      expect(Math.round(r.width)).toBe(16);
      expect(Math.round(r.height)).toBe(16);
      // The name and its meaning sit beside the radio, the meaning on its own line under the name (never run together).
      expect(l.x).toBeGreaterThanOrEqual(r.x + r.width);
      expect(m.x).toBeGreaterThanOrEqual(r.x + r.width);
      expect(m.y).toBeGreaterThanOrEqual(l.y + l.height - 1);
      // Everything stays inside its card, which has its own border.
      for (const inner of [r, l, m]) {
        expect(inner.x).toBeGreaterThanOrEqual(c.x);
        expect(inner.x + inner.width).toBeLessThanOrEqual(c.x + c.width + 0.5);
      }
      expect(await card.evaluate(el => getComputedStyle(el).borderTopWidth)).toBe('1px');
    }
    // The checked card is marked like the via cards.
    const checked = await levels.locator('.pandaos-setup-level').first().evaluate(el => getComputedStyle(el).boxShadow);
    expect(checked).not.toBe('none');
  });
}

test('the HTTPS option card keeps its bold menu path at the description size', async ({ page }) => {
  await start(page, {}, [connectSeed('relay-box', 'relay-box')]);
  await panel(page).locator('.pandaos-relay-card').getByRole('button', { name: /^Connect to (another )?PandaOS$/ }).click();
  const option = relayDialog(page).locator('.pandaos-relay-option').filter({ hasText: 'HTTPS address' });
  const sizes = await option.evaluate(el => {
    const small = el.querySelector('small')!, path = small.querySelector('strong')!;
    return { small: getComputedStyle(small).fontSize, path: getComputedStyle(path).fontSize, title: getComputedStyle(el.querySelector(':scope > span > strong')!).fontSize };
  });
  expect(sizes.path).toBe(sizes.small);
  expect(sizes.title).not.toBe(sizes.small);
});
