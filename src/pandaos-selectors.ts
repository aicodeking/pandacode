/* PandaOS view-state selectors (Settings → Connections → PandaOS). Pure and DOM-free: the read-only view state the
 * settings page hands its region builders, and every derived value (harness and approval policy, saved copies, the
 * inline confirmation questions, field errors). Imports only pandaos-core.ts; pandaos-model.ts re-exports it. */
import { approvalModes } from './approval-modes';
import type { Provider, ProviderId } from './types';
import type { RemoteDevice, RemoteSignIn, RemoteStatus } from './remote-types';
import {
  LAUNCH_MODES, DISK_ERASE_ADVICE, SAFETY, bareHost, boatApiBase, boatEndpointLabel, hostOf, isOsInstall, isPromptingStandardHarness, sameName, targetSubtitle,
  targetTitle, toWire, validateTarget,
} from './pandaos-core';
import type {
  HarnessRef, LaunchMode, PandaOsBoatProbe, PandaOsChecklistItem, PandaOsCommandBlock, PandaOsLiveContext, PandaOsHostOs, PandaOsSnapshot, PandaOsSshProbe, PandaOsTargetInput,
  PendingDiscard, Probe,
} from './pandaos-core';

/* ---------- Harness approval policy ---------- */

/** The Launch summary chip, honest about the chosen harness's Standard policy. A harness outside the prompting
 * allowlist (`PROMPTING_STANDARD_HARNESSES`) fails closed: Ask first and Auto both warn. */
export function launchSafety(mode: LaunchMode, harness?: HarnessRef): { tone: string; icon: string; text: string } {
  if (mode === 'full' || !harness) return SAFETY[mode];
  if (isPromptingStandardHarness(harness.id)) {
    return mode === 'ask' ? { ...SAFETY.ask, text: `Uses ${harness.name}’s Standard approval rules · Prompt keeps secrets out of chat` } : SAFETY.auto;
  }
  return mode === 'auto'
    ? { tone: 'warn', icon: 'alert', text: `${harness.name} Auto mode runs commands with minimal prompting · Prompt still pauses before disk writes` }
    : { tone: 'warn', icon: 'alert', text: `${harness.name} Standard mode may run some actions unprompted · Prompt still pauses before disk writes` };
}
/** The Approvals note: the chosen harness's own description of the mode, never a promise it does not keep. */
export function launchModeNote(mode: LaunchMode, harness: HarnessRef | undefined, description: string | undefined): { text: string; warn: boolean } {
  const fallback = LAUNCH_MODES.find(item => item.id === mode)!.note;
  if (mode === 'full') return { text: fallback, warn: true };
  if (!harness || !description) return { text: fallback, warn: false };
  const text = description.replace('Use the harness’s normal rules. Ask you', 'Uses the harness’s normal rules and asks you');
  if (!isPromptingStandardHarness(harness.id)) return { text: `${text} ${DISK_ERASE_ADVICE}`, warn: true };
  return mode === 'auto' ? { text, warn: false } : { text: `Recommended. ${text}`, warn: false };
}

/* ---------- Wizard view state and selectors (pandaos-settings.ts owns the state) ---------- */

/** `apiUrl` is the boat host PandaCode's global connection points at (absent on builds that do not report it). */
export type BoatConnection = { provider: string; connected: boolean; detail: string | null; apiUrl?: string | null };
/** A read-only snapshot of the settings view's state, handed to the selectors here and the region builders. */
export interface PandaOsViewState {
  draft: PandaOsTargetInput; modeChosen: boolean; step: number; showErrors: boolean; walkthroughVisited: boolean;
  touched: ReadonlySet<string>; snapshot?: PandaOsSnapshot; loadError: string; loading: boolean; fleetError: string; removeErrors: ReadonlyMap<string, string>;
  remote?: RemoteStatus; devices: RemoteDevice[]; boat?: BoatConnection;
  sshProbe: Probe<PandaOsSshProbe>; sshHostProbeMissing: boolean; boatProbe: Probe<PandaOsBoatProbe>; sshPortRaw: string; boatInlineUrl?: string;
  boatBusy: boolean; boatError: string; boatUrlErr: string; boatKeyErr: string;
  os: PandaOsHostOs; harness: ProviderId | ''; launchMode: LaunchMode; providers: Provider[]; defaultProvider: ProviderId;
  showAllHarnesses: boolean; saving: boolean; launching: boolean; wizardError: string; lockedHint: boolean;
  confirmRemove: string; pendingDiscard: PendingDiscard | null; activePhase: number;
  signIn?: RemoteSignIn; signingIn: boolean; signInError: string; openUrlFailed: boolean; signInOrigin: 'hero' | 'guide';
  confirmBoatDisconnect: boolean; confirmBoatReplaceUrl: string | null; promptOpen: boolean; wrappedCode: ReadonlySet<string>;
  /** The inline "start anyway?" check before a risky auto-send launch (`riskyAutoSend`). */
  confirmLaunch: boolean;
}
/** Key-based plans that run through Claude Code; never offered as a harness on their own. */
const PLANS = new Set<ProviderId>(['glm', 'mimo', 'alibaba']);
const isLinuxDevice = (device: RemoteDevice) => !device.current && device.host === true && /linux|pandaos|nixos/i.test(device.platform);
export const linuxDevices = (s: PandaOsViewState) => s.devices.filter(isLinuxDevice);
export const candidateDevices = (s: PandaOsViewState, target: PandaOsTargetInput) =>
  linuxDevices(s).filter(device => sameName(device.name, target.deviceName));
