/* Browser preview of `remote_agent_sign_in` (src-tauri/src/remote/agent_login.rs), paced like the real host
 * (methods/agents.rs): a start answers `starting` and the link and code arrive at the next status read; a
 * pasted code answers `needs-code` until the next read says done or failed; Cancel shows at once.
 * Tests: `__agentSignInCalls` records calls (`__agentSignInReplies` the replies, in the order asked); `__codexApproved = true` finishes a waiting Codex sign-in at
 * a status read; `__agentSignInError` fails the next call with that text; `__agentStatusFailures = n`
 * fails the next n status reads as unreachable; `__agentRefused = ['dev-nas']` refuses those computers
 * like a host where this device lacks Full access (`__agentRefusedOld`: like an older host, worded for tasks);
 * `__agentHostStart = ['dev-nas:claude']` starts those sign-ins at
 * the next status read as if another device had. Claude takes the code `good-code`; `bad-format` is refused the way
 * its CLI refuses a malformed code (it asks again); any other code fails the sign-in. `__agentDelay = ms` answers
 * the next start, code or cancel after ms, `__agentStatusDelay = ms` the next status read (taken when asked, so it
 * can arrive stale); `__agentNotInstalled = ['dev-nas:codex']` and `__agentSignedIn = [...]` set those agents' state.
 * A start answers `startedNow` like the host: true only when it started the sign-in. The code `silent` changes
 * nothing; `__agentUnknown` / `__agentEnvironment` make a login state unknown or environment-only;
 * `__agentStartLink` puts Codex's link in the start reply; `__agentHostReplace = ['dev-nas:codex']` replaces that run
 * with another device's (a new run id and link) at the next read; `__agentHostRestart = ['dev-nas']` forgets that
 * computer's sign-ins like a restarted host (its run ids start again at a new random point, as the host's do).
 * `__agentCodeDropped = true` delivers the next code but fails its call as if the connection dropped;
 * `__agentHostFail = {'dev-nas:codex': reason}` fails that running sign-in with the reason at the next read;
 * `__agentStartDropped = true` starts the next sign-in but fails its call as if the connection dropped. A Cancel
 * answers failed and not `settled`, like the host before the CLI has ended; the next read settles it, or with
 * `__agentCancelCrosses = ['dev-nas:codex']` ends it done (the CLI finished as the Cancel came). A
 * refusal names this computer's device id (`__thisDeviceId`, as preview-remote.ts reads it).
 * Claude's link names its run, so another run's link differs. A code or cancel naming another run than the current one
 * is refused (`That sign-in already ended.`), and a code is taken once Claude's link shows, as on the host.
 * `__agentClaudeWaits = ['dev-nas:claude']` keeps that Claude run waiting with its link (its prompt never seen);
 * `__agentCodexNoCode = ['dev-nas:codex']` shows Codex's link with no code read; `__agentCancelDropped = true`
 * cancels but fails the call as if the connection dropped.
 * `__agentPending = ['dev-nas']` answers like a host where this device waits for approval.
 * `__agentGithub = true` adds GitHub's row (gh's device flow, like Codex's): `__githubApproved = true` finishes a
 * waiting GitHub sign-in at a status read, signed in as `octocat`; `signOut` signs it out.
 * `__agentEnvironmentRejected = ['dev-nas:github']`: signed out by a token set there that GitHub refuses;
 * `__agentUnverified = ['dev-nas:github']`: a saved account gh couldn't check (unknown, with its login).
 * `__agentSignOutDropped = 'done' | 'late' | 'lost'` fails the next sign-out's call as if the connection dropped: it
 * signed out there, does so after the next status read, or never got there. */
import type { RemoteAgent } from './remote-agent-login';

