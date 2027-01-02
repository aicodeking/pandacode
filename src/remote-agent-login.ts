/* Settings → Connections → Remote access → Agent sign-in: signs Claude Code, Codex and the GitHub CLI in on
 * another of your computers from here, so a server never needs a terminal for it (src-tauri/src/remote/agent_login.rs,
 * methods/agents.rs). That computer runs the sign-in; this window shows Codex's and GitHub's one-time code, opens the
 * sign-in page in this computer's browser (the visible link works where a pop-up is blocked) and passes
 * back the code Claude's page shows. */
import { copyToClipboard } from './clipboard.ts';
import { escape, icon } from './dom';
import { errorText } from './error-text';
import { githubSignedIn } from './remote-progress';
import { infoMark } from './tooltip';
import type { RemoteDevice, RemoteHost } from './remote-types';

type Provider = 'claude' | 'codex' | 'github';
type State = 'starting' | 'waiting' | 'needs-code' | 'done' | 'failed';
/** `codeRejections`: Claude codes the CLI refused in this run; a rise re-arms the code field. `run`: which start it is.
 * `settled: false`: stopped but not yet ended there (a Cancel that crossed it finishing may still end done). */
interface SignIn { state: State; url?: string; userCode?: string; message?: string; codeRejections?: number; run?: number; settled?: boolean }
/** `signedInVia: 'environment'`: signed in through an API key or token in its environment there, in a connection mode that uses it.
 * With `signedIn: false` GitHub didn't take that token. `account`: GitHub's login there, while signed in; with
 * `signedIn: null`, one saved there that gh couldn't check. */
export interface RemoteAgent { provider: Provider; name: string; installed: boolean; signedIn: boolean | null; signedInVia?: 'environment'; account?: string; signIn: SignIn | null }
/** `startedNow`: only on the start call that started the CLI there (its link may open by itself); `startedRun`: that run's id. */
interface Reply { agents: RemoteAgent[]; startedNow?: boolean; startedRun?: number }
/** `agents`: the last good reply, kept through a failed poll (`warning`). `error`: no reply to show; `stuck` when Retry can't help. */
interface DeviceView { agents?: RemoteAgent[]; error?: string; stuck?: boolean; warning?: string; failures: number }
interface Live { status: HTMLElement; alert: HTMLElement }
/** A computer's warning (a status region) and error (an alert region), kept across redraws. */
interface Notes { warning: HTMLElement; error: HTMLElement }
/** A computer's block, kept while it is listed: its top row (offline, error or loading), its warning and error, then one
 * item per agent (`rows`, by agent key): the agent's row and, right under it, the agent's alert. */
interface Block { el: HTMLElement; top: HTMLElement; rows: Map<string, HTMLElement> }
type Action = 'status' | 'start' | 'code' | 'cancel' | 'signOut';

const POLL_MS = 2000, MAX_POLL_MS = 30_000;
const ACTIVE: State[] = ['starting', 'waiting', 'needs-code'];
const TIP = 'Signs Claude Code, Codex and the GitHub CLI in on that computer, for the setup its agents use, without opening a terminal there. GitHub signs in as the user PandaCode runs as there, the one that clones projects for remote tasks. Needs Full access on that computer. The sign-in page opens in this computer’s browser.';
/** Agents whose sign-in shows a one-time code to enter on its page (copied before the page opens). */
const DEVICE_CODE: Provider[] = ['codex', 'github'];
/** With this computer's ID unknown, the grant command names where to find it instead. */
const grant = (thisDevice: string | undefined) => thisDevice ? `\`sudo panda-connect grant ${thisDevice} full\`` : '`sudo panda-connect grant`, followed by this computer’s ID (shown under Remote access) and `full`';
const none = (thisDevice: string | undefined) => `None of your other computers has remote control on. Turn it on there under Settings → Connections → Remote access to sign its agents in from here. A PandaOS server has it on by default: connect to it under Settings → Connections → PandaOS, then give this computer Full there with ${grant(thisDevice)}.`;
/** How long "Checking code…" waits for Claude's answer before giving the field back. */
const CODE_ANSWER_MS = 15_000;
/** A sign-out ends there within this (agents/github.rs `SIGN_OUT_BUDGET`, 12 s, and its status reads). */
const SIGN_OUT_MS = 20_000;
const NO_ANSWER = 'No answer from Claude yet. Paste the code again, or Cancel.';
/** Refusals and old hosts: asking again won't help until something changes there. */
const STUCK = /needs Full access|blocked this device|waiting for approval|not allowed/i;
/** An older host words a refusal for any method it doesn't know as being about tasks. */
const TASK_REFUSAL = /can only view tasks|starting new tasks needs Full|is not allowed to do that/i;
/** Errors the host itself answers a start or code with (methods/agents.rs): shown in the agent's alert, never retried. */
const HOST_REASON = /is still ending its last sign-in|is not installed on that computer|^Could not start |isn.t signing in on that computer any more|Only Claude Code takes a pasted code|^Paste the code the sign-in page shows|^That sign-in already ended\.$|isn.t waiting for a code on that computer|is still checking the last code/;
/** What the status says when the sign-in page couldn't open by itself. */
const OPEN_FAILED = 'Couldn’t open the sign-in page. Use Open the sign-in page.';
/** A call that may have reached the computer and run there (client.rs `maybe_ran`). */
const MAYBE_SENT = /^(That computer did not answer in time|The connection to the relay was lost)\.$/;
/** This computer's own errors for a call it never sent (client.rs, socket.rs, remote.rs). */
const NOT_SENT = /^(That computer is offline|That computer is not on this account|Not connected to the relay|Sign in to PandaCode Connect first|Too much is waiting to go to the relay\. Try again in a moment|Too many requests to that computer\. Try again in a moment)\.$/;
const transport = (text: string) => MAYBE_SENT.test(text) || NOT_SENT.test(text);
/** A code whose call dropped may still have reached the sign-in: its answer is read again rather than assumed lost. */
const dropped = (where: string) => `The connection dropped while sending the code to ${where}. Wait a moment; if the sign-in doesn’t finish, enter the code again.`;
/** What a start, code or cancel that surely didn't reach the computer says (polls say "Trying again…"). */
const ACTION_WARNING: Record<Exclude<Action, 'status'>, (where: string, why: string) => string> = {
  start: (where, why) => `The sign-in didn’t reach ${where} (${why}). Press Sign in again.`,
  code: (where, why) => `The code didn’t reach ${where} (${why}). Submit it again.`,
  cancel: (where, why) => `Cancel didn’t reach ${where} (${why}). Press Cancel again.`,
  signOut: (where, why) => `Sign out didn’t reach ${where} (${why}). Press Sign out again.`,
};
/** A reason inside parentheses, without its own closing period. */
const inner = (message: string) => message.trim().replace(/\.$/, '');
/** PandaOS's package name for each harness (`sudo panda-agents-install <name>`, docs/pandaos.md). */
const PACKAGE: Record<Exclude<Provider, 'github'>, string> = { claude: 'claude-code', codex: 'codex' };
const notInstalled = (agent: RemoteAgent, where: string) => agent.provider === 'github' ? `Not installed. Install the GitHub CLI (\`gh\`) on ${where}, then press Refresh.` : `Not installed. Install ${agent.name} on ${where} (on PandaOS: \`sudo panda-agents-install ${PACKAGE[agent.provider]}\`; on T3 boxes, add it to \`/etc/pandaos/agents.nix\` instead, see the PandaOS guide), then press Refresh.`;
/** GitHub signed in by a `GH_TOKEN` / `GITHUB_TOKEN` set there: gh refuses `auth login` and `logout` while it's set. */
const githubToken = (agent: RemoteAgent) => agent.provider === 'github' && agent.signedInVia === 'environment';
function tokenText(agent: RemoteAgent, where: string): string {
  const token = `\`GH_TOKEN\` or \`GITHUB_TOKEN\` set on ${where}`;
  // gh reports a token it couldn't check (no network) the same way as a refused one.
  if (agent.signedIn === false) return `The ${token} isn’t accepted. Replace or remove it there. The GitHub CLI also reports this when it can’t reach GitHub.`;
  if (agent.signedIn === null) return `Uses the ${token}, which couldn’t be checked. Remove it there to sign in from here.`;
  return `${agent.account ? `Signed in as ${agent.account}` : 'Signed in'} with a ${token}. Remove it there to sign in from here.`;
}
/** The host's texts say "that computer": its name instead. */
const named = (text: string, where: string) => text.replace(/\bthat computer\b/gi, () => where);
const loginText = (agent: RemoteAgent, where: string) => githubToken(agent) ? tokenText(agent, where)
  : agent.signedIn === null && agent.account ? `The saved sign-in for ${agent.account} couldn’t be checked`
  : !agent.installed ? notInstalled(agent, where) : agent.signedIn === true ? (agent.account ? `Signed in as ${agent.account}` : 'Signed in') : agent.signedIn === false ? 'Not signed in' : 'Sign-in status unknown';
