/* Set up this server (pandaos-server-setup.ts): pure markup and error wording for the Connect to PandaOS dialog's setup
 * step and the Done step's Grant panel. PandaCode adds its own SSH key to the server, turns on the server's own
 * relay and grants this computer Control or Full there (the user chooses), all through src-tauri/src/remote/server_setup.rs. Every value is
 * escaped here; nothing reads the DOM. Password fields are never prefilled: a password lives only in the dialog's memory. */
import { escape } from './dom';
import { CUSTOM_BUILDS_DOCS, PANDAOS_DOCS, SELF_RELAY_PANDACODE_TEXT, copyButtonHtml, grantCommand } from './pandaos-connect-relay-markup';
import { splitKind } from './pandaos-host-key';

type IconFn = (name: string, cls?: string) => string;
export type SetupStepId = 'key' | 'check' | 'relay';
export type StepState = 'todo' | 'running' | 'done' | 'failed';
export type SetupFailureKind = 'password-needed' | 'password-refused' | 'password-wrong' | 'sudo-wrong' | 'sudo-needed' | 'sudo-denied'
  | 'unsupported' | 'missing' | 'relay-failed' | 'not-seen' | 'ssh-missing' | 'other';
export interface SetupFailure {
  kind: SetupFailureKind; title: string; detail: string; hint: string;
  /** The failure is about the password: the field shows it and takes focus. */
  password?: boolean;
  /** A docs link (opened in the browser, never in the app). */
  learnMore?: { href: string; label: string };
}
/** `remote_relay_setup_install` (server_setup.rs). */
export interface SetupInstalled { key: 'added' | 'present'; signedInWith: 'key' | 'password'; publicKey: string; fingerprint: string }
/** `remote_relay_setup_relay`. `warnings`: lines of `own-relay on` the user must see at that step (server_setup.rs
 * `relay_warnings`: e.g. the SSH user is not a connect user and was not added, so connecting as it would be refused). */
export interface SetupRelay { relay: 'on' | 'already-on'; warnings?: string[] }
export interface SetupView {
  steps: Record<SetupStepId, StepState>;
  running: boolean;
  /** Everything is done: Continue goes on to connecting. */
  ready: boolean;
  /** The last progress line (`remote://relay-setup`), shown under the relay step. */
  progress?: string;
  failure?: SetupFailure;
  installed?: SetupInstalled;
  relay?: SetupRelay['relay'];
  /** `SetupRelay.warnings`, shown with the ready message. */
  warnings?: string[];
  /** A password is held in memory for this dialog (the field may stay empty). */
  remembered: boolean;
  /** PandaCode's public key line, for a server that takes no password (`remote_relay_setup_key`). */
  publicKey?: string;
}
/** The access the Done step's Grant panel gives (server_setup.rs `GRANT_LEVELS` checks it again). */
export type GrantLevel = 'control' | 'full';
/** `level`: the choice in the panel; `granted`: what the last grant gave (state 'done'). */
export type GrantView = { state: 'idle' | 'running' | 'done'; failure?: SetupFailure; remembered: boolean; level: GrantLevel; granted?: GrantLevel };
export const GRANT_LEVEL_NAME: Record<GrantLevel, string> = { control: 'Control', full: 'Full' };
/** What each level lets this computer do on the server's host (grants.rs: `task.start` needs Full). */
export const GRANT_LEVEL_MEANS: Record<GrantLevel, string> = {
  control: 'Follow and steer the server’s existing tasks and answer their approvals. It can’t start new tasks there.',
  full: 'Everything Control does, and start new tasks on the server: choose it under Run on when you start a task here.',
};
/** The advice for a grant the server's host refused because it has never seen this computer (grant_not_seen). docs/pandaos.md
 * quotes it word for word in its setup messages table (tests/pandaos-server-setup.test.mjs checks). */
export const NOT_SEEN_HINT = 'The server grants only a computer that has reached its PandaCode host over the relay. Grant reaches it first, but the host didn’t answer (it may still be starting). Make sure the server is on, wait a moment, then choose Grant again. If it still says so, choose the server under Run on once, then Grant again, or run the grant command on the server.';

