import { expect, test } from '@playwright/test';
import {
  BOAT_KEY, calls, chooseMode, clipboardWrites, configureRemote, containsAll, continueTo, CURL, dialog, errorFor,
  expectPosixBoatAccount, gateSaves, holdSaves, expectAttestedDd, expectBoatFieldErrors, expectFieldError, expectPill, expectPosixBoatCli, expectPsHttpsGet,
  expectRemoteValidation, expectSshProbeTones, expectWindowsBoatCli, fill, fleet, GREETER_NOTE, guideCode, guideStep, mockPandaOs,
  expectLaunchThenReview, hero, openPrompt, os, pandaosCalls, pill, PINNED_RUNBOOK, previewCall, POSIX_HEALTHZ, promptCode, quickClicks,
  recordCalls, safetyGateCount, scrollToPhase, settle, slotEm, SSH_ERRORS, sshErrorLines, stageTitle, start, startWizard, stepIds,
  stubClipboard, expectT3Update, toggleLabel, USB_ISO, V0_2_0_SHA, walkTo, expectCopyLabel, watchLive, wizard,
} from './pandaos-test-helpers';
import {
  expectNoShift, expectShellPinned, expectStep1Gate, harnessLabels, rects, backTour, shellPin, sshLayout, tabTo,
} from './pandaos-a11y-helpers';
test.describe.configure({ timeout: 60_000 });
test('PandaOS Connect on a self-hosted boat server requires an access method or an agent CLI', async ({ page }) => {
  await startWizard(page, 'connect', 'Configure');
  const setup = wizard(page), accessError = setup.locator('#pandaos-access-error');
  await setup.getByRole('radio', { name: /Self-hosted boat server/ }).click();
  for (const enabled of await setup.locator('.pandaos-toggle-card:has(input:checked)').all()) await enabled.click();
  for (const enabled of await setup.locator('[data-cli][aria-pressed="true"]').all()) await enabled.click();
  for (const action of ['next', 'save']) {
    await setup.locator(`[data-action="${action}"]`).click();
    await expect(accessError).toHaveText('Pick a way to reach the box to continue.');
    await expect(stageTitle(page)).toHaveText('Configure');
    expect(await pandaosCalls(page, 'pandaos_save_target')).toHaveLength(0);
  }
  await toggleLabel(page, 'pandaConnect').click();
  await expect(accessError).toBeEmpty();
  await toggleLabel(page, 'pandaConnect').click();
  await setup.locator('[data-cli="codex"]').click();
  await expect(accessError).toBeEmpty();
  await continueTo(page, 'Walkthrough');
  expect(await pandaosCalls(page, 'pandaos_save_target')).toHaveLength(1);
});
test('PandaOS remote install: validate, replace stale SSH checks, auto-save, walk through and launch', async ({ page }) => {
  await mockPandaOs(page, 'pandaos_probe_ssh', `
    if (args.port === 2222) {
      const reply = await new Promise(resolve => { window.__releaseOldSsh = resolve; });
      requestAnimationFrame(() => { window.__oldSshDelivered = true; });
      return reply;
    }
  `);
  await start(page);
  await expectStep1Gate(page);
  await expect(wizard(page).getByText('What gets set up')).toHaveCount(0);
  await chooseMode(page, 'install-remote');
  const preview = wizard(page).locator('.pandaos-preview');
  await expect(preview.locator('li')).toHaveCount(3);
  await expect(preview).toContainText('Boots the NixOS installer and asks before every disk write');
  await continueTo(page, 'Configure');
  await expect(wizard(page).locator('[data-profile="server"]')).toHaveAttribute('aria-checked', 'true');
  await expect(wizard(page).locator('[data-seg="installMethod"][data-value="kexec"]')).toHaveAttribute('aria-pressed', 'true');
  await expectRemoteValidation(page);
  await fill(page, '#pandaos-device', 'srv-01');
  await fill(page, '#pandaos-ssh-host', '203.0.113.10');
  await fill(page, '#pandaos-domain', 'boat.example.com');
  await fill(page, '#pandaos-email', 'ops@example.com');
  await expectSshProbeTones(page);
  await fill(page, '#pandaos-ssh-host', '203.0.113.10');
  expect(await pandaosCalls(page, 'pandaos_save_target')).toHaveLength(0);
  await continueTo(page, 'Walkthrough');
  const saved = fleet(page).locator('.pandaos-target');
  await expect(saved.locator('.pandaos-target-head strong')).toHaveText('srv-01');
  await expect(saved.locator('.pandaos-target-where')).toHaveText('root@203.0.113.10 · kexec · api.boat.example.com');
  const [first] = await pandaosCalls(page, 'pandaos_save_target');
  expect(first.target).toMatchObject({
    name: 'srv-01', mode: 'install-remote', profile: 'server', host: '203.0.113.10', sshUser: 'root', sshPort: 22,
    installMethod: 'kexec', domain: 'boat.example.com', acmeEmail: 'ops@example.com', boatApiUrl: '',
  });
  await expect(guideCode(page, 'kexec')).toContainText('KEXEC_SHA256=8c08e3459f28ad2d7cf931ea6075415ef92f5b59ba5d15a10ac60b093f4c1c52');
  await expect(guideCode(page, 'install')).toContainText('./pi/bin/panda-install --profile server --build');
  await expect(guideCode(page, 'install')).not.toContainText('--yes');
  const total = await wizard(page).locator('.pandaos-guide-step').count();
  const topMeter = wizard(page).locator('.pandaos-guide-bar [role="progressbar"]');
  await expect(topMeter).toHaveAttribute('aria-label', `0 of ${total} steps done`);
  await expect(wizard(page).getByRole('checkbox', { name: 'Test SSH and the hardware Done' })).not.toBeChecked();
  await wizard(page).locator('#pandaos-check-preflight').check();
  await expect(topMeter).toHaveAttribute('aria-valuenow', '1');
  await expect(saved.locator('.pandaos-progress small')).toHaveText(`1/${total} steps`);
  await expect.poll(async () => (await pandaosCalls(page, 'pandaos_save_target')).at(-1)?.target.checkedSteps).toEqual(['preflight']);
  const [created, ...later] = await pandaosCalls(page, 'pandaos_save_target');
  expect(created.target.id).toBeUndefined();
  expect(new Set(later.map(args => args.target.id))).toEqual(new Set(['pandaos-1']));
  await continueTo(page, 'Launch agent');
  await expectLaunchThenReview(page);
});
test('PandaOS editing the SSH host during Continue autosave keeps the wizard on Configure', async ({ page }) => {
  await holdSaves(page);
  await start(page);
  await configureRemote(page);
  const release = await gateSaves(page), next = wizard(page).locator('button[data-action="next"]');
  await next.click();
  await expect(next).toHaveAttribute('aria-busy', 'true');
  await expect.poll(() => pandaosCalls(page, 'pandaos_save_target')).toMatchObject([{ target: { host: '203.0.113.10' } }]);
  await fill(page, '#pandaos-ssh-host', '198.51.100.7');
  await release();
  await expect(fleet(page).locator('.pandaos-target-where')).toContainText('root@203.0.113.10');
  await expect(stageTitle(page)).toHaveText('Configure');
  await expect(wizard(page).locator('#pandaos-ssh-host')).toHaveValue('198.51.100.7');
});
test('PandaOS R12 1440×900: Choose → Configure → Walkthrough → Launch, and hero Discard never scroll the Settings shell; Back stays put', async ({ page }) => {
  await start(page, { width: 1440, height: 900 });
  const first = await shellPin(page), pinned = (label: string) => expectShellPinned(page, first, label);
  expect(first.top).toBeGreaterThanOrEqual(0);
  await pinned('Choose');
  await chooseMode(page, 'install-remote');
  await pinned('Choose picked');
  await continueTo(page, 'Configure');
  await pinned('Configure');
  for (const [id, value] of [['device', 'srv-01'], ['ssh-host', '203.0.113.10'], ['domain', 'boat.example.com'], ['email', 'ops@example.com']]) await fill(page, `#pandaos-${id}`, value);
  await pinned('Configure filled');
  const heroAsk = hero(page).getByRole('group', { name: /^Discard unsaved changes to .+ and start a new setup\?$/ });
  await hero(page).getByRole('button', { name: 'New setup wizard' }).click();
  await pinned('hero Discard open');
  await heroAsk.getByRole('button', { name: 'Keep editing' }).click();
  await expect(heroAsk).toBeHidden();
  await pinned('hero Discard closed');
  await continueTo(page, 'Walkthrough');
  await pinned('Walkthrough');
  await continueTo(page, 'Launch agent');
  await pinned('Launch agent');
  await backTour(page, pinned);
});
for (const operation of ['install-remote', 'install-usb'] as const) for (const action of ['launch', 'review'] as const) test(`PandaOS R23 ${operation} ${action} creates an Ask first chat and refuses escalation`, async ({ page }) => {
  await recordCalls(page);
  await start(page);
  if (operation === 'install-remote') await configureRemote(page, 'Launch agent');
  else await walkTo(page, operation, 'Launch agent');
  const approvals = wizard(page).getByRole('group', { name: 'Approvals' });
  const launch = wizard(page).locator('[data-action="launch"]'), review = wizard(page).getByRole('button', { name: 'Review in chat' });
  await wizard(page).locator('[data-action="toggle-harnesses"]').click();
  await wizard(page).getByRole('radio', { name: 'Codex', exact: true }).click();
  await expect(launch).toBeDisabled();
  await expect(review).toBeDisabled();
  await expect(wizard(page).locator('#pandaos-approval-note')).toHaveText('OS installs require a harness that prompts before commands. Choose a prompting harness or copy the prompt below.');
  await openPrompt(page);
  await expect(wizard(page).getByRole('button', { name: 'Copy prompt: agent instructions' })).toBeEnabled();
  await wizard(page).getByRole('radio', { name: 'Claude Code', exact: true }).click();
  for (const name of ['Auto', 'Full access']) {
    await expect(approvals.getByRole('button', { name })).toBeDisabled();
    await expect(approvals.getByRole('button', { name })).toHaveAccessibleDescription(/Disabled for OS installs so you approve the exact target disk before wiping\./);
  }
  await expect(approvals.getByRole('button', { name: 'Ask first', pressed: true })).toBeEnabled();
  await (action === 'launch' ? launch : review).click();
  await expect(dialog(page)).toBeHidden();
  const name = operation === 'install-remote' ? 'srv-01' : 'pandaos', title = `PandaOS setup · ${name}`;
  const prompt = page.locator('#prompt');
  if (action === 'launch') {
    await expect.poll(() => calls(page, 'send_message')).toEqual([expect.objectContaining({ text: expect.stringContaining('Hard safety gates') })]);
  } else {
    await expect(prompt).toHaveValue(/Hard safety gates/);
    expect(await calls(page, 'send_message')).toEqual([]);
  }
  expect(await calls(page, 'chat_create')).toEqual([]);
  expect(await pandaosCalls(page, 'pandaos_create_install_chat')).toEqual([
    expect.objectContaining({ operation, provider: 'claude', host: operation === 'install-remote' ? '203.0.113.10' : name, title }),
  ]);
  const sessionId = await prompt.getAttribute('data-session-id');
  for (const mode of ['auto', 'full']) {
    await expect(previewCall(page, 'update_session', { sessionId, mode }))
      .rejects.toThrow(/Error: PandaOS OS-install chats stay locked in Ask first mode so every disk-writing command requires your approval\.$/m);
  }
  for (const command of ['architect_enable', 'architect_configure', 'architect_start']) {
    await expect(previewCall(page, command, { sessionId })).rejects.toThrow(/(?:^|page\.evaluate: )Error: PandaOS OS-install chats cannot use Agent Teams or background full-access workers so every disk-writing command stays behind Ask first approval\.$/m);
  }
  expect(await previewCall(page, 'list_sessions', {})).toContainEqual(expect.objectContaining({ id: sessionId, title, mode: 'ask' }));
});
test('PandaOS boat server: private keys, focus, and Disconnect follows the returned connection state', async ({ page }) => {
  await recordCalls(page, { keepFirstBoatDisconnect: true });
  await startWizard(page, 'boat-server', 'Configure');
  await expect(wizard(page).locator('#pandaos-device, #pandaos-ssh-host')).toHaveCount(0);
  const health = wizard(page).getByRole('button', { name: 'Check /healthz' });
  const url = wizard(page).locator('#pandaos-boat-url'), key = wizard(page).locator('#pandaos-boat-key');
  await fill(page, '#pandaos-boat-url', 'https://unreachable.test/api/v1');
  await health.click();
  await expectPill(page, 'danger', 'Could not reach the boat API. Check the address and your network.');
  await fill(page, '#pandaos-boat-url', 'https://api.boat.example.com/api/v1');
  await health.click();
  await expect(pill(page)).toContainText('HTTP 200');
  expect((await pandaosCalls(page, 'pandaos_probe_boat')).map(args => args.apiUrl)).toEqual(['https://unreachable.test/api/v1', 'https://api.boat.example.com/api/v1']);
  await expectBoatFieldErrors(page, url, key);
  const disconnect = wizard(page).locator('button[data-action="boat-disconnect"]');
  await wizard(page).getByRole('button', { name: 'Connect boat server' }).press('Enter');
  await expect(wizard(page).getByText('boat is connected')).toBeVisible();
  await expect(disconnect).toBeFocused();
  expect(await calls(page, 'cloud_connect')).toEqual([{ provider: 'boat', key: BOAT_KEY, options: { apiUrl: 'https://api.boat.example.com/api/v1' } }]);
  await expect(hero(page)).toContainText('boat server · Connected to');
  await expect(hero(page).locator('.pandaos-topology')).toHaveAttribute('data-state', 'live');
  await continueTo(page, 'Walkthrough');
  expect(await stepIds(page)).toEqual(['healthz', 'boat-cli', 'boat-login', 'boat-whoami', 'boat-connect']);
  await expect(wizard(page).locator('.pandaos-phase')).toHaveCount(0);
  await expect(wizard(page).locator('.pandaos-guide-bar .pandaos-progress small')).toHaveText('1/5 steps');
  await expect(guideStep(page, 'boat-connect').locator('.pandaos-detected')).toHaveText('Detected');
  await containsAll(guideCode(page, 'healthz'), POSIX_HEALTHZ);
  await expectPosixBoatAccount(guideCode(page, 'boat-login'), 'https://api.boat.example.com/v1/me', 'login');
  await expectPosixBoatAccount(guideCode(page, 'boat-whoami'), 'https://api.boat.example.com/v1/me', 'verify');
  for (const args of await pandaosCalls(page, 'pandaos_save_target')) {
    expect(JSON.stringify(args)).not.toContain(BOAT_KEY);
    expect(args.target.boatApiUrl).toBe('https://api.boat.example.com/api/v1');
  }
  expect(JSON.stringify(await page.evaluate(() => (window as any).__pandaosCalls))).not.toContain(BOAT_KEY);
  await wizard(page).locator('[data-step="1"]').click();
  const actionRow = () => rects(page, '.pandaos-wizard .pandaos-actions > button, .pandaos-wizard .pandaos-connected');
  const beforeAsk = await actionRow();
  await disconnect.click();
  const confirm = wizard(page).getByRole('group', { name: 'Disconnect boat for all tasks?', exact: true });
  await expect(confirm.locator('[data-action="boat-disconnect-cancel"]')).toBeFocused();
  expectNoShift(beforeAsk, await actionRow(), 'Disconnect question');
  await confirm.locator('[data-action="boat-disconnect-cancel"]').click();
  await expect(disconnect).toBeFocused();
  expect(await calls(page, 'cloud_disconnect')).toHaveLength(0);
  await disconnect.press('Enter');
  await expect(confirm.getByRole('button', { name: 'Cancel' })).toBeFocused();
  await tabTo(page, confirm.getByRole('button', { name: 'Cancel' }), confirm.getByRole('button', { name: 'Disconnect' }));
  const news = await watchLive(page);
  await page.keyboard.press('Enter');
  await expect(wizard(page).getByText('boat is still connected. Try Disconnect again.', { exact: true })).toBeVisible();
  await expect(wizard(page).getByText('boat is connected', { exact: true })).toBeVisible();
  await expect(hero(page)).toContainText('boat server · Connected to api.boat.example.com');
  await expect(disconnect).toBeFocused();
  await expect.poll(async () => (await news()).join(' | ')).toContain('Couldn’t disconnect boat: boat is still connected. Try Disconnect again.');
  expect((await news()).join(' ')).not.toContain('Disconnected from boat');
  await disconnect.press('Enter');
  await confirm.getByRole('button', { name: 'Disconnect', exact: true }).press('Enter');
  await expect.poll(async () => (await news()).join(' | ')).toContain('Disconnected from boat');
  await expect(wizard(page).getByRole('button', { name: 'Connect boat server' })).toBeVisible();
  await expect(key).toBeFocused();
  await expect(key).toHaveValue('');
  await expect(hero(page)).toContainText('boat server · Not configured');
  expect(await calls(page, 'cloud_disconnect')).toEqual([{ provider: 'boat' }, { provider: 'boat' }]);
});
test('PandaOS boat walkthrough keeps loopback HTTP for health checks and requires HTTPS for key login', async ({ page }) => {
  await startWizard(page, 'boat-server', 'Walkthrough', () => fill(page, '#pandaos-boat-url', 'http://localhost:8080/api/v1'));
  await os(page, 'Linux').click();
  await expect(guideCode(page, 'healthz')).toContainText("curl -q -sS --noproxy '*' --proto '=http,https'");
  await expect(guideCode(page, 'healthz')).toContainText('http://localhost:8080/healthz');
  await expectPosixBoatAccount(guideCode(page, 'boat-login'), "'https://<boat-api-host>/v1/me'", 'login');
  await wizard(page).locator('[data-step="1"]').click();
  await fill(page, '#pandaos-boat-url', 'https://api.boat.example.com/team-a/api/v1');
  await continueTo(page, 'Walkthrough');
  await expectPosixBoatAccount(guideCode(page, 'boat-login'), 'https://api.boat.example.com/team-a/v1/me', 'login');
  await expectPosixBoatAccount(guideCode(page, 'boat-whoami'), 'https://api.boat.example.com/team-a/v1/me', 'verify');
});
test('PandaOS walkthrough boat form: inline URL and key errors are tied to their fields, then it connects with no dead end', async ({ page }) => {
  await recordCalls(page);
  await start(page);
  await configureRemote(page, 'Walkthrough');
  const step = guideStep(page, 'boat-connect'), url = step.locator('#pandaos-boat-url-inline'), key = step.locator('#pandaos-boat-key');
  await expect(url).toHaveValue('https://api.boat.example.com/api/v1');
  await step.getByRole('button', { name: 'Connect boat server' }).click();
  await expect(key).toBeFocused();
  await expect(key).toHaveAttribute('aria-invalid', 'true');
  await expect(step.locator('#pandaos-boat-key-error')).toHaveText('Paste the API key first.');
  await url.fill('http://api.boat.example.com/api/v1');
  await key.fill(BOAT_KEY);
  await step.getByRole('button', { name: 'Connect boat server' }).click();
  await expectFieldError(url, step.locator('#pandaos-boat-url-inline-error'), /.+/);
  await expect(step.getByRole('alert')).toHaveCount(0);
  await url.fill('https://api.boat.example.com/api/v1');
  await expect(url).toHaveAttribute('aria-invalid', 'false');
  await expect(step.locator('#pandaos-boat-url-inline-error')).toHaveText('');
  await step.getByRole('button', { name: 'Connect boat server' }).click();
  await expect(step.getByText('boat is connected')).toBeVisible();
  await expect(step.locator('.pandaos-detected')).toHaveText('Detected');
  await expect(step.locator('.pandaos-check')).toBeChecked();
  expect(await calls(page, 'cloud_connect')).toEqual([{ provider: 'boat', key: BOAT_KEY, options: { apiUrl: 'https://api.boat.example.com/api/v1' } }]);
  for (const args of await pandaosCalls(page, 'pandaos_save_target')) expect(JSON.stringify(args)).not.toContain(BOAT_KEY);
  expect(await stepIds(page)).toEqual([
    'preflight', 'dns', 'record-network', 'kexec', 'extra-template', 'upload-extra', 'held-disks', 'launch-agent', 'install',
    'boot-entry', 'server-verify', 'healthz', 'guest-images', 'guest-images-full', 'owner-key', 'boat-token-cleanup', 'boat-cli', 'boat-login', 'boat-whoami',
    'boat-connect', 'local-connect', 'panda-connect', 'panda-connect-verify', 'agent-clis', 'agent-sign-in', 'agent-doctor',
  ]);
  await expect(guideCode(page, 'owner-key')).toHaveText('sudo boat-admin init >/dev/null');
  await expect(guideCode(page, 'boat-token-cleanup')).toHaveText('sudo rm -f /root/boat-owner-token');
  await expect(guideStep(page, 'boat-token-cleanup')).toContainText('only after you confirm the owner key is saved');
  await expect(guideCode(page, 'held-disks')).toContainText('# mdadm --stop /dev/mdX');
  await expect(guideCode(page, 'boot-entry')).toContainText('efibootmgr -c -d /dev/nvme0n1 -p 1 -L PandaOS');
  await expect(guideStep(page, 'dns').locator('.ds-chip[data-audience="dns"]')).toHaveText('DNS provider');
  await expect(guideCode(page, 'upload-extra')).toContainText("scp -P 22 -- extra.nix root@203.0.113.10:/root/extra.nix &&\nssh -p 22 -- root@203.0.113.10 'test -s /root/extra.nix");
  await expect(guideCode(page, 'install')).toContainText("--sudo-nopasswd --ssh-key '<your-public-key>'");
});
test('PandaOS R9 commands: direct boat CLI download (boat_SHA256SUMS + attestation in a temp dir), guest image gates, and the Windows boat CLI', async ({ page }) => {
  await start(page);
  await configureRemote(page, 'Walkthrough');
  await os(page, 'macOS').click();
  const cli = guideCode(page, 'boat-cli');
  const release = 'https://github.com/AICodeKing/pandaos/releases/download/v0.2.0';
  await expectPosixBoatCli(page, cli, release);
  await os(page, 'Windows').click();
  await expectWindowsBoatCli(cli, release);
  await containsAll(guideCode(page, 'boat-whoami'), [
    'Remove-Item Env:BOAT_API_KEY', 'Remove-Item Env:BOAT_API_URL', 'Remove-Item Env:BOAT_URL',
    'ReadAllText($config)', '($saved.url -ceq $base)', "$result = Get-BoatHttp ([Uri]'https://api.boat.example.com/v1/me') $key $true",
    'Authorization: Bearer $key', 'if ($code -ne 200) { throw "Expected HTTP 200 from the authenticated /v1/me with zero redirects;',
  ]);
  const upload = guideStep(page, 'upload-extra');
  await expect(upload.locator('.pandaos-code-label')).toHaveText('powershell');
  await expect(upload.locator('pre code')).toContainText(
    /scp -P 22 -- extra\.nix 'root@203\.0\.113\.10:\/root\/extra\.nix'\s+if \(\$LASTEXITCODE -ne 0\) \{ throw "scp exited with code \$LASTEXITCODE\." \}\s+ssh -p 22 -- 'root@203\.0\.113\.10' 'test -s \/root\/extra\.nix[^'\n]+'\s+if \(\$LASTEXITCODE -ne 0\) \{ throw "ssh exited with code \$LASTEXITCODE\." \}/,
  );
  await expect(guideStep(page, 'boat-cli')).toContainText('%LOCALAPPDATA%\\boat\\bin\\boat.exe');
  await expect(guideStep(page, 'boat-cli')).toContainText('have not been tested on Windows yet');
  await containsAll(guideCode(page, 'healthz'), [
    '[System.Security.Authentication.SslProtocols]::Tls12', "$result = Get-BoatHttp ([Uri]'https://api.boat.example.com/healthz') '' $false",
    'Unsafe Boat destination address.', '$candidate.ConnectAsync($ip, $uri.Port)', 'if ($result.Code -ne 200) { return $result }',
    'if ($code -ne 200) { throw "HTTP $code" }',
  ]);
  await expect(guideStep(page, 'healthz').locator('.pandaos-code-label')).toHaveText('powershell');
  await os(page, 'Linux').click();
  await containsAll(guideCode(page, 'healthz'), POSIX_HEALTHZ);
  await expect(cli).not.toContainText('install.ps1');
  await continueTo(page, 'Launch agent');
  await expect(wizard(page).locator('.pandaos-summary div', { hasText: 'API host' }).locator('dd')).toHaveText('api.boat.example.com');
  await openPrompt(page);
  await expect(promptCode(page)).toContainText('8. Never flash an ISO, import guest images, or use a boat CLI binary if checksum '
    + 'verification or `gh attestation verify` fails or is skipped.');
  await expect(promptCode(page)).toContainText('the downloaded `boat` binary in its temp folder (never run install.sh, and never run or install boat before it passes)');
  await expect(promptCode(page)).toContainText(`\`--source-ref refs/tags/v0.2.0\` and \`--source-digest ${V0_2_0_SHA}\`; if any check fails, delete the download and stop.`);
});
test('PandaOS USB install: host OS commands, the automated Windows SHA-256 check, and the tty8 first-boot notes', async ({ page }) => {
  await startWizard(page, 'install-usb', 'Walkthrough', async () => {
    await expect(wizard(page).locator('[data-profile="headless"]')).toHaveAttribute('aria-checked', 'true');
  });
  await os(page, 'macOS').click();
  await containsAll(guideCode(page, 'download'), ['shasum -a 256 "$tmp/$iso"', 'mktemp -d ./.pandaos-dl.XXXXXX', `trap 'rm -rf "$tmp"' EXIT`]);
  const macFlash = guideCode(page, 'flash');
  await expect(macFlash).toContainText(/gh attestation verify "\$stage\/verified\.iso"[\s\S]*shasum -a 256 < "\$stage\/verified\.iso"\)[\s\S]*sudo sh -eu -c/);
  await expect(macFlash).toContainText(/diskutil info "\$disk"[\s\S]+Whole:[^\n]+"Yes"[\s\S]+Device Location:[^\n]+"External"/);
  await expect(macFlash).toContainText(/identity=\$\(disk_identity\)[\s\S]*\[ "\$actual" = "\$expected" \][\s\S]*exec 3< "\$root_stage\/verified\.iso"[\s\S]*diskutil unmountDisk "\$disk"\s+check_disk\s+remaining=\$\(mounted_target_disks\)[\s\S]*\[ -z "\$remaining" \][\s\S]*test -c "\$raw"\s+exec 4> "\$raw"\s+check_disk\s+dd bs=4m <&3 >&4/);
  await expect(guideCode(page, 'attest')).toContainText('gh attestation verify "$iso" --repo AICodeKing/pandaos');
  await expect(guideCode(page, 'attest')).toContainText(`(\n  set -eu\n  iso='${USB_ISO}'`);
  await expect(guideCode(page, 'attest')).toContainText(`--source-digest ${V0_2_0_SHA}\n  echo "VERIFIED $iso"\n)`);
  await expect(guideStep(page, 'flash')).toContainText(`Continue only after the previous step prints VERIFIED ${USB_ISO}.`);
  await expect(guideCode(page, 'download')).toContainText(`${CURL} -fsSL -o "$tmp/$iso" "$base/$iso"`);
  await expect(guideCode(page, 'install')).toHaveText('sudo panda-install --profile headless --user panda --hostname pandaos');
  await expect(guideStep(page, 'iso-reboot')).toContainText('unplug the USB stick and reboot');
  await expect(guideCode(page, 'iso-reboot')).toHaveCount(0);
  await os(page, 'Linux').click();
  await containsAll(guideCode(page, 'download'), ['sha256sum "$tmp/$iso"', '[ "$actual" = "$expected" ] ||', 'mv -f "$tmp/$iso" "./$iso"']);
  await expectAttestedDd(page, ["sudo sh -eu -c 'disk=$1", '[ -b "$disk" ]', '[ "$type" = disk ]', '[ "$transport" = usb ]',
    '[ "$removable" = 1 ]', '[ "$actual" = "$expected" ] ||', 'exec 3< "$root_stage/verified.iso"', 'umount --all-targets -- "$device" || exit 1',
    'remaining=$(lsblk -nrpo MOUNTPOINT "$disk")', '[ -z "$remaining" ] ||', 'check_disk\nexec 4> "$disk"\ncheck_disk',
    '[ "$actual_device" = "$expected_device" ]', 'dd bs=4M conv=fsync status=progress <&3 >&4']);
  await os(page, 'Windows').click();
  const download = guideCode(page, 'download');
  await expect(download).toContainText("$ErrorActionPreference = 'Stop'");
  await expectPsHttpsGet(download);
  await containsAll(download, [
    "$tmp = Join-Path (Get-Location) ('.pandaos-dl-' + [guid]::NewGuid().ToString('N'))",
    "$sums = Join-Path $tmp 'SHA256SUMS'", 'if (-not $line) { throw "$iso is not listed in SHA256SUMS" }',
    '$actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash',
    'if ($actual -ne $expected) { throw "SHA-256 mismatch for $iso (expected $expected, got $actual)" }\n  Move-Item -Force -LiteralPath (Join-Path $tmp $iso) -Destination $iso\n  "OK $iso"',
    '} finally { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue -LiteralPath $tmp }',
  ]);
  await expect(download).not.toContainText('shasum');
  await expect(guideStep(page, 'download')).toContainText('replaces the ISO only after its SHA-256 matches');
  await expect(guideStep(page, 'download').locator('.pandaos-code-label')).toHaveText('powershell');
  await expect(guideCode(page, 'attest')).toContainText('gh attestation verify $iso --repo AICodeKing/pandaos');
  await expect(guideCode(page, 'attest')).toContainText('if ($LASTEXITCODE -ne 0) { throw "ISO attestation failed for $iso" }\n  "VERIFIED $iso"\n}');
  await expect(guideStep(page, 'flash')).toContainText('Rufus');
  await expect(guideStep(page, 'flash')).toContainText(`Continue only after the previous step prints VERIFIED ${USB_ISO}.`);
  await containsAll(guideStep(page, 'panda-connect'), [
    'tty8 “Connect this box to PandaCode now? [y/N]”. If you already answered y, run panda-connect status --json first.',
    'reports "signedIn":true, "service":"active", and the intended deviceName',
    'If any check fails, run sudo panda-connect sign-in --device-name <name>',
  ]);
  await expect(guideStep(page, 'panda-connect')).not.toContainText('p PandaCode, b both');
  await expect(guideStep(page, 'agent-clis')).toContainText('The first-boot picker on tty8 can do this too.');
});
test('PandaOS remote virtual ISO: OS switcher, provenance check and the console boot', async ({ page }) => {
  await startWizard(page, 'install-remote', 'Configure');
  await fill(page, '#pandaos-domain', 'boat.example.com');
  const host = wizard(page).locator('#pandaos-ssh-host');
  await wizard(page).getByRole('button', { name: 'Virtual ISO', exact: true }).click();
  await expect(host).toHaveValue('');
  await expect(hero(page).getByRole('img', { name: /over Provider console ISO, then encrypted relay:/ })).toBeVisible();
  await wizard(page).getByRole('button', { name: 'Test SSH reachability' }).click();
  await expectFieldError(host, errorFor(page, 'sshHost'), 'Enter an SSH host to test reachability, or leave it blank for console-first ISO.');
  await continueTo(page, 'Walkthrough');
  await expect(wizard(page).locator('[data-step-id="preflight"], [data-step-id="kexec"]')).toHaveCount(0);
  await os(page, 'Linux').click();
  await expect(guideCode(page, 'download')).toContainText('pandaos-v0.2.0-server-x86_64-linux.iso');
  await expect(guideCode(page, 'attest')).toContainText("--source-ref 'refs/tags/v0.2.0'");
  await expect(guideCode(page, 'attest')).toContainText(`--source-digest ${V0_2_0_SHA}`);
  await os(page, 'Windows').click();
  await expect(guideCode(page, 'download')).toContainText('throw "SHA-256 mismatch for $iso (expected $expected, got $actual)"');
  await os(page, 'macOS').click();
  await expect(guideCode(page, 'iso-boot')).toContainText("# ssh -p 22 -- 'panda@<live-iso-ip>'");
  await expect(guideCode(page, 'install')).toContainText("--sudo-nopasswd --ssh-key '<your-public-key>'");
  await expect(guideStep(page, 'install')).toContainText('yourself at the virtual console; never type a password into the agent chat');
  await expect(guideStep(page, 'first-boot-rebuild')).toHaveCount(0);
  await expect(guideStep(page, 'iso-reboot')).toContainText('unmount the virtual ISO in your server provider’s panel and reboot');
  await expect(guideStep(page, 'iso-boot')).toContainText('For static IP, use nmcli');
  await expect(guideStep(page, 'install')).toContainText('persistent network settings to extra.nix');
  await expect(guideCode(page, 'iso-reboot')).toHaveCount(0);
  expect((await stepIds(page)).slice(0, 7)).toEqual(['dns', 'download', 'attest', 'iso-boot', 'launch-agent', 'install', 'iso-reboot']);
  await continueTo(page, 'Launch agent');
  await expect(wizard(page).locator('.pandaos-summary div', { has: page.getByText('Target', { exact: true }) }).locator('dd')).toHaveText('Provider console (live ISO)');
  await expect(wizard(page).getByRole('button', { name: 'Launch ISO install agent', exact: true })).toBeEnabled();
  await openPrompt(page);
  await expect(promptCode(page)).toContainText('Network lockout on a virtual ISO install');
  expect(await pandaosCalls(page, 'pandaos_probe_ssh')).toEqual([]);
  expect((await pandaosCalls(page, 'pandaos_save_target')).at(-1)?.target).toMatchObject({ installMethod: 'iso', host: '' });
});
test('PandaOS USB server: trusted installs rebuild on first boot, multi-tenant installs build with tenant flags', async ({ page }) => {
  await startWizard(page, 'install-usb', 'Walkthrough', async () => {
    await wizard(page).locator('[data-profile="server"]').click();
    await fill(page, '#pandaos-domain', 'boat.example.com');
    await fill(page, '#pandaos-email', 'ops@example.com');
    await expect(wizard(page).locator('[data-seg="trustMode"][data-value="trusted"]')).toHaveAttribute('aria-pressed', 'true');
  });
  const trustedSteps = await stepIds(page);
  expect(trustedSteps.slice(0, 18)).toEqual([
    'dns', 'download', 'attest', 'flash', 'boot', 'install', 'iso-reboot', 'first-boot-rebuild', 'server-verify', 'healthz', 'guest-images',
    'guest-images-full', 'owner-key', 'boat-token-cleanup', 'boat-cli', 'boat-login', 'boat-whoami', 'boat-connect',
  ]);
  await expect(guideCode(page, 'first-boot-rebuild')).toContainText('sudo nixos-rebuild switch --flake /etc/pandaos#pandaos');
  await expect(guideCode(page, 'install')).toContainText('--untrusted-tenants false');
  await expect(guideCode(page, 'install')).not.toContainText('--build');
  await wizard(page).locator('[data-step="1"]').click();
  await wizard(page).locator('[data-seg="trustMode"][data-value="multi-tenant"]').click();
  await expect(wizard(page).locator('.pandaos-note[data-tone="warn"]', { hasText: 'Multi-tenant hosts need separate tenant domains' })).toBeVisible();
  await continueTo(page, 'Walkthrough');
  await containsAll(guideCode(page, 'install'), ['--build', '--untrusted-tenants true', "--vm-domain '<vm-domain>'", "--desktop-domain '<desktop-domain>'",
    "--dns-provider '<provider>'", '--extra-config /path/to/extra.nix']);
  expect(await stepIds(page)).toEqual(trustedSteps.map(id => id === 'first-boot-rebuild' ? 'dns-credentials' : id));
  await expect(guideStep(page, 'dns-credentials')).toContainText('Set DNS provider credentials on first boot');
  await expect(guideCode(page, 'dns')).toContainText('*.<vm-domain>');
  expect((await pandaosCalls(page, 'pandaos_save_target')).at(-1).target).toMatchObject({ mode: 'install-usb', profile: 'server', untrustedTenants: true });
});
test('PandaOS server’s own relay stays off, with the reason, while the pinned PandaOS predates relay = "self"', async ({ page }) => {
  // OWN_RELAY_MIN_PANDAOS is null today (no pinned PandaOS ships relay.nix); tests/pandaos-own-relay.test.mjs covers the enabled path.
  await startWizard(page, 'connect', 'Configure');
  const own = wizard(page).locator('#pandaos-ownRelay'), card = toggleLabel(page, 'ownRelay');
  await expect(own).toBeDisabled();
  await expect(own).not.toBeChecked();
  await expect(own).toHaveAccessibleDescription('Needs a newer PandaOS release than v0.2.0; PandaCode Connect works today.');
  await expect(card).toContainText('Server’s own relay');
  await card.click({ force: true });
  await expect(own).not.toBeChecked();
  await expect(wizard(page).locator('#pandaos-pandaConnect')).toBeChecked();
  await toggleLabel(page, 't3Connect').click();
  await expect(own).toHaveAccessibleDescription('Needs a newer PandaOS release than the T3 Code build after v0.2.0; PandaCode Connect works today.');
  await expect(card).not.toContainText('50bf8e0');
  await continueTo(page, 'Walkthrough');
  expect(await stepIds(page)).not.toContain('own-relay');
  await expect(wizard(page)).not.toContainText('relay = "self"');
  await expect(guideStep(page, 'panda-connect')).toBeVisible();
});

