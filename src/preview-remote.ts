/** Browser preview for PandaCode Connect: in-memory sample account and computers, no network. Native builds use src-tauri/src/remote. */
import type { RemoteDevice, RemoteSignIn, RemoteStatus, RemoteTarget } from './remote-types';
import type { Access, LinkRequest, OrchestrationStatus } from './machine-orchestration';
import { previewOnPandaOs, previewRelay, previewRelayConnecting, previewRelayView } from './preview-relay';
import { previewAgentSignIn } from './preview-agent-login';

/** This computer's device id; tests may set `__thisDeviceId` (a real 36-character UUID, say) before the page loads. */
const THIS: string = (window as any).__thisDeviceId ?? 'dev-this';
let signedIn = false, hostEnabled = false, notifyEnabled = false, remoteFullAccess = false;
let devices: RemoteDevice[] = [], cancelSignIn: (() => void) | undefined;
const offline = new Set<string>(), revoked = new Set<string>();
const status = (): RemoteStatus => ({ configured: true, signedIn, account: signedIn ? { login: previewOnPandaOs() ? 'pandaos' : 'octocat' } : undefined, device: { id: THIS, name: 'This Mac', fingerprint: '3fa91c07d2b64e58a1e07c94b25d3f66' }, hostEnabled, notifyEnabled, remoteFullAccess, connected: signedIn, relay: previewRelayView(), relayConnecting: previewRelayConnecting() });
const sampleDevices = (): RemoteDevice[] => allDevices().filter(device => !revoked.has(device.id));
const allDevices = (): RemoteDevice[] => [
  { id: THIS, name: 'This Mac', platform: 'macOS', fingerprint: '3fa91c07d2b64e58a1e07c94b25d3f66', host: hostEnabled, online: true, lastSeen: Date.now(), current: true },
  { id: 'dev-studio', name: 'Studio iMac', platform: 'macOS', fingerprint: '9b02e4aa71c3d6050c8e2b7f41a96d13', host: true, online: !offline.has('dev-studio'), lastSeen: Date.now(), current: false },
  { id: 'dev-nas', name: 'Home NAS', platform: 'Linux', fingerprint: '17aa5e90b3c4d2867f30e1ac95b4c028', host: true, online: !offline.has('dev-nas'), lastSeen: Date.now(), current: false },
  { id: 'dev-laptop', name: 'Old laptop', platform: 'Windows', fingerprint: 'c4d81f3e0a9957b26e3d0a8c17f4b952', host: true, online: false, lastSeen: Date.now() - 86_400_000, current: false },
  { id: 'dev-mini', name: 'ProMini', platform: 'macOS', fingerprint: '5e60b1d2c3a49f78a0b1c2d3e4f50617', host: !hostOff.has('dev-mini'), online: true, lastSeen: Date.now(), current: false },
];
/* Machine orchestration (docs/machine-orchestration.md): links, the switch and pending link requests. */
let orchestration = false, pending: LinkRequest[] = [];
const hostOff = new Set<string>(['dev-mini']);
const links = new Map<string, Access>();
const targets = () => (signedIn ? sampleDevices() : []).filter(d => !d.current && d.host);
/** Stored links whose computer left the account (`__remoteRevoke`), as `links::status_of` lists them. */
const departedLinks = () => signedIn ? allDevices().filter(d => revoked.has(d.id) && links.has(d.id)).map(d => ({ deviceId: d.id, name: d.name, platform: '', online: false, access: links.get(d.id)!, departed: true })) : [];
const orchestrationStatus = (): OrchestrationStatus => ({ enabled: orchestration, links: [...targets().filter(d => links.has(d.id)).map(d => ({ deviceId: d.id, name: d.name, platform: d.platform, online: d.online, access: links.get(d.id)! })), ...departedLinks()] });
function setLink(deviceId: string, access: Access | null, emit: (name: string, payload: unknown) => void): OrchestrationStatus {
  if (access && !targets().some(d => d.id === deviceId)) throw new Error('Turn on remote control on that computer before linking it.');
  if (access && !['read', 'ask', 'full'].includes(access)) throw new Error(`Unknown access: ${access}`);
  if (access) links.set(deviceId, access); else links.delete(deviceId);
  emit('orchestration://status', orchestrationStatus());
  return orchestrationStatus();
}
/** Test hooks: an agent asking to link a machine, and a computer turning remote control on or off. */
function installOrchestrationHooks(emit: (name: string, payload: unknown) => void): void {
  const w = window as any;
  w.__machineLinkRequest = (sessionId: string, machine: string | null, reason: string) => {
    const request: LinkRequest = { requestId: crypto.randomUUID(), sessionId, machine, reason };
    pending = [...pending.filter(item => item.sessionId !== sessionId), request];
    emit('machine-link-request', request);
    return request.requestId;
  };
  w.__machineHost = (id: string, on: boolean) => { if (on) hostOff.delete(id); else hostOff.add(id); devices = sampleDevices(); emit('remote://presence', devices); emit('orchestration://status', orchestrationStatus()); };
  w.__machineLinkResponses ??= [];
  w.__machineLinkSettle = (requestId: string) => { pending = pending.filter(item => item.requestId !== requestId); emit('machine-link-settled', { requestId }); };
  w.__orchestrationEnable = (on: boolean) => { orchestration = on; emit('orchestration://status', orchestrationStatus()); };
}
export function invokeRemote<T>(command: string, args: Record<string, any>, emit: (name: string, payload: unknown) => void): Promise<T> {
  return Promise.resolve().then(() => handle(command, args, emit) as T);
}
function handle(command: string, args: Record<string, any>, emit: (name: string, payload: unknown) => void): unknown {
  const w = window as any;
  switch (command) {
    case 'remote_status':
      if (w.__remoteStatusFailures > 0) { w.__remoteStatusFailures--; throw new Error('The relay is unavailable.'); }
      w.__remoteOnline = (id: string, online: boolean) => setPreviewOnline(id, online, emit);
      w.__remoteRevoke = (id: string) => { revoked.add(id); devices = sampleDevices(); emit('remote://presence', devices); };
      return status();
    case 'remote_relay_connect_start': case 'remote_relay_connect_finish': case 'remote_relay_connect_cancel': case 'remote_relay_reset':
    case 'remote_relay_host_key_scan': case 'remote_relay_host_key_trust': case 'remote_relay_host_key_replace':
    case 'remote_relay_setup_key': case 'remote_relay_setup_install': case 'remote_relay_setup_relay': case 'remote_relay_setup_grant':
      return previewRelay(command, args, { emit, status, switchTo: on => { signedIn = on; devices = on ? sampleDevices() : []; links.clear(); if (!on) { hostEnabled = false; notifyEnabled = false; remoteFullAccess = false; } emit('remote://status', status()); emit('remote://presence', devices); } });
    case 'remote_sign_in_start':
      if (previewOnPandaOs()) throw new Error('This computer is connected to a PandaOS relay, which signs in by pairing. Connect to PandaOS again, or switch back to PandaCode Connect first.');
      return { userCode: 'WDJB-MJHT', verificationUri: 'https://github.com/login/device', expiresIn: 900 } satisfies RemoteSignIn;
    case 'remote_sign_in_finish': return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { cancelSignIn = undefined; signedIn = true; devices = sampleDevices(); emit('remote://status', status()); resolve(status()); }, (window as any).__signInDelay ?? 400);
      cancelSignIn = () => { clearTimeout(timer); reject(new Error('Sign-in cancelled')); };
    });
    case 'remote_sign_in_cancel': cancelSignIn?.(); cancelSignIn = undefined; return {};
    case 'remote_sign_out': signedIn = false; hostEnabled = false; notifyEnabled = false; remoteFullAccess = false; devices = []; links.clear(); emit('remote://status', status()); return status();
    case 'remote_set_host_enabled':
      if (args.fullAccess !== undefined) remoteFullAccess = Boolean(args.fullAccess);
      if (args.enabled !== undefined) { hostEnabled = Boolean(args.enabled); devices = sampleDevices(); emit('remote://presence', devices); }
      return status();
    case 'remote_set_notify_enabled':
      notifyEnabled = Boolean(args.enabled);
      return status();
    case 'remote_devices':
      if (w.__remoteDevicesFailures > 0) { w.__remoteDevicesFailures--; throw new Error('The device list could not be loaded.'); }
      return devices = signedIn ? sampleDevices() : [];
    case 'remote_resubscribe':
      (w.__remoteResubscribes ??= []).push(args);
      if (w.__remoteResubscribeHold) return new Promise<void>(resolve => { w.__remoteResubscribeRelease = () => { w.__remoteResubscribeHold = false; resolve(); }; });
      return {};
    case 'remote_agent_sign_in': return previewAgentSignIn(args);
    case 'remote_revoke_device': devices = devices.filter(d => d.id !== args.deviceId); links.delete(args.deviceId); emit('remote://presence', devices); return {};
    // Other online computers with remote control on; preview.ts mocks remote_repo_check and remote_start_task.
    case 'remote_targets': return (signedIn ? sampleDevices() : []).filter(d => !d.current && d.host && d.online).map((d): RemoteTarget => ({ deviceId: d.id, name: d.name, platform: d.platform, online: d.online, lastSeen: d.lastSeen }));
    case 'orchestration_status': installOrchestrationHooks(emit); return orchestrationStatus();
    case 'orchestration_set_enabled': orchestration = Boolean(args.enabled); emit('orchestration://status', orchestrationStatus()); return orchestrationStatus();
    case 'orchestration_set_link': return setLink(args.deviceId, args.access ?? null, emit);
    case 'orchestration_pending': {
      // Tests: `__seedLinkRequest` is a request made before this window loaded; `__pendingDelay`
      // holds the snapshot back so events can race it.
      installOrchestrationHooks(emit);
      const seed = w.__seedLinkRequest as LinkRequest | undefined;
      if (seed && !pending.some(item => item.requestId === seed.requestId)) pending = [...pending, seed];
      const snapshot = [...pending];
      return w.__pendingDelay ? new Promise(resolve => setTimeout(() => resolve(snapshot), w.__pendingDelay)) : snapshot;
    }
    case 'orchestration_link_respond': {
      const request = pending.find(item => item.requestId === args.requestId);
      if (!request) throw new Error('That link request has already been answered.');
      const next = args.deviceId && args.access ? setLink(args.deviceId, args.access, emit) : orchestrationStatus();
      pending = pending.filter(item => item !== request);
      w.__machineLinkResponses.push({ requestId: request.requestId, deviceId: args.deviceId ?? null, access: args.access ?? null });
      emit('machine-link-settled', { requestId: request.requestId });
      return next;
    }
    default: throw new Error(`Unknown preview command: ${command}`);
  }
}
/** The host's start stages as `remote://start-progress` events, like `remote/start.rs` sends them.
 * Tests steer it: `__remoteStartStep` (ms per step, default 250), `__remoteStartManual` (each
 * step waits for `__remoteStartNext()`), `__remoteStartFail` (an error text sent at preparing). */