/** docs/pandaos-relay.md: how to give the server a PandaCode with own-relay support. */
export const NEWER_PANDACODE_DOCS = PANDAOS_DOCS.replace(/pandaos\.md$/, 'pandaos-relay.md') + '#running-a-newer-pandacode-on-the-server';
/** docs/pandaos.md: the click-through setup, and its manual fallback (the key by hand). */
export const SETUP_DOCS = `${PANDAOS_DOCS}#set-up-this-server`;
export const MANUAL_KEY_DOCS = `${PANDAOS_DOCS}#add-an-ssh-key`;
export const STEP_TEXT: Record<SetupStepId, string> = {
  key: 'Add PandaCode’s SSH key for your user',
  check: 'Check the server’s PandaCode supports its own relay',
  relay: 'Turn on the server’s own relay (rebuilds the server; can take several minutes)',
};
const STATE_TEXT: Record<StepState, string> = { todo: 'not started', running: 'in progress', done: 'done', failed: 'failed' };
const STATE_ICON: Record<StepState, string> = { todo: 'circle', running: 'refresh', done: 'check', failed: 'alert' };
export const freshSteps = (): Record<SetupStepId, StepState> => ({ key: 'todo', check: 'todo', relay: 'todo' });

/** The command that adds `publicKey` by hand on the server's console (for a server that takes no password over SSH). */
export const manualKeyCommand = (publicKey: string) =>
  `mkdir -p ~/.ssh && chmod 700 ~/.ssh && echo "${publicKey}" >> ~/.ssh/authorized_keys && chmod 600 ~/.ssh/authorized_keys`;

/** Sorts server_setup.rs's errors (`<kind>: <text>`) into what to do next. The kind is never shown. `context` 'grant':
 * the Done step's Grant Control panel (its command is shown above the error there). */
export function classifySetupFailure(raw: string, context: 'setup' | 'grant' = 'setup'): SetupFailure {
  const [kind, text] = splitKind(raw);
  switch (kind) {
    case 'setup_password_needed': return { kind: 'password-needed', password: true, title: 'Enter your password for the server', detail: text,
      hint: 'The server didn’t accept this computer’s SSH keys. Your password is used once to sign in and add PandaCode’s own key; it is never saved.' };
    case 'setup_password_wrong': return { kind: 'password-wrong', password: true, title: 'The server didn’t accept that password', detail: text,
      hint: 'Check the password and the user (PandaOS’s own account is panda), then choose Set up server again.' };
    case 'setup_password_refused': return { kind: 'password-refused', title: 'This server accepts SSH keys only', detail: text,
      hint: 'Add PandaCode’s key once on the server itself: open its console (your provider’s web console, or a screen on the box), sign in as the same user, paste the command below, then choose Set up server again. On a server you are still installing, pass this key to panda-install --ssh-key instead and skip this step.',
      learnMore: { href: MANUAL_KEY_DOCS, label: 'Other ways to add an SSH key' } };
    case 'sudo_password_wrong': return { kind: 'sudo-wrong', password: true, title: 'sudo didn’t accept the password', detail: text,
      hint: 'sudo asks for your own password on the server. Check it, then try again.' };
    case 'sudo_password_needed': return { kind: 'sudo-needed', password: true, title: 'sudo needs your password', detail: text,
      hint: 'Enter your password on the server: sudo reads it once to run the root step; it is never saved.' };
    case 'sudo_denied': return { kind: 'sudo-denied', title: 'This user can’t run root commands on the server', detail: text,
      hint: 'Use the server’s own account panda (it may use sudo), or run the step on the server yourself as shown in the docs.',
      learnMore: { href: SETUP_DOCS, label: 'Set up the server by hand' } };
    case 'own_relay_unsupported': return { kind: 'unsupported', title: 'The server’s PandaCode needs a newer build', detail: text,
      hint: `The server’s own relay needs ${stripTags(SELF_RELAY_PANDACODE_TEXT)}. No published release has it yet: give the server a newer PandaCode, then choose Set up server again. Nothing was changed.`,
      learnMore: { href: NEWER_PANDACODE_DOCS, label: 'How to run a newer PandaCode on the server' } };
    case 'own_relay_missing': return { kind: 'missing', title: 'This server’s PandaOS has no own relay yet', detail: text,
      hint: 'It needs a PandaOS revision with relay support and a PandaCode build with relay support. Nothing was changed.',
      learnMore: { href: CUSTOM_BUILDS_DOCS, label: 'Which builds work' } };
    case 'own_relay_failed': return { kind: 'relay-failed', title: 'Turning on the server’s relay failed', detail: text,
      hint: 'If the rebuild failed before switching, the server put its earlier settings back. Check the message above, then try again.',
      learnMore: { href: `${PANDAOS_DOCS}#turning-on-the-servers-own-relay`, label: 'What turning on the relay does' } };
    case 'grant_not_seen': return { kind: 'not-seen', title: 'The server hasn’t seen this computer yet', detail: text, hint: NOT_SEEN_HINT };
    case 'ssh_missing': return { kind: 'ssh-missing', title: 'The OpenSSH client isn’t installed', detail: text,
      hint: 'Install the OpenSSH client, then try again. On Windows: Settings → Optional features → add “OpenSSH Client”.' };
    default: return context === 'grant'
      ? { kind: 'other', title: 'Granting access didn’t finish', detail: text, hint: 'Check that the server is on, then choose Grant again, or run the grant command shown above on the server.' }
      : { kind: 'other', title: 'Setting up the server didn’t finish', detail: text, hint: 'Check the host, user and port, that the server is on, then try again.' };
  }
}
const stripTags = (html: string) => html.replace(/<[^>]+>/g, '');

