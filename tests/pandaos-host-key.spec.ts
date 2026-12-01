import { expect, test, type Locator, type Page } from '@playwright/test';
import { connectSeed, panel, shot, start as startPage } from './pandaos-test-helpers';

/* Connect to PandaOS over SSH, first contact with a server (src/pandaos-host-key.ts): the tunnel's ssh never accepts a new
 * host key by itself, so the dialog fetches the key, shows its SHA256 fingerprint to compare with what `panda-connect info` prints,
 * and adds it only after Trust; a changed key is replaced only after the user types the end of its fingerprint as the
 * server prints it (checked natively against the scanned key), and never silently. Mocked by src/preview-relay.ts (`__relayHostKeyBlocker` makes a changed key not replaceable from the app):
 * `__relayHostKey = 'unknown' | 'changed'` makes the SSH start stop at the host key until it is trusted,
 * `__relayHostKeyScanError` fails one scan, `__relayHostKeyHold` holds a scan until `__relayHostKeyRelease()`. */
test.describe.configure({ timeout: 60_000 });

/** src/preview-relay.ts PREVIEW_HOST_KEY_FINGERPRINT. */
const HOST_KEY_FP = 'SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU';
const relayDialog = (page: Page) => page.getByRole('dialog', { name: 'Connect to PandaOS' });
const live = (page: Page) => relayDialog(page).locator('[data-relay-live]');
const calls = (page: Page, command: string): Promise<any[]> => page.evaluate(name => ((window as any).__relayCalls ?? [])
  .filter((call: any) => call.command === name).map((call: any) => call.args), command);

async function start(page: Page, hostKey: 'unknown' | 'changed', boot: Parameters<typeof startPage>[1] = {}) {
  await startPage(page, boot, [connectSeed('relay-box', 'relay-box')]);
  await page.evaluate(state => { const w = window as any; w.__relayHostKey = state; w.__relayManual = true; }, hostKey);
}
/** Opens the dialog, fills SSH details and switches: the start stops at the host key. */
async function connectOverSsh(page: Page): Promise<Locator> {
  await panel(page).locator('.pandaos-relay-card').getByRole('button', { name: 'Connect to PandaOS' }).click();
  const box = relayDialog(page);
  await expect(box).toBeVisible();
  await box.getByLabel('Host').fill('box.example.com');
  await box.getByLabel('User').fill('panda');
  await box.getByLabel('Port').fill('2222');
  await box.getByRole('button', { name: 'Continue' }).click();
  await box.getByRole('button', { name: 'Switch and open browser' }).click();
  return box;
}
const ENDPOINT = { kind: 'ssh', host: 'box.example.com', user: 'panda', port: 2222 };

test('PandaOS host key: a new server’s SSH key: fingerprint to compare with panda-connect info, Trust adds it, then the browser approval', async ({ page }) => {
  await start(page, 'unknown');
  const box = await connectOverSsh(page);
  const title = box.getByRole('heading', { name: 'Check the server’s SSH key' });
  await expect(title).toBeFocused();
  await expect(box).toContainText('This computer hasn’t connected to [box.example.com]:2222 over SSH before.');
  await expect(box).toContainText('on the server, open its desktop menu PandaCode Connect › SSH host key fingerprint (or run panda-connect info) and compare the SSH host key fingerprint it shows with this one');
  const group = box.getByRole('group', { name: 'ED25519 key fingerprint' });
  await expect(group.locator('code')).toHaveText(HOST_KEY_FP);
  await expect(box.locator('[data-hostkey-fallback]')).toContainText('On an older PandaOS without that menu entry or panda-connect info, run ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub on the server instead.');
  await expect(box).not.toContainText('relay is off');
  await expect(box).toContainText('adds it to ~/.ssh/known_hosts and connects');
  await expect(live(page)).toHaveText('Compare the ED25519 key fingerprint with the one your server shows (its desktop menu PandaCode Connect › SSH host key fingerprint, or panda-connect info) before you trust it.');
  expect(await calls(page, 'remote_relay_host_key_scan')).toEqual([{ endpoint: ENDPOINT }]);
  expect(await calls(page, 'remote_relay_host_key_trust'), 'nothing is trusted before the click').toEqual([]);
  await shot(page, 'hostkey-1-confirm');
  await box.getByRole('button', { name: 'Trust and connect' }).click();
  // Trusted: the connect runs again by itself and reaches the browser approval.
  await expect(box.getByRole('heading', { name: 'Approve in your browser' })).toBeVisible();
  expect(await calls(page, 'remote_relay_host_key_trust')).toEqual([{ scanId: expect.any(String) }]);
  expect(await calls(page, 'remote_relay_connect_start')).toHaveLength(2);
  await expect.poll(() => page.evaluate(() => typeof (window as any).__relayApprove)).toBe('function');
  await page.evaluate(() => (window as any).__relayApprove());
  await expect(box.getByRole('heading', { name: 'Connected to box.example.com' })).toBeVisible();
});

