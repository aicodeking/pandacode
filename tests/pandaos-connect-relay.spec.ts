import { expect, test, type Locator, type Page } from '@playwright/test';
import { clipboardWrites, connectSeed, dialog, hero, panel, serverSeed, shot, signInFromHero, start as startPage, stubClipboard } from './pandaos-test-helpers';

/* Connect to PandaOS (src/pandaos-connect-relay.ts): Settings → Connections → PandaOS switches this computer from
 * PandaCode Connect to a PandaOS server's own relay, over an SSH tunnel (the default: no code, a confirmation only the
 * dialog shows) or https (a code from sudo panda-connect approve), with browser approval after matching this
 * computer's key fingerprint. What the waiting step asks for follows the start reply's `codeless`. The relay commands are mocked
 * by src/preview-relay.ts: `__relayManual` holds the approval until `__relayApprove()` or `__relayFail(text)`,
 * `__relayStartError` fails the start, and `__relayCalls` records every call. */
test.describe.configure({ timeout: 60_000 });

/** The card is always usable; these specs save a box unless they pass their own setups. */
async function start(page: Page, boot: Parameters<typeof startPage>[1] = {}, targets: Record<string, unknown>[] = [connectSeed('relay-box', 'relay-box')]) {
  await startPage(page, boot, targets);
}

const card = (page: Page) => panel(page).locator('.pandaos-relay-card');
const connectButton = (page: Page) => card(page).getByRole('button', { name: /^Connect to (another )?PandaOS$/ });
const relayDialog = (page: Page) => page.getByRole('dialog', { name: 'Connect to PandaOS' });
const live = (page: Page) => relayDialog(page).locator('[data-relay-live]');
const relayCalls = (page: Page, command: string): Promise<any[]> => page.evaluate(name => ((window as any).__relayCalls ?? [])
  .filter((call: any) => call.command === name).map((call: any) => call.args), command);
const EXPIRED = 'The pairing request expired or was declined. Start again.';
/** src/preview-relay.ts PREVIEW_RELAY_FINGERPRINT: the relay ID label, shown for information only. */
const RELAY_ID = '3F2A 91C0 7B44 E5D8 0A6C 1F93 B27E 4D05';
/** src/preview-remote.ts device fingerprint (3fa91c07…), grouped as the approval page shows its "Key fingerprint". */
const KEY_FINGERPRINT = '3FA9 1C07 D2B6 4E58 A1E0 7C94 B25D 3F66';
const MATCH = 'Approve only if the page shows this device name and key fingerprint.';
const APPROVE = 'Approve in your browser', OPEN_PAGE = 'Open the approval page';
/** src/preview-relay.ts PREVIEW_CONFIRMATION and PREVIEW_SERVER_HOST. */
const CONFIRMATION = 'K7Q-4XM', SERVER = 'Home NAS';
/** The card while signed out of PandaCode Connect: off, as the page's header says (never "Using PandaCode Connect"). */
const CONNECT_OFF = 'PandaCode Connect is off (not signed in).';

async function manualApproval(page: Page) {
  await page.evaluate(() => { (window as any).__relayManual = true; });
}
async function openDialog(page: Page): Promise<Locator> {
  await connectButton(page).click();
  const box = relayDialog(page);
  await expect(box).toBeVisible();
  await expect(box).toHaveAttribute('aria-describedby', 'pandaos-relay-description');
  return box;
}
/** The preview's pairing request id (preview-relay.ts). */
const REQUEST_ID = 'pr'.padEnd(43, 'Q');
async function continueToConfirm(box: Locator) {
  await box.getByRole('button', { name: 'Continue' }).click();
  await expect(box.getByRole('heading', { name: /^Switch (away from PandaCode Connect|to another PandaOS relay)\?$/ })).toBeFocused();
}
/** Picks the HTTPS method (SSH is the default) and returns the address field. */
async function chooseHttps(box: Locator): Promise<Locator> {
  await box.getByRole('radio', { name: /HTTPS address/ }).check();
  return box.getByLabel('Relay address');
}
/** `opened`: whether the preview's browser opened (`__relayOpened`), which picks the heading. */
async function switchAndWait(page: Page, box: Locator, via: 'https' | 'ssh' = 'https', opened = true) {
  const heading = opened ? APPROVE : OPEN_PAGE;
  await box.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(box.getByRole('heading', { name: heading })).toBeVisible();
  await expect(box).not.toContainText('Opening your browser');
  if (via === 'ssh') {
    await expect(box).toContainText('No code is needed over SSH.');
    await expect(box).not.toContainText('sudo panda-connect pair');
    const confirm = box.getByRole('group', { name: 'Confirmation for the page' });
    await expect(confirm.locator('[data-relay-confirmation]')).toHaveText(CONFIRMATION);
    await expect(confirm).toContainText('Only this dialog shows it');
    // The page grants nothing: Control right away takes root's command, which the dialog names and copies.
    await expect(box).not.toContainText('Approve and grant Control');
    await expect(box).toContainText(`run sudo panda-connect approve ${REQUEST_ID} --grant control on the server as root instead of approving on the page.`);
    await expect(box.getByRole('button', { name: 'Copy the approve with Control command' })).toBeVisible();
    await expect(live(page)).toHaveText(`${heading}. No code is needed: type the confirmation ${CONFIRMATION} on the page, then approve only if the page shows this computer’s device name and key fingerprint.`);
  } else {
    // The code is bound to this request: the dialog names the exact command with its request id.
    await expect(box).toContainText(`enter the code from sudo panda-connect approve ${REQUEST_ID} on your server, or from its desktop menu PandaCode Connect › Own relay: connect a device › Approve a request (it approves only this request), then approve this computer.`);
    await expect(live(page)).toHaveText(`${heading}. Enter the code from sudo panda-connect approve ${REQUEST_ID} on your server, then approve only if the page shows this computer’s device name and key fingerprint.`);
  }
  const fingerprint = box.getByRole('group', { name: 'This computer' });
  await expect(fingerprint.locator('[data-relay-device-name]')).toHaveText('This Mac');
  await expect(fingerprint.locator('code')).toHaveText(KEY_FINGERPRINT);
  await expect(fingerprint).toContainText(MATCH);
  await expect(box.locator('.pandaos-relay-id')).toHaveText(`Relay ID (for information) ${RELAY_ID}`);
  await expect(box).not.toContainText('Relay fingerprint');
  await expect(box.getByRole('button', { name: 'Cancel' })).toBeFocused();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__relayApprove)).toBe('function');
}
async function connectOverHttps(page: Page, url = 'https://relay.example.com') {
  await manualApproval(page);
  const box = await openDialog(page);
  await (await chooseHttps(box)).fill(url);
  await continueToConfirm(box);
  await switchAndWait(page, box);
  await page.evaluate(() => (window as any).__relayApprove());
  await expect(box.getByRole('heading', { name: /^Connected to / })).toBeVisible();
  await expect(box.getByRole('button', { name: 'Show devices' })).toBeFocused();
  return box;
}
async function remotePanel(page: Page) {
  const remote = dialog(page).getByRole('tabpanel', { name: 'Remote access' });
  await expect(remote).toBeVisible();
  return remote;
}

