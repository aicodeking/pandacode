import { expect, test } from '@playwright/test';
import { spawn, type ChildProcessWithoutNullStreams } from 'node:child_process';
import { createHash, createHmac, randomBytes, randomUUID } from 'node:crypto';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { request as httpRequest } from 'node:http';
import { connect, createServer, type AddressInfo, type Server } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

/* The self-hosted relay's approval page in real browsers (Chromium and WebKit), against the built bundle
 * (relay: `npm run build:selfhost`). A real browser decides the form POST's Origin and Sec-Fetch-Site
 * headers itself, so this is what catches a page whose Approve and Deny every browser would refuse
 * (`Referrer-Policy: no-referrer` made browsers send `Origin: null`). Two ways in, as PandaCode uses them:
 * the code path over plain TCP, and the codeless SSH-tunnel path (a request started on the tunnel
 * socket with a proof of the connect secret (an HMAC of a relay nonce; the secret itself is never sent), opened
 * through a local TCP forward to that socket, as
 * src-tauri/src/remote/tunnel.rs `browser_end` does), which takes the confirmation only PandaCode's
 * dialog shows. No page grants anything on the server's host: with the host enrolled, the page prints the root command
 * (`sudo panda-connect approve <id> --grant control`, relay admin `approve`), the only way an approval binds a grant. */

const BUNDLE = join(process.cwd(), 'relay', 'selfhost', 'dist', 'pandaos-relay.mjs');

interface Reply { status: number; json: Record<string, unknown> }
interface Relay { dir: string; port: number; tunnelSocket: string; forwardPort: number; secret: string; process: ChildProcessWithoutNullStreams; forward: Server }

function call(target: { port: number } | { socketPath: string }, path: string, body: unknown): Promise<Reply> {
  const data = JSON.stringify(body);
  const host = 'port' in target ? `127.0.0.1:${target.port}` : '127.0.0.1:40000';
  return new Promise((resolve, reject) => {
    const req = httpRequest({ ...('port' in target ? { host: '127.0.0.1', port: target.port } : target), method: 'POST', path,
      headers: { host, 'content-type': 'application/json', 'content-length': Buffer.byteLength(data) }, agent: false }, res => {
      let text = '';
      res.setEncoding('utf8');
      res.on('data', chunk => { text += chunk; });
      res.on('end', () => {
        let json: Record<string, unknown> = {};
        try { json = JSON.parse(text) as Record<string, unknown>; } catch { /* not JSON */ }
        resolve({ status: res.statusCode ?? 0, json });
      });
    });
    req.on('error', reject);
    req.end(data);
  });
}

/** A request id is random base64url and may start with '-': callers pass it after '--' so it is never read as an option. */
function runBundle(args: string[]): Promise<string> {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [BUNDLE, ...args]);
    let out = '', err = '';
    child.stdout.on('data', chunk => { out += chunk; });
    child.stderr.on('data', chunk => { err += chunk; });
    child.on('close', code => (code === 0 ? resolve(out) : reject(new Error(`pandaos-relay ${args[0]} exited ${code}: ${err}`))));
  });
}

async function startRelay(): Promise<Relay> {
  if (!existsSync(BUNDLE)) throw new Error(`Build the relay bundle first: cd relay && npm ci && npm run build:selfhost (missing ${BUNDLE})`);
  const dir = mkdtempSync(join(tmpdir(), 'pdr-pw-'));
  const tunnelSocket = join(dir, 't.sock'), secretFile = join(dir, 'secret');
  const child = spawn(process.execPath, [BUNDLE, '--state-dir', join(dir, 'state'), '--listen', '127.0.0.1:0', '--name', 'approval-box',
    '--tunnel-socket', tunnelSocket, '--secret-file', secretFile]);
  const port = await new Promise<number>((resolve, reject) => {
    let out = '';
    child.stdout.on('data', chunk => {
      out += chunk;
      const match = /listening on http:\/\/127\.0\.0\.1:(\d+)/.exec(out);
      if (match) resolve(Number(match[1]));
    });
    child.on('exit', code => reject(new Error(`pandaos-relay exited ${code}`)));
  });
  // What PandaCode's browser end does over SSH: a loopback TCP port piped to the tunnel socket.
  const forward = createServer(tcp => {
    const unix = connect(tunnelSocket);
    tcp.pipe(unix).pipe(tcp);
    tcp.on('error', () => unix.destroy());
    unix.on('error', () => tcp.destroy());
  });
  await new Promise<void>(resolve => forward.listen(0, '127.0.0.1', resolve));
  const secret = readFileSync(secretFile, 'utf8').trim();
  return { dir, port, tunnelSocket, forwardPort: (forward.address() as AddressInfo).port, secret, process: child, forward };
}