test('PandaOS host key: a changed SSH key is replaced in the app only after the end of its fingerprint is typed', async ({ page }) => {
  await start(page, 'changed');
  const box = await connectOverSsh(page);
  const alert = box.getByRole('alert');
  await expect(alert).toContainText('The server’s SSH key has changed');
  await expect(box.getByRole('heading', { name: 'The server’s SSH key has changed' })).toBeFocused();
  await expect(alert).toContainText('PandaCode replaces the saved key only after you confirm the new one is your server’s');
  await expect(alert).toContainText('~/.ssh/known_hosts:3');
  await expect(box.getByRole('group', { name: 'Key the server sends now (ED25519)' }).locator('code')).toHaveText(HOST_KEY_FP);
  await expect(box).not.toContainText('ssh-keygen -R');
  await expect(box).not.toContainText('terminal');
  await expect(box.getByRole('button', { name: /Trust/ })).toHaveCount(0);
  await expect(live(page)).toHaveText('Warning: the server’s SSH key has changed. Compare the new fingerprint with the server before you replace the saved key.');
  await shot(page, 'hostkey-2-changed');
  // Replace… only opens the confirmation: nothing is replaced yet.
  await box.getByRole('button', { name: 'Replace saved key…' }).click();
  const confirmTitle = box.getByRole('heading', { name: 'Replace the saved SSH key?' });
  await expect(confirmTitle).toBeVisible();
  const typed = box.getByLabel('End of the ED25519 fingerprint from panda-connect info');
  await expect(typed).toBeFocused();
  await expect(box).not.toContainText(HOST_KEY_FP);
  await expect(box).toContainText('keeps the previous file as ~/.ssh/known_hosts.old');
  expect(await calls(page, 'remote_relay_host_key_replace'), 'nothing is replaced before the second click').toEqual([]);
  await shot(page, 'hostkey-3-replace-confirm');
  // Back returns to the warning; still nothing written.
  await box.getByRole('button', { name: 'Back' }).click();
  await expect(box.getByRole('heading', { name: 'The server’s SSH key has changed' })).toBeFocused();
  expect(await calls(page, 'remote_relay_host_key_replace')).toEqual([]);
  await box.getByRole('button', { name: 'Replace saved key…' }).click();
  // Too short: refused here, nothing sent.
  await typed.fill('4UvCOqU');
  await box.getByRole('button', { name: 'Replace and connect' }).click();
  await expect(box.locator('[data-hostkey-typed-error]')).toHaveText('Type at least the last 8 characters of the fingerprint panda-connect info prints on the server.');
  await expect(typed).toHaveAttribute('aria-invalid', 'true');
  await expect(typed).toHaveValue('4UvCOqU');
  expect(await calls(page, 'remote_relay_host_key_replace')).toEqual([]);
  // Not the end of the scanned key: the native side refuses, the scan stays to type again.
  await typed.fill('r4UvCOqX');
  await box.getByRole('button', { name: 'Replace and connect' }).click();
  await expect(box.locator('[data-hostkey-typed-error]')).toContainText('That is not the end of the key the server sent.');
  await expect(live(page)).toContainText('That is not the end of the key the server sent.');
  // The right end, as panda-connect info prints it.
  await typed.fill(HOST_KEY_FP.slice(-12));
  await box.getByRole('button', { name: 'Replace and connect' }).click();
  await expect(box.getByRole('heading', { name: 'Approve in your browser' })).toBeVisible();
  expect(await calls(page, 'remote_relay_host_key_replace')).toEqual([
    { scanId: expect.any(String), typed: 'r4UvCOqX' },
    { scanId: expect.any(String), typed: HOST_KEY_FP.slice(-12) },
  ]);
  expect(await calls(page, 'remote_relay_host_key_trust'), 'a changed key is never trusted beside the old one').toEqual([]);
  expect(await calls(page, 'remote_relay_connect_start')).toHaveLength(2);
});

test('PandaOS host key: a changed key PandaCode cannot edit says why and keeps the manual steps; Check again never writes', async ({ page }) => {
  await start(page, 'changed');
  await page.evaluate(() => { (window as any).__relayHostKeyBlocker = 'The saved key is in a system-wide file (/etc/ssh/ssh_known_hosts:4), which PandaCode doesn’t edit. Ask the computer’s administrator to remove that entry.'; });
  const box = await connectOverSsh(page);
  await expect(box.getByRole('heading', { name: 'The server’s SSH key has changed' })).toBeFocused();
  await expect(box).toContainText('PandaCode can’t replace it here: The saved key is in a system-wide file (/etc/ssh/ssh_known_hosts:4)');
  await expect(box).toContainText('ssh-keygen -R "[box.example.com]:2222"');
  await expect(box.getByRole('button', { name: /Replace|Trust/ })).toHaveCount(0);
  await expect(live(page)).toHaveText('Warning: the server’s SSH key has changed. PandaCode can’t replace the saved key itself.');
  await box.getByRole('button', { name: 'Check again' }).click();
  await expect.poll(() => calls(page, 'remote_relay_host_key_scan').then(list => list.length)).toBe(2);
  await expect(box.getByRole('heading', { name: 'The server’s SSH key has changed' })).toBeVisible();
  expect(await calls(page, 'remote_relay_host_key_trust')).toEqual([]);
  expect(await calls(page, 'remote_relay_host_key_replace')).toEqual([]);
  await box.getByRole('button', { name: 'Edit address' }).click();
  await expect(box.getByLabel('Host')).toHaveValue('box.example.com');
});