/** A GitHub row to bring into view and focus once it shows (a failed start's "Sign in to GitHub" action), by computer. */
let wantedGithub: string | undefined, headingShown = false;
/** Computers whose GitHub sign-in was reached from a failed start: the next sign-in there that ends done says to press
 * Retry. Cleared by that sign-in and when the section closes (Settings closed), so a later, unrelated one doesn't. */
const fromStrip = new Set<string>();
const renders = new Set<() => void>();
/** Focuses `deviceId`'s GitHub row (its Sign in button) in Agent sign-in as soon as it shows. */
export function revealGithubSignIn(deviceId: string): void {
  wantedGithub = deviceId; headingShown = false; fromStrip.add(deviceId);
  for (const render of renders) render();
}
const active = (run: SignIn | null | undefined) => !!run && ACTIVE.includes(run.state);
/** Whether `run` takes a pasted code: once Claude's link shows, even before its prompt is seen (the host takes it then). */
const takesCode = (provider: Provider, run: SignIn | null | undefined) => run?.state === 'needs-code' || (provider === 'claude' && run?.state === 'waiting' && !!run.url);
/** The host's reason for a Cancel (account_sign_in.rs `CANCELLED`). */
const CANCELLED = 'Sign-in cancelled.';
/** What each element last said (for [`say`]). */
const said = new WeakMap<HTMLElement, string>();
/** Sets `el`'s text, with each `…` segment shown as code; built from text nodes, never parsed as markup. Text with an
 * odd backtick stays literal. Only a change touches the element, so a live region announces real changes only. */
function say(el: HTMLElement, text: string): void {
  if ((said.get(el) ?? el.textContent ?? '') === text) return;
  said.set(el, text);
  const parts = text.split('`');
  if (parts.length < 3 || parts.length % 2 === 0) { el.textContent = text; return; }
  el.replaceChildren(...parts.map((part, at) => {
    if (at % 2 === 0) return part;
    const code = document.createElement('code');
    code.textContent = part;
    return code;
  }));
}