const activeStarts = new Map<string, () => void>();
/** Start id → the row it is starting. */
const startRows = new Map<string, string>();
/** A start whose reply was lost waits here until cancelled (or `undefined` once it attached). */
export function holdPreviewRemoteStart(sessionId: string, cancel: (() => void) | undefined): void {
  if (cancel) activeStarts.set(sessionId, () => { activeStarts.delete(sessionId); cancel(); }); else activeStarts.delete(sessionId);
}
/** By row id or, like native code, by start id. */
export function cancelPreviewRemoteStart(sessionId: string, startId?: string): boolean {
  const cancel = activeStarts.get(startRows.get(startId ?? '') ?? sessionId) ?? activeStarts.get(sessionId); if (!cancel) return false;
  cancel(); return true;
}
export async function previewRemoteStart(args: Record<string, any>, emit: (name: string, payload: unknown) => void): Promise<void> {
  const w = window as any, repo = args.repo ?? 'orbit-labs/orbit', key = String(args.sessionId ?? args.startId ?? '');
  if (args.startId) startRows.set(args.startId, key);
  const step = () => new Promise<void>((resolve, reject) => {
    const cancel = () => { activeStarts.delete(key); if (w.__remoteStartManual) w.__remoteStartNext = undefined; reject(new Error('Remote start cancelled.')); };
    const next = () => { if (activeStarts.get(key) === cancel) activeStarts.delete(key); resolve(); };
    activeStarts.set(key, cancel);
    if (w.__remoteStartManual) w.__remoteStartNext = next; else setTimeout(next, w.__remoteStartStep ?? 250);
  });
  const send = (stage: string, percent: number | null = null, detail: string | null = null, reason?: string) => emit('remote://start-progress', { deviceId: args.deviceId, startId: args.startId ?? null, repo, stage, percent, detail, ...(reason ? { reason } : {}) });
  try {
    await step();
    for (const [stage, percent] of [['finding', null], ['downloading', null], ['downloading', 12], ['downloading', 58], ['downloading', 100], ['preparing', null]] as const) {
      send(stage, percent); await step();
    }
    // `__remoteStartFailReason`: the error frame's `reason` (`gh_signed_out`), absent when unset.
    const failure = w.__remoteStartFail;
    if (failure) { const reason = w.__remoteStartFailReason; w.__remoteStartFail = w.__remoteStartFailReason = undefined; send('error', null, failure, reason); throw new Error(failure); }
    // `__remoteStartBusy`: the host's checkout was busy, so it reports the worktree it used instead.
    send('starting', null, w.__remoteStartBusy ?? null); await step();
  } finally { activeStarts.delete(key); }
}
/** Test hook: a computer going offline or coming back. */
export function setPreviewOnline(id: string, online: boolean, emit: (name: string, payload: unknown) => void): void {
  if (online) offline.delete(id); else offline.add(id);
  devices = sampleDevices(); emit('remote://presence', devices); emit('orchestration://status', orchestrationStatus());
}