test('PandaOS host key: a refused replace returns to the warning with the reason and no Replace button', async ({ page }) => {
  await start(page, 'changed');
  await page.evaluate(() => { (window as any).__relayHostKeyReplaceError = 'host_key_changed: The key box.example.com sends now is marked as revoked on this computer. PandaCode will not trust it.'; });
  const box = await connectOverSsh(page);
  await box.getByRole('button', { name: 'Replace saved key…' }).click();
  await box.getByLabel('End of the ED25519 fingerprint from panda-connect info').fill(HOST_KEY_FP.slice(-8));
  await box.getByRole('button', { name: 'Replace and connect' }).click();
  await expect(box.getByRole('heading', { name: 'The server’s SSH key has changed' })).toBeFocused();
  await expect(box).toContainText('PandaCode can’t replace it here: The key box.example.com sends now is marked as revoked');
  await expect(box.getByRole('button', { name: /Replace/ })).toHaveCount(0);
  expect(await calls(page, 'remote_relay_connect_start')).toHaveLength(1);
});

test('PandaOS host key: Cancel never trusts; a failed scan says so and Try again checks again', async ({ page }) => {
  await start(page, 'unknown');
  await page.evaluate(() => { (window as any).__relayHostKeyScanError = 'The server did not send its SSH host key in time.'; });
  const box = await connectOverSsh(page);
  await expect(box.getByRole('alert')).toContainText('Couldn’t check the server’s SSH key');
  await expect(box.getByRole('alert')).toContainText('The server did not send its SSH host key in time.');
  await expect(box.getByRole('button', { name: 'Try again' })).toBeFocused();
  await box.getByRole('button', { name: 'Try again' }).click();
  await expect(box.getByRole('heading', { name: 'Check the server’s SSH key' })).toBeFocused();
  await box.getByRole('button', { name: 'Cancel' }).click();
  await expect(box.getByLabel('Host')).toHaveValue('box.example.com');
  expect(await calls(page, 'remote_relay_host_key_trust')).toEqual([]);
  expect(await calls(page, 'remote_relay_connect_start')).toHaveLength(1);
});

test('PandaOS host key: leaving while the key is fetched drops the late reply', async ({ page }) => {
  await start(page, 'unknown');
  await page.evaluate(() => { (window as any).__relayHostKeyHold = true; });
  const box = await connectOverSsh(page);
  await expect(box.getByRole('heading', { name: 'Checking the server’s SSH key…' })).toBeVisible();
  await expect(box.getByRole('button', { name: 'Cancel' })).toBeFocused();
  await box.getByRole('button', { name: 'Cancel' }).click();
  await expect(box.getByLabel('Host')).toBeVisible();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__relayHostKeyRelease)).toBe('function');
  await page.evaluate(() => (window as any).__relayHostKeyRelease());
  await page.waitForTimeout(150);
  await expect(box.getByLabel('Host')).toBeVisible();
  await expect(box.getByRole('heading', { name: 'Check the server’s SSH key' })).toHaveCount(0);
});

test('PandaOS host key: the host-key steps reflow at 540×900 @ 160% and keep every control named', async ({ page }) => {
  await start(page, 'unknown', { width: 540, height: 900, scale: 1.6 });
  const box = await connectOverSsh(page);
  await expect(box.getByRole('heading', { name: 'Check the server’s SSH key' })).toBeFocused();
  const report = () => box.evaluate(node => {
    const controls = [...node.querySelectorAll<HTMLElement>('button, input, select, a[href]')].filter(el => el.getClientRects().length);
    return {
      unnamed: controls.filter(el => !(el.getAttribute('aria-label') || el.textContent?.trim() || (el as HTMLInputElement).labels?.length)).length,
      overflow: Math.max(0, ...[...node.querySelectorAll('*')].filter(child => child.getClientRects().length && !child.closest('.sr-only'))
        .map(child => child.getBoundingClientRect().right - node.getBoundingClientRect().right)),
      focusInside: node.contains(document.activeElement),
    };
  });
  for (const label of ['confirm', 'changed']) {
    const result = await report();
    expect(result.unnamed, `${label}: unnamed controls`).toBe(0);
    expect(result.overflow, `${label}: horizontal overflow (px)`).toBeLessThanOrEqual(1);
    expect(result.focusInside, `${label}: focus inside`).toBe(true);
    if (label === 'confirm') {
      await page.evaluate(() => { (window as any).__relayHostKey = 'changed'; });
      await box.getByRole('button', { name: 'Cancel' }).click();
      await box.getByRole('button', { name: 'Continue' }).click();
      await box.getByRole('button', { name: 'Switch and open browser' }).click();
      await expect(box.getByRole('heading', { name: 'The server’s SSH key has changed' })).toBeFocused();
    }
  }
});