test('PandaOS connect is usable by anyone: no saved server or release needed, the relay = "self" requirement is a note', async ({ page }) => {
  // Whether the server runs its own relay is only known by asking it: the start call refuses anything else, clearly.
  await startPage(page, {}, []);
  await expect(connectButton(page)).toBeEnabled();
  await expect(card(page)).not.toContainText('Needs a newer PandaOS release');
  await expect(card(page)).not.toHaveAttribute('data-relay-gated', '');
  await expect(card(page)).toContainText('The server needs PandaOS with services.pandacode-host.relay = "self" in its configuration and a PandaCode package on the server whose pandacode serve supports --device-json and --relay-token-file (the relay signs the server’s own host in with them).');
  await expect(card(page)).not.toContainText(/newer than|first release after/);
  const box = await openDialog(page);
  await expect(box.getByLabel('Host')).toBeFocused();
});

test('PandaOS connect opens on SSH, the recommended method that needs no code; HTTPS says it needs one', async ({ page }) => {
  await start(page);
  await expect(card(page)).toContainText('Over SSH you approve in the browser, no code; over HTTPS each new device must first be approved on the server.');
  const box = await openDialog(page);
  const ssh = box.getByRole('radio', { name: /SSH \(recommended\)/ });
  await expect(ssh).toBeChecked();
  await expect(box.getByLabel('Host')).toBeFocused();
  await expect(box.getByLabel('Relay address')).toBeHidden();
  await expect(box.locator('.pandaos-relay-option', { hasText: 'SSH (recommended)' })).toContainText('No code needed: PandaCode logs in with your SSH key, then you approve from the browser.');
  // HTTPS says up front that every new device is approved on the server, by command or desktop menu.
  await expect(box.locator('.pandaos-relay-option', { hasText: 'HTTPS address' })).toContainText('Each new device must be approved on the server: run sudo panda-connect approve <request id> there (the approval page shows the exact command)');
  await expect(box.locator('.pandaos-relay-option', { hasText: 'HTTPS address' })).toContainText('desktop menu PandaCode Connect › Own relay: connect a device › Approve a request');
  await expect(box).toContainText('panda-connect group');
  // The socket is folded under Advanced and empty by default (the PandaOS default socket).
  await expect(box.getByLabel('Relay socket on the server')).toBeHidden();
  await box.locator('.pandaos-relay-advanced summary').click();
  await expect(box.getByLabel('Relay socket on the server')).toHaveValue('');
  await expect(box.getByLabel('Relay socket on the server')).toHaveAccessibleDescription(/Leave empty for the PandaOS default, \/run\/panda-relay\/tunnel\.sock\./);
  await shot(page, 'relay-1-form');
});

test('PandaOS connect over HTTPS: confirm, code and fingerprint, browser approval, then the PandaOS device list', async ({ page }) => {
  await start(page);
  await expect(card(page)).toContainText(CONNECT_OFF);
  const box = await openDialog(page);
  await manualApproval(page);
  const url = await chooseHttps(box);
  await expect(url).toBeVisible();
  await url.fill('relay.example.com');
  await continueToConfirm(box);
  await expect(box).toContainText('https://relay.example.com');
  await expect(box).toContainText('This computer stops using PandaCode Connect');
  await expect(box).toContainText('This new device must be approved on the server: run sudo panda-connect approve with the request id the page shows (or use the desktop menu PandaCode Connect › Own relay: connect a device › Approve a request), enter its code there, check the key fingerprint and approve.');
  await shot(page, 'relay-2-confirm');
  await switchAndWait(page, box);
  expect(await relayCalls(page, 'remote_relay_connect_start')).toEqual([{ endpoint: { kind: 'url', url: 'relay.example.com' }, attemptId: expect.any(String) }]);
  expect(await relayCalls(page, 'remote_relay_connect_finish')).toHaveLength(1);
  await expect(box.locator('.pandaos-relay-wait')).toContainText(/The request expires at /);
  await shot(page, 'relay-3-waiting');
  await page.evaluate(() => (window as any).__relayApprove());
  await expect(box.getByRole('heading', { name: 'Connected to relay.example.com' })).toBeVisible();
  await expect(box.getByRole('button', { name: 'Show devices' })).toBeFocused();
  await expect(box).toContainText('over HTTPS');
  // approve --grant control grants Control itself, which cannot start tasks: Run on is named only once it has Full.
  await expect(box.getByRole('heading', { name: 'Next: check this computer’s access on the server' })).toBeVisible();
  await expect(box.locator('[data-relay-run-on]')).toHaveText(`Once it has Full, choose ${SERVER} under Run on (the computer menu of a new task) to start a task there.`);
  await expect(box).toContainText('Approving with sudo panda-connect approve <request id> --grant full instead gives Full right away.');
  await expect(box.getByRole('button', { name: `Choose ${SERVER} under Run on` })).toBeVisible();
  await expect(box).not.toContainText('Open the server once');
  // approve grants only while it still waits on the server and with Control chosen: the dialog says so.
  await expect(box).not.toContainText('there is nothing else to do');
  await expect(box).toContainText('but only while that command is still waiting in the server’s terminal (about 15 minutes)');
  await expect(live(page)).toHaveText('Connected to relay.example.com');
  await shot(page, 'relay-4-done');
  await expect(card(page)).toContainText('Using relay.example.com over HTTPS');
  await box.getByRole('button', { name: 'Show devices' }).click();
  await expect(box).toBeHidden();
  const remote = await remotePanel(page);
  await expect(remote).toContainText('Paired with your PandaOS relay');
  await expect(remote.locator('.remote-relay')).toContainText('relay.example.com over HTTPS');
  await expect(remote.locator('.remote-device').first()).toBeVisible();
  await expect(remote.locator('.remote-device', { hasText: 'Home NAS' })).toBeVisible();
  await shot(page, 'relay-5-devices');
});

test('PandaOS connect over SSH fills a remote install with the installed box’s login, panda on port 22', async ({ page }) => {
  // The saved SSH fields of a remote install are the rescue system's root login (here on port 2200): never the box's.
  await start(page, {}, [serverSeed('srv-r', 'srv-rescue', '198.51.100.7', { sshUser: 'root', sshPort: 2200 })]);
  const box = await openDialog(page);
  await box.getByLabel('Saved PandaOS server').selectOption({ label: 'srv-rescue · panda@198.51.100.7:22' });
  await expect(box.getByLabel('Host')).toHaveValue('198.51.100.7');
  await expect(box.getByLabel('User')).toHaveValue('panda');
  await expect(box.getByLabel('Port')).toHaveValue('22');
  await continueToConfirm(box);
  await expect(box).toContainText('panda@198.51.100.7:22 over SSH.');
});