const agents = new Map<string, RemoteAgent[]>();
const sent = new Map<string, string>();
const fresh = (): RemoteAgent[] => [
  { provider: 'claude', name: 'Claude Code', installed: true, signedIn: false, signIn: null },
  { provider: 'codex', name: 'Codex', installed: true, signedIn: false, signIn: null },
  ...((window as any).__agentGithub ? [{ provider: 'github' as const, name: 'GitHub', installed: true, signedIn: false, signIn: null }] : []),
];
const GITHUB_DEVICE = 'https://github.com/login/device';
const NAMES: Record<string, string> = { 'dev-studio': 'Studio iMac', 'dev-nas': 'Home NAS' };
const me = () => (window as any).__thisDeviceId ?? 'dev-this';
/** Run ids, like the host's: each start gets the next, from a random start that a restart picks again. */
const seed = () => Math.floor(Math.random() * 2 ** 52);
let lastRun = seed();
const CODEX_DEVICE = 'https://auth.openai.com/codex/device';

/** What the host's sign-ins did since the last read. */
function advance(deviceId: string, list: RemoteAgent[]): void {
  const w = window as any;
  for (const agent of list) {
    const k = `${deviceId}:${agent.provider}`, run = agent.signIn, hostStart: string[] = w.__agentHostStart ?? [];
    const replace: string[] = w.__agentHostReplace ?? [], fail: Record<string, string> = w.__agentHostFail ?? {};
    if (fail[k] && run && ['starting', 'waiting', 'needs-code'].includes(run.state)) { agent.signIn = { state: 'failed', message: fail[k], run: run.run }; delete fail[k]; }
    else if (hostStart.includes(k)) { w.__agentHostStart = hostStart.filter(item => item !== k); agent.signIn = { state: 'starting', run: ++lastRun }; sent.delete(k); }
    // Another device cancelled this run and started its own between two reads.
    else if (replace.includes(k)) {
      w.__agentHostReplace = replace.filter(item => item !== k); sent.delete(k); ++lastRun;
      agent.signIn = agent.provider === 'codex' ? { state: 'waiting', url: CODEX_DEVICE, userCode: 'R2R2-R2R2', run: lastRun } : { state: 'needs-code', url: `https://claude.com/cai/oauth/authorize?code=true&state=run-${lastRun}`, run: lastRun };
    }
    // A cancelled run settles once its CLI has ended (another device's start replaces it first).
    else if (run?.state === 'failed' && run.settled === false) {
      const crosses: string[] = w.__agentCancelCrosses ?? [];
      if (crosses.includes(k)) { w.__agentCancelCrosses = crosses.filter(item => item !== k); agent.signIn = { state: 'done', run: run.run, settled: true }; agent.signedIn = true; }
      else agent.signIn = { ...run, settled: true };
    }
    else if (run?.state === 'starting' && agent.provider === 'github') agent.signIn = { state: 'waiting', url: GITHUB_DEVICE, userCode: '1A2B-C3D4', run: run.run };
    else if (run?.state === 'waiting' && agent.provider === 'github' && w.__githubApproved) { w.__githubApproved = false; agent.signIn = { state: 'done', run: run.run }; agent.signedIn = true; agent.account = 'octocat'; }
    else if (run?.state === 'starting') agent.signIn = agent.provider === 'codex'
      ? { state: 'waiting', url: CODEX_DEVICE, ...((w.__agentCodexNoCode ?? []).includes(k) ? {} : { userCode: 'K7QD-3MZPX' }), run: run.run }
      : { state: (w.__agentClaudeWaits ?? []).includes(k) ? 'waiting' : 'needs-code', url: `https://claude.com/cai/oauth/authorize?code=true&state=run-${run.run}`, run: run.run };
    else if ((run?.state === 'needs-code' || (run?.state === 'waiting' && agent.provider === 'claude')) && sent.has(k)) {
      const code = sent.get(k), ok = code === 'good-code'; sent.delete(k);
      // `silent`: Claude says nothing the host recognises and keeps waiting.
      if (code === 'silent') continue;
      agent.signIn = code === 'bad-format'
        ? { ...run, message: 'Claude didn’t accept that code. Paste the code again.', codeRejections: (run.codeRejections ?? 0) + 1 }
        : ok ? { state: 'done', run: run.run } : { state: 'failed', message: 'Claude didn’t accept that code. Start again and paste the new code.', run: run.run };
      agent.signedIn = ok || agent.signedIn;
    } else if (run?.state === 'waiting' && agent.provider === 'codex' && w.__codexApproved) { agent.signIn = { state: 'done' }; agent.signedIn = true; }
  }
}