test('PandaOS T3 Code Connect and Direct T3 Code turn each other off; t3-verify checks the right service', async ({ page }) => {
  await startWizard(page, 'connect', 'Configure');
  const t3Connect = wizard(page).locator('#pandaos-t3Connect'), t3Direct = wizard(page).locator('#pandaos-t3Direct');
  await toggleLabel(page, 't3Connect').click();
  await expect(t3Connect).toBeChecked();
  await expect(wizard(page).locator('#pandaos-ssh-host')).toHaveCount(0);
  await toggleLabel(page, 't3Direct').click();
  await expect(t3Direct).toBeChecked();
  await expect(t3Connect).not.toBeChecked();
  await toggleLabel(page, 'pandaConnect').click();
  await expect(wizard(page).locator('#pandaos-pandaConnect')).not.toBeChecked();
  const topology = hero(page).getByRole('img', { name: 'This computer to pandaos over Direct T3: Not connected' });
  await expect(topology).toBeVisible();
  await expect(topology.locator('.pandaos-link small').filter({ hasText: /^Direct T3$/ })).toBeVisible();
  await expect(wizard(page).getByRole('group', { name: 'SSH for the T3 Code tunnel' })).toBeVisible();
  await expect(wizard(page).locator('#pandaos-ssh-user')).toHaveValue('panda');
  await expect(toggleLabel(page, 't3Connect')).toContainText('Use from T3 Code apps via relay · includes the update step');
  await expect(toggleLabel(page, 't3Direct')).toContainText('No relay: SSH tunnel to port 3773 · includes the update step');
  for (const key of ['t3Connect', 't3Direct']) await expect(toggleLabel(page, key)).not.toContainText('50bf8e0');
  await fill(page, '#pandaos-ssh-host', 'box.example.com');
  await continueTo(page, 'Walkthrough');
  await expect(guideCode(page, 't3-tunnel')).toHaveText('ssh -p 22 -N -L 3773:127.0.0.1:3773 -- panda@box.example.com');
  await expect(guideCode(page, 't3-verify')).toHaveText('t3-connect status --json');
  await expect(guideStep(page, 't3-verify')).toContainText('in your own private terminal: sign-in logs can show device codes.');
  await expect(guideStep(page, 't3-verify')).toContainText('Look for "service":"active".');
  await expect(guideStep(page, 't3-connect')).toHaveCount(0);
  await wizard(page).locator('.pandaos-actions [data-action="back"]').click();
  await toggleLabel(page, 't3Connect').click();
  await expect(t3Direct).not.toBeChecked();
  await continueTo(page, 'Walkthrough');
  await expect(guideCode(page, 't3-connect')).toHaveText('sudo t3-connect sign-in');
  await expect(guideStep(page, 't3-verify')).toContainText('Look for "signedIn":true and "service":"active".');
  await expect(guideStep(page, 't3-tunnel')).toHaveCount(0);
  const saved = (await pandaosCalls(page, 'pandaos_save_target')).at(-1);
  expect([saved.target.connectT3Code, saved.target.t3Direct]).toEqual([true, false]);
});
test('PandaOS T3 walkthroughs: the guarded update chain, then agent CLIs through agents.nix, never panda-agents-install', async ({ page }) => {
  await startWizard(page, 'connect', 'Walkthrough', () => toggleLabel(page, 't3Connect').click());
  await expect(guideStep(page, 'update-for-t3')).toContainText('Required on v0.2.0 boxes; when `command -v t3-connect` already '
    + 'succeeds it prints a skip note and changes nothing.');
  await expect(guideStep(page, 'update-for-t3')).toContainText('is safe to rerun (an already-pinned flake.nix is accepted)');
  await expectT3Update(guideCode(page, 'update-for-t3'));
  await containsAll(guideStep(page, 'update-for-t3'), ['return to the release channel with: ( tmp=', '-v to=release', 'sudo panda-update run']);
  const ids = await stepIds(page);
  expect(ids.indexOf('update-for-t3')).toBeLessThan(ids.indexOf('t3-connect'));
  const agents = guideCode(page, 'agent-clis');
  await containsAll(agents, ["printf '%s\\n' '{ ... }: { pandaos.agents.clis = [ ", 'sudo tee /etc/pandaos/agents.nix >/dev/null &&',
    'sudo nixos-rebuild switch --flake /etc/pandaos#pandaos &&', 'sudo panda-agents sync --user agent && sudo panda-agents doctor --user agent']);
  await expect(agents).not.toContainText('panda-agents-install');
  await expect(guideStep(page, 'agent-clis')).toContainText('works on both commit-pinned and kexec T3');
  await expect(guideStep(page, 'agent-clis')).toContainText('replaces the declarative CLI list rather than merging');
  await continueTo(page, 'Launch agent');
  await openPrompt(page);
  await expect(promptCode(page)).toContainText('Before t3-connect (required on v0.2.0 boxes), have me run on the box, in one rebuild:');
  await expectT3Update(promptCode(page));
  await expect(promptCode(page)).toContainText('so a newer release is never pinned back to 50bf8e0.');
  await expect(promptCode(page)).not.toContainText('panda-update-verify');
  await expect(promptCode(page)).toContainText('Confirm the full CLI list with me before writing it.');
});
test('PandaOS T3 on a USB install notes the v0.2.0 ISOs predate t3-connect and pins the prompt to the T3 commit', async ({ page }) => {
  await startWizard(page, 'install-usb', 'Walkthrough', () => toggleLabel(page, 't3Connect').click());
  await expect(guideStep(page, 'download')).toContainText('T3 Code: the v0.2.0 ISO predates t3-connect; the first-boot update step '
    + 'below switches the installed box to commit 50bf8e0.');
  await expectT3Update(guideCode(page, 'update-for-t3'));
  await expect(guideStep(page, 'update-for-t3')).toContainText('The v0.2.0 ISO predates t3-connect (a box that already has it skips '
    + 'the pin). This pins inputs.pandaos.url in /etc/pandaos/flake.nix to pinned commit 50bf8e0…, which includes t3-connect');
  const ids = await stepIds(page);
  expect(ids.indexOf('update-for-t3')).toBeLessThan(ids.indexOf('t3-connect'));
  await continueTo(page, 'Launch agent');
  await openPrompt(page);
  await expect(promptCode(page)).toContainText('https://raw.githubusercontent.com/AICodeKing/pandaos/50bf8e0fdf8743b1e1c099e40506b86b0c71ba2f/AGENT_SETUP.md');
  await expect(promptCode(page)).toContainText('T3 Code needs post-v0.2.0 PandaOS');
  for (const text of ['/main/', 'SSH target:', 'root@']) await expect(promptCode(page)).not.toContainText(text);
});
test('PandaOS Launch agent: permissive Standard harnesses warn at Ask first, Claude Code stays strict', async ({ page }) => {
  await startWizard(page, 'connect', 'Launch agent');
  await wizard(page).locator('[data-action="toggle-harnesses"]').click();
  const safety = wizard(page).locator('.pandaos-safety'), note = wizard(page).locator('#pandaos-approval-note');
  for (const [id, name] of [['cursor', 'Cursor CLI'], ['codex', 'Codex'], ['deepseek', 'DeepSeek'], ['devin', 'Devin CLI'], ['muse', 'Muse Code'], ['zcode', 'ZCode']]) {
    await wizard(page).locator(`[data-harness="${id}"]`).click();
    await expect(wizard(page).locator(`[data-harness="${id}"]`)).toHaveAttribute('aria-checked', 'true');
    await expect(wizard(page).locator('[data-launch-mode="ask"]')).toHaveAttribute('aria-pressed', 'true');
    await expect(safety, id).toHaveAttribute('data-tone', 'warn');
    await expect(safety, id).toHaveText(`${name} Standard mode may run some actions unprompted · Prompt still pauses before disk writes`);
    await expect(note, id).toHaveAttribute('data-tone', 'warn');
    await expect(note, id).toContainText('For disk-erasing installs, use Review in chat or a harness that prompts before every command.');
  }
  await wizard(page).locator('[data-harness="claude"]').click();
  await expect(safety).toHaveAttribute('data-tone', 'success');
  await expect(safety).toHaveText('Uses Claude Code’s Standard approval rules · Prompt keeps secrets out of chat');
  await expect(note).not.toHaveAttribute('data-tone', /.*/);
  await expect(note).toHaveText(/^Recommended\. /);
  await expect(note).not.toContainText('For disk-erasing installs');
  const approvals = wizard(page).getByRole('group', { name: 'Approvals', exact: true });
  await expect(approvals.getByRole('button', { name: 'Ask first' })).toHaveAccessibleDescription(/^Recommended\. /);
  await expect(approvals.getByRole('button', { name: 'Auto' })).toHaveAccessibleDescription(/automatically/i);
  const full = approvals.getByRole('button', { name: 'Full access' });
  await expect(full).toBeEnabled();
  await expect(full).toHaveAccessibleDescription(/^No approval prompts\./);
});
test('PandaOS harness grid collapses to a few and expands with Show all', async ({ page }) => {
  await startWizard(page, 'connect', 'Launch agent');
  const harnesses = wizard(page).locator('.pandaos-harness'), toggle = wizard(page).locator('[data-action="toggle-harnesses"]');
  await expect(harnesses).toHaveCount(8);
  await expect(toggle).toHaveAttribute('aria-expanded', 'false');
  const tops = await harnesses.evaluateAll(nodes => nodes.map(node => Math.round(node.getBoundingClientRect().top)));
  expect(new Set(tops).size, `harness rows ${tops}`).toBe(2);
  const total = Number((await toggle.textContent())!.match(/\d+/)![0]);
  expect(total).toBeGreaterThan(8);
  await expect(wizard(page).locator('.pandaos-harness[aria-checked="true"]')).toHaveCount(1);
  await toggle.click();
  await expect(harnesses).toHaveCount(total);
  await expect(toggle).toHaveText('Show fewer');
  for (const [width, height] of [[1280, 800], [1440, 900]]) {
    await page.setViewportSize({ width, height });
    await expect(wizard(page).locator('[data-harness="github-copilot"] > span')).toHaveText('GitHub Copilot CLI');
    for (const label of await harnessLabels(page)) expect.soft(label, `${width}px “${label.text}”`).toMatchObject({ ellipsis: false, clipped: false });
    expect((await harnessLabels(page)).map(label => label.text)).toContain('GitHub Copilot CLI');
  }
  await toggle.click();
  await expect(toggle).toHaveText(`Show all ${total} harnesses`);
});
test('PandaOS a new setup type resets approvals to Ask first after Full access', async ({ page }) => {
  await startWizard(page, 'connect', 'Launch agent');
  const launchMode = (id: string) => wizard(page).locator(`[data-launch-mode="${id}"]`);
  await launchMode('full').click();
  await expect(wizard(page).locator('.pandaos-safety')).toHaveAttribute('data-tone', 'warn');
  await wizard(page).locator('[data-step="0"]').click();
  await chooseMode(page, 'connect');
  await wizard(page).locator('[data-step="3"]').click();
  await expect(launchMode('full')).toHaveAttribute('aria-pressed', 'true');
  await wizard(page).locator('[data-step="0"]').click();
  await walkTo(page, 'install-usb', 'Launch agent');
  await expect(launchMode('ask')).toHaveAttribute('aria-pressed', 'true');
});
test('PandaOS copy buttons and Wrap: exact clipboard contents, Label in Name (WCAG 2.5.3), per-block wrapping', async ({ page }) => {
  await stubClipboard(page);
  await start(page);
  await configureRemote(page, 'Walkthrough');
  await expectCopyLabel(page, '[data-copy="preflight"]', 'Copy', 'Copy Test SSH and the hardware command');
  const command = await guideCode(page, 'preflight').textContent();
  expect(command).toContain("ssh -p 22 -- root@203.0.113.10 'uname -m;");
  expect(await clipboardWrites(page)).toEqual([command]);
  const step = guideStep(page, 'install'), wrap = step.getByRole('button', { name: /^Wrap long lines: Install/ });
  await expect(step.locator('.pandaos-code-tools button')).toHaveText(['Wrap', 'Copy']);
  await expect(step.locator('pre')).toHaveCSS('white-space', 'pre');
  await wrap.click();
  await expect(wrap).toHaveAttribute('aria-pressed', 'true');
  await expect(step.locator('pre')).toHaveCSS('white-space', 'pre-wrap');
  await expect(guideStep(page, 'kexec').locator('[data-wrap]')).toHaveAttribute('aria-pressed', 'false');
  await step.getByRole('button', { name: /^Copy Install/ }).click();
  await expect.poll(async () => (await clipboardWrites(page)).at(-1)).toBe(await guideCode(page, 'install').textContent());
  await wizard(page).locator('#pandaos-check-preflight').check();
  await expect(wrap).toHaveAttribute('aria-pressed', 'true');
  await wrap.click();
  await expect(step.locator('pre')).toHaveCSS('white-space', 'pre');
  await continueTo(page, 'Launch agent');
  await openPrompt(page);
  await expectCopyLabel(page, '[data-copy="__prompt"]', 'Copy prompt', 'Copy prompt: agent instructions');
  await expect.poll(async () => (await clipboardWrites(page)).at(-1)).toBe(await promptCode(page).textContent());
  expect(await promptCode(page).textContent()).toMatch(PINNED_RUNBOOK);
  await wizard(page).getByRole('button', { name: 'Wrap long lines: Agent instructions' }).click();
  await expect(wizard(page).getByRole('button', { name: 'Wrap long lines: Agent instructions' })).toHaveAttribute('aria-pressed', 'true');
});
test('PandaOS boat server refuses shell metacharacters in the API URL before any probe or connect', async ({ page }) => {
  await recordCalls(page);
  await startWizard(page, 'boat-server', 'Configure');
  const url = wizard(page).locator('#pandaos-boat-url');
  for (const value of ['https://boat.example.com&id/api/v1', 'https://boat.example.com/$(id)', 'https://a(b).example.com/api/v1']) {
    await fill(page, '#pandaos-boat-url', value);
    await expect(errorFor(page, 'boatApiUrl')).toHaveText('The URL can’t contain spaces, quotes or shell symbols.');
    await expect(url).toHaveAttribute('aria-invalid', 'true');
    await wizard(page).getByRole('button', { name: 'Check /healthz' }).click();
    await expect(url).toBeFocused();
    await wizard(page).locator('#pandaos-boat-key').fill(BOAT_KEY);
    await wizard(page).getByRole('button', { name: 'Connect boat server' }).click();
    await expect(url).toBeFocused();
  }
  expect(await pandaosCalls(page, 'pandaos_probe_boat')).toHaveLength(0);
  expect(await calls(page, 'cloud_connect')).toHaveLength(0);
  await wizard(page).locator('.pandaos-actions [data-action="next"]').click();
  await expect(stageTitle(page)).toHaveText('Configure');
  expect(await pandaosCalls(page, 'pandaos_save_target')).toHaveLength(0);
  await fill(page, '#pandaos-boat-url', 'https://boat.example.com/api/v1');
  await expect(errorFor(page, 'boatApiUrl')).toHaveText('');
});
test('PandaOS Configure copy, live Continue, ssh hint, and a blur that never drops the Back click', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__pandaosSshMissing = true; });
  await startWizard(page, 'install-remote', 'Configure');
  for (const [id, text] of [['device', 'panda-01'], ['ssh-host', '203.0.113.10'], ['domain', 'boat.example.com'], ['email', 'ops@example.com']]) {
    await expect(wizard(page).locator(`#pandaos-${id}`)).toHaveAttribute('placeholder', `e.g. ${text}`);
  }
  await expect(wizard(page).locator('#pandaos-ssh-user')).toHaveValue('root');
  await expect(wizard(page).getByText('No ssh client was found on this computer; the reachability test still checks the port.')).toBeVisible();
  const host = wizard(page).locator('#pandaos-ssh-host'), back = wizard(page).locator('.pandaos-actions [data-action="back"]');
  await host.click();
  await back.evaluate(node => node.scrollIntoView({ block: 'center' }));
  const box = (await back.boundingBox())!;
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await continueTo(page, 'Configure');
  expect(await pandaosCalls(page, 'pandaos_save_target')).toHaveLength(0);
  const next = wizard(page).locator('.pandaos-actions [data-action="next"]'), email = wizard(page).locator('#pandaos-email');
  await expect(wizard(page).locator('label[for="pandaos-email"]')).toHaveText('TLS email (optional)');
  await next.click();
  await expect(errorFor(page, 'sshHost')).toHaveText('Enter a host name or IP.');
  await expect(errorFor(page, 'domain')).toHaveText('Enter the server’s base domain.');
  await expect(errorFor(page, 'acmeEmail')).toHaveText('');
  await expect(next).toHaveAttribute('aria-disabled', 'true');
  for (const [field, value, blocked] of [
    [host, '203.0.113.10', true], [wizard(page).locator('#pandaos-domain'), 'boat.example.com', false],
    [email, 'ops.example.com', true], [email, '', false], [email, 'ops@example.com', false],
  ] as const) {
    await field.fill(value);
    if (blocked) await expect(next).toHaveAttribute('aria-disabled', 'true');
    else await expect(next).not.toHaveAttribute('aria-disabled', 'true');
  }
  await expect(errorFor(page, 'sshHost')).toBeEmpty();
  await next.click();
  await expect(stageTitle(page)).toHaveText('Walkthrough');
});
test('PandaOS a USB install with Direct T3 Code tunnels in as panda', async ({ page }) => {
  await startWizard(page, 'install-usb', 'Launch agent', async () => {
    await toggleLabel(page, 't3Direct').click();
    await expect(wizard(page).locator('#pandaos-ssh-user')).toHaveValue('panda');
    await fill(page, '#pandaos-ssh-host', '203.0.113.10');
  });
  await openPrompt(page);
  await expect(promptCode(page)).toContainText('- SSH target: panda@203.0.113.10 (port 22)');
  await expect(promptCode(page)).not.toContainText('root@');
  await wizard(page).locator('.pandaos-actions [data-action="back"]').click();
  await expect(guideCode(page, 't3-tunnel')).toHaveText('ssh -p 22 -N -L 3773:127.0.0.1:3773 -- panda@203.0.113.10');
  await expect(guideStep(page, 'install')).toContainText('installed PandaOS is SSH-key-only');
  await expect(guideCode(page, 'install')).toContainText("--ssh-key '<your-public-key>'");
  await expect(guideCode(page, 'install')).not.toContainText('--sudo-nopasswd');
});
test('PandaOS R14 USB + Direct T3 with no host yet: the optional-host hint shows, Continue unlocks Walkthrough, no IP invented', async ({ page }) => {
  await startWizard(page, 'install-usb', 'Configure', () => toggleLabel(page, 't3Direct').click());
  const host = wizard(page).getByRole('textbox', { name: 'Host or IP (optional)', exact: true });
  const next = wizard(page).locator('.pandaos-actions [data-action="next"]');
  const hint = 'Optional until first boot: enter the box’s IP once PandaOS is running, or fill it in now.';
  await expect(host).toHaveValue('');
  await expect(host).toHaveAttribute('aria-describedby', /\bpandaos-ssh-host-hint\b/);
  await expect(host).toHaveAccessibleDescription(hint);
  const ssh = wizard(page).getByRole('group', { name: 'SSH for the T3 Code tunnel' });
  await expect(ssh.getByText(hint, { exact: true })).toHaveCount(1);
  await expect(ssh.locator('.pandaos-probe ~ :is(p, .pandaos-field-hint)')).toHaveCount(0);
  await expect(next).not.toHaveAttribute('aria-disabled', 'true');
  await expect(host).not.toHaveAttribute('aria-invalid', 'true');
  await continueTo(page, 'Walkthrough');
  await expect(guideCode(page, 't3-tunnel')).toHaveText("ssh -p 22 -N -L 3773:127.0.0.1:3773 -- panda@'<host>'");
});
for (const forced of [false, true]) {
  test(`PandaOS desktop 1440px${forced ? ' in Forced Colors' : ''}: SSH host, user and port errors fit one line and never shift the SSH labels or the controls below`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 940 });
    if (forced) await page.emulateMedia({ forcedColors: 'active' });
    await startWizard(page, 'install-remote', 'Configure');
    await fill(page, '#pandaos-ssh-host', '203.0.113.10');
    const tops = await wizard(page).locator('.pandaos-ssh-grid input').evaluateAll(nodes => nodes.map(node => Math.round(node.getBoundingClientRect().top)));
    expect(new Set(tops).size).toBe(1);
    const before = await sshLayout(page);
    expect(before.length).toBeGreaterThanOrEqual(8);
    const slot = await errorFor(page, 'sshPort').evaluate(node => ({ height: node.getBoundingClientRect().height, line: parseFloat(getComputedStyle(node).lineHeight) }));
    expect(await slotEm(page, 'sshPort')).toBeCloseTo(1.45, 1);
    expect(slot.height).toBeGreaterThanOrEqual(slot.line);
    const tolerance = forced ? 1 : 0.01;
    for (const [host, user, port, hostError, userError, portError] of SSH_ERRORS) {
      for (const [id, value] of [['ssh-host', host], ['ssh-user', user], ['ssh-port', port]]) await fill(page, `#pandaos-${id}`, value);
      for (const [key, text] of [['sshHost', hostError], ['sshUser', userError], ['sshPort', portError]]) await expect(errorFor(page, key)).toHaveText(text);
      for (const line of await sshErrorLines(page)) expect.soft(parseFloat(line.split(': ').at(-1)!), line).toBeLessThan(1.5);
      expectNoShift(before, await sshLayout(page), `${hostError} / ${userError}`, tolerance, true);
    }
    for (const [id, value] of [['ssh-host', '203.0.113.10'], ['ssh-user', 'root'], ['ssh-port', '22']]) await fill(page, `#pandaos-${id}`, value);
    await expect(errorFor(page, 'sshPort')).toHaveText('');
    expectNoShift(before, await sshLayout(page), 'errors cleared', tolerance);
  });
}
test('PandaOS phase jumps: pills focus each phase heading below the sticky bar, scrolling marks the active phase, hidden at 520px', async ({ page }) => {
  await start(page, { width: 1440, height: 760 });
  await configureRemote(page, 'Walkthrough');
  const bar = wizard(page).locator('.pandaos-guide-bar'), jumps = bar.locator('nav.pandaos-phase-jumps');
  const phases = ['Prepare', 'Install PandaOS', 'Configure server', 'Connect'];
  const current = () => jumps.locator('[aria-current="true"]').evaluateAll(nodes => nodes.map(node => node.textContent));
  await expect(jumps).toHaveAttribute('aria-label', 'Jump to phase');
  await expect(jumps.getByRole('button')).toHaveText(phases);
  await expect.poll(current).toEqual(['Prepare']);
  for (const name of ['Install PandaOS', 'Configure server', 'Connect', 'Prepare', 'Connect', 'Install PandaOS']) {
    await jumps.getByRole('button', { name, exact: true }).click();
    await expect.poll(current).toEqual([name]);
    await settle(page, 10);
    expect(await current()).toEqual([name]);
    const heading = wizard(page).locator(`h5#pandaos-phase-${phases.indexOf(name)}`);
    await expect(heading).toBeFocused();
    await expect(heading).toHaveText(name);
    await expect(heading).toBeInViewport();
    await expect.poll(async () => {
      const [barBox, headingBox] = await Promise.all([bar.boundingBox(), heading.boundingBox()]);
      return Boolean(barBox && headingBox && headingBox.y >= barBox.y + barBox.height - 1);
    }, { message: `${name} heading clears the sticky bar` }).toBe(true);
  }
  await guideStep(page, 'owner-key').scrollIntoViewIfNeeded();
  await expect.poll(current).toEqual(['Configure server']);
  for (const index of [0, 1, 2, 3, 2, 1, 0]) {
    await scrollToPhase(page, index);
    await expect.poll(current, { message: `scrolled to ${phases[index]}` }).toEqual([phases[index]]);
  }
  await page.setViewportSize({ width: 520, height: 900 });
  await expect(jumps).toBeHidden();
  await expect(wizard(page).locator('h5.pandaos-phase')).toHaveCount(4);
  await expect(bar.locator('[data-focus-key="next-top"]')).toBeVisible();
});
test('PandaOS step navigation brings the wizard top back into view', async ({ page }) => {
  await start(page, { width: 1280, height: 700 });
  await configureRemote(page, 'Walkthrough');
  const rail = wizard(page).locator('.pandaos-steps'), next = wizard(page).locator('.pandaos-actions [data-action="next"]');
  await next.scrollIntoViewIfNeeded();
  await expect(rail).not.toBeInViewport();
  await next.click();
  await expect(stageTitle(page)).toHaveText('Launch agent');
  await expect(rail).toBeInViewport();
  await expect(stageTitle(page)).toBeFocused();
  const back = wizard(page).locator('.pandaos-actions [data-action="back"]');
  await back.scrollIntoViewIfNeeded();
  await back.click();
  await expect(stageTitle(page)).toHaveText('Walkthrough');
  await expect(guideStep(page, 'preflight')).toBeInViewport();
});
test('PandaOS a single mode-card click after leaving or resetting step 0 never counts as a double-click', async ({ page }) => {
  await start(page);
  const mode = (id: string) => wizard(page).locator(`[data-mode="${id}"]`);
  await quickClicks(page, ['[data-mode="connect"]', '.pandaos-actions [data-action="next"]', '[data-step="0"]', '[data-mode="connect"]']);
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await expect(mode('connect')).toHaveAttribute('aria-checked', 'true');
  await quickClicks(page, ['[data-mode="install-usb"]', '.pandaos-actions [data-action="next"]', '.pandaos-hero [data-action="new-wizard"]',
    '.pandaos-hero [data-action="discard-confirm"]', '[data-mode="install-usb"]']);
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await expect(mode('install-usb')).toHaveAttribute('aria-checked', 'true');
  await quickClicks(page, ['[data-mode="connect"]', '[data-mode="connect"]']);
  await expect(stageTitle(page)).toHaveText('Configure');
  await wizard(page).locator('[data-step="0"]').click();
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await mode('install-usb').dblclick();
  await expect(stageTitle(page)).toHaveText('Configure');
});
test('PandaOS R10 prompt: only the gates a setup can hit (boat server 7, connect 5, USB 9, remote desktop 8); remote desktop installs note the greeter', async ({ page }) => {
  await start(page);
  await configureRemote(page, 'Walkthrough');
  await expect(guideStep(page, 'install')).not.toContainText('Desktop greeter');
  await wizard(page).locator('[data-step="1"]').click();
  await wizard(page).locator('[data-profile="desktop"]').click();
  await continueTo(page, 'Walkthrough');
  await expect(guideStep(page, 'install')).toContainText(GREETER_NOTE);
  await continueTo(page, 'Launch agent');
  const counts: Record<string, number> = { 'install-remote': await safetyGateCount(page) };
  await expect(promptCode(page)).toContainText('Every SSH or scp to the live ISO, the kexec installer or the installed PandaOS passes explicit port 22 (`ssh -p 22`, `scp -P 22`)');
  await expect(promptCode(page)).toContainText(`and https://raw.githubusercontent.com/AICodeKing/pandaos/${V0_2_0_SHA}/docs/install.md `
    + '("Hosted server over ssh (kexec)", same revision). Use only these pinned copies.');
  for (const mode of ['install-usb', 'connect', 'boat-server']) {
    await wizard(page).locator('[data-step="0"]').click();
    await walkTo(page, mode, 'Launch agent', mode === 'boat-server' ? () => fill(page, '#pandaos-boat-url', 'https://api.boat.example.com/api/v1') : undefined);
    counts[mode] = await safetyGateCount(page);
    if (mode === 'install-usb') await containsAll(promptCode(page), ['have zero remaining mounts', '9. On a fresh USB install, the first boot asks on tty8']);
  }
  expect(counts).toEqual({ 'install-remote': 8, 'install-usb': 9, connect: 5, 'boat-server': 7 });
  await expect(promptCode(page)).toContainText('3. Never install or run a downloaded `boat` binary unless');
  await containsAll(promptCode(page), POSIX_HEALTHZ);
  await expectPosixBoatAccount(promptCode(page), 'https://api.boat.example.com/v1/me', 'login');
  await expect(promptCode(page)).toContainText(/Authorization: Bearer \$key[\s\S]*Get-BoatHttp \(\[Uri\]'https:\/\/api\.boat\.example\.com\/v1\/me'\) \$key \$true[\s\S]*if \(\$code -ne 200\)[^\n]+zero redirects/);
  await expect(promptCode(page)).not.toContainText('Before ANY disk erase');
});