test('PandaOS connect over SSH fills host, user and port from a saved server', async ({ page }) => {
  // A box connected as it is (not installed by PandaCode) keeps its own SSH login.
  await start(page, {}, [connectSeed('srv-a', 'srv-01', { host: '203.0.113.10', sshUser: 'admin', sshPort: 2222 })]);
  await manualApproval(page);
  const box = await openDialog(page);
  await expect(box.getByLabel('Saved PandaOS server')).toBeFocused();
  await expect(box.getByLabel('Relay address')).toBeHidden();
  await box.getByLabel('Saved PandaOS server').selectOption({ label: 'srv-01 · admin@203.0.113.10:2222' });
  await expect(box.getByLabel('Host')).toHaveValue('203.0.113.10');
  await expect(box.getByLabel('User')).toHaveValue('admin');
  await expect(box.getByLabel('Port')).toHaveValue('2222');
  await shot(page, 'relay-7-ssh');
  await continueToConfirm(box);
  await expect(box).toContainText('admin@203.0.113.10:2222 over SSH.');
  await expect(box).toContainText('No code is needed: type the confirmation PandaCode shows, check the key fingerprint and approve.');
  await expect(box).not.toContainText('sudo panda-connect pair');
  await switchAndWait(page, box, 'ssh');
  // No socket typed: the endpoint leaves it out, so the native side uses /run/panda-relay/tunnel.sock.
  expect(await relayCalls(page, 'remote_relay_connect_start')).toEqual([{ endpoint: { kind: 'ssh', host: '203.0.113.10', user: 'admin', port: 2222 }, attemptId: expect.any(String) }]);
  await shot(page, 'relay-3-waiting-ssh');
  await page.evaluate(() => (window as any).__relayApprove());
  await expect(box.getByRole('heading', { name: 'Connected to 203.0.113.10' })).toBeVisible();
  await expect(box).toContainText('over an SSH tunnel');
  // Root's `approve --grant control` already granted it on the server's host: nothing to run there.
  await expect(box.getByRole('heading', { name: `Next: follow and steer ${SERVER}’s tasks` })).toBeVisible();
  await expect(box).toContainText(`${SERVER} gave this computer Control when it was approved on the server: it can follow and steer the server’s existing tasks and answer their approvals, but it can’t start new tasks there.`);
  await expect(box).not.toContainText('To use it, choose');
  await expect(box.locator('[data-relay-run-on]')).toHaveText(`Once it has Full, choose ${SERVER} under Run on (the computer menu of a new task) to start a task there.`);
  // Starting tasks needs Full: the desktop menu first, then the command.
  await expect(box.locator('[data-relay-full]')).toContainText('To start new tasks there, give this computer Full: on the server, open its desktop menu PandaCode Connect › Change device access, pick this computer and choose Full, or run');
  await expect(box.locator('[data-relay-grant-command]')).toHaveText(/^sudo panda-connect grant \S+ full$/);
  await expect(box).not.toContainText('server is ready');
  await expect(box).not.toContainText('Open the server once');
  await expect(card(page)).toContainText('Using 203.0.113.10 over an SSH tunnel');
});

test('PandaOS connect Done step: the button chooses the server’s host under Run on', async ({ page }) => {
  await start(page, {}, [connectSeed('srv-a', 'srv-01', { host: '203.0.113.10', sshUser: 'admin', sshPort: 2222 })]);
  await manualApproval(page);
  const box = await openDialog(page);
  await box.getByLabel('Saved PandaOS server').selectOption({ label: 'srv-01 · admin@203.0.113.10:2222' });
  await continueToConfirm(box);
  await switchAndWait(page, box, 'ssh');
  await page.evaluate(() => (window as any).__relayApprove());
  const choose = box.getByRole('button', { name: `Choose ${SERVER} under Run on` });
  await expect(choose).toBeVisible();
  await choose.click();
  await expect(box).toBeHidden();
  // Settings closes and new tasks run on the server's host.
  await expect(page.locator('#settings-page')).toBeHidden();
  await page.locator('.new-task-button').click();
  await expect(page.locator('#composer-computer')).toHaveAccessibleName(`Computer: ${SERVER}`);
});

test('Connect to PandaOS from Run on, and again from Remote access once signed out of the PandaOS relay', async ({ page }) => {
  await page.goto('/');
  await page.locator('.new-task-button').click();
  // Signed out with no other computer: Run on offers Connect to PandaOS beside the setup entry.
  await page.locator('#composer-computer').click();
  await page.getByRole('menu', { name: 'Run on' }).getByRole('menuitemradio', { name: 'Connect to PandaOS…' }).click();
  const box = relayDialog(page);
  await expect(box).toBeVisible();
  await expect(box.getByRole('radio', { name: /SSH \(recommended\)/ })).toBeChecked();
  await box.getByRole('button', { name: 'Close dialog' }).click();
  await expect(box).toBeHidden();
});

test('Remote access signed out of a PandaOS relay offers a Connect to PandaOS again button', async ({ page }) => {
  await start(page);
  await connectOverHttps(page);
  await relayDialog(page).getByRole('button', { name: 'Show devices' }).click();
  const remote = await remotePanel(page);
  await remote.getByRole('button', { name: 'Sign out' }).click();
  await expect(remote).toContainText('Not paired with this PandaOS relay. Connect to PandaOS again, or switch back to PandaCode Connect.');
  await expect(remote).not.toContainText('Settings → Connections → PandaOS');
  await remote.getByRole('button', { name: 'Connect to PandaOS again' }).click();
  const box = relayDialog(page);
  await expect(box).toBeVisible();
  await expect(box.getByRole('heading', { name: 'Connect to PandaOS' })).toBeVisible();
});

test('PandaOS connect over SSH approved on the page (no grant): Grant Control comes first, then Full, then Run on', async ({ page }) => {
  await start(page);
  await manualApproval(page);
  await page.evaluate(() => { (window as any).__relayGranted = false; });
  const box = await openDialog(page);
  await box.getByLabel('Host').fill('box.example.com');
  await continueToConfirm(box);
  await switchAndWait(page, box, 'ssh');
  await page.evaluate(() => (window as any).__relayApprove());
  await expect(box.getByRole('heading', { name: 'Next: grant this computer access on the server' })).toBeVisible();
  const next = box.locator('[data-relay-next]');
  // In reading order: Grant Control (which reaches the server's host itself first), then Full, then Run on.
  const order = await next.evaluate(el => [...el.querySelectorAll('[data-relay-grant-first], [data-setup-grant], [data-relay-full], [data-relay-run-on]')]
    .map(n => n.hasAttribute('data-relay-grant-first') ? 'first' : n.hasAttribute('data-setup-grant') ? 'panel' : n.hasAttribute('data-relay-full') ? 'full' : 'run-on'));
  expect(order).toEqual(['first', 'panel', 'full', 'run-on']);
  await expect(next.getByRole('button', { name: 'Grant Control' })).toBeVisible();
  await expect(box.locator('[data-relay-grant-command]')).toContainText('sudo panda-connect grant');
  await expect(box.getByRole('button', { name: `Choose ${SERVER} under Run on` })).toBeVisible();
  await expect(box).not.toContainText('Settings → Remote access');
});