/** Status reads that still show the old state before a dropped sign-out ends there (`__agentSignOutDropped = 'late'`). */
const lateSignOut = new Map<string, number>();
function signOut(agent: RemoteAgent, k: string): void {
  const w = window as any;
  agent.signedIn = false; delete agent.account;
  for (const flag of ['__agentSignedIn', '__agentUnverified']) w[flag] = (w[flag] ?? []).filter((item: string) => item !== k);
}

export function previewAgentSignIn(args: Record<string, any>): unknown {
  const w = window as any;
  (w.__agentSignInCalls ??= []).push({ ...args });
  if (w.__agentSignInError) { const error = w.__agentSignInError; w.__agentSignInError = undefined; throw new Error(error); }
  if ((w.__agentRefused ?? []).includes(args.deviceId)) throw new Error(`Signing agents in on ${NAMES[args.deviceId] ?? 'that computer'} needs Full access. Next: give this device (ID ${me()}) full access there: in PandaCode, Remote access › Devices; on a PandaOS server, the desktop menu PandaCode Connect › Change device access › Full, or \`sudo panda-connect grant ${me()} full\`.`);
  if ((w.__agentPending ?? []).includes(args.deviceId)) throw new Error(`Waiting for approval on ${NAMES[args.deviceId] ?? 'that computer'}. Next: grant this device (ID ${me()}) full access there: in PandaCode, Remote access › Devices; on a PandaOS server, the desktop menu PandaCode Connect › Change device access, or \`sudo panda-connect grant ${me()} full\`.`);
  // An older host words its refusal for a method it doesn't know as being about tasks.
  if ((w.__agentRefusedOld ?? []).includes(args.deviceId)) throw new Error(`This device can only view tasks on ${NAMES[args.deviceId] ?? 'that computer'}. Next: give this device (ID ${me()}) full access there: in PandaCode, Remote access › Devices; on a PandaOS server, the desktop menu PandaCode Connect › Change device access › Full, or \`sudo panda-connect grant ${me()} full\`.`);
  if (args.action === 'status' && w.__agentStatusFailures > 0) { w.__agentStatusFailures--; throw new Error('That computer did not answer in time.'); }
  // The host restarted: its sign-ins are gone.
  if (args.action === 'status' && (w.__agentHostRestart ?? []).includes(args.deviceId)) { w.__agentHostRestart = w.__agentHostRestart.filter((id: string) => id !== args.deviceId); agents.delete(args.deviceId); lastRun = seed(); }
  const list = agents.get(args.deviceId) ?? fresh();
  agents.set(args.deviceId, list);
  for (const a of list) {
    const k = `${args.deviceId}:${a.provider}`;
    a.installed = !(w.__agentNotInstalled ?? []).includes(k);
    if ((w.__agentSignedIn ?? []).includes(k)) { a.signedIn = true; if (a.provider === 'github') a.account = 'octocat'; }
    if ((w.__agentUnknown ?? []).includes(k)) a.signedIn = null;
    if ((w.__agentEnvironment ?? []).includes(k)) { a.signedIn = true; a.signedInVia = 'environment'; }
    if ((w.__agentEnvironmentRejected ?? []).includes(k)) { a.signedIn = false; a.signedInVia = 'environment'; }
    if ((w.__agentUnverified ?? []).includes(k)) { a.signedIn = null; a.account = 'octocat'; }
  }
  const agent = list.find(a => a.provider === args.provider), k = `${args.deviceId}:${args.provider}`;
  if (args.action !== 'status' && !agent) throw new Error('Sign-in from another computer is available for Claude Code and Codex.');
  if (args.action === 'status') advance(args.deviceId, list);
  const late = lateSignOut.get(args.deviceId), github = list.find(a => a.provider === 'github');
  if (args.action === 'status' && late !== undefined && github) { if (late > 0) lateSignOut.set(args.deviceId, late - 1); else { lateSignOut.delete(args.deviceId); signOut(github, `${args.deviceId}:github`); } }
  // Another device's start that got there first: this start then starts nothing.
  const hostStart: string[] = w.__agentHostStart ?? [];
  if (args.action === 'start' && agent && hostStart.includes(k)) { w.__agentHostStart = hostStart.filter(item => item !== k); agent.signIn = { state: 'starting', run: ++lastRun }; }
  let startedNow = false;
  if (args.action === 'start' && agent && !['starting', 'waiting', 'needs-code'].includes(agent.signIn?.state ?? '')) {
    // `__agentStartLink`: the start's own reply already carries Codex's link and code.
    agent.signIn = w.__agentStartLink && agent.provider === 'codex' ? { state: 'waiting', url: CODEX_DEVICE, userCode: 'K7QD-3MZPX', run: ++lastRun } : { state: 'starting', run: ++lastRun };
    sent.delete(k); startedNow = true;
    if (w.__agentStartDropped) { w.__agentStartDropped = undefined; throw new Error('That computer did not answer in time.'); }
  }
  // Like the host: a code or cancel naming a run that isn't the current one changes nothing.
  if ((args.action === 'code' || args.action === 'cancel') && args.run != null && agent?.signIn && args.run !== agent.signIn.run) throw new Error('That sign-in already ended.');
  if (args.action === 'cancel' && agent && ['starting', 'waiting', 'needs-code'].includes(agent.signIn?.state ?? '')) agent.signIn = { state: 'failed', message: 'Sign-in cancelled.', run: agent.signIn?.run, settled: false };
  if (args.action === 'signOut') {
    if (agent?.provider !== 'github') throw new Error('Only GitHub can be signed out from another computer.');
    const dropped = w.__agentSignOutDropped; w.__agentSignOutDropped = undefined;
    if (dropped === 'late') lateSignOut.set(args.deviceId, 1);
    if (dropped === 'late' || dropped === 'lost') throw new Error('The connection to the relay was lost.');
    signOut(agent, k);
    if (dropped) throw new Error('That computer did not answer in time.');
  }
  if (args.action === 'cancel' && w.__agentCancelDropped) { w.__agentCancelDropped = undefined; throw new Error('That computer did not answer in time.'); }
  if (args.action === 'code' && agent) {
    if (!['starting', 'waiting', 'needs-code'].includes(agent.signIn?.state ?? '')) throw new Error('Claude Code isn’t signing in on that computer any more. Start the sign-in again.');
    if (agent.signIn?.state !== 'needs-code' && !(agent.provider === 'claude' && agent.signIn?.url)) throw new Error('Claude Code isn’t waiting for a code on that computer yet. Paste the code once its sign-in page shows one.');
    sent.set(k, args.code);
    if (w.__agentCodeDropped) { w.__agentCodeDropped = undefined; throw new Error('That computer did not answer in time.'); }
  }
  const reply = structuredClone(args.action === 'start' ? { agents: list, startedNow, ...(startedNow ? { startedRun: agent?.signIn?.run } : {}) } : { agents: list });
  (w.__agentSignInReplies ??= []).push({ action: args.action, deviceId: args.deviceId, reply });
  const delay = args.action === 'status' ? w.__agentStatusDelay : w.__agentDelay;
  if (!delay) return reply;
  if (args.action === 'status') w.__agentStatusDelay = undefined; else w.__agentDelay = undefined;
  return new Promise(resolve => setTimeout(() => resolve(reply), delay));
}