function stepsHtml(view: SetupView, icon: IconFn): string {
  const order: SetupStepId[] = ['key', 'check', 'relay'];
  return `<ol class="pandaos-setup-steps" aria-label="Setup steps">${order.map(id => {
    const state = view.steps[id];
    const extra = id === 'relay' && state === 'running' && view.progress ? `<span class="pandaos-setup-progress">${escape(view.progress)}</span>` : '';
    return `<li data-setup-step="${id}" data-state="${state}"${state === 'running' ? ' aria-current="step"' : ''}>${icon(STATE_ICON[state])}<span>${escape(STEP_TEXT[id])}<span class="sr-only"> (${STATE_TEXT[state]})</span>${extra}</span></li>`;
  }).join('')}</ol>`;
}

function failureHtml(failure: SetupFailure, publicKey: string | undefined, icon: IconFn, id: string): string {
  const detail = failure.detail && failure.detail !== failure.title ? `<p>${escape(failure.detail)}</p>` : '';
  const learn = failure.learnMore ? `<p><a href="${escape(failure.learnMore.href)}" data-relay-act="setup-learn" data-href="${escape(failure.learnMore.href)}" class="pandaos-relay-learn" target="_blank" rel="noopener noreferrer">${escape(failure.learnMore.label)}</a></p>` : '';
  const manual = failure.kind === 'password-refused' && publicKey
    ? `<div class="pandaos-relay-cmd"><code class="pandaos-relay-command" data-setup-manual-key>${escape(manualKeyCommand(publicKey))}</code>${copyButtonHtml(manualKeyCommand(publicKey), 'Copy the add-key command')}</div>` : '';
  return `<div class="pandaos-relay-error" role="alert" data-kind="${failure.kind}">${icon('alert')}<div>
      <h4 id="${id}" tabindex="-1">${escape(failure.title)}</h4>${detail}<p>${escape(failure.hint)}</p>${manual}${learn}</div></div>`;
}

/** The password field: never prefilled, never autofilled or saved by the browser. */
function passwordHtml(id: string, label: string, help: string, invalid: boolean, disabled: boolean): string {
  return `<div class="pandaos-relay-field pandaos-setup-password">
      <label for="${id}">${escape(label)}</label>
      <input id="${id}" type="password" autocomplete="off" autocapitalize="off" spellcheck="false" aria-describedby="${id}-help" aria-invalid="${invalid}"${disabled ? ' disabled' : ''}>
      <small id="${id}-help">${escape(help)}</small>
    </div>`;
}

/** The setup step. `who` is `user@host:port`. */
export function setupHtml(who: string, user: string, view: SetupView, icon: IconFn): string {
  const help = view.remembered
    ? 'Kept in memory only until this dialog closes. Leave empty to use the password you already entered.'
    : 'For sudo, to turn on the relay. PandaOS’s SSH accepts keys only by default, so it is not used to sign in there; on a server that also takes passwords over SSH, PandaCode signs in with it once to add its key. Never saved.';
  const field = view.ready ? '' : passwordHtml('pandaos-relay-setup-password', `Password for ${user} on the server`, help, Boolean(view.failure?.password), view.running);
  const done = view.ready
    ? `<p class="pandaos-setup-ready" data-setup-ready>${icon('check')}<span>${view.relay === 'already-on' ? 'The server already runs its own relay' : 'The server now runs its own relay'}${view.installed?.key === 'added' ? ', and PandaCode’s key is on it' : ''}. Continue to connect this computer.</span></p>${warningsHtml(view.warnings, icon)}` : '';
  const failure = view.failure ? failureHtml(view.failure, view.publicKey, icon, 'pandaos-relay-setup-error') : '';
  const primary = view.ready
    ? '<button type="button" class="primary-button" data-relay-act="setup-continue">Continue</button>'
    : `<button type="button" class="primary-button" data-relay-act="setup-run"${view.running ? ' disabled aria-disabled="true"' : ''}>${view.running ? 'Setting up…' : view.failure ? 'Set up server again' : 'Set up server'}</button>`;
  const skip = view.ready ? '' : `<button type="button" class="secondary-button" data-relay-act="setup-skip"${view.running ? ' disabled' : ''}>Skip: it’s already set up</button>`;
  return `<section class="pandaos-relay-panel pandaos-setup" aria-labelledby="pandaos-relay-setup-title" aria-busy="${view.running}">
      <h3 id="pandaos-relay-setup-title" tabindex="-1">Set up this server</h3>
      <p>PandaCode signs in to <strong class="pandaos-relay-address">${escape(who)}</strong>, adds its own SSH key for your user and turns on the server’s own relay. The server’s SSH host key is checked first, as when connecting. If the server accepts SSH keys only and none of yours yet, it first needs one command pasted on its console; PandaCode shows it.</p>
      ${stepsHtml(view, icon)}
      ${field}${failure}${done}
      <div class="dialog-footer"><button type="button" class="secondary-button" data-relay-act="back">Back</button>${skip}${primary}</div>
    </section>`;
}