test('PandaOS connect over SSH without the connect secret says a code is needed and shows the approve command', async ({ page }) => {
  await start(page);
  await manualApproval(page);
  await page.evaluate(() => { (window as any).__relayNoSecret = true; });
  const box = await openDialog(page);
  await box.getByLabel('Host').fill('box.example.com');
  await continueToConfirm(box);
  await box.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(box.getByRole('heading', { name: APPROVE })).toBeVisible();
  await expect(box).toContainText('PandaCode couldn’t read the server’s connect secret over SSH, so this request needs a code.');
  await expect(box.locator('.pandaos-relay-wait code.pandaos-relay-command')).toHaveText(`sudo panda-connect approve ${REQUEST_ID}`);
  await expect(box.locator('[data-relay-confirmation]')).toHaveCount(0);
  await expect(box).not.toContainText('No code is needed');
  await expect(live(page)).toHaveText(`${APPROVE}. PandaCode couldn’t read the server’s connect secret over SSH, so this request needs a code. Enter the code from sudo panda-connect approve ${REQUEST_ID} on your server, then approve only if the page shows this computer’s device name and key fingerprint.`);
  await expect.poll(() => page.evaluate(() => typeof (window as any).__relayApprove)).toBe('function');
  await page.evaluate(() => (window as any).__relayApprove());
  await expect(box.getByRole('heading', { name: 'Next: check this computer’s access on the server' })).toBeVisible();
});

test('PandaOS connect sends a custom relay socket from Advanced, checked like the native side', async ({ page }) => {
  await start(page);
  await manualApproval(page);
  const box = await openDialog(page);
  await box.getByLabel('Host').fill('box.example.com');
  await box.getByLabel('User').fill('panda');
  await box.locator('.pandaos-relay-advanced summary').click();
  const socket = box.getByLabel('Relay socket on the server');
  for (const bad of ['run/panda-relay/tunnel.sock', '/run/../etc/tunnel.sock', '/run//tunnel.sock', '/run/panda relay.sock', `/${'a'.repeat(104)}`]) {
    await socket.fill(bad);
    await box.getByRole('button', { name: 'Continue' }).click();
    await expect(socket, bad).toHaveAttribute('aria-invalid', 'true');
    await expect(socket).toBeFocused();
    await expect(socket).toHaveAccessibleDescription(/The relay socket must be an absolute path like \/run\/panda-relay\/tunnel\.sock/);
  }
  // Folded again with an error inside, Continue unfolds Advanced so the field can take focus.
  await box.locator('.pandaos-relay-advanced summary').click();
  await expect(socket).toBeHidden();
  await box.getByRole('button', { name: 'Continue' }).click();
  await expect(socket).toBeFocused();
  await socket.fill('  /srv/relay/tunnel.sock ');
  await expect(socket).toHaveAttribute('aria-invalid', 'false');
  await continueToConfirm(box);
  await expect(box).toContainText('panda@box.example.com:22 over SSH (socket /srv/relay/tunnel.sock).');
  await switchAndWait(page, box, 'ssh');
  expect(await relayCalls(page, 'remote_relay_connect_start')).toEqual([{ endpoint: { kind: 'ssh', host: 'box.example.com', user: 'panda', port: 22, socket: '/srv/relay/tunnel.sock' }, attemptId: expect.any(String) }]);
  // Cancel returns to the form with the socket kept and Advanced open.
  await box.getByRole('button', { name: 'Cancel' }).click();
  await expect(socket).toHaveValue('  /srv/relay/tunnel.sock ');
  await expect(socket).toBeVisible();
});

test('PandaOS connect checks fields in place: required, https only, no path, SSH port range', async ({ page }) => {
  await start(page);
  const box = await openDialog(page);
  const url = await chooseHttps(box);
  await box.getByRole('button', { name: 'Continue' }).click();
  await expect(url).toHaveAttribute('aria-invalid', 'true');
  await expect(url).toBeFocused();
  await expect(url).toHaveAccessibleDescription(/Enter the relay’s https:\/\/ address\./);
  await url.fill('http://relay.example.com');
  await expect(url).toHaveAccessibleDescription(/Use https:\/\/ \(plain http only for 127\.0\.0\.1 or \[::1\]\)\./);
  await url.fill('https://relay.example.com/pair');
  await expect(url).toHaveAccessibleDescription(/Use the address only, with no path\./);
  await url.fill('https://relay.example.com');
  await expect(url).toHaveAttribute('aria-invalid', 'false');
  await box.getByRole('radio', { name: /SSH \(recommended\)/ }).check();
  await box.getByLabel('Port').fill('70000');
  await box.getByRole('button', { name: 'Continue' }).click();
  await expect(box.getByLabel('Host')).toBeFocused();
  await expect(box.getByLabel('Host')).toHaveAccessibleDescription('Enter the server’s host name or address.');
  await expect(box.getByLabel('User')).toHaveValue('panda');
  await expect(box.getByLabel('User')).toHaveAttribute('aria-invalid', 'false', { timeout: 1000 });
  await expect(box.getByLabel('Port')).toHaveAccessibleDescription('Use 1–65535.');
  expect(await relayCalls(page, 'remote_relay_connect_start')).toEqual([]);
});

test('PandaOS connect asks before switching away from a GitHub sign-in; Back keeps the address', async ({ page }) => {
  await start(page);
  await signInFromHero(page);
  await expect(card(page)).toContainText('Using PandaCode Connect (GitHub sign-in)');
  const box = await openDialog(page);
  await (await chooseHttps(box)).fill('https://relay.example.com');
  await continueToConfirm(box);
  await expect(box.getByRole('heading', { name: 'Switch away from PandaCode Connect?' })).toBeVisible();
  await expect(box).toContainText('signed out of PandaCode Connect (GitHub @octocat) and removed from that device list');
  await expect(box).toContainText('You can switch back any time in Settings → Connections → Remote access.');
  await box.getByRole('button', { name: 'Back' }).click();
  await expect(box.getByLabel('Relay address')).toHaveValue('https://relay.example.com');
  expect(await relayCalls(page, 'remote_relay_connect_start')).toEqual([]);
  await box.getByRole('button', { name: 'Cancel' }).click();
  await expect(box).toBeHidden();
  await expect(connectButton(page)).toBeFocused();
  await expect(hero(page)).toContainText('Signed in as @octocat');
});