export function matchedDevice(s: PandaOsViewState, target: PandaOsTargetInput): RemoteDevice | undefined {
  if (target.remoteDeviceId) return linuxDevices(s).find(device => device.id === target.remoteDeviceId);
  if (target.mode !== 'connect') return undefined;
  const candidates = candidateDevices(s, target);
  return candidates.length === 1 ? candidates[0] : undefined;
}
export const boatConnected = (s: PandaOsViewState) => Boolean(s.boat?.connected);
/** PandaCode keeps one global boat connection: it belongs to a target only when it points at the same API base. */
export function boatMatchesUrl(s: PandaOsViewState, url: string): boolean {
  const mine = boatApiBase(s.boat?.apiUrl ?? '');
  return boatConnected(s) && mine !== '' && mine === boatApiBase(url);
}
export const defaultBoatUrl = (target: PandaOsTargetInput) => target.mode === 'boat-server' ? target.boatApiUrl
  : target.domain.trim() ? `https://api.${target.domain.trim()}/api/v1` : '';
export const boatMatchesTarget = (s: PandaOsViewState, target: PandaOsTargetInput) =>
  target.mode === 'boat-server' || target.profile === 'server' ? boatMatchesUrl(s, defaultBoatUrl(target)) : false;
/** The boat host PandaCode is connected to now, for "replaces that connection" notes. */
export const boatHostOf = (s: PandaOsViewState) => hostOf(s.boat?.apiUrl ?? '') || s.boat?.detail || 'another boat server';
export { boatEndpointLabel } from './pandaos-core';
/** The connected boat endpoint (`boatEndpointLabel`, read apart from `other`), else `boatHostOf`'s fallback. */
export const boatEndpointOf = (s: PandaOsViewState, other?: string | null) =>
  boatEndpointLabel(s.boat?.apiUrl ?? '', other) || boatHostOf(s);
export const connectUrl = (s: PandaOsViewState) => s.draft.mode === 'boat-server' ? s.draft.boatApiUrl : s.boatInlineUrl ?? defaultBoatUrl(s.draft);
export const liveContext = (s: PandaOsViewState, target: PandaOsTargetInput): PandaOsLiveContext => ({
  remoteSignedIn: Boolean(s.remote?.signedIn), matchedDeviceOnline: Boolean(matchedDevice(s, target)?.online),
  boatConnected: boatMatchesTarget(s, target),
});
export const harnessesOf = (s: PandaOsViewState) => s.providers.filter(provider => provider.installed && !PLANS.has(provider.id));
export function chosenHarness(s: PandaOsViewState): ProviderId | '' {
  const list = harnessesOf(s);
  if (s.harness && list.some(item => item.id === s.harness)) return s.harness;
  return list.find(item => item.id === s.defaultProvider)?.id ?? list[0]?.id ?? '';
}
/** The harness and the approval mode Launch will use. Pure: never falls back to Full access on its own. */
export function launchState(s: PandaOsViewState) {
  const chosen = chosenHarness(s), modes = chosen ? approvalModes(chosen) : [];
  const install = isOsInstall(s.draft.mode);
  const available = (id: LaunchMode) => (!install || id === 'ask')
    && (!chosen || modes.some(mode => mode.id === id && !mode.disabled));
  const mode: LaunchMode = available(s.launchMode) ? s.launchMode : available('ask') ? 'ask' : available('auto') ? 'auto' : 'ask';
  return { chosen, available, mode, blocked: !chosen || !available(mode) || (install && !isPromptingStandardHarness(chosen)) };
}
export const unlocked = (s: PandaOsViewState, index: number) =>
  index === 0 || (index === 1 ? s.modeChosen : s.modeChosen && validateTarget(s.draft).valid);