async function stopRelay(relay: Relay | undefined): Promise<void> {
  if (!relay) return;
  await new Promise<void>(resolve => relay.forward.close(() => resolve()));
  const exited = new Promise(resolve => relay.process.on('exit', resolve));
  relay.process.kill('SIGTERM');
  await exited;
  rmSync(relay.dir, { recursive: true, force: true });
}

const device = (name: string) => ({ id: randomUUID(), name, platform: 'macos', publicKey: randomBytes(32).toString('base64') });
/** What PandaCode sends instead of the connect secret (relay/selfhost/connect-proof.ts, auth.rs `connect_proof_mac`). */
async function secretProof(r: Relay, challenge: string): Promise<{ nonce: string; mac: string }> {
  const reply = await call({ socketPath: r.tunnelSocket }, '/v1/pair/nonce', {});
  expect(reply.status).toBe(200);
  const nonce = String(reply.json.nonce);
  return { nonce, mac: createHmac('sha256', Buffer.from(r.secret, 'utf8')).update(`pandaos-relay connect-secret v1|${nonce}|${challenge}`).digest('base64url') };
}
const pkce = () => {
  const verifier = randomBytes(32).toString('base64url');
  return { verifier, challenge: createHash('sha256').update(verifier).digest('base64url') };
};

test.describe('PandaOS relay approval page in a real browser', () => {
  test.describe.configure({ mode: 'serial' });
  let relay: Relay | undefined;
  test.beforeAll(async () => { relay = await startRelay(); });
  test.afterAll(async () => { await stopRelay(relay); });

  test('PandaOS relay approval: the code path approves and the app signs in', async ({ page }) => {
    const r = relay!;
    const p = pkce();
    const started = await call({ port: r.port }, '/v1/pair/start', { device: device('Browser code laptop'), challenge: p.challenge });
    expect(started.status).toBe(200);
    expect(started.json.codeless).toBe(false);
    const requestId = String(started.json.requestId);
    // The bound code (`approve`, relay admin `approve-code`) the page names: it approves only this request.
    const bound = JSON.parse(await runBundle(['approve-code', '--state-dir', join(r.dir, 'state'), '--json', '--', requestId]));
    expect(bound.request.requestId).toBe(requestId);
    const code = String(bound.code);
    await page.goto(`http://127.0.0.1:${r.port}/connect?request=${requestId}`);
    await expect(page.getByRole('heading', { name: 'Connect a device to approval-box' })).toBeVisible();
    await expect(page.getByText('Browser code laptop')).toBeVisible();
    // The exact grant the command applies is printed, never left to its default.
    await expect(page.getByText(`sudo panda-connect approve ${requestId} --grant control`, { exact: true })).toBeVisible();
    await expect(page.getByText(/approve-code/)).toHaveCount(0);
    await page.getByLabel('Pairing code').fill(code);
    await page.getByRole('button', { name: 'Approve' }).click();
    await expect(page.getByRole('heading', { name: 'Device approved' })).toBeVisible();
    // Only the next step: back to PandaCode, while the root command still waiting on the server grants.
    await expect(page.getByText(/^Return to PandaCode: it finishes signing in on its own, and you can close this page\. The sudo panda-connect approve still waiting/)).toBeVisible();
    const signedIn = await call({ port: r.port }, '/v1/auth/pair', { requestId, verifier: p.verifier });
    expect(signedIn.status).toBe(200);
    expect(typeof signedIn.json.token).toBe('string');
  });

  test('PandaOS relay approval: the SSH tunnel page approves without a code but with the confirmation, and says a secret holder can start requests too', async ({ page }) => {
    const r = relay!;
    const p = pkce();
    const socket = { socketPath: r.tunnelSocket };
    const started = await call(socket, '/v1/pair/start', { device: device('Browser tunnel laptop'), challenge: p.challenge, secretProof: await secretProof(r, p.challenge) });
    expect(started.status).toBe(200);
    expect(started.json.codeless).toBe(true);
    const confirmation = String(started.json.confirmation);
    expect(confirmation).toMatch(/^[0-9A-Z]{3}-[0-9A-Z]{3}$/);
    const requestId = String(started.json.requestId);
    await page.goto(`http://127.0.0.1:${r.forwardPort}/connect?request=${requestId}`);
    await expect(page.getByText(/needs no pairing code/)).toBeVisible();
    await expect(page.getByText(/including a script running as that user/)).toBeVisible();
    await expect(page.getByLabel('Pairing code')).toHaveCount(0);
    // No host enrolled on this relay yet: plain Approve, and no root grant command to name.
    await expect(page.getByRole('button', { name: 'Approve and grant Control' })).toHaveCount(0);
    await expect(page.getByText(/--grant control/)).toHaveCount(0);
    // A wrong confirmation approves nothing.
    await page.getByLabel('Confirmation from PandaCode').fill('AAA-AAA');
    await page.getByRole('button', { name: 'Approve' }).click();
    await expect(page.getByRole('alert')).toContainText('That confirmation does not match this request');
    expect((await call(socket, '/v1/auth/pair', { requestId, verifier: p.verifier })).status).toBe(428);
    await page.getByLabel('Confirmation from PandaCode').fill(confirmation.toLowerCase());
    await page.getByRole('button', { name: 'Approve' }).click();
    await expect(page.getByRole('heading', { name: 'Device approved' })).toBeVisible();
    const signedIn = await call(socket, '/v1/auth/pair', { requestId, verifier: p.verifier });
    expect(signedIn.status).toBe(200);
    expect(typeof signedIn.json.token).toBe('string');
  });

  test('PandaOS relay approval: with the server’s host enrolled, the page grants nothing and names the root command; root’s approve binds the grant', async ({ page }) => {
    const r = relay!;
    const host = device('approval-box host');
    const enrolled = JSON.parse(await runBundle(['sign-in-host', JSON.stringify(host), '--state-dir', join(r.dir, 'state')]));
    expect(typeof enrolled.token).toBe('string');
    const socket = { socketPath: r.tunnelSocket };

    // A connect user's own request, confirmed on the page: approved, but no grant (the page offers none).
    const self = pkce();
    const selfDevice = device('Self-approved laptop');
    const selfStart = await call(socket, '/v1/pair/start', { device: selfDevice, challenge: self.challenge, secretProof: await secretProof(r, self.challenge) });
    const selfId = String(selfStart.json.requestId);
    await page.goto(`http://127.0.0.1:${r.forwardPort}/connect?request=${selfId}`);
    await expect(page.locator('form button')).toHaveText(['Approve', 'Deny']);
    await expect(page.getByText(`sudo panda-connect approve ${selfId} --grant control`, { exact: true })).toBeVisible();
    await expect(page.getByText(`sudo panda-connect grant ${selfDevice.id} control`, { exact: true })).toBeVisible();
    await page.getByLabel('Confirmation from PandaCode').fill(String(selfStart.json.confirmation));
    await page.getByRole('button', { name: 'Approve' }).click();
    await expect(page.getByRole('heading', { name: 'Device approved' })).toBeVisible();
    await expect(page.getByText(`sudo panda-connect grant ${selfDevice.id} control`, { exact: true })).toBeVisible();
    const selfSignedIn = await call(socket, '/v1/auth/pair', { requestId: selfId, verifier: self.verifier });
    expect(selfSignedIn.status).toBe(200);
    expect(selfSignedIn.json.hostGrant).toBeNull();

    // Root runs the command the page names: the approval binds Control on the server's host.
    const p = pkce();
    const laptop = device('Granted laptop');
    const started = await call(socket, '/v1/pair/start', { device: laptop, challenge: p.challenge, secretProof: await secretProof(r, p.challenge) });
    const requestId = String(started.json.requestId);
    const approved = JSON.parse(await runBundle(['approve', '--grant', 'control', '--state-dir', join(r.dir, 'state'), '--json', '--', requestId]));
    expect(approved.ok).toBe(true);
    expect(approved.granted).toBe(true);
    const signedIn = await call(socket, '/v1/auth/pair', { requestId, verifier: p.verifier });
    expect(signedIn.status).toBe(200);
    expect(signedIn.json.hostGrant).toBe('control');
    expect(signedIn.json.host).toEqual({ id: host.id, name: 'approval-box host' });
    // Its page, opened after, names only the next step: Full to start tasks.
    await page.goto(`http://127.0.0.1:${r.forwardPort}/connect?request=${requestId}`);
    await expect(page.getByRole('heading', { name: 'Device approved' })).toBeVisible();
    await expect(page.getByText(`sudo panda-connect grant ${laptop.id} full`, { exact: true })).toBeVisible();
    // A retry (its first reply lost on the way back) gets the very same sign-in.
    const retried = await call(socket, '/v1/auth/pair', { requestId, verifier: p.verifier });
    expect(retried.status).toBe(200);
    expect(retried.json).toEqual(signedIn.json);
  });

  test('PandaOS relay approval: Deny needs the confirmation too, then ends the request', async ({ page }) => {
    const r = relay!;
    const p = pkce();
    const started = await call({ socketPath: r.tunnelSocket }, '/v1/pair/start', { device: device('Browser denied laptop'), challenge: p.challenge, secretProof: await secretProof(r, p.challenge) });
    const requestId = String(started.json.requestId);
    await page.goto(`http://127.0.0.1:${r.forwardPort}/connect?request=${requestId}`);
    await expect(page.getByText('Approve and Deny both need it.')).toBeVisible();
    // The browser asks for the confirmation first: an empty Deny submits nothing.
    await page.getByRole('button', { name: 'Deny' }).click();
    await expect(page.getByRole('heading', { name: 'Request denied' })).toHaveCount(0);
    expect((await call({ socketPath: r.tunnelSocket }, '/v1/auth/pair', { requestId, verifier: p.verifier })).status).toBe(428);
    await page.getByLabel('Confirmation from PandaCode').fill(String(started.json.confirmation));
    await page.getByRole('button', { name: 'Deny' }).click();
    await expect(page.getByRole('heading', { name: 'Request denied' })).toBeVisible();
    expect((await call({ socketPath: r.tunnelSocket }, '/v1/auth/pair', { requestId, verifier: p.verifier })).status).toBe(410);
  });

  test('PandaOS relay approval: on the code page Deny needs a code for the request', async ({ page }) => {
    const r = relay!;
    const p = pkce();
    const started = await call({ port: r.port }, '/v1/pair/start', { device: device('Browser code denied laptop'), challenge: p.challenge });
    const requestId = String(started.json.requestId);
    await page.goto(`http://127.0.0.1:${r.port}/connect?request=${requestId}`);
    await page.getByRole('button', { name: 'Deny' }).click();
    await expect(page.getByRole('alert')).toContainText('To deny this request, type a code for it');
    expect((await call({ port: r.port }, '/v1/auth/pair', { requestId, verifier: p.verifier })).status).toBe(428);
    const code = String(JSON.parse(await runBundle(['approve-code', '--state-dir', join(r.dir, 'state'), '--json', '--', requestId])).code);
    await page.getByLabel('Pairing code').fill(code);
    await page.getByRole('button', { name: 'Deny' }).click();
    await expect(page.getByRole('heading', { name: 'Request denied' })).toBeVisible();
    expect((await call({ port: r.port }, '/v1/auth/pair', { requestId, verifier: p.verifier })).status).toBe(410);
  });

  test('PandaOS relay approval: a request PandaCode cancelled shows as cancelled, not approved', async ({ page }) => {
    const r = relay!;
    const p = pkce();
    const started = await call({ port: r.port }, '/v1/pair/start', { device: device('Browser cancelled laptop'), challenge: p.challenge });
    const requestId = String(started.json.requestId);
    await page.goto(`http://127.0.0.1:${r.port}/connect?request=${requestId}`);
    expect((await call({ port: r.port }, '/v1/pair/cancel', { requestId, verifier: p.verifier })).status).toBe(200);
    const code = String(JSON.parse(await runBundle(['pair', '--state-dir', join(r.dir, 'state'), '--json'])).code);
    await page.getByLabel('Pairing code').fill(code);
    await page.getByRole('button', { name: 'Approve' }).click();
    await expect(page.getByRole('heading', { name: 'Request cancelled' })).toBeVisible();
    expect((await call({ port: r.port }, '/v1/auth/pair', { requestId, verifier: p.verifier })).status).toBe(410);
  });
});