test('PandaOS connect Cancel while waiting stops the pairing; Escape closes and cancels too', async ({ page }) => {
  await start(page);
  await manualApproval(page);
  let box = await openDialog(page);
  await (await chooseHttps(box)).fill('https://relay.example.com');
  await continueToConfirm(box);
  await switchAndWait(page, box);
  await box.getByRole('button', { name: 'Cancel' }).click();
  await expect(box.getByLabel('Relay address')).toHaveValue('https://relay.example.com');
  await expect(live(page)).toHaveText('Connecting to PandaOS was cancelled.');
  expect(await relayCalls(page, 'remote_relay_connect_cancel')).toHaveLength(1);
  await expect(card(page)).toContainText(CONNECT_OFF);
  // Escape while waiting closes the dialog, cancels the pairing and returns focus to the card's button.
  await continueToConfirm(box);
  await switchAndWait(page, box);
  await page.keyboard.press('Escape');
  await expect(box).toBeHidden();
  await expect(connectButton(page)).toBeFocused();
  expect(await relayCalls(page, 'remote_relay_connect_cancel')).toHaveLength(2);
  await expect(dialog(page)).toBeVisible();
  box = await openDialog(page);
  await expect(box.getByRole('radio', { name: /SSH \(recommended\)/ })).toBeChecked();
  await expect(await chooseHttps(box)).toHaveValue('');
});

test('PandaOS connect Cancel after the switch already committed shows Done, not cancelled', async ({ page }) => {
  await start(page);
  await manualApproval(page);
  const box = await openDialog(page);
  await (await chooseHttps(box)).fill('https://relay.example.com');
  await continueToConfirm(box);
  await switchAndWait(page, box);
  // The approval lands and the switch commits just before Cancel reaches the native side: nothing is left to cancel.
  await page.evaluate(() => { (window as any).__relayCommitBeforeCancel = true; });
  await box.getByRole('button', { name: 'Cancel' }).click();
  await expect(box.getByRole('heading', { name: /^Connected to relay\.example\.com/ })).toBeVisible();
  await expect(live(page)).not.toHaveText('Connecting to PandaOS was cancelled.');
  expect(await relayCalls(page, 'remote_relay_connect_cancel')).toHaveLength(1);
  await expect(card(page)).toContainText('Using relay.example.com over HTTPS');
  await expect(box.getByLabel('Relay address')).toHaveCount(0);
});

test('PandaOS connect Cancel while starting, then start again: an older start answering late never replaces the new attempt', async ({ page }) => {
  await start(page);
  await manualApproval(page);
  await page.evaluate(() => { (window as any).__relayStartHold = true; });
  const box = await openDialog(page);
  await (await chooseHttps(box)).fill('https://relay.example.com');
  await continueToConfirm(box);
  await box.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(box.getByRole('heading', { name: 'Checking the relay…' })).toBeVisible();
  await expect(box.getByRole('button', { name: 'Cancel' })).toBeFocused();
  await box.getByRole('button', { name: 'Cancel' }).click();
  await expect(live(page)).toHaveText('Connecting to PandaOS was cancelled.');
  await expect(box.getByLabel('Relay address')).toHaveValue('https://relay.example.com');
  // Start again while the first start is still out.
  await continueToConfirm(box);
  await box.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(box.getByRole('heading', { name: 'Checking the relay…' })).toBeVisible();
  const starts = await relayCalls(page, 'remote_relay_connect_start');
  expect(starts).toHaveLength(2);
  const [first, second] = starts.map(call => call.attemptId as string);
  expect(first).not.toEqual(second);
  expect(await relayCalls(page, 'remote_relay_connect_cancel')).toEqual([{ attemptId: first }]);
  // The new start answers first: the dialog waits for that attempt's approval.
  await page.evaluate(() => (window as any).__relayStartReleases[1]());
  await expect(box.getByRole('heading', { name: APPROVE })).toBeVisible();
  await expect.poll(() => relayCalls(page, 'remote_relay_connect_finish')).toEqual([{ attemptId: second }]);
  // Then the cancelled start answers late: ignored (only its own attempt is cancelled again), the new one stays.
  await page.evaluate(() => (window as any).__relayStartReleases[0]());
  await expect.poll(() => relayCalls(page, 'remote_relay_connect_cancel')).toEqual([{ attemptId: first }, { attemptId: first }]);
  await expect(box.getByRole('heading', { name: APPROVE })).toBeVisible();
  await expect(box).toContainText(`sudo panda-connect approve ${REQUEST_ID}`);
  expect(await relayCalls(page, 'remote_relay_connect_finish')).toEqual([{ attemptId: second }]);
  await expect.poll(() => page.evaluate(() => typeof (window as any).__relayApprove)).toBe('function');
  await page.evaluate(() => (window as any).__relayApprove());
  await expect(box.getByRole('heading', { name: /^Connected to relay\.example\.com/ })).toBeVisible();
});

test('PandaOS connect: a backdrop click closes the dialog and cancels the pairing, once', async ({ page }) => {
  await start(page);
  await manualApproval(page);
  const box = await openDialog(page);
  await (await chooseHttps(box)).fill('https://relay.example.com');
  await continueToConfirm(box);
  await switchAndWait(page, box);
  // The shared #dialog closes on a backdrop click (main.ts closeModal -> dialog.close()), not through Cancel or Escape.
  const rect = await box.boundingBox();
  if (!rect) throw new Error('the relay dialog has no box');
  await page.mouse.click(Math.max(2, rect.x / 2), Math.max(2, rect.y / 2));
  await expect(box).toBeHidden();
  // The cancel is sent after the dialog closes, so poll for it (CI saw it land late).
  await expect.poll(() => relayCalls(page, 'remote_relay_connect_cancel')).toHaveLength(1);
  // A late approval from the cancelled attempt changes nothing: this computer still uses PandaCode Connect.
  await page.evaluate(() => (window as any).__relayApprove?.());
  await expect(card(page)).toContainText(CONNECT_OFF);
  expect(await relayCalls(page, 'remote_relay_connect_cancel')).toHaveLength(1);
});

test('PandaOS connect tells a deliberate Deny apart: no blind retry when the fingerprint did not match', async ({ page }) => {
  await start(page);
  await manualApproval(page);
  const box = await openDialog(page);
  await box.getByLabel('Host').fill('203.0.113.10');
  await box.getByLabel('User').fill('panda');
  await continueToConfirm(box);
  await switchAndWait(page, box, 'ssh');
  await page.evaluate(() => (window as any).__relayFail('The pairing request was denied on the approval page.'));
  const alert = box.getByRole('alert');
  await expect(alert.getByRole('heading', { name: 'The pairing request was denied' })).toBeVisible();
  await expect(alert).toContainText('If you denied it because the device name or key fingerprint didn’t match, don’t retry; check you’re connecting to the right server.');
  await expect(alert).not.toContainText('expired');
});

