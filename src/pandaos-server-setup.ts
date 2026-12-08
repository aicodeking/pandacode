/* Set up this server (docs/pandaos.md "Set up this server", docs/ipc.md): the Connect to PandaOS dialog's setup step and
 * the Done step's Grant panel, run through src-tauri/src/remote/server_setup.rs:
 * - `remote_relay_setup_install({ endpoint, password })` adds PandaCode's own SSH key to the user's authorized_keys
 *   (signing in with this computer's keys when they work, else with the password, typed at ssh's own prompt);
 * - `remote_relay_setup_relay({ endpoint, sudoPassword })` runs `panda-connect own-relay check`, then
 *   `sudo -S panda-connect own-relay on`, with `remote://relay-setup` events (`{ line }`) while the server rebuilds;
 * - `remote_relay_setup_grant({ endpoint, deviceId, hostId, level, sudoPassword })` first reaches the server's own host
 *   (`hostId`, the finish reply's `serverHost.id`) once over the relay, so it records this computer (it grants only a device
 *   it has seen), then runs `sudo -S panda-connect grant <id> <level>`: `level` is the panel's Control / Full choice
 *   (the native side accepts only those two).
 * The password is typed once and kept only in this closure (never in storage, the DOM or a log) until the dialog
 * closes (`forget`); its field is never prefilled. An SSH host-key stop goes to the dialog's host-key flow, which
 * resumes the setup once the user trusted the key. Markup and wording: pandaos-server-setup-markup.ts. */
import { errorText } from './error-text';
import type { RelayEndpoint } from './pandaos-connect-relay-markup';
import { hostKeyStart, splitKind, type HostKeyState } from './pandaos-host-key';
import {
  classifySetupFailure, freshSteps, grantPanelHtml, setupHtml, type GrantView, type SetupFailure, type SetupInstalled, type SetupRelay,
  type GrantLevel, type SetupStepId, type SetupView, GRANT_LEVEL_NAME,
} from './pandaos-server-setup-markup';
import type { RemoteHost } from './remote-types';

type IconFn = (name: string, cls?: string) => string;
export const SETUP_PASSWORD = '#pandaos-relay-setup-password';
export const GRANT_PASSWORD = '#pandaos-relay-grant-password';
/** Where focus lands after a redraw, by what happened. */
export const SETUP_FOCUS = {
  title: '#pandaos-relay-setup-title', password: SETUP_PASSWORD, error: '#pandaos-relay-setup-error', ready: '[data-relay-act="setup-continue"]',
  grantError: '#pandaos-relay-grant-error', grantPassword: GRANT_PASSWORD, granted: '[data-setup-granted]',
  grantLevel: (level: GrantLevel) => `#pandaos-relay-grant-level-${level}`,
} as const;

export interface SetupDeps {
  host: Pick<RemoteHost, 'call' | 'listen'>;
  /** The dialog body: the password fields are read from here, once, when a step starts. */
  body: HTMLElement;
  /** The SSH endpoint the form holds now. */
  endpoint(): RelayEndpoint;
  /** Redraws the dialog's current step, then focuses `focus` when given. */
  redraw(focus?: string): void;
  announce(text: string): void;
  /** ssh stopped at the server's host key: the dialog confirms it (pandaos-host-key.ts), then calls `resume()`. Returns false
   * when the key was already trusted in this dialog (ssh still refuses it: an error, never a loop). */
  hostKey(state: HostKeyState): boolean;
}
export interface ServerSetup {
  html(who: string, user: string, icon: IconFn): string;
  grantHtml(server: string, deviceId: string | undefined, icon: IconFn): string;
  /** `hostId`: the server's own host (finish's `serverHost.id`), reached over the relay before the grant. */
  /** A fresh setup view (entering the step again); the password stays until `forget`. */
  reset(): void;
  run(): Promise<void>;
  /** Runs the setup again after the host-key flow trusted the server's key. */
  resume(): Promise<void>;
  grant(deviceId: string, hostId?: string): Promise<void>;
  /** The panel's Control / Full choice (a radio changed): redraws the panel so the button names it. */
  chooseLevel(level: string): void;
  /** What the last Grant gave this computer, once it finished; undefined before (the Done step words its next steps by it). */
  granted(): GrantLevel | undefined;
  /** Drops the password and ignores replies still on the way (the dialog closed). */
  forget(): void;
}