/** Notes `own-relay on` printed that matter now (`SetupRelay.warnings`): shown at the setup step, not discovered later. */
function warningsHtml(warnings: string[] | undefined, icon: IconFn): string {
  if (!warnings?.length) return '';
  return `<div class="pandaos-relay-error pandaos-setup-warning" role="note" data-setup-warnings>${icon('alert')}<div>
      <h4>Note from the server</h4>${warnings.map(line => `<p>${escape(line)}</p>`).join('')}
      <p>Until that is done, connecting as this SSH user is refused by the server’s relay. Or go Back and use the server’s own account panda, which may always use it.</p></div></div>`;
}

/** The Control / Full choice: radios, so it reads as one question; changing it redraws the button's name. */
function levelChoiceHtml(level: GrantLevel, disabled: boolean): string {
  const option = (value: GrantLevel) => `<div class="pandaos-setup-level"><input type="radio" name="pandaos-relay-grant-level" id="pandaos-relay-grant-level-${value}" value="${value}"${value === level ? ' checked' : ''}${disabled ? ' disabled' : ''} aria-describedby="pandaos-relay-grant-level-${value}-means"><label for="pandaos-relay-grant-level-${value}"><strong>${GRANT_LEVEL_NAME[value]}</strong></label><small id="pandaos-relay-grant-level-${value}-means">${escape(GRANT_LEVEL_MEANS[value])}</small></div>`;
  return `<fieldset class="pandaos-setup-levels" data-setup-levels><legend>Access to give this computer</legend>${option('control')}${option('full')}</fieldset>`;
}

/** The Done step's Grant panel: root's `grant <device-id> <control|full>`, run over SSH with sudo -S. */
export function grantPanelHtml(view: GrantView, server: string, deviceId: string | undefined, icon: IconFn): string {
  if (view.state === 'done') {
    const what = view.granted === 'full'
      ? 'Full: it can start new tasks there (choose the server under Run on), and follow and steer existing ones.'
      : 'Control: it can follow and steer the server’s existing tasks and answer their approvals. Starting new tasks there needs Full.';
    return `<div class="pandaos-relay-next pandaos-setup-grant" data-setup-grant="done" data-setup-granted-level="${view.granted ?? 'control'}">
        <p class="pandaos-setup-ready" data-setup-granted tabindex="-1">${icon('check')}<span><strong>${escape(server)}</strong> gave this computer ${what}</span></p>
      </div>`;
  }
  const running = view.state === 'running', name = GRANT_LEVEL_NAME[view.level];
  const field = view.remembered ? '' : passwordHtml('pandaos-relay-grant-password', 'Your password on the server (for sudo)', 'sudo reads it once to run the grant. Never saved.', Boolean(view.failure?.password), running);
  const failure = view.failure ? failureHtml(view.failure, undefined, icon, 'pandaos-relay-grant-error') : '';
  const command = deviceId ? `<code class="pandaos-relay-command" data-setup-grant-command>${escape(grantCommand(deviceId, view.level))}</code>` : '';
  return `<div class="pandaos-relay-next pandaos-setup-grant" data-setup-grant="${view.state}" aria-busy="${running}">
      <h4 id="pandaos-relay-grant-title">Grant access from here</h4>
      ${levelChoiceHtml(view.level, running)}
      <p>PandaCode first reaches the server’s PandaCode host once over the relay, so it lists this computer, then runs the root command ${command} on the server over SSH for you (sudo reads your password once).</p>
      ${field}${failure}
      <p><button type="button" class="primary-button" data-relay-act="grant-access"${running ? ' disabled aria-disabled="true"' : ''}>${running ? `Granting ${name}…` : `Grant ${name}`}</button></p>
    </div>`;
}