test('PandaOS connect explains an expired code, a non-PandaOS address and an unreachable SSH host, each with Try again', async ({ page }) => {
  await start(page);
  await manualApproval(page);
  const box = await openDialog(page);
  await (await chooseHttps(box)).fill('https://relay.example.com');
  await continueToConfirm(box);
  await switchAndWait(page, box);
  await page.evaluate(text => (window as any).__relayFail(text), EXPIRED);
  const alert = box.getByRole('alert');
  await expect(alert).toContainText('The pairing request expired or was declined');
  await expect(alert).toContainText('Try again, then on your server run sudo panda-connect approve <request id> for the new request');
  await expect(alert).toContainText('Over HTTPS every new device is approved on the server.');
  await shot(page, 'relay-6-expired');
  await expect(box.getByRole('button', { name: 'Try again' })).toBeFocused();
  await box.getByRole('button', { name: 'Try again' }).click();
  await expect(box.getByRole('heading', { name: APPROVE })).toBeVisible();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__relayApprove)).toBe('function');
  await page.evaluate(() => (window as any).__relayApprove());
  await expect(box.getByRole('heading', { name: 'Connected to relay.example.com' })).toBeVisible();
  await box.getByRole('button', { name: 'Done' }).click();
  // Not a PandaOS relay: the start fails before any browser opens; Edit address returns to the form.
  await page.evaluate(() => { (window as any).__relayStartError = 'That address is not a PandaOS relay.'; });
  const again = await openDialog(page);
  await (await chooseHttps(again)).fill('https://example.com');
  await continueToConfirm(again);
  await expect(again.getByRole('heading', { name: 'Switch to another PandaOS relay?' })).toBeVisible();
  await again.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(again.getByRole('alert')).toContainText('That address is not a PandaOS relay');
  // The hint names the PandaOS option that runs the relay and where its unit logs (panda-relay).
  await expect(again.getByRole('alert')).toContainText('services.pandacode-host.relay = "self"; systemctl status panda-relay and journalctl -u panda-relay');
  await expect(again.getByRole('alert')).not.toContainText('pandaos-relay');
  await again.getByRole('button', { name: 'Edit address' }).click();
  await expect(again.getByLabel('Relay address')).toHaveValue('https://example.com');
  // Unreachable over SSH: the hint is about the host, port and network.
  await page.evaluate(() => { (window as any).__relayStartError = 'SSH could not open the tunnel: ssh: connect to host box port 22: Connection refused.'; });
  await again.getByRole('radio', { name: /SSH \(recommended\)/ }).check();
  await again.getByLabel('Host').fill('box.example.com');
  await again.getByLabel('User').fill('root');
  await continueToConfirm(again);
  await again.getByRole('button', { name: 'Switch and open browser' }).click();
  await expect(again.getByRole('alert')).toContainText('Couldn’t reach the server');
  await expect(again.getByRole('alert')).toContainText('Check the host and port');
  // ssh logged in but found no relay: the server's relay is not set up or not running. No relay flags are shown.
  await page.evaluate(() => { (window as any).__relayStartError = 'SSH signed in, but the server has no PandaOS relay id at /run/panda-relay/relay-id. Check that it runs its own relay, and the relay socket under Advanced.'; });
  await again.getByRole('button', { name: 'Try again' }).click();
  await expect(again.getByRole('alert')).toContainText('The server’s relay isn’t ready for SSH');
  await expect(again.getByRole('alert')).toContainText('The server may not run its own relay yet: turn it on from its desktop menu PandaCode Connect › Turn on own relay, or run sudo panda-connect own-relay on there');
  await expect(again.getByRole('alert')).not.toContainText('why it stopped');
  await expect(again.getByRole('alert')).toContainText('journalctl -u panda-relay');
  // Learn how opens the docs section on turning the relay on, in the browser.
  await page.evaluate(() => { const w = window as any; w.__learnOpened = []; w.open = (url: string) => { w.__learnOpened.push(String(url)); return null; }; });
  await again.getByRole('link', { name: 'Learn how to turn on the server’s relay' }).click();
  await expect(again.getByRole('alert')).toBeVisible();
  await expect.poll(() => page.evaluate(() => (window as any).__learnOpened as string[])).toContain('https://github.com/aicodeking/pandacode/blob/pandacode/pandaos-connect/docs/pandaos.md#turning-on-the-servers-own-relay');
  await expect(again.getByRole('alert')).not.toContainText('--id-file');
  // The SSH user is not allowed to use the relay: name connectUsers; the kind prefix is never shown.
  await page.evaluate(() => { (window as any).__relayStartError = 'relay_permission: SSH signed in, but this user may not use the PandaOS relay. On the server, add the user to services.panda-relay.connectUsers, rebuild, then connect again.'; });
  await again.getByRole('button', { name: 'Try again' }).click();
  await expect(again.getByRole('alert')).toContainText('Your SSH user can’t use the server’s relay');
  await expect(again.getByRole('alert')).toContainText('Sign in as the default user panda (it may use the relay). Or let this SSH user use it: add it to services.panda-relay.connectUsers in /etc/pandaos/extra.nix on the server and rebuild');
  await expect(again.getByRole('alert')).toContainText('systemctl status panda-relay');
  await expect(again.getByRole('alert')).not.toContainText('relay_permission');
  // SSH could not sign in: a key, never a password, and Learn how opens the docs on adding an SSH key.
  await page.evaluate(() => { (window as any).__relayStartError = 'SSH could not open the tunnel: panda@box: Permission denied (publickey).'; });
  await again.getByRole('button', { name: 'Try again' }).click();
  await expect(again.getByRole('alert')).toContainText('SSH couldn’t sign in to the server');
  await page.evaluate(() => { (window as any).__learnOpened = []; });
  await again.getByRole('link', { name: 'Learn how to add an SSH key to the server' }).click();
  await expect.poll(() => page.evaluate(() => (window as any).__learnOpened as string[])).toContain('https://github.com/aicodeking/pandacode/blob/pandacode/pandaos-connect/docs/pandaos.md#add-an-ssh-key');
  // No ssh command on this computer: install the OpenSSH client.
  await page.evaluate(() => { (window as any).__relayStartError = 'ssh_missing: Connecting over SSH needs the ssh command, which was not found.'; });
  await again.getByRole('button', { name: 'Try again' }).click();
  await expect(again.getByRole('alert')).toContainText('The OpenSSH client isn’t installed');
  await expect(again.getByRole('alert')).toContainText('Settings → Optional features');
  await expect(again.getByRole('alert')).not.toContainText('ssh_missing');
  // An expired request over SSH never asks for a code.
  await manualApproval(page);
  await again.getByRole('button', { name: 'Try again' }).click();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__relayFail)).toBe('function');
  await page.evaluate(text => (window as any).__relayFail(text), EXPIRED);
  await expect(again.getByRole('alert')).toContainText('approve this computer on the server’s page before the request expires');
  await expect(again.getByRole('alert')).not.toContainText('panda-connect pair');
});