const ANNOUNCE = {
  key: 'Setting up the server: adding PandaCode’s SSH key…',
  check: 'Checking that the server’s PandaCode supports its own relay…',
  relay: 'Turning on the server’s own relay. The server rebuilds, which can take several minutes.',
} as const;

export function createServerSetup(deps: SetupDeps): ServerSetup {
  let password = '', run = 0;
  let view: SetupView = blank();
  let grantView: GrantView = { state: 'idle', remembered: false, level: 'control' };
  const idleGrant = (remembered: boolean): GrantView => ({ state: 'idle', remembered, level: 'control' });
  function blank(): SetupView {
    return { steps: freshSteps(), running: false, ready: false, remembered: Boolean(password) };
  }
  /** The typed password, read once and cleared from the field: it then lives only in this closure. */
  function take(selector: string): void {
    const input = deps.body.querySelector<HTMLInputElement>(selector);
    if (input?.value) { password = input.value; input.value = ''; }
  }
  const secret = () => password || null;
  const mark = (step: SetupStepId, state: SetupView['steps'][SetupStepId]) => ({ ...view.steps, [step]: state });

  function failed(mine: number, error: unknown, step: SetupStepId): void {
    if (mine !== run) return;
    const text = errorText(error, 'Setting up the server failed.');
    const keyStop = hostKeyStart(text);
    view = { ...view, running: false };
    if (keyStop && deps.hostKey(keyStop)) return;
    const failure: SetupFailure = keyStop
      ? { kind: 'other', title: 'SSH still doesn’t accept the server’s key', detail: splitKind(text)[1], hint: 'Your SSH settings may keep host keys in another file or under another name for this server. Check them, then try again.' }
      : classifySetupFailure(text);
    // A refused password is forgotten, so the field asks again.
    if (failure.password) password = '';
    view = { ...view, failure, steps: mark(step, 'failed'), remembered: Boolean(password) };
    if (failure.kind === 'password-refused') void loadPublicKey(mine);
    deps.redraw(failure.password ? SETUP_FOCUS.password : SETUP_FOCUS.error);
    deps.announce(`${failure.title}. ${failure.hint}`);
  }
  /** A server that takes no password: show PandaCode's key so it can be added on the server's console. */
  async function loadPublicKey(mine: number): Promise<void> {
    try {
      const key = await deps.host.call<{ publicKey: string }>('remote_relay_setup_key');
      if (mine !== run || !view.failure) return;
      view = { ...view, publicKey: key.publicKey };
      deps.redraw(SETUP_FOCUS.error);
    } catch { /* The hint still says where to add a key. */ }
  }

  async function setup(): Promise<void> {
    if (view.running) return;
    take(SETUP_PASSWORD);
    const mine = ++run, endpoint = deps.endpoint();
    view = { ...blank(), running: true, steps: { key: 'running', check: 'todo', relay: 'todo' } };
    deps.redraw();
    deps.announce(ANNOUNCE.key);
    let installed: SetupInstalled;
    try {
      installed = await deps.host.call<SetupInstalled>('remote_relay_setup_install', { endpoint, password: secret() });
    } catch (error) { failed(mine, error, 'key'); return; }
    if (mine !== run) return;
    view = { ...view, installed, steps: { key: 'done', check: 'running', relay: 'todo' } };
    deps.redraw();
    deps.announce(`${installed.key === 'added' ? 'PandaCode’s key was added.' : 'PandaCode’s key was already on the server.'} ${ANNOUNCE.check}`);
    const stop = await deps.host.listen('remote://relay-setup', (event: { line?: unknown } | undefined) => progress(mine, event?.line)).catch(() => undefined);
    try {
      const reply = await deps.host.call<SetupRelay>('remote_relay_setup_relay', { endpoint, sudoPassword: secret() });
      if (mine !== run) return;
      const warnings = Array.isArray(reply.warnings) ? reply.warnings.filter((line): line is string => typeof line === 'string' && line.length > 0) : [];
      view = { ...view, running: false, ready: true, relay: reply.relay, warnings, progress: undefined, steps: { key: 'done', check: 'done', relay: 'done' } };
      deps.redraw(SETUP_FOCUS.ready);
      const note = warnings.length ? ` Note from the server: ${warnings.join(' ')}` : '';
      deps.announce(`${reply.relay === 'already-on' ? 'The server already runs its own relay.' : 'The server now runs its own relay.'}${note} Choose Continue to connect this computer.`);
    } catch (error) {
      failed(mine, error, view.steps.check === 'done' ? 'relay' : 'check');
    } finally {
      stop?.();
    }
  }
  /** A step line from `own-relay on` (server_setup.rs emits `Step …` lines, and warnings, which the reply carries too). */
  function progress(mine: number, line: unknown): void {
    if (mine !== run || !view.running || typeof line !== 'string' || !line.startsWith('Step ')) return;
    if (line.startsWith('Step 0/3')) {
      view = { ...view, steps: { key: 'done', check: 'done', relay: 'running' } };
      deps.redraw();
      deps.announce(ANNOUNCE.relay);
      return;
    }
    view = { ...view, progress: line, steps: { key: 'done', check: 'done', relay: 'running' } };
    deps.redraw();
    deps.announce(line);
  }

  async function grant(deviceId: string, hostId?: string): Promise<void> {
    if (grantView.state !== 'idle') return;
    take(GRANT_PASSWORD);
    const mine = run, level = grantView.level, name = GRANT_LEVEL_NAME[level];
    grantView = { state: 'running', remembered: Boolean(password), level };
    deps.redraw();
    deps.announce(`Granting this computer ${name} on the server…`);
    try {
      await deps.host.call('remote_relay_setup_grant', { endpoint: deps.endpoint(), deviceId, hostId: hostId ?? null, level, sudoPassword: secret() });
      if (mine !== run) return;
      grantView = { state: 'done', remembered: Boolean(password), level, granted: level };
      deps.redraw(SETUP_FOCUS.granted);
      deps.announce(level === 'full'
        ? 'Full granted. This computer can start new tasks on the server: choose it under Run on.'
        : 'Control granted. This computer can follow and steer the server’s existing tasks; starting new tasks there needs Full.');
    } catch (error) {
      if (mine !== run) return;
      const failure = classifySetupFailure(errorText(error, `Granting ${name} failed.`), 'grant');
      if (failure.password) password = '';
      grantView = { state: 'idle', failure, remembered: Boolean(password), level };
      deps.redraw(failure.password ? SETUP_FOCUS.grantPassword : SETUP_FOCUS.grantError);
      deps.announce(`${failure.title}. ${failure.hint}`);
    }
  }

  return {
    html: (who, user, icon) => setupHtml(who, user, { ...view, remembered: Boolean(password) }, icon),
    grantHtml: (server, deviceId, icon) => grantPanelHtml({ ...grantView, remembered: Boolean(password) }, server, deviceId, icon),
    reset() { run++; view = blank(); grantView = idleGrant(Boolean(password)); },
    run: setup,
    resume: setup,
    grant,
    chooseLevel(level) {
      if (grantView.state !== 'idle' || (level !== 'control' && level !== 'full') || level === grantView.level) return;
      grantView = { ...grantView, level };
      deps.redraw(SETUP_FOCUS.grantLevel(level));
      deps.announce(`${GRANT_LEVEL_NAME[level]} chosen. Choose Grant ${GRANT_LEVEL_NAME[level]} to give it.`);
    },
    granted: () => (grantView.state === 'done' ? grantView.granted : undefined),
    forget() { run++; password = ''; view = blank(); grantView = idleGrant(false); },
  };
}