export const savedTargetOf = (s: PandaOsViewState, id: string) => s.snapshot?.targets.find(item => item.id === id);
/** True while the draft has never been saved or differs from its saved copy in pandaos.json. */
export function unsaved(s: PandaOsViewState): boolean {
  const saved = s.draft.id ? savedTargetOf(s, s.draft.id) : undefined;
  return !saved || JSON.stringify(toWire(s.draft)) !== JSON.stringify(toWire(saved));
}
/** Edits worth a "Discard unsaved changes?" check before the wizard starts over. */
export const hasEdits = (s: PandaOsViewState) => s.draft.id ? unsaved(s) : s.modeChosen && (s.step > 0 || s.touched.size > 0);
/** Never "…to X and open X?": the same setup reloads; a different one with the same name adds where it points. */
export function discardQuestion(s: PandaOsViewState, action: PendingDiscard): string {
  const current = s.modeChosen ? targetTitle(s.draft) : 'this setup', lead = `Discard unsaved changes to ${current} and`;
  if (action.kind === 'fresh') return `${lead} start a new setup?`;
  const other = savedTargetOf(s, action.id), name = other ? targetTitle(other) : 'that setup';
  if (!other || !sameName(name, current)) return `${lead} ${action.kind} ${name}?`;
  if (other.id === s.draft.id) return action.kind === 'open' ? `${lead} reload it?` : `${lead} launch its saved copy?`;
  const where = other.mode === 'boat-server' ? hostOf(other.boatApiUrl) : bareHost(other.sshHost);
  return `${lead} ${action.kind} ${name} (${where || targetSubtitle(other)})?`;
}
/** Confirm Auto and Full access on every setup, and Ask first on harnesses outside the prompting allowlist.
 * Boat server setups also run local commands to download and install the boat CLI. */
export function riskyAutoSend(s: PandaOsViewState): boolean {
  const { chosen, mode } = launchState(s);
  return mode !== 'ask' || (chosen !== '' && !isPromptingStandardHarness(chosen));
}
/** One compact line per case, so the confirmation box and the normal launch footer keep nearly one height. */
export function launchConfirmQuestion(s: PandaOsViewState): string {
  const { chosen, mode } = launchState(s), name = harnessesOf(s).find(item => item.id === chosen)?.name ?? 'This harness';
  if (s.draft.mode === 'connect' && mode !== 'full') return `Runs sudo commands on the box; ${name} may run commands without prompting.`;
  if (s.draft.mode === 'boat-server' && mode !== 'full') return `Installs the boat CLI on this computer; ${name} may run commands without prompting.`;
  return `Full access skips approval prompts while ${name} runs system commands.`;
}
/** Only one device-code card exists: in the walkthrough when it started the sign-in there, else in the hero. */
export const signInPlace = (s: PandaOsViewState): 'hero' | 'guide' => s.signInOrigin === 'guide' && s.step === 2 ? 'guide' : 'hero';
export const signInActive = (s: PandaOsViewState) => Boolean(s.signIn || s.signingIn || s.signInError);
/** A field's message once it was left or Continue was tried; the boat URL also shows a failed Connect's URL error. */
export function fieldError(s: PandaOsViewState, key: string): string {
  const error = (s.showErrors || s.touched.has(key)) ? validateTarget(s.draft).errors[key] ?? '' : '';
  if (key === 'sshHost' && s.sshHostProbeMissing) {
    return 'Enter an SSH host to test reachability, or leave it blank for console-first ISO.';
  }
  return error || (key === 'boatApiUrl' ? s.boatUrlErr : '');
}

/* ---------- Walkthrough list helpers ---------- */

export function checklistProgress(items: PandaOsChecklistItem[]): { done: number; total: number } {
  return { done: items.filter(item => item.done).length, total: items.length };
}
/** Consecutive steps of one phase, each section numbered on from the last (`start` is 1-based). */
export function phaseSections<T>(
  blocks: PandaOsCommandBlock[], render: (block: PandaOsCommandBlock, index: number) => T,
): { phase: string; start: number; items: T[] }[] {
  return blocks.reduce<{ phase: string; start: number; items: T[] }[]>((sections, block, index) => {
    const last = sections[sections.length - 1], item = render(block, index), phase = block.phase ?? '';
    return last && last.phase === phase
      ? [...sections.slice(0, -1), { ...last, items: [...last.items, item] }]
      : [...sections, { phase, start: index + 1, items: [item] }];
  }, []);
}