test('PandaOS connect shows the approval link when the browser did not open', async ({ page }) => {
  await page.addInitScript(() => { const w = window as any; w.__opened = []; w.open = (url: string) => { w.__opened.push(String(url)); return null; }; });
  await start(page);
  // The start reply leaves out deviceFingerprint: the dialog falls back to remote_status's device fingerprint.
  await page.evaluate(() => { const w = window as any; w.__relayOpened = false; w.__relayNoDeviceFingerprint = true; });
  await manualApproval(page);
  const box = await openDialog(page);
  await (await chooseHttps(box)).fill('https://relay.example.com');
  await continueToConfirm(box);
  await switchAndWait(page, box, 'https', false);
  await expect(box.getByRole('heading', { name: APPROVE })).toHaveCount(0);
  const link = box.getByRole('link', { name: /^https:\/\/relay\.example\.com\/connect\?request=/ });
  await expect(link).toBeVisible();
  await link.click();
  await expect.poll(() => page.evaluate(() => (window as any).__opened as string[])).toEqual([expect.stringMatching(/^https:\/\/relay\.example\.com\/connect\?request=/)]);
  await expect(box).toBeVisible();
});

test('PandaOS relay status in Remote access: Switch back to PandaCode Connect asks first, then signs out to GitHub', async ({ page }) => {
  await start(page);
  const box = await connectOverHttps(page);
  await box.getByRole('button', { name: 'Show devices' }).click();
  const remote = await remotePanel(page);
  const row = remote.locator('.remote-relay');
  await expect(row).toContainText('Relay: PandaOS');
  await expect(row.locator('code')).toHaveText('https://relay.example.com');
  // A PandaOS relay lets a device remove only itself (403 otherwise): no Revoke on other devices, the server's ways instead.
  await expect(remote.locator('.remote-device').first()).toBeVisible();
  await expect(remote.locator('[data-revoke]')).toHaveCount(0);
  await expect(remote.getByRole('button', { name: /^Revoke / })).toHaveCount(0);
  await expect(remote.locator('[data-pandaos-revoke-note]')).toHaveText('To remove another device from this PandaOS relay, use the server: sudo panda-connect revoke DEVICE-ID (ids: sudo panda-connect devices), or its desktop menu PandaCode Connect › Own relay: connect a device › Revoke device.');
  const how = remote.getByRole('img', { name: 'How to remove Old laptop' });
  await expect(how).toHaveAttribute('aria-description', 'A PandaOS relay lets a device remove only itself. Remove this one on the server: run sudo panda-connect revoke dev-laptop, or use the server desktop menu PandaCode Connect › Own relay: connect a device › Revoke device.');
  await row.getByRole('button', { name: 'Switch back to PandaCode Connect' }).click();
  await expect(row.getByRole('button', { name: 'Switch back to PandaCode Connect' })).toHaveAttribute('aria-expanded', 'true');
  const question = remote.getByRole('group', { name: 'Switch back to PandaCode Connect?' });
  await expect(question).toContainText('Leave relay.example.com?');
  await expect(question.getByRole('button', { name: 'Keep PandaOS' })).toBeFocused();
  await shot(page, 'relay-8-switch-back');
  await question.getByRole('button', { name: 'Keep PandaOS' }).click();
  await expect(row.getByRole('button', { name: 'Switch back to PandaCode Connect' })).toBeFocused();
  expect(await relayCalls(page, 'remote_relay_reset')).toEqual([]);
  await row.getByRole('button', { name: 'Switch back to PandaCode Connect' }).click();
  await remote.getByRole('button', { name: 'Switch back', exact: true }).click();
  await expect(remote.getByRole('button', { name: 'Sign in with GitHub' })).toBeFocused();
  expect(await relayCalls(page, 'remote_relay_reset')).toHaveLength(1);
  await expect(remote.locator('.remote-relay, .remote-relay-confirm')).toHaveCount(0);
  await expect(remote.locator('.remote-device')).toHaveCount(0);
  await dialog(page).getByRole('tab', { name: 'PandaOS', exact: true }).click();
  await expect(card(page)).toContainText(CONNECT_OFF);
  await expect(connectButton(page)).toHaveText('Connect to PandaOS');
});

/** A light audit in the spirit of axe: a named modal, labelled controls, unique ids, no sideways scroll. */
async function auditDialog(page: Page, label: string) {
  const box = relayDialog(page);
  const report = await box.evaluate(node => {
    const controls = [...node.querySelectorAll<HTMLElement>('button, input, select, a[href]')].filter(el => el.getClientRects().length);
    const ids = [...document.querySelectorAll('[id]')].map(el => el.id);
    const scroll = (el: Element) => Math.max(0, el.scrollWidth - el.clientWidth);
    return {
      unnamed: controls.filter(el => {
        const labelled = (el as HTMLInputElement).labels?.length || el.getAttribute('aria-label') || el.getAttribute('aria-labelledby') || el.textContent?.trim();
        return !labelled;
      }).map(el => el.outerHTML.slice(0, 80)),
      duplicateIds: ids.filter((id, index) => id.startsWith('pandaos-relay') && ids.indexOf(id) !== index),
      overflow: Math.max(scroll(node), ...[...node.querySelectorAll('*')].filter(child => child.getClientRects().length && !child.closest('.sr-only')).map(child => {
        const box = child.getBoundingClientRect(), outer = node.getBoundingClientRect();
        return Math.max(0, box.right - outer.right, outer.left - box.left);
      })),
      focusInside: node.contains(document.activeElement),
    };
  });
  expect(report.unnamed, `${label}: unnamed controls`).toEqual([]);
  expect(report.duplicateIds, `${label}: duplicate ids`).toEqual([]);
  expect(report.overflow, `${label}: horizontal overflow (px)`).toBeLessThanOrEqual(1);
  expect(report.focusInside, `${label}: focus inside the dialog`).toBe(true);
}

for (const forcedColors of ['none', 'active'] as const) test(`PandaOS connect at 540×900 @ 160% (${forcedColors === 'active' ? 'Forced Colors' : 'dark'}): every phase reflows, stays labelled and keeps edges`, async ({ page }) => {
  await page.emulateMedia({ forcedColors });
  await start(page, { width: 540, height: 900, scale: 1.6 }, [serverSeed('srv-a', 'workbench-with-a-really-long-device-name-01', '203.0.113.10')]);
  const pane = await panel(page).evaluate(node => node.scrollWidth - node.clientWidth);
  expect(pane, 'PandaOS page horizontal overflow (px)').toBeLessThanOrEqual(0);
  await card(page).scrollIntoViewIfNeeded();
  await shot(page, `relay-0-card-${forcedColors}`);
  await manualApproval(page);
  const box = await openDialog(page);
  await auditDialog(page, 'form');
  await box.locator('.pandaos-relay-advanced summary').click();
  await box.getByLabel('Relay socket on the server').fill('relative/socket');
  await box.getByRole('button', { name: 'Continue' }).click();
  await auditDialog(page, 'form with errors');
  await chooseHttps(box);
  await box.getByRole('button', { name: 'Continue' }).click();
  await auditDialog(page, 'https form with an error');
  await box.getByRole('radio', { name: /SSH \(recommended\)/ }).check();
  await box.getByLabel('Relay socket on the server').fill('');
  await box.getByLabel('Saved PandaOS server').selectOption({ index: 1 });
  await continueToConfirm(box);
  await auditDialog(page, 'confirm');
  await shot(page, `relay-9-narrow-confirm-${forcedColors}`);
  await switchAndWait(page, box, 'ssh');
  await auditDialog(page, 'waiting');
  await page.evaluate(text => (window as any).__relayFail(text), EXPIRED);
  await expect(box.getByRole('alert')).toBeVisible();
  await auditDialog(page, 'error');
  if (await page.evaluate(() => matchMedia('(forced-colors: active)').matches)) {
    const edge = await box.locator('.pandaos-relay-error').evaluate(node => getComputedStyle(node).borderLeftStyle);
    expect(edge).toBe('solid');
  }
  await box.getByRole('button', { name: 'Try again' }).click();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__relayApprove)).toBe('function');
  await page.evaluate(() => (window as any).__relayApprove());
  await expect(box.getByRole('button', { name: 'Show devices' })).toBeFocused();
  await auditDialog(page, 'done');
});