/** Mounts the section; Remote access passes its device list with `update` (no fetch of its own). */
export function mountRemoteAgentLogin(root: HTMLElement, host: RemoteHost): { update(devices: RemoteDevice[]): void; dispose(): void } {
  /** `ready` once Remote access passed its first device list. */
  /** `markup`: what each redrawn element shows. `focusNext`: where focus goes next, a `|`-separated list of keys (the
   * first that exists wins). `emptyNote`: what shows with no other computer. */
  let devices: RemoteDevice[] = [], disposed = false, ready = false, focusNext = '';
  const emptyNote = document.createElement('p');
  emptyNote.className = 'remote-note';
  const markup = new WeakMap<HTMLElement, string>(), notes = new Map<string, Notes>(), blocks = new Map<string, Block>();
  /** Codes whose call dropped (by agent): the computer's warning says so while the code is checked. */
  const droppedCodes = new Set<string>();
  /** The run id each sign-in this window started got: only that run's link opens by itself. */
  const startedRun: Record<string, number | undefined> = {};
  const views: Record<string, DeviceView> = {}, codes: Record<string, string> = {}, timers: Record<string, number> = {};
  /** Sign-ins started or seen running here: their outcome is shown; an old one on the host is not. */
  const watched = new Set<string>(), opened = new Set<string>();
  /** Sign-ins started from this window (only their links open by themselves); Claude codes sent and not yet answered,
   * with the run each was sent to: a new run (another device's start) is no answer and shows its own code field. */
  const started = new Set<string>(), checking = new Map<string, number | undefined>();
  /** Per code sent: the run's refusal count then, so a rise means Claude asked again (only while `checking` holds it). */
  const rejectedAt: Record<string, number> = {};
  /** A start or cancel sent and not answered yet; a "Sign in again" waiting for the user to confirm replacing the account. */
  const pending = new Map<string, 'start' | 'cancel' | 'signOut'>(), confirming = new Set<string>(), confirmingOut = new Set<string>();
  /** What the host answered a start or code with (or a note of this window's), shown until the user acts on that agent again. */
  const hostErrors: Record<string, string> = {};
  /** GitHub sign-ins reached from a failed start that ended done (their status says to press Retry); computers
   * reached that way that list no GitHub row (an older host: a note says what to do instead). */
  const retryHint = new Set<string>(), noGithub = new Set<string>();
  /** GitHub sign-outs whose reply was lost: the account then, and until when the status is read again before saying
   * it is still signed in (the logout may still be running there). `signOutSent`: when each was sent. */
  const lostSignOut = new Map<string, { account?: string; until: number }>(), signOutSent: Record<string, number> = {};
  /** When each code now being checked was sent. */
  const checkingSince: Record<string, number> = {};
  /** Per computer: the last call sent, and the latest start, code or cancel whose reply was applied; a status
   * sent before that is stale (it may arrive later, from the read lane) and is dropped. */
  const sent: Record<string, number> = {}, actionApplied: Record<string, number> = {};
  /** Per computer: the newest call whose answer was applied. Any status sent before it is dropped: its snapshot is
   * older (it may hold a run that has since been replaced). Run ids can't order this: a restarted host starts them
   * again at a random point. */
  const applied: Record<string, number> = {};
  /** Runs the user cancelled from this window (by agent): their end is said in the status region, not as an alert. */
  const cancelledHere = new Map<string, number | undefined>();
  /** Per agent: Codex's code copied to the clipboard before its page opened; a page that couldn't open by itself. */
  const copied = new Map<string, string>(), openFailed = new Set<string>();
  /** Unbinds this section's listeners when it is disposed (a remount binds its own). */
  const listening = new AbortController();
  /** One status and one alert region per agent, kept across polls so only real changes are announced. An alert sits
   * right under its agent's row and is never moved or re-inserted while its computer is listed. */
  const live = new Map<string, Live>();
  const body = document.createElement('div');
  root.replaceChildren(body);
  const key = (deviceId: string, provider: Provider) => `${deviceId}:${provider}`;
  const hosts = () => devices.filter(device => !device.current && device.host);
  const online = (deviceId: string) => devices.some(device => device.id === deviceId && device.online);
  const nameOf = (deviceId: string) => devices.find(device => device.id === deviceId)?.name ?? 'that computer';
  function failText(e: unknown, deviceId: string): string {
    const text = errorText(e), next = text.indexOf('Next:');
    if (/unknown method/i.test(text)) return `Update PandaCode on ${nameOf(deviceId)} to sign its agents in from here.`;
    if (TASK_REFUSAL.test(text)) return `Signing agents in on ${nameOf(deviceId)} needs Full access.${next >= 0 ? ` ${text.slice(next)}` : ' Give this device Full access there under Remote access › Devices.'}`;
    return text;
  }
  const stuck = (text: string) => STUCK.test(text) || text.startsWith('Update PandaCode on');
  const k$ = (k: string) => CSS.escape(k);

  function liveFor(k: string): Live {
    let regions = live.get(k);
    if (!regions) {
      const status = document.createElement('span'), alert = document.createElement('div');
      status.className = 'remote-agent-status'; status.setAttribute('role', 'status'); status.tabIndex = -1; status.dataset.key = `${k}:status`;
      alert.className = 'remote-code remote-agent-alert'; alert.setAttribute('role', 'alert'); alert.dataset.agentAlert = k;
      live.set(k, regions = { status, alert });
    }
    return regions;
  }
  function notesFor(deviceId: string): Notes {
    let regions = notes.get(deviceId);
    if (!regions) {
      const warning = document.createElement('p'), error = document.createElement('small');
      warning.className = 'remote-note remote-agent-warning'; warning.setAttribute('role', 'status'); warning.dataset.agentWarning = deviceId;
      error.className = 'remote-agent-error'; error.id = `agent-error-${deviceId}`; error.setAttribute('role', 'alert'); error.dataset.agentError = deviceId;
      notes.set(deviceId, regions = { warning, error });
    }
    return regions;
  }
  /** Whether `run` ended by a Cancel the user pressed here. */
  const ownCancel = (k: string, run: SignIn | null | undefined) => run?.state === 'failed' && run.message === CANCELLED && cancelledHere.has(k) && cancelledHere.get(k) === run.run;
  function statusText(k: string, run: SignIn | null, where: string): string {
    if (pending.get(k) === 'start') return `Starting the sign-in on ${where}…`;
    if (pending.get(k) === 'cancel') return 'Cancelling…';
    if (pending.get(k) === 'signOut') return 'Signing out…';
    if (lostSignOut.has(k)) return `Checking whether GitHub is signed out on ${where}…`;
    if (retryHint.has(k)) return 'Signed in. Go back to the task and press Retry.';
    if (watched.has(k) && ownCancel(k, run)) return CANCELLED;
    if (!run || !watched.has(k) || !active(run)) return '';
    if (run.state === 'starting') return `Starting the sign-in on ${where}…`;
    const unopened = openFailed.has(k) ? `${OPEN_FAILED} ` : '';
    if (takesCode(split(k)[1], run)) return checking.has(k) ? 'Checking code…' : run.state === 'needs-code' ? `${unopened}Paste the code the sign-in page shows.` : `${unopened}Sign in on the page, then paste the code it shows.`;
    // Codex printed its link but no code PandaCode could read (a changed layout).
    if (split(k)[1] === 'codex' && run.url && !run.userCode) return `${unopened}Open the page and enter the code Codex shows on ${where}’s terminal.`;
    if (split(k)[1] === 'github' && run.url && !run.userCode) return `${unopened}Open the page and enter the code the GitHub CLI shows on ${where}’s terminal.`;
    // The code is in the status text too, so a screen reader announces it as it arrives.
    const wasCopied = run.userCode && copied.get(k) === run.userCode ? 'Code copied. ' : '';
    return run.userCode ? `${wasCopied}${unopened}Enter code ${run.userCode} on the sign-in page, then come back here.` : `${unopened}Waiting for you to finish in your browser…`;
  }
  function panel(deviceId: string, agent: RemoteAgent): string {
    const run = agent.signIn, k = key(deviceId, agent.provider), where = escape(nameOf(deviceId)), name = escape(agent.name), ek = escape(k);
    if (!run || !watched.has(k) || !active(run)) return '';
    const userCode = run.userCode ? `<p>Enter this code on the sign-in page:</p><div class="remote-code-row"><output class="remote-user-code" aria-label="One-time code for ${name} on ${where}">${escape(run.userCode)}</output><button type="button" class="secondary-button" data-agent-copy="${escape(run.userCode)}" data-key="${ek}:copy">${icon('copy')}Copy code</button></div>` : '';
    const paste = takesCode(agent.provider, run) && !checking.has(k) ? `<div class="remote-code-row"><input type="text" class="remote-agent-code" data-agent-code="${ek}" data-key="${ek}:code" aria-label="Code from the ${name} sign-in page" placeholder="Paste the code the page shows" autocomplete="off" spellcheck="false" maxlength="4096" value="${escape(codes[k] ?? '')}"><button type="button" class="primary-button" data-agent-submit="${ek}" data-key="${ek}:submit">Submit</button></div>` : '';
    const link = run.url ? `<a class="remote-agent-open" href="${escape(run.url)}" data-agent-open="${escape(run.url)}" data-key="${ek}:open">Open the sign-in page${icon('external')}</a>` : '';
    const cancelling = pending.get(k) === 'cancel' ? ' disabled' : '';
    return `<div class="remote-code remote-agent-panel">${userCode}${paste}<div class="remote-code-row">${link}<button type="button" class="secondary-button" data-agent-cancel="${ek}" data-key="${ek}:cancel" aria-label="Cancel signing ${name} in on ${where}"${cancelling}>Cancel</button></div></div>`;
  }
  /** Asks before a sign-in that replaces the account the agent is signed in with there. */
  function confirmPanel(k: string, agent: RemoteAgent, where: string): string {
    const ek = escape(k), name = escape(agent.name);
    // gh keeps the earlier account; the other CLIs replace it.
    const [text, go, keep] = agent.provider === 'github'
      ? [agent.signedIn === true ? `The account you sign in with becomes the active GitHub account on ${where}.` : `PandaCode can’t tell whether GitHub is signed in on ${where}. If it is, the account you sign in with becomes the active one.`, 'Continue to sign in', agent.signedIn === true ? 'Keep the current account' : 'Don’t sign in']
      : agent.signedInVia === 'environment'
      ? [`${name} on ${where} is signed in with an API key or token from its environment, which its connection mode uses. Signing in saves a ${name} login as well; while that key or token is set, it keeps taking precedence.`, 'Sign in anyway', 'Don’t sign in']
      : agent.signedIn === true ? [`This replaces the account ${name} is signed in with on ${where}.`, 'Replace and sign in', 'Keep the current account']
      : [`PandaCode can’t tell whether ${name} is signed in on ${where}. If it is, signing in replaces that account.`, 'Sign in anyway', 'Don’t sign in'];
    return `<div class="remote-code remote-agent-panel" role="group" aria-labelledby="${ek}:replace"><p id="${ek}:replace">${text}</p><div class="remote-code-row"><button type="button" class="primary-button" data-agent-confirm="${ek}" data-key="${ek}:confirm">${go}</button><button type="button" class="secondary-button" data-agent-keep="${ek}" data-key="${ek}:keep">${keep}</button></div></div>`;
  }
  /** Asks before GitHub signs out there: remote tasks then can't clone private repos. */
  function signOutPanel(k: string, where: string): string {
    const ek = escape(k);
    return `<div class="remote-code remote-agent-panel" role="group" aria-labelledby="${ek}:replace"><p id="${ek}:replace">Sign GitHub out on ${where}? Remote tasks on ${where} won’t be able to clone private repos until GitHub is signed in again. This removes the login from ${where} but doesn’t revoke it on GitHub. To revoke it, open GitHub’s settings, then Applications.</p><div class="remote-code-row"><button type="button" class="primary-button" data-agent-sign-out-confirm="${ek}" data-key="${ek}:confirm">Sign out</button><button type="button" class="secondary-button" data-agent-keep="${ek}" data-key="${ek}:keep">Stay signed in</button></div></div>`;
  }
  function agentRow(deviceId: string, agent: RemoteAgent): string {
    const k = key(deviceId, agent.provider), ek = escape(k), where = escape(nameOf(deviceId)), label = escape(agent.name);
    const busy = (active(agent.signIn) && watched.has(k)) || pending.has(k) || confirming.has(k) || confirmingOut.has(k) || lostSignOut.has(k);
    const refresh = !agent.installed || (githubToken(agent) && agent.signedIn !== true && !busy);
    const start = refresh ? `<button type="button" class="secondary-button" data-agent-retry="${escape(deviceId)}" data-key="${ek}:refresh" aria-label="Refresh ${where} (${label})">Refresh</button>`
      : busy || githubToken(agent) ? '' : `<button type="button" class="secondary-button" data-agent-start="${ek}" data-key="${ek}:start" aria-label="${agent.signedIn ? 'Sign in again' : 'Sign in'} on ${where} (${label})">${agent.signedIn ? `Sign in again on ${where}` : `Sign in on ${where}`}</button>`;
    // Only GitHub signs out from here (`gh auth logout`): the box's agents and remote starts then can't use it. Also
    // while its state is unknown: gh may hold a login it couldn't check.
    const signOut = agent.provider === 'github' && agent.installed && agent.signedIn !== false && !githubToken(agent) && !busy ? `<button type="button" class="secondary-button" data-agent-sign-out="${ek}" data-key="${ek}:sign-out" aria-label="Sign out on ${where} (${label})">Sign out</button>` : '';
    const button = signOut ? `<div class="remote-code-row">${start}${signOut}</div>` : start;
    const below = confirming.has(k) ? confirmPanel(k, agent, where) : confirmingOut.has(k) ? signOutPanel(k, where) : panel(deviceId, agent);
    return `<div class="setting-row" data-agent-row="${ek}"><div><strong>${label} on ${where}</strong><small class="remote-agent-login-text" data-coded="${escape(loginText(agent, nameOf(deviceId)))}" data-key="${ek}:text" tabindex="-1"></small><span data-live-status="${ek}"></span></div>${button}</div>${below}`;
  }
  /** The computer's own row above its agents, under its heading: offline, its error (the text is in its error region,
   * just below), or loading. */
  function deviceTop(device: RemoteDevice): string {
    const view = views[device.id], id = escape(device.id), name = escape(device.name);
    if (!device.online) return `<div class="setting-row"><div><small>Offline</small></div></div>`;
    if (view?.error) {
      const [label, aria] = view.stuck ? ['Refresh', `Refresh ${name}`] : ['Retry', `Retry ${name}`];
      return `<div class="setting-row"><div></div><button type="button" class="secondary-button" data-agent-retry="${id}" data-key="${id}:retry" aria-label="${aria}" aria-describedby="agent-error-${id}">${label}</button></div>`;
    }
    if (!view?.agents) return `<div class="setting-row" data-key="${id}:loading" tabindex="-1" aria-label="${name}: checking its agents"><div><small>Checking its agents…</small></div></div>`;
    if (noGithub.has(device.id) && !view.agents.some(agent => agent.provider === 'github')) return `<p class="remote-note" data-key="${id}:no-github" tabindex="-1">${name} runs an older PandaCode without GitHub sign-in here. Update PandaCode on ${name}, or run <code>gh auth login</code> there as the user PandaCode runs as.</p>`;
    return '';
  }
  function blockFor(deviceId: string): Block {
    let block = blocks.get(deviceId);
    if (!block) {
      const el = document.createElement('div'), heading = document.createElement('h4'), top = document.createElement('div'), regions = notesFor(deviceId);
      // One labelled group per computer, so its agents don't run into the next computer's.
      el.dataset.agentDevice = deviceId; el.className = 'remote-agent-computer'; el.setAttribute('role', 'group');
      heading.className = 'remote-agent-computer-name'; heading.id = `agent-computer-${deviceId}`; heading.textContent = nameOf(deviceId);
      el.setAttribute('aria-labelledby', heading.id);
      el.append(heading, top, regions.warning, regions.error);
      blocks.set(deviceId, block = { el, top, rows: new Map() });
    }
    return block;
  }
  /** The element holding agent `k`'s row; its alert follows it. */
  function rowFor(block: Block, k: string): HTMLElement {
    let row = block.rows.get(k);
    if (!row) {
      const item = document.createElement('div');
      row = document.createElement('div');
      item.dataset.agentItem = k;
      item.append(row, liveFor(k).alert);
      block.el.append(item);
      block.rows.set(k, row);
    }
    return row;
  }
  /** Redraws `el` only when its markup changed. */
  function put(el: HTMLElement, html: string): void {
    if (markup.get(el) !== html) { fill(el, html); markup.set(el, html); }
  }
  /** A shown element matching `selector` (never one in a hidden agent item). */
  const shown = (selector: string) => body.querySelector<HTMLElement>(`${selector}:not([hidden] *)`);
  /** What an agent's alert says: why its watched sign-in failed, or why Claude asks for the code again. */
  function alertText(k: string, agent: RemoteAgent, where: string): string {
    const run = agent.signIn;
    // The host's own GitHub texts say "that computer" and may name GitHub already.
    const github = agent.provider === 'github', text = github && hostErrors[k] ? named(hostErrors[k], where) : hostErrors[k];
    if (text) return text.startsWith(`${agent.name} on `) || (github && text.includes('GitHub')) ? text : `${agent.name} on ${where}: ${text}`;
    if (!run || !watched.has(k) || ownCancel(k, run)) return '';
    const why = run.state === 'failed' ? run.message ?? 'The sign-in didn’t finish.' : run.state === 'needs-code' && !checking.has(k) ? run.message ?? '' : '';
    return why && `${agent.name} on ${where}: ${github ? named(why, where) : why}`;
  }
  /** Replaces `el`'s markup and moves the agents' kept status regions into their slots. */
  function fill(el: HTMLElement, html: string): void {
    el.innerHTML = html;
    for (const slot of el.querySelectorAll<HTMLElement>('[data-live-status]')) slot.replaceWith(liveFor(slot.dataset.liveStatus!).status);
    for (const coded of el.querySelectorAll<HTMLElement>('[data-coded]')) say(coded, coded.dataset.coded!);
  }
  /** Focus back on the control with `focusKey`; if it went (Retry → its row → the reply), on the next control of the
   * same agent, then of the same computer (keys run computer:agent:control), else the heading. Never the page. */
  function refocus(focusKey: string, caret: number | null): void {
    const agentPrefix = focusKey.slice(0, focusKey.lastIndexOf(':') + 1), devicePrefix = focusKey.slice(0, focusKey.indexOf(':') + 1);
    const control = (prefix: string) => prefix ? shown(`:is(button, input, a, [data-key$=":loading"])[data-key^="${k$(prefix)}"]`) : null;
    const again = shown(`[data-key="${k$(focusKey)}"]`) ?? control(agentPrefix) ?? control(devicePrefix) ?? shown('[data-key="heading"]');
    again?.focus();
    if (again instanceof HTMLInputElement && caret !== null) again.setSelectionRange(caret, caret);
  }
  /** Redraws only what changed: the heading and blocks when the list of computers does, a computer's top row and each
   * agent's row when their own markup does, so one computer's progress never touches another's. Regions are never
   * re-inserted while their computer is listed, and get new text only when it changed. */
  function render(): void {
    if (disposed) return;
    if (!ready) { body.innerHTML = ''; return; }
    const list = hosts(), listed = new Set(list.map(device => device.id));
    const thisDevice = devices.find(device => device.current)?.id;
    // A computer that left the list takes its regions with it.
    for (const k of live.keys()) if (!listed.has(split(k)[0])) { live.delete(k); delete hostErrors[k]; }
    for (const id of [...notes.keys(), ...blocks.keys()]) if (!listed.has(id)) { notes.delete(id); blocks.delete(id); }
    const focused = document.activeElement instanceof HTMLElement && body.contains(document.activeElement) ? document.activeElement : undefined;
    const focusKey = focused?.dataset.key, caret = focused instanceof HTMLInputElement ? focused.selectionStart : null;
    if (!body.firstElementChild) body.innerHTML = `<h3 class="settings-heading" id="agent-sign-in" tabindex="-1" data-key="heading">Agent sign-in ${infoMark(TIP, 'About agent sign-in')}</h3><div class="settings-group remote-agent-login"></div>`;
    const group = body.lastElementChild as HTMLElement;
    say(emptyNote, none(thisDevice));
    // Only what changed moves: a computer that left goes, a new one goes in before the next kept one, and the blocks
    // already there stay where they are (their live regions are never re-inserted).
    const wanted: Element[] = list.length ? list.map(device => blockFor(device.id).el) : [emptyNote];
    for (const child of [...group.children]) if (!wanted.includes(child)) child.remove();
    wanted.forEach((el, at) => { if (group.children[at] !== el) group.insertBefore(el, group.children[at] ?? null); });
    for (const device of list) {
      const block = blockFor(device.id), view = views[device.id], agents = device.online ? view?.agents ?? [] : [];
      block.el.toggleAttribute('data-offline', !device.online);
      const heading = block.el.firstElementChild as HTMLElement;
      if (heading.textContent !== device.name) heading.textContent = device.name;
      block.el.toggleAttribute('data-stuck', device.online && !!view?.error && !!view.stuck);
      put(block.top, deviceTop(device));
      const keys = new Set(agents.map(agent => key(device.id, agent.provider)));
      for (const agent of agents) put(rowFor(block, key(device.id, agent.provider)), agentRow(device.id, agent));
      for (const [k, row] of block.rows) row.parentElement!.hidden = !keys.has(k);
      const regions = notesFor(device.id), error = device.online ? view?.error ?? '' : '';
      const codeDropped = [...droppedCodes].some(k => split(k)[0] === device.id && checking.has(k));
      const warning = device.online && view?.agents ? view.warning ?? (codeDropped ? dropped(nameOf(device.id)) : '') : '';
      say(regions.warning, warning);
      say(regions.error, error);
    }
    if (focused && focusKey && document.activeElement !== focused) refocus(focusKey, caret);
    for (const device of list) for (const agent of views[device.id]?.agents ?? []) {
      const k = key(device.id, agent.provider), regions = liveFor(k), run = agent.signIn;
      const status = device.online ? statusText(k, run, nameOf(device.id)) : '', alert = alertText(k, agent, nameOf(device.id));
      say(regions.status, status);
      say(regions.alert, alert);
    }
    // A failed start's "Sign in to GitHub" action: once that computer's agents are known, its GitHub row (an older host
    // has none: the section heading, already shown, is as far as it goes).
    // Until then the heading shows and takes focus, once; after that the row takes focus only while it is still in
    // this section (someone who moved on keeps their place, and nothing jumps later).
    // A refusal there (no Full access, waiting for approval): that computer's Refresh, with its reason beside it.
    const mayFocus = !headingShown || root.contains(document.activeElement);
    if (wantedGithub && views[wantedGithub]?.error) {
      const id = k$(wantedGithub), block = blocks.get(wantedGithub), retry = shown(`[data-key="${id}:retry"]`);
      if (retry) { wantedGithub = undefined; if (mayFocus) { block?.el.scrollIntoView({ block: 'center' }); retry.focus({ preventScroll: true }); } }
    } else if (wantedGithub && views[wantedGithub]?.agents) {
      const k = key(wantedGithub, 'github'), row = shown(`[data-agent-row="${k$(k)}"]`);
      // An older host lists no GitHub row: a note in its block says what to do there instead.
      if (!row) { noGithub.add(wantedGithub); const device = devices.find(item => item.id === wantedGithub); if (device) put(blocks.get(wantedGithub)!.top, deviceTop(device)); }
      const heading = shown(`[data-key="${k$(wantedGithub)}:no-github"]`) ?? shown('[data-key="heading"]');
      wantedGithub = undefined;
      const control = [`${k}:start`, `${k}:refresh`, `${k}:sign-out`, `${k}:status`, `${k}:text`].map(next => shown(`[data-key="${k$(next)}"]`)).find(el => el?.checkVisibility()) ?? heading;
      if (mayFocus) { (row ?? heading)?.scrollIntoView({ block: 'center' }); control?.focus({ preventScroll: true }); }
    } else if (wantedGithub && !headingShown) {
      const heading = shown('[data-key="heading"]');
      if (heading) { headingShown = true; heading.scrollIntoView({ block: 'start' }); heading.focus({ preventScroll: true }); }
    } else if (wantedGithub && !mayFocus) wantedGithub = undefined;
    // Focus follows the flow only while it is in this section (or nowhere): Start or Cancel → its status, Codex's code →
    // Copy code, a code prompt → its field, the end (done, failed, cancelled) → Sign in. Never Cancel, so a second Enter
    // can't cancel.
    if (focusNext) {
      const target = focusNext.split('|').map(next => shown(`[data-key="${k$(next)}"]`)).find(Boolean), where = document.activeElement;
      if (target && (!where || where === document.body || root.contains(where))) target.focus();
      if (target) focusNext = '';
    }
  }
  /** Polls while a sign-in seen running here runs or hasn't settled (a Cancel may cross it finishing), or after a call
   * that didn't get through (until a read succeeds), backing off after failures. A refusal or an old host (`stuck`)
   * waits for Refresh. */
  function schedule(deviceId: string): void {
    window.clearTimeout(timers[deviceId]);
    const view = views[deviceId];
    const watching = view?.agents?.some(agent => (active(agent.signIn) || agent.signIn?.settled === false) && watched.has(key(deviceId, agent.provider)));
    const checkingOut = [...lostSignOut.keys()].some(k => split(k)[0] === deviceId);
    if (!(watching || checkingOut || view?.warning || (view?.error && !view.stuck)) || !online(deviceId)) return;
    const wait = Math.min(POLL_MS * 2 ** (view?.failures ?? 0), MAX_POLL_MS);
    timers[deviceId] = window.setTimeout(() => void call(deviceId, 'status'), wait);
  }
  /** Applies a reply: notes finished sign-ins, moves focus with the flow, redraws, then opens a new link once. */
  /** Opens a sign-in page by itself: Codex's code goes to the clipboard first (the page opens either way). A page that
   * couldn't open says so in the status, and focus goes to its visible link. */
  async function openPage(k: string, url: string, code: string | undefined): Promise<void> {
    if (code) await copyToClipboard(code).then(() => { copied.set(k, code); }, () => undefined);
    await host.openUrl(url).catch(() => { openFailed.add(k); focusNext = `${k}:open`; });
    render();
  }
  /** A sign-out whose reply was lost, once a status read shows what it did: said, and focus on what to do next. */
  function settleSignOut(deviceId: string, agent: RemoteAgent): void {
    const k = key(deviceId, agent.provider), lost = lostSignOut.get(k), where = nameOf(deviceId);
    if (!lost) return;
    const other = agent.signedIn === true && !!agent.account && !!lost.account && agent.account !== lost.account;
    if (agent.signedIn !== false && !other && Date.now() < lost.until) return;
    lostSignOut.delete(k);
    focusNext = agent.signedIn === false ? `${k}:start` : `${k}:sign-out|${k}:start|${k}:text`;
    if (agent.signedIn === false) host.notify(`${agent.name} is signed out on ${where}`);
    else hostErrors[k] = other ? `GitHub on ${where} is now signed in as ${agent.account}. Press Sign out again to remove it too.`
      : agent.signedIn === true ? `GitHub is still signed in on ${where}. Press Sign out to try again.`
      : `Couldn’t tell whether GitHub was signed out on ${where}. Press Sign out to try again.`;
  }
  function apply(deviceId: string, reply: Reply, action: Action, provider: Provider | undefined): void {
    const before = views[deviceId]?.agents ?? [], toOpen: [string, string, string | undefined][] = [];
    // Only the start that started the CLI there may open its page by itself (a retried or raced start doesn't).
    if (action === 'start' && provider) {
      const k = key(deviceId, provider);
      // The run this start began, as the host recorded it (not whatever run the status read after it shows).
      if (reply.startedNow === true) { started.add(k); startedRun[k] = reply.startedRun; }
      else { started.delete(k); delete startedRun[k]; }
    }
    if (action === 'signOut' && provider) {
      const k = key(deviceId, provider), agent = reply.agents.find(item => item.provider === provider);
      focusNext = `${k}:start`;
      if (agent?.signedIn === false) host.notify(`${agent.name} is signed out on ${nameOf(deviceId)}`);
    }
    for (const agent of reply.agents) {
      settleSignOut(deviceId, agent);
      const k = key(deviceId, agent.provider), run = agent.signIn, was = before.find(old => old.provider === agent.provider)?.signIn;
      if (active(run)) watched.add(k);
      const asks = takesCode(agent.provider, run);
      if (!asks || run?.run !== checking.get(k)) checking.delete(k);
      // Claude refused the code and waits for another: the field comes back with the host's reason.
      const askedAgain = asks && checking.has(k) && (run?.codeRejections ?? 0) > (rejectedAt[k] ?? 0);
      if (askedAgain) checking.delete(k);
      // Claude may refuse a code without a word we know: after a while with no answer the field comes back.
      const unanswered = asks && checking.has(k) && Date.now() - (checkingSince[k] ?? Date.now()) >= CODE_ANSWER_MS;
      if (unanswered) { checking.delete(k); hostErrors[k] = NO_ANSWER; focusNext = `${k}:code`; }
      // Only a sign-in started here and still running may open its link by itself.
      if (active(was) && !active(run)) started.delete(k);
      // The host lost it (restarted or updated): say so rather than show nothing.
      if (watched.has(k) && active(was) && !run) hostErrors[k] = `The sign-in on ${nameOf(deviceId)} ended (the computer restarted or PandaCode was updated). Start it again.`;
      if (watched.has(k) && active(was) && !active(run)) focusNext = `${k}:start`;
      if (watched.has(k) && asks && (!takesCode(agent.provider, was) || askedAgain)) focusNext = `${k}:code`;
      if (started.has(k) && run?.run === startedRun[k] && run?.userCode && !was?.userCode) focusNext = `${k}:copy`;
      // Codex's code is on screen before its page opens.
      // Only this window's own run: another device may have replaced it between polls.
      const ownRun = started.has(k) && run?.run === startedRun[k];
      const deviceCode = DEVICE_CODE.includes(agent.provider);
      if (run?.url && ownRun && active(run) && (!deviceCode || run.userCode) && !opened.has(`${k} ${run.run} ${run.url}`)) { opened.add(`${k} ${run.run} ${run.url}`); toOpen.push([k, run.url, deviceCode ? run.userCode : undefined]); }
      // However it was signed in there (a terminal, another device), its failed starts only need Retry now.
      if (agent.provider === 'github' && agent.signedIn === true) githubSignedIn(deviceId);
      if (run?.state === 'done' && watched.has(k) && agent.provider === 'github' && fromStrip.delete(deviceId)) retryHint.add(k);
      // "Signed in … press Retry" holds only while the row is signed in.
      if (agent.signedIn !== true) retryHint.delete(k);
      if (run?.state === 'done' && watched.has(k)) { watched.delete(k); started.delete(k); delete codes[k]; host.notify(`${agent.name} is signed in on ${nameOf(deviceId)}`); }
    }
    views[deviceId] = { agents: reply.agents, failures: 0 };
    render();
    schedule(deviceId);
    for (const [k, url, code] of toOpen) void openPage(k, url, code);
  }
  /** A failed call. A refusal or an old host stops polling and offers Refresh. A start or code whose call dropped may
   * have got there: the warning says so and the state is read again at once. Any other text this computer doesn't know as its
   * own goes in that agent's alert, after "<agent> on <computer>:" (a status read: the computer's, after its name).
   * Anything else surely didn't reach the computer: the last state stays with a warning, an unsent code goes back in
   * its field, and polling (backing off) reads the real state again. */
  function failed(deviceId: string, action: Action, provider: Provider | undefined, message: string, code?: string): void {
    const view = views[deviceId], agents = view?.agents, where = nameOf(deviceId), k = provider && key(deviceId, provider);
    if (k && action === 'start') started.delete(k);
    if (stuck(message)) { views[deviceId] = { error: message, stuck: true, failures: 0 }; if (action !== 'status') focusNext = `${deviceId}:retry`; }
    else if (k && action === 'code' && MAYBE_SENT.test(message) && agents) {
      droppedCodes.add(k); render(); void call(deviceId, 'status'); return;
    }
    // A cancel whose call dropped may or may not have stopped it there: read what it did at once.
    else if (k && action === 'cancel' && MAYBE_SENT.test(message) && agents) {
      views[deviceId] = { agents, failures: view?.failures ?? 0, warning: `Cancel may not have reached ${where}. Checking…` };
      focusNext = `${k}:status`; render(); void call(deviceId, 'status'); return;
    }
    // A sign-out whose call dropped may have signed out there: read what it did at once.
    else if (k && action === 'signOut' && MAYBE_SENT.test(message) && agents) {
      views[deviceId] = { agents, failures: view?.failures ?? 0, warning: `Sign out may not have reached ${where}. Checking…` };
      lostSignOut.set(k, { account: agents.find(agent => agent.provider === provider)?.account, until: (signOutSent[k] ?? Date.now()) + SIGN_OUT_MS });
      focusNext = `${k}:status`; render(); void call(deviceId, 'status'); return;
    }
    // A start whose call dropped may have started the sign-in there: read what it did at once.
    else if (k && action === 'start' && MAYBE_SENT.test(message) && agents) {
      views[deviceId] = { agents, failures: view?.failures ?? 0, warning: `The sign-in may have started on ${where}; checking…` };
      focusNext = `${k}:status`; render(); void call(deviceId, 'status'); return;
    }
    else if (action === 'status' && !transport(message)) {
      const text = `${where}: ${message}`;
      views[deviceId] = agents ? { agents, failures: (view?.failures ?? 0) + 1, warning: text } : { error: text, failures: (view?.failures ?? 0) + 1 };
    }
    else if (k && action !== 'status' && (HOST_REASON.test(message) || !transport(message))) {
      hostErrors[k] = message;
      if (action === 'code') { checking.delete(k); codes[k] = code ?? ''; }
      const run = agents?.find(agent => agent.provider === provider)?.signIn;
      focusNext = action === 'code' && active(run) ? `${k}:code` : action === 'signOut' ? `${k}:sign-out|${k}:start` : `${k}:start`;
      // gh may have switched to another account it holds: the row shows that one, with Sign out again.
      if (action === 'signOut') { render(); void call(deviceId, 'status'); return; }
    } else if (agents) {
      const warning = action === 'status' ? `Couldn’t reach ${where} (${inner(message)}). Trying again…` : ACTION_WARNING[action](where, inner(message));
      views[deviceId] = { agents, failures: (view?.failures ?? 0) + 1, warning };
      if (k && action === 'code') { checking.delete(k); codes[k] = code ?? ''; focusNext = `${k}:code`; }
      if (k && action !== 'code') focusNext = `${k}:${action === 'start' ? 'start' : 'status'}`;
    } else views[deviceId] = { error: `Couldn’t reach ${where} (${inner(message)}). Trying again…`, failures: (view?.failures ?? 0) + 1 };
    render();
    schedule(deviceId);
  }
  /** `run`: the run a code or cancel is for (the host refuses it for a newer one another device started). */
  async function call(deviceId: string, action: Action, provider?: Provider, code?: string, run?: number): Promise<void> {
    const seq = sent[deviceId] = (sent[deviceId] ?? 0) + 1, k = provider && key(deviceId, provider);
    let reply: Reply | undefined, error: unknown;
    try { reply = await host.call<Reply>('remote_agent_sign_in', { deviceId, action, provider, code, run }); }
    catch (e) { error = e; }
    if (disposed) return;
    if (k && action !== 'status' && action !== 'code') pending.delete(k);
    // Any reply sent before an answer already applied (an action's or a newer status's) says less than that one did. A
    // stale status is dropped; a stale start, code or cancel keeps what only it knows (which run it started), not its
    // older snapshot of the agents.
    const stale = seq < Math.max(actionApplied[deviceId] ?? 0, applied[deviceId] ?? 0), kept = views[deviceId]?.agents;
    if (stale && action === 'status') return;
    if (!stale && action !== 'status') actionApplied[deviceId] = seq;
    if (!stale) applied[deviceId] = seq;
    if (reply) apply(deviceId, stale && kept ? { ...reply, agents: kept } : reply, action, provider);
    else failed(deviceId, action, provider, failText(error, deviceId), code);
  }
  /** The user acted on an agent: what the host last answered no longer applies. */
  const acted = (k: string) => { delete hostErrors[k]; confirming.delete(k); confirmingOut.delete(k); };
  function begin(k: string): void {
    const [deviceId, provider] = split(k);
    acted(k); retryHint.delete(k); watched.add(k); checking.delete(k); cancelledHere.delete(k); copied.delete(k); openFailed.delete(k); pending.set(k, 'start');
    // A new run may show the same link again: it opens once more.
    for (const seen of [...opened]) if (seen.startsWith(`${k} `)) opened.delete(seen);
    focusNext = `${k}:status`; render();
    void call(deviceId, 'start', provider);
  }
  function update(next: RemoteDevice[]): void {
    if (next === devices && ready) return;
    ready = true;
    const before = new Set(hosts().filter(device => device.online).map(device => device.id));
    devices = next;
    for (const device of hosts()) if (device.online && (!before.has(device.id) || !views[device.id])) void call(device.id, 'status');
    for (const device of hosts()) if (!device.online) window.clearTimeout(timers[device.id]);
    render();
  }
  const split = (k: string): [string, Provider] => { const at = k.lastIndexOf(':'); return [k.slice(0, at), k.slice(at + 1) as Provider]; };
  function submit(k: string): void {
    const [deviceId, provider] = split(k), code = (codes[k] ?? '').trim();
    if (!code) { hostErrors[k] = 'Paste the code first.'; focusNext = `${k}:code`; render(); return; }
    delete codes[k]; acted(k); droppedCodes.delete(k); checkingSince[k] = Date.now();
    rejectedAt[k] = views[deviceId]?.agents?.find(agent => agent.provider === provider)?.signIn?.codeRejections ?? 0;
    const run = views[deviceId]?.agents?.find(agent => agent.provider === provider)?.signIn?.run;
    checking.set(k, run); focusNext = `${k}:status`; render();
    void call(deviceId, 'code', provider, code, run);
  }
  root.addEventListener('click', event => {
    const target = (event.target as HTMLElement).closest<HTMLElement>('button, a[data-agent-open]');
    if (!target) return;
    const data = target.dataset;
    if (data.agentOpen) { event.preventDefault(); void host.openUrl(data.agentOpen).catch(e => (host.notifyError ?? host.notify)(errorText(e))); }
    else if (data.agentStart) {
      const k = data.agentStart, [deviceId, provider] = split(k);
      const agent = views[deviceId]?.agents?.find(item => item.provider === provider);
      // Ask first unless it surely isn't signed in: a sign-in replaces the account it uses.
      if (agent && agent.signedIn !== false) { acted(k); confirming.add(k); focusNext = `${k}:keep`; render(); } else begin(k);
    }
    else if (data.agentConfirm) begin(data.agentConfirm);
    else if (data.agentKeep) { const k = data.agentKeep; const out = confirmingOut.has(k); acted(k); focusNext = out ? `${k}:sign-out` : `${k}:start`; render(); }
    else if (data.agentCancel) {
      const k = data.agentCancel, [deviceId, provider] = split(k);
      const run = views[deviceId]?.agents?.find(agent => agent.provider === provider)?.signIn?.run;
      acted(k); started.delete(k); pending.set(k, 'cancel'); focusNext = `${k}:status`; cancelledHere.set(k, run); render();
      void call(deviceId, 'cancel', provider, undefined, run);
    }
    else if (data.agentSubmit) submit(data.agentSubmit);
    else if (data.agentSignOut) { const k = data.agentSignOut; acted(k); confirmingOut.add(k); focusNext = `${k}:keep`; render(); }
    else if (data.agentSignOutConfirm) {
      const k = data.agentSignOutConfirm, [deviceId, provider] = split(k);
      acted(k); retryHint.delete(k); pending.set(k, 'signOut'); signOutSent[k] = Date.now(); focusNext = `${k}:status`; render();
      void call(deviceId, 'signOut', provider);
    }
    else if (data.agentRetry) {
      // Refresh on an agent's row: focus comes back to that agent (its Sign in, Refresh again, or status text).
      const agentKey = data.key?.endsWith(':refresh') ? data.key.slice(0, -':refresh'.length) : '';
      if (agentKey) focusNext = `${agentKey}:start|${agentKey}:refresh|${agentKey}:text`;
      for (const k of Object.keys(hostErrors)) if (k.startsWith(`${data.agentRetry}:`)) delete hostErrors[k];
      delete views[data.agentRetry]; render(); void call(data.agentRetry, 'status');
    }
    else if (data.agentCopy) void copyToClipboard(data.agentCopy).then(() => host.notify('Code copied'), e => (host.notifyError ?? host.notify)(`Couldn’t copy; ${errorText(e)}`));
  }, { signal: listening.signal });
  root.addEventListener('input', event => { const input = event.target as HTMLInputElement; if (input.dataset.agentCode) codes[input.dataset.agentCode] = input.value; }, { signal: listening.signal });
  root.addEventListener('keydown', event => {
    const input = event.target as HTMLInputElement;
    if (event.key === 'Enter' && input.dataset.agentCode) { event.preventDefault(); submit(input.dataset.agentCode); }
    const asking = input.closest?.<HTMLElement>('[data-agent-confirm], [data-agent-sign-out-confirm], [data-agent-keep]');
    if (event.key === 'Escape' && asking) { const k = asking.dataset.agentConfirm ?? asking.dataset.agentSignOutConfirm ?? asking.dataset.agentKeep!; const out = confirmingOut.has(k); event.preventDefault(); acted(k); focusNext = out ? `${k}:sign-out` : `${k}:start`; render(); }
  }, { signal: listening.signal });
  render();
  renders.add(render);
  return { update, dispose: () => { disposed = true; wantedGithub = undefined; fromStrip.clear(); renders.delete(render); listening.abort(); for (const timer of Object.values(timers)) window.clearTimeout(timer); } };
}