test('PandaOS connect copy buttons: the approve command while waiting and the grant Full command on Done, named and announced', async ({ page }) => {
  await stubClipboard(page);
  await start(page);
  await manualApproval(page);
  const box = await openDialog(page);
  await (await chooseHttps(box)).fill('https://relay.example.com');
  await continueToConfirm(box);
  await switchAndWait(page, box);
  const approve = box.getByRole('button', { name: 'Copy the approve command' });
  await expect(approve).toHaveText('Copy');
  await approve.focus();
  await approve.press('Enter');
  expect(await clipboardWrites(page)).toEqual([`sudo panda-connect approve ${REQUEST_ID}`]);
  await expect(live(page)).toHaveText(`Copied: sudo panda-connect approve ${REQUEST_ID}`);
  // The button says so too, then goes back to Copy; focus stays on it.
  await expect(box.getByRole('button', { name: 'Copied the approve command' })).toHaveText('Copied');
  await expect(box.getByRole('button', { name: 'Copied the approve command' })).toBeFocused();
  await expect(approve).toHaveText('Copy', { timeout: 4000 });
  await page.evaluate(() => (window as any).__relayApprove());
  await expect(box.getByRole('heading', { name: /^Connected to / })).toBeVisible();
  const deviceId = (await box.locator('[data-relay-device-id]').textContent())?.trim() ?? '';
  expect(deviceId).not.toBe('');
  const command = box.locator('[data-relay-grant-command]');
  await expect(command).toHaveText(`sudo panda-connect grant ${deviceId} full`);
  await box.getByRole('button', { name: 'Copy the grant Full command' }).click();
  expect(await clipboardWrites(page)).toEqual([`sudo panda-connect approve ${REQUEST_ID}`, `sudo panda-connect grant ${deviceId} full`]);
  await expect(live(page)).toHaveText(`Copied: sudo panda-connect grant ${deviceId} full`);
  const grant = box.getByRole('button', { name: /^Copy(ed)? the grant Full command$/ });
  await page.evaluate(() => {
    const w = window as any;
    (navigator.clipboard as any).writeText = async () => {
      w.__clipboardStartedInClick = w.__dispatchingCopy;
      throw new Error('denied');
    };
    w.__fallbackCopies = [];
    document.execCommand = command => {
      if (command !== 'copy') return false;
      const field = document.querySelector<HTMLTextAreaElement>('dialog[open] textarea[readonly]');
      if (!field || field.selectionStart !== 0 || field.selectionEnd !== field.value.length) return false;
      w.__fallbackCopies.push(field.value);
      return true;
    };
  });
  await grant.evaluate((button: HTMLButtonElement) => {
    const w = window as any;
    button.focus();
    w.__dispatchingCopy = true;
    try { button.click(); } finally { w.__dispatchingCopy = false; }
  });
  await expect.poll(() => page.evaluate(() => (window as any).__fallbackCopies)).toEqual([`sudo panda-connect grant ${deviceId} full`]);
  expect(await page.evaluate(() => (window as any).__clipboardStartedInClick)).toBe(true);
  await expect(live(page)).toHaveText(`Copied: sudo panda-connect grant ${deviceId} full`);
  await expect(grant).toBeFocused();
  // When neither clipboard path works, the command stays available for manual copy.
  await page.evaluate(() => { document.execCommand = () => false; });
  await grant.click();
  await expect(live(page)).toHaveText(/Couldn’t copy\..*Please select the text and copy it manually\./);
  await expect(command).toHaveText(`sudo panda-connect grant ${deviceId} full`);
});

test('PandaOS connect at 1024×600: the HTTPS waiting step scrolls its body while the title and Close stay in view', async ({ page }) => {
  await start(page, { width: 1024, height: 600 });
  await manualApproval(page);
  const box = await openDialog(page);
  await (await chooseHttps(box)).fill('https://relay.example.com');
  await continueToConfirm(box);
  await switchAndWait(page, box);
  const title = box.getByRole('heading', { name: 'Connect to PandaOS', level: 2 }), close = box.getByRole('button', { name: 'Close dialog' });
  const body = box.locator('.pandaos-relay-body');
  const metrics = () => box.evaluate(el => {
    const scroller = el.querySelector<HTMLElement>('.pandaos-relay-body')!, rect = el.getBoundingClientRect();
    return { dialogScrolls: el.scrollHeight > el.clientHeight + 1, bodyScrolls: scroller.scrollHeight > scroller.clientHeight + 1,
      inViewport: rect.top >= 0 && rect.bottom <= window.innerHeight + 0.5, sideways: el.scrollWidth > el.clientWidth + 1 };
  });
  // The step is taller than the window allows: the body scrolls, never the dialog, and nothing scrolls sideways.
  expect(await metrics()).toEqual({ dialogScrolls: false, bodyScrolls: true, inViewport: true, sideways: false });
  const inView = async (locator: Locator) => {
    const [rect, frame] = [await locator.boundingBox(), await box.boundingBox()];
    expect(rect && frame && rect.y >= frame.y && rect.y + rect.height <= frame.y + frame.height + 0.5).toBe(true);
  };
  await body.evaluate(el => { el.scrollTop = el.scrollHeight; });
  await expect.poll(() => body.evaluate(el => el.scrollTop)).toBeGreaterThan(0);
  await inView(title); await inView(close);
  await expect(close).toBeVisible();
  // The step's own controls are reached by scrolling the body: Cancel and the copy button.
  const cancel = box.getByRole('button', { name: 'Cancel' });
  await cancel.scrollIntoViewIfNeeded();
  await inView(cancel); await inView(title);
  await box.getByRole('button', { name: 'Copy the approve command' }).scrollIntoViewIfNeeded();
  await inView(close);
  await close.click();
  await expect(box).toBeHidden();
});
