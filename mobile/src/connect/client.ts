// The phone's Connect client: a viewer of tasks on the user's computers (it never hosts).
// Owns the relay socket, the pending calls and the store; screens call `connect.*` and read
// state with the hooks in src/store. See README.md beside this file.
import './polyfill.ts';
import { startNote } from './start-note.ts';
import { initialState, taskKey, useConnect, type ConnectState } from '../store/index.ts';
import { chunks, dueIcons, mergeIcons } from '../store/icon-cache.ts';
import { clearIcons, loadIcons, resetIcons, saveIcons, useIcons } from '../store/icons.ts';
import { useDrafts } from '../store/draft.ts';
import { File, Paths } from 'expo-file-system';
import { create } from 'zustand';
import { BUILD_DEMO, DEMO_FILE, demoAtStart } from '../demo.ts';
import { demoCall, type DemoHost } from '../demo-host.ts';
import { delivering, settled, unconfirm, unconfirmedVerdict, undeliver, unmatched, withoutSent, type Sent } from '../store/sent.ts';
import { applyTeamEvent, decodeTeam, decodeTeamRun, teamBusy, teamRun, type CouncilConfig, type Team } from '../store/team.ts';
import { applyEvent, ended, fromList, fromSubscribe, idleLive, lastId, mergeMessages, prependMessages, staleLists, withTeamRun } from '../store/reduce.ts';
import { cachedLastId, clearThreads, readThread, saveThread } from '../store/threads.ts';
import { PrefetchQueue, prefetchOrder } from '../store/prefetch.ts';
import { Cursors, encodeCursors, followReplay, parseCursors } from '../store/replay.ts';
import { missingKeys } from '../store/gone.ts';
import { Batcher } from './batcher.ts';
import { clearCursors, readCursors, saveCursorsSoon } from './cursor-file.ts';
import { RetryLater } from './renewal.ts';
import { followStart, unsentFields, type StartReply } from './start-retry.ts';
import { clearBlobs } from '../store/attachment-files.ts';
import type { Variant } from '../store/attachments.ts';
import { fetchAttachment, type AttachmentDeps, type Source } from './attachments.ts';
import * as auth from './auth.ts';
import { deleteAccount as deleteAccountSteps } from './delete-account.ts';
import { forgetPhoneState, signOutSteps } from './sign-out.ts';
import { build, NOT_CONFIGURED } from './config.ts';
import { open, pairKey, seal, uuid } from './crypto.ts';
import { BackgroundGate, LOST, maybeRan, NOT_CONNECTED, OFFLINE, outdated, Pending, promptMaybeRan, RATE, Replay, request, STALE, START_TIMEOUT_MS, TIMEOUT_MS, UNKNOWN_METHOD, type Method } from './rpc.ts';
import * as secrets from './secrets.ts';
import { isLegacyHelloError, legacy as legacyCapabilities, parseHello, supports } from './api/hello.ts';
import { attachLimits, uploadImages, type ImageChunk, type SendImage } from '../store/attach.ts';
import { capabilitiesOf, forgetCapabilities, markMissing, refusalMeansStale, setCapabilities } from './api/capabilities.ts';
import { RESTART_HINT_MS, wentOffline } from '../store/host-update.ts';
import { AppState } from 'react-native';
import { RelaySocket, type ConnectionQuality, type QualityListener } from './socket.ts';
import { markCurrent, markStartup } from './perf.ts';
import { clearInbox, readInbox, saveInboxSoon } from './inbox-file.ts';
import { decodeInbox, encodeInbox, type RestoredInbox } from '../store/inbox-cache.ts';
import { attempt, configured, stopping, unanswered, unconfigured, unpaused, unstopping } from './optimistic.ts';
import { planPull, pullCurrent } from '../store/git.ts';
import { newestPage, olderByAfterId, pageMessages, workerNewer, workerNewest, workerOlder, type Fetch, type WorkerPage } from './paging.ts';
import type { Live } from '../store/reduce.ts';
import type { AgentEvent, Bot, Changes, ConfigureParams, Device, Diff, MergeMethod, Message, MessagePage, Provider, ProviderModel, PullDetail, RunFinished, StartParams, SubscribeReply, TaskSummary, TasksList } from './types.ts';

const RENEW_MS = 9 * 60_000;
const REFRESH_MS = 12 * 3600_000;
const MAX_FRAME = 256 * 1024;
const MAX_PAGES = 50;
/** Messages asked for when a thread opens with nothing held, and per older page on scroll. */
const TAIL = 60;
const OLDER = 60;
/** The first page's JSON budget: packed, about 12 KB, one round trip on 3G; older pages load on
 * scroll. afterId catch-up pages may be bigger: the host cuts them until they pack into one frame.
 * Older hosts ignore `budget` (docs/connect-benchmark.md). */
const TAIL_BUDGET = 32 * 1024;
/** afterId catch-up pages, open or background, stay small so inflating and parsing one on the
 * JS thread does not stutter the screen. */
const CATCH_UP_BUDGET = 256 * 1024;
/** One message the host cut, fetched whole (`limit: 1`). */
const WHOLE_BUDGET = 1024 * 1024;
/** A refused open asks the API whether the token still works at most this often. */
const PROBE_MS = 60_000;
let probedAt = 0;
/** afterId pages a background prefetch may copy. */
const PREFETCH_PAGES = 2;
/** Task lists refresh this often while the app is open (faster while a task runs). */
const LIST_IDLE_MS = 60_000;
const LIST_ACTIVE_MS = 15_000;
/** Presence frames come in bursts; a list younger than this is fresh enough. */
const LIST_FRESH_MS = 5_000;
/** A merge waits on GitHub and the host's git. */
const MERGE_TIMEOUT_MS = 60_000;
/** Calls made while the socket connects (a tap at launch, after foregrounding) wait this long for presence before failing. */
const CONNECT_WAIT_MS = 5_000;
/** A user action while the socket waits to reconnect connects now and waits this long for presence. */
const USER_CONNECT_WAIT_MS = 10_000;
/** After a reconnect, read calls made within this window go to each host as one `batch`. */
const BATCH_WINDOW_MS = 2_000;

let token: string | null = null;
let secret: Uint8Array | null = null;
let presence = false;
let signInAbort: AbortController | null = null;
let timers: ReturnType<typeof setInterval>[] = [];
/** Per module instance: Fast Refresh re-runs this file with fresh state while the store says ready. */
let initialized = false;
const pending = new Pending();
const gate = new BackgroundGate();
/** Hosts asked host.hello on this socket (or in this demo); cleared when the socket closes and per
 * host when it goes offline, so a host updated meanwhile is asked again. */
const helloed = new Set<string>();
/** Settles when init has read the secrets: calls wait for it (the socket starts as soon as the token is read). */
let booted: Promise<void> = Promise.resolve();
/** Calls waiting for the socket's presence frame (see whenConnected). */
let connectWaiters: (() => void)[] = [];
const inbound = new Replay();
/** Pair keys by device id, with the public key they were derived from. */
const keys = new Map<string, { publicKey: string; key: Uint8Array }>();
/** Tasks the UI has open, per host; subscribed, renewed, and re-subscribed on presence. */
const watched = new Map<string, Set<string>>();
/** Running tasks per host, subscribed too so the inbox can show what each is doing (at most GLANCE_MAX). */
const glanced = new Map<string, Set<string>>();
const GLANCE_MAX = 20;
/** Every subscribed task of a host: open ones and running ones. */
const subscribed = (host: string) => new Set([...(watched.get(host) ?? []), ...(glanced.get(host) ?? [])]);
/** Per taskKey: the message calls in order (one at a time), and the newest copy (it owns `history`). */
const queues = new Map<string, Promise<unknown>>();
const copies = new Map<string, Promise<unknown>>();
/** Cache reads per taskKey this launch (single flight; the first one fills the store). */
const warming = new Map<string, Promise<void>>();
/** When each thread was last copied in full (prefetch skips fresh ones). */
const copiedAt = new Map<string, number>();
/** Hosts whose task.messages has no tail/beforeId (replies without hasOlder): afterId paging only. */
const legacy = new Set<string>();

const state = () => useConnect.getState();
const patch = (update: Partial<ConnectState> | ((s: ConnectState) => Partial<ConnectState>)) => useConnect.setState(update);

const socket = new RelaySocket({
  token: () => token,
  url: () => `${build!.relay.replace(/^https:/, 'wss:')}/v1/connect?host=0`,
  onOpen: () => {
    markStartup('socket');
    patch({ connected: true, error: null });
    void refreshIfDue();
    timers = [setInterval(() => void subscribeAll(), RENEW_MS), setInterval(() => void refreshIfDue(), REFRESH_MS), setInterval(pollLists, LIST_ACTIVE_MS)];
  },
  onClose: () => {
    timers.forEach(clearInterval);
    timers = [];
    presence = false;
    helloed.clear();
    renewals.clear();
    batchUntil = 0;
    pending.failAll(LOST);
    patch({ connected: false });
  },
  onText: frame,
  onRefused: (used, revoked) => {
    if (revoked || auth.expired(used)) return signOutIf(used);
    // A WebSocket upgrade hides its HTTP status; ask the API whether the token still works.
    if (Date.now() - probedAt < PROBE_MS) return;
    probedAt = Date.now();
    auth.listDevices(used).catch(error => { if (error instanceof auth.SignedOut) signOutIf(error.token); });
  },
});

// In development Fast Refresh re-runs this module whenever it or an import changes: the new
// instance (token unset, socket closed) would serve every call while the old socket still kept
// the store connected, so each new copy failed with NOT_SIGNED_IN. The newest instance closes the
// previous socket, and init() (re-run by the layout's effect) starts this one.
const instances = globalThis as { __pandacodeSocket?: RelaySocket };
instances.__pandacodeSocket?.dispose();
instances.__pandacodeSocket = socket;

/** The build-time demo applies until the user leaves it once this launch. */
let buildDemo = BUILD_DEMO;

/**
 * Reads secrets and connects when signed in, or enters demo mode. Call once at app start.
 * Everything is read at once; the socket starts as soon as the token is read, and the inbox cache
 * is drawn with the first frame (ready), before the socket opens.
 */
async function init(): Promise<void> {
  if (initialized) return;
  initialized = true;
  if (demoAtStart(buildDemo, buildDemo ? null : await readDemo())) return seedDemo();
  const saved = secrets.getToken().then(value => {
    // A newer instance took over while this one read secrets: two sockets would replace each other.
    if (!current()) return value;
    token = value && !auth.expired(value) && build ? value : null;
    if (token) socket.start();
    return value;
  });
  // Resume tokens before any subscribe: the boot wait below covers them.
  const resume = readCursors().then(raw => { if (current()) cursors.restore(parseCursors(raw, Date.now())); });
  const read = Promise.all([saved, secrets.getAccount(), secrets.getDeviceId(), secrets.getSecret(), readInbox(), resume]);
  booted = read.then(() => undefined, () => undefined);
  void loadIcons();
  const [, account, deviceId, key, cached] = await read;
  if (!current()) return;
  secret = key;
  const restored = token && account ? decodeInbox(cached, account.id) : null;
  patch(s => ({ ready: true, deviceId, signedIn: !!token, account: token ? account : null, ...(restored ? withCached(s, restored) : {}) }));
  markStartup('ready');
  void secrets.forgetPins();
}

/** The cached inbox under whatever live data already arrived (presence can beat the file). */
function withCached(s: ConnectState, cached: RestoredInbox): Partial<ConnectState> {
  return { devices: s.devices.length ? s.devices : cached.devices, tasks: { ...cached.tasks, ...s.tasks }, bots: { ...cached.bots, ...s.bots } };
}

// The inbox cache follows the store: devices, lists and bots, saved shortly after they change.
useConnect.subscribe((s, prev) => {
  if (s.tasks === prev.tasks && s.devices === prev.devices && s.bots === prev.bots) return;
  if (!current() || s.demo || !token || !s.account) return;
  saveInboxSoon(() => {
    const now = state();
    return current() && !now.demo && token && now.account ? encodeInbox(now.account.id, now.devices, now.tasks, now.bots) : null;
  });
});
/** False in a module instance Fast Refresh replaced. */
function current() { return instances.__pandacodeSocket === socket; }

async function signInStart(): Promise<auth.SignInCode> {
  if (!build) throw new Error(NOT_CONFIGURED);
  signInAbort?.abort();
  signInAbort = new AbortController();
  return auth.startSignIn();
}

/** Waits for approval on GitHub and registers this phone. */
async function signInFinish(code: auth.SignInCode): Promise<void> {
  const abort = signInAbort ?? new AbortController();
  const result = await auth.finishSignIn(code, abort.signal);
  if (signInAbort === abort) signInAbort = null;
  token = result.token;
  presence = false;
  patch({ signedIn: true, account: result.account, deviceId: result.deviceId, error: null });
  socket.stop();
  socket.start();
}

function signInCancel() {
  signInAbort?.abort();
  signInAbort = null;
}

// ---- Demo mode (src/demo.ts) ----

const demoFile = () => new File(Paths.document, DEMO_FILE);
const readDemo = async () => {
  try {
    const f = demoFile();
    return f.exists ? await f.text() : null;
  } catch { return null; }
};

async function seedDemo() {
  const data = await import('../demo-data.ts');
  data.seedDemo();
  patch({ demo: true, error: null });
  discoverAll();
}

/** From sign-in: fake computers and tasks, no network, kept across launches. */
async function enterDemo(): Promise<void> {
  signInCancel();
  const f = demoFile();
  if (!f.exists) f.create();
  await f.write('1');
  await seedDemo();
}

/** What this phone keeps for an account: drafts, older-page errors, snoozes, pins and the outbox.
 * Imported on call: store/local.ts imports this module. */
const forgetLocal = () => forgetPhoneState({
  clearDrafts: () => {
    useDrafts.setState({ text: {}, focus: {} });
    useOlderFailed.setState({}, true);
  },
  clearLocal: () => import('../store/local.ts').then(local => local.clearLocal()),
});

/** Back to sign-in with nothing of the demo left. */
async function leaveDemo(): Promise<void> {
  buildDemo = false;
  const f = demoFile();
  if (f.exists) f.delete();
  resetIcons();
  helloed.clear();
  forgetCapabilities();
  await forgetLocal();
  forgetResends();
  useConnect.setState({ ...initialState(), ready: true }, true);
  initialized = false;
  await init();
}

const demoHost: DemoHost = { get: () => state(), set: patch, later: (run, ms) => { setTimeout(run, ms); }, now: Date.now };

async function signOut(): Promise<void> {
  if (state().demo) return leaveDemo();
  await signOutSteps({
    stop: () => {
      socket.stop();
      pending.failAll('Signed out.');
      token = null;
      keys.clear();
      watched.clear();
      glanced.clear();
      cursors.clear();
      forgetThreads();
      presence = false;
    },
    forgetLocal,
    clearSession: secrets.clearSession,
    reset: () => {
      const { deviceId, ready } = state();
      useConnect.setState({ ...initialState(), deviceId, ready }, true);
    },
  });
}

/** A refusal signs out only if it refused the token that is still current. */
function signOutIf(used: string) {
  if (token !== used) return;
  void signOut().then(() => patch({ error: auth.SIGNED_OUT }));
}

async function refreshIfDue() {
  const old = token;
  if (!old || !auth.needsRefresh(old)) return;
  try {
    const fresh = await auth.refreshToken(old);
    if (!fresh || token !== old) return;
    token = fresh;
    await secrets.setToken(fresh);
  } catch (error) {
    if (error instanceof auth.SignedOut) signOutIf(error.token);
  }
}

// ---- Devices ----

const validDevice = (d: any): d is Device =>
  d && typeof d.id === 'string' && /^[\x21-\x7e]{1,200}$/.test(d.id) && typeof d.name === 'string' && typeof d.publicKey === 'string';

/** Hosts presence last listed as online: a host in here that a presence frame no longer lists
 * online has just gone down (or is mid-restart), so its waiting calls are failed at once. */
const onlineHosts = new Set<string>();

/** Every device signed in to the same GitHub account is the user's: presence is the whole list. */
function applyDevices(list: unknown[]) {
  const devices = list.filter(validDevice).slice(0, 64);
  for (const id of keys.keys()) if (!devices.some(d => d.id === id && d.publicKey === keys.get(id)!.publicKey)) keys.delete(id);
  for (const map of [watched, glanced]) for (const id of map.keys()) if (!devices.some(d => d.id === id)) map.delete(id);
  // A host that just left the list or went offline dropped its socket, as Update and restart does.
  // A call already on its way there is never answered and no `undeliverable` comes (the relay had
  // forwarded it), so it would wait out its 20 s timeout. Fail it now, with LOST like a closed
  // socket: the request may have reached the host, so a prompt stays "Unconfirmed" rather than
  // being dropped as never sent (`promptMaybeRan`).
  for (const id of wentOffline(onlineHosts, devices)) {
    onlineHosts.delete(id);
    pending.fail(id, undefined, LOST);
  }
  for (const d of devices) if (d.online) onlineHosts.add(d.id);
  // Listed online again: whatever restart it announced has finished, so the card stops saying it is.
  if (Object.keys(state().restarting).some(id => onlineHosts.has(id))) {
    patch(s => ({ restarting: Object.fromEntries(Object.entries(s.restarting).filter(([id]) => !onlineHosts.has(id))) }));
  }
  patch({ devices });
  discoverAll();
}

/** The device list over HTTP; only needed before the socket's first presence frame. */
async function refreshDevices(): Promise<void> {
  if (!token || presence) return;
  const used = token;
  try {
    const devices = await auth.listDevices(used);
    if (!presence) applyDevices(devices);
  } catch (error) {
    if (error instanceof auth.SignedOut) signOutIf(error.token);
    throw error;
  }
}

async function revokeDevice(deviceId: string): Promise<void> {
  if (state().demo) {
    if (deviceId === state().deviceId) return leaveDemo();
    return patch(s => ({ devices: s.devices.filter(d => d.id !== deviceId) }));
  }
  if (!token) throw new Error(NOT_SIGNED_IN);
  const used = token;
  await auth.revokeDevice(used, deviceId).catch(error => {
    if (error instanceof auth.SignedOut) signOutIf(error.token);
    throw error;
  });
  if (deviceId === state().deviceId) return signOut();
}

/** Deletes the account and every device from the relay, then wipes this phone's secrets and caches and signs out. */
async function deleteAccount(): Promise<void> {
  if (!token) throw new Error(NOT_SIGNED_IN);
  const used = token;
  await deleteAccountSteps({
    remove: () => auth.deleteAccount(used).catch(error => {
      if (error instanceof auth.SignedOut) signOutIf(error.token);
      throw error;
    }),
    wipe: async () => {
      await secrets.wipe();
      await clearIcons();
      forgetThreads();
    },
    signOut: async () => {
      await signOut();
      // A fresh key and device id for the next sign-in.
      secret = await secrets.getSecret();
      patch({ deviceId: await secrets.getDeviceId() });
    },
  });
}

// ---- Calls ----

/** Thrown by calls made while the token is still loading or after sign-out; screens don't show it. */
export const NOT_SIGNED_IN = 'Sign in to PandaCode Connect first.';

function callable(deviceId: string): Device {
  if (!token) throw new Error(NOT_SIGNED_IN);
  const s = state();
  if (deviceId === s.deviceId) throw new Error('That is this phone.');
  const device = s.devices.find(d => d.id === deviceId);
  if (!device) throw new Error('That computer is no longer on your account.');
  if (!device.online) throw new Error(OFFLINE);
  return device;
}

function pairFor(device: Device): Uint8Array {
  const cached = keys.get(device.id);
  if (cached?.publicKey === device.publicKey) return cached.key;
  const key = pairKey(secret!, state().deviceId, device.publicKey, device.id);
  keys.set(device.id, { publicKey: device.publicKey, key });
  return key;
}

/** Resolves once presence arrived on an open socket, or after a while (the call then fails as
 * before). A user action (`user`) waiting out a reconnect backoff connects now and waits longer. */
function whenConnected(user = false): Promise<void> {
  if ((presence && socket.open) || !token) return Promise.resolve();
  if (user) socket.kick();
  if (!(socket.open || socket.connecting)) return Promise.resolve();
  const ms = user ? USER_CONNECT_WAIT_MS : CONNECT_WAIT_MS;
  return new Promise(resolve => {
    const done = () => {
      clearTimeout(timer);
      connectWaiters = connectWaiters.filter(w => w !== done);
      resolve();
    };
    const timer = setTimeout(done, ms);
    connectWaiters.push(done);
  });
}

/** Reads the client makes by itself (resubscribing, paging a transcript in, refreshing lists and
 * pull requests, polling a start): they wait for a reconnect but never cut its backoff short. */
const AUTOMATIC_METHODS: ReadonlySet<string> = new Set(['host.hello', 'subscribe', 'task.messages', 'task.workerMessages', 'tasks.list', 'task.pull', 'task.pullDetect', 'task.team', 'task.startStatus', 'providers.list', 'providers.models', 'projects.icons', 'bots.list']);

/** Whether a call is the user's own, so it may `kick()` the socket out of its reconnect backoff:
 * not `background` work, not one of the [`AUTOMATIC_METHODS`], not a caller's `automatic` poll. */
export const userInitiated = (method: Method, background: boolean, automatic = false) => !background && !automatic && !AUTOMATIC_METHODS.has(method);

/**
 * One request to a host. `background` work (prefetch, icons, attachments, glance subscribes, bots)
 * waits its turn: at most one per host in flight, so a tap never queues behind a pile of it.
 * Only a user-initiated call ([`userInitiated`]) reconnects at once; automatic ones wait.
 */
async function call<T>(deviceId: string, method: Method, params: unknown, timeoutMs = TIMEOUT_MS, background = false, automatic = false): Promise<T> {
  await booted;
  if (state().demo) return demoCall(demoHost, deviceId, method, params) as Promise<T>;
  await whenConnected(userInitiated(method, background, automatic));
  if (!background) return batcher.call(deviceId, method, params, timeoutMs) as Promise<T>;
  const release = await gate.turn(deviceId);
  try {
    return await (batcher.call(deviceId, method, params, timeoutMs) as Promise<T>);
  } finally {
    release();
  }
}

function send<T>(deviceId: string, method: Method, params: unknown, timeoutMs: number): Promise<T> {
  const device = callable(deviceId);
  const message = request(method, params);
  const body = seal(pairFor(device), state().deviceId, device.id, JSON.stringify(message));
  const frame = JSON.stringify({ to: device.id, body, ref: message.id });
  if (frame.length > MAX_FRAME) throw new Error('That request is too large.');
  const reply = pending.wait(device.id, message.id, timeoutMs);
  if (!socket.send(frame)) pending.fail(device.id, message.id, NOT_CONNECTED);
  return reply as Promise<T>;
}

/** Until when read calls are grouped per host (a reconnect or a return to the foreground). */
let batchUntil = 0;
const batcher = new Batcher({
  send: (deviceId, method, params, timeoutMs) => send(deviceId, method, params, timeoutMs),
  limit: deviceId => {
    if (Date.now() >= batchUntil) return 0;
    const caps = capabilitiesOf(deviceId);
    return caps?.kind === 'hello' && caps.methods.has('batch') ? caps.limits.maxBatch ?? 8 : 0;
  },
});

/** Hosts whose host.hello says they run a repeated task.send/steer/bot.message `sendId` once. */
const dedupesSends = (deviceId: string) => {
  const caps = capabilitiesOf(deviceId);
  return caps?.kind === 'hello' && caps.features.has('sendId');
};

// ---- Incoming frames ----

function frame(text: string) {
  let value: any;
  try { value = JSON.parse(text); } catch { return; }
  switch (value?.kind) {
    case 'presence':
      if (!Array.isArray(value.devices)) return;
      // The first presence of a socket: open threads catch up alongside the subscribe.
      if (!presence) {
        for (const host of watched.keys()) catchUp.add(host);
        batchUntil = Date.now() + BATCH_WINDOW_MS;
      }
      presence = true;
      markStartup('presence');
      applyDevices(value.devices);
      // Lists first: every online host is asked at once (cached lists count as stale).
      void refreshLists(LIST_FRESH_MS);
      void subscribeAll();
      connectWaiters.forEach(wake => wake());
      return;
    case 'undeliverable':
      if (typeof value.to === 'string') pending.fail(value.to, typeof value.ref === 'string' ? value.ref : undefined, value.reason === 'rate' ? RATE : OFFLINE);
      return;
    case 'error':
      patch({ error: typeof value.error === 'string' ? `Relay: ${value.error.slice(0, 300)}` : 'The relay reported an error.' });
      return;
  }
  const { from, to, body } = value ?? {};
  const s = state();
  if (typeof from !== 'string' || typeof body !== 'string' || to !== s.deviceId || from === s.deviceId) return;
  const device = s.devices.find(d => d.id === from);
  // Only a device presence lists may answer or send events, opened with the key it lists now.
  if (!device?.publicKey) return;
  let message: any;
  try { message = JSON.parse(open(pairFor(device), from, to, body)); } catch { return; }
  // Replies and events carry ts + nonce: a stale or repeated one (or an older host's) is dropped.
  if ((message?.type === 'res' || message?.type === 'event') && !inbound.check(message.ts, message.nonce)) {
    if (message.type === 'res') pending.resolve(from, { id: message.id, ok: false, error: STALE });
    return;
  }
  if (message?.type === 'res') pending.resolve(from, message);
  else if (message?.type === 'event' && message.name === 'agent.events') {
    events(from, message.data?.events, message.data?.epoch);
    // The host dropped events it could not buffer: hold what comes next and replay from here.
    if (message.data?.lagged === true) {
      cursors.hold(from);
      void subscribeHost(from);
    }
  }
  else if (message?.type === 'event' && message.name === 'run.finished') void finished(from, message.data);
  // The computer is about to restart to install an update (host_methods.rs `tell_viewers`). The reply
  // to host.updateAndRestart already marks the phone that asked; this is for every OTHER phone
  // watching, which would otherwise only see the computer vanish and come back. Presence clears it
  // once the computer is listed online again, so it never outlives the restart it describes.
  else if (message?.type === 'event' && message.name === 'host.restarting') {
    const version = typeof message.data?.version === 'string' ? message.data.version.slice(0, 40) : '';
    if (version) {
      const hint = { version, at: Date.now() };
      patch(s => ({ restarting: { ...s.restarting, [from]: hint } }));
      // A hint, not a fact (RESTART_HINT_MS): the host says this before it installs, so a FAILED
      // install leaves it online and it never restarts — the card must stop saying "Restarting…"
      // and go back to showing the failure. Expire it here so reading it stays pure for render.
      setTimeout(() => patch(s => (s.restarting[from]?.at === hint.at
        ? { restarting: Object.fromEntries(Object.entries(s.restarting).filter(([id]) => id !== from)) }
        : {})), RESTART_HINT_MS);
    }
  }
}

const active = (status?: string) => status === 'running' || status === 'waiting';

/** Per host: its event journal's epoch and the newest `seq` seen per task, so a subscribe asks
 * only for what was missed; live events wait while a subscribe's replay is in flight. Saved
 * (cursor-file.ts) so a relaunch resumes from them. */
const cursors = new Cursors();
const saveCursors = () => saveCursorsSoon(() => (current() && token && !state().demo ? encodeCursors(cursors.snapshot(), Date.now()) : null));

function events(host: string, raw: unknown, epoch?: unknown, live = true) {
  const ids = subscribed(host);
  if (!ids.size || !Array.isArray(raw)) return;
  if (live && cursors.keep(host, epoch, raw as AgentEvent[])) return;
  const { events: list, gaps } = cursors.check(host, epoch, raw as AgentEvent[]);
  // An event names an earlier one this phone never got (newer hosts' `prev`): as after `lagged`,
  // hold what comes next and replay from where this phone is.
  if (gaps.length) {
    cursors.hold(host);
    void subscribeHost(host);
  }
  saveCursors();
  const started = new Set<string>();
  patch(s => {
    const live = { ...s.live };
    for (const event of list as AgentEvent[]) {
      if (typeof event?.sessionId !== 'string' || typeof event.kind !== 'string' || !ids.has(event.sessionId)) continue;
      const key = taskKey(host, event.sessionId);
      const before = live[key]?.status;
      live[key] = applyEvent(live[key] ?? idleLive(), { ...event, text: typeof event.text === 'string' ? event.text : '' });
      if (!active(before) && active(live[key].status)) started.add(event.sessionId);
    }
    let teams = s.teams;
    for (const event of list as AgentEvent[]) {
      if (event?.kind !== 'team' || typeof event.sessionId !== 'string' || !ids.has(event.sessionId)) continue;
      const key = taskKey(host, event.sessionId);
      const team = teams[key] === 'outdated' ? undefined : teams[key];
      const next = applyTeamEvent(team, event.data);
      if (next === team || next === undefined) continue;
      teams = { ...teams, [key]: next };
      // Older hosts send no team-settled event: a loaded team's workers say when a held task is done.
      const run = team ? teamRun(next) : undefined;
      if (run && live[key]?.held) live[key] = withTeamRun(live[key], run);
    }
    let sent = s.sent;
    for (const id of started) if (sent[taskKey(host, id)]) sent = { ...sent, [taskKey(host, id)]: delivering(sent[taskKey(host, id)]) };
    return { live, sent, teams, tasks: withStatuses(s, host, live) };
  });
  // A turn that starts on its own (the host delivering a queued prompt after the last run's
  // copy) saved its prompt before its first event: copy it now, not only at this run's end.
  for (const id of started) if (watched.get(host)?.has(id)) void loadMessages(host, id).catch(() => undefined);
}

/** Mirrors live statuses into the host's task list. */
function withStatuses(s: ConnectState, host: string, live: ConnectState['live']): ConnectState['tasks'] {
  const list = s.tasks[host];
  if (!list) return s.tasks;
  let changed = false;
  const tasks = list.tasks.map(t => {
    const status = live[taskKey(host, t.sessionId)]?.status;
    if (!status || status === t.status) return t;
    changed = true;
    return { ...t, status };
  });
  // Unchanged → same object, so a streamed delta doesn't re-render task lists.
  return changed ? { ...s.tasks, [host]: { ...list, tasks } } : s.tasks;
}

async function finished(host: string, data: RunFinished) {
  if (typeof data?.sessionId !== 'string') return;
  void listTasks(host).catch(() => undefined); // titles, statuses and order
  const key = taskKey(host, data.sessionId);
  if (watched.get(host)?.has(data.sessionId)) {
    await loadMessages(host, data.sessionId).catch(() => undefined); // the next subscribe retries
    // The turn may have opened a pull request (or changed the linked one).
    if (key in state().pulls) void loadPull(host, data.sessionId, true).catch(() => undefined);
  } else if (!state().live[key]) return;
  // A glanced task (no open thread) ends now too: a newer host keeps listing an architect with a
  // busy team as running, so its list row alone would not settle the finished turn's activity.
  // Newer hosts send the row's status: 'running' while the team works (hold), the final one when
  // it settles (`teamSettled`, possibly after an ordinary run.finished: ending twice is harmless).
  const hold = active(data.status);
  const status = data.teamSettled === true && typeof data.status === 'string' && data.status && !hold ? data.status : data.stopped ? 'stopped' : data.successful ? 'idle' : 'failed';
  patch(s => {
    // A team still working (newer hosts say so; else the loaded team) keeps the task working.
    const listed = data.team !== undefined ? decodeTeamRun(data.team) : teamRun(s.teams[key]);
    const team = hold && !teamBusy(listed) ? { status: 'running', activeWorkers: listed?.activeWorkers ?? 0 } : listed;
    // The host's run ends with its process, background subagents included: only the team holds.
    const live = { ...s.live, [key]: ended(s.live[key], status, team, []) };
    return { live, sent: editSent(s.sent, key, settled), tasks: withStatuses(s, host, live) };
  });
}

// ---- Subscriptions and messages ----

/** Keeps these tasks' events and messages flowing while the UI shows them. */
function watch(deviceId: string, sessionIds: string[]) {
  const ids = watched.get(deviceId) ?? new Set();
  const before = ids.size;
  sessionIds.forEach(id => ids.add(id));
  watched.set(deviceId, ids);
  prefetch.hold('thread');
  if (ids.size !== before) void subscribeHost(deviceId);
}

/** Follows a host's running tasks (from its list) so their activity shows in the inbox. */
function glance(deviceId: string, sessionIds: string[]) {
  const before = glanced.get(deviceId) ?? new Set<string>();
  const next = new Set(sessionIds.slice(0, GLANCE_MAX));
  if (next.size) glanced.set(deviceId, next);
  else glanced.delete(deviceId);
  if ([...next].some(id => !before.has(id) && !watched.get(deviceId)?.has(id))) void subscribeHost(deviceId);
}

function unwatch(deviceId: string, sessionIds: string[]) {
  const ids = watched.get(deviceId);
  sessionIds.forEach(id => ids?.delete(id));
  if (ids && !ids.size) watched.delete(deviceId);
  if (!watched.size) prefetch.release('thread');
}

async function subscribeAll() {
  await Promise.all([...new Set([...watched.keys(), ...glanced.keys()])].map(subscribeHost));
}

/** Hosts whose next subscribe also copies its open threads' new messages (after a reconnect). */
const catchUp = new Set<string>();

/** Per host: the subscribe in flight, and whether the set changed since it was sent. */
const subscribing = new Map<string, Promise<void>>();
const resubscribe = new Set<string>();
/** A failed subscribe (a renewal, or one cut short) is tried again per host, 2 s doubling to a minute. */
const renewals = new RetryLater({
  run: host => {
    if (socket.open && state().devices.some(d => d.id === host && d.online)) void subscribeHost(host);
    else renewals.succeeded(host); // back online, presence resubscribes
  },
});

/** One subscribe call per host at a time: calls in the same tick share it, and changes made while
 * it is in flight go out in one more call after it. */
function subscribeHost(deviceId: string): Promise<void> {
  const running = subscribing.get(deviceId);
  if (running) {
    resubscribe.add(deviceId);
    return running;
  }
  const run = (async () => {
    await Promise.resolve(); // the rest of this tick joins in
    do {
      resubscribe.delete(deviceId);
      await subscribeOnce(deviceId);
    } while (resubscribe.has(deviceId));
  })().finally(() => subscribing.delete(deviceId));
  subscribing.set(deviceId, run);
  return run;
}

/** Subscribe replies catch up on missed status changes, pending requests and messages. */
async function subscribeOnce(deviceId: string): Promise<void> {
  const ids = [...subscribed(deviceId)].slice(0, 500);
  if (!ids.length || !socket.open) return;
  // Only glanced tasks (no open thread on this host): background work.
  const background = !watched.get(deviceId)?.size;
  // After a reconnect the afterId copies of open threads go out with the subscribe instead of
  // after its reply: one round trip less. The reply's lastId check below runs once they land.
  const early = catchUp.delete(deviceId) ? earlyCopies(deviceId, ids) : [];
  // Newer hosts replay what was missed after each `afterSeq` (or answer `gap`), in pages while `more`.
  const { reply, tasks, held } = await followReplay(cursors, deviceId, ids, params => call<SubscribeReply>(deviceId, 'subscribe', params, TIMEOUT_MS, background), (list, epoch) => events(deviceId, list, epoch, false));
  const showHeld = () => {
    for (const entry of held.entries) events(deviceId, entry.events, entry.epoch, false);
    if (held.overflow) resubscribe.add(deviceId);
  };
  if (!reply) {
    showHeld();
    renewals.failed(deviceId);
    return;
  }
  renewals.succeeded(deviceId);
  saveCursors();
  // Tasks the host says it no longer has were deleted on the desktop: their open screens close.
  // Imported on call: store/local.ts imports this module.
  const gone = missingKeys(deviceId, reply.missing, ids);
  if (gone.length) void import('../store/local.ts').then(local => local.markDeleted(gone)).catch(() => undefined);
  patch(s => {
    const live = { ...s.live };
    for (const t of tasks) {
      const key = taskKey(deviceId, t.sessionId);
      live[key] = fromSubscribe(live[key] ?? idleLive(), t.status, t.pending, t, teamRun(s.teams[key]));
    }
    return { live, tasks: withStatuses(s, deviceId, live) };
  });
  // What arrived live meanwhile is newer than the snapshot.
  showHeld();
  await Promise.all(early);
  // A gap means events were lost: the messages copy catches up.
  for (const t of tasks) if (watched.get(deviceId)?.has(t.sessionId) && (t.gap === true || t.lastId > lastId(state().messages[taskKey(deviceId, t.sessionId)]))) void loadMessages(deviceId, t.sessionId).catch(() => undefined);
}

/** Starts the copy of every open thread of a host that already holds messages (a thread with
 * none is copied by its screen). Failures are left to the lastId check after the subscribe. */
function earlyCopies(deviceId: string, ids: string[]): Promise<void>[] {
  const open = ids.filter(id => watched.get(deviceId)?.has(id) && state().messages[taskKey(deviceId, id)]?.length);
  return open.map(id => loadMessages(deviceId, id).catch(() => undefined));
}

/** One task's task.messages call with these params; a background copy (prefetch) turns foreground once the thread is open. */
const fetchFor = (deviceId: string, sessionId: string, background = false): Fetch => params =>
  call<MessagePage>(deviceId, 'task.messages', { sessionId, ...params }, TIMEOUT_MS, background && !watched.get(deviceId)?.has(sessionId));

/** Stores a page: after the newest message, before the oldest, or in place of the window (a tail).
 * Prepend and replace also record whether older messages remain. Saved to disk shortly after. */
function store(deviceId: string, sessionId: string, page: Message[], mode: 'append' | 'prepend' | 'replace', reply?: Partial<MessagePage> | null) {
  const key = taskKey(deviceId, sessionId);
  patch(s => {
    const held = s.messages[key] ?? [];
    const merged = mode === 'replace' ? page : mode === 'prepend' ? prependMessages(held, page) : mergeMessages(held, page);
    const { [key]: _, ...rest } = s.older;
    const older = mode === 'append' ? s.older : reply?.hasOlder ? { ...rest, [key]: 'more' as const } : rest;
    return { messages: { ...s.messages, [key]: merged }, older, sent: editSent(s.sent, key, sent => unmatched(sent, merged)), tasks: withTitle(s, deviceId, sessionId, reply?.title) };
  });
  saveThread(key, () => ({ messages: state().messages[key], hasOlder: state().older[key] !== undefined }));
}

/** Runs a task's message calls one at a time, in order. */
function serial<T>(key: string, run: () => Promise<T>): Promise<T> {
  const next = (queues.get(key) ?? Promise.resolve()).catch(() => undefined).then(run);
  queues.set(key, next);
  const done = () => { if (queues.get(key) === next) queues.delete(key); };
  next.then(done, done);
  return next;
}

/** Draws the thread from the disk cache when the store holds none of it (press-in, open, prefetch). */
function peek(deviceId: string, sessionId: string): Promise<void> {
  const key = taskKey(deviceId, sessionId);
  if (state().demo || key in state().messages) return Promise.resolve();
  let read = warming.get(key);
  if (!read) {
    read = readThread(key).then(cached => {
      if (!cached || key in state().messages) return;
      patch(s => ({ messages: { ...s.messages, [key]: cached.messages }, older: cached.hasOlder ? { ...s.older, [key]: 'more' } : s.older }));
    }, () => undefined);
    warming.set(key, read);
  }
  return read;
}

/**
 * Brings a thread up to date. With nothing held (in memory or on disk) the newest page comes
 * first (tail); then the messages after the newest one held, following hasMore. A held window
 * far behind (its first afterId page has more after it) is replaced by the tail. Hosts without
 * tail/beforeId page by afterId from the start, as before. Runs one call at a time per task.
 */
function loadMessages(deviceId: string, sessionId: string, pages = MAX_PAGES, background = false): Promise<void> {
  const key = taskKey(deviceId, sessionId);
  const run = async (): Promise<string> => {
    await peek(deviceId, sessionId);
    const fetch = fetchFor(deviceId, sessionId, background);
    const tail = () => newestPage(fetch, deviceId, legacy, { tail: true, limit: TAIL, budget: TAIL_BUDGET });
    const held = !!state().messages[key]?.length;
    if (!held) {
      // An older host answers as for afterId 0 (the first page) or refuses (then the loop starts at 0).
      const { page, legacy: old } = await tail();
      // A prefetch learning the host is older stops: its first page is the oldest, not the newest.
      if (old && pages < MAX_PAGES) return 'afterId';
      if (page) store(deviceId, sessionId, pageMessages(page), old ? 'append' : 'replace', page);
      if (page && !page.hasMore) return old ? 'afterId' : 'tail';
    }
    for (let n = 0; n < pages; n++) {
      const reply = await fetch({ afterId: lastId(state().messages[key]), budget: CATCH_UP_BUDGET });
      if (n === 0 && held && reply?.hasMore) {
        const { page, legacy: old } = await tail();
        if (!old && page) {
          store(deviceId, sessionId, pageMessages(page), 'replace', page);
          if (!page.hasMore) return 'tail';
          continue;
        }
      }
      const messages = pageMessages(reply);
      store(deviceId, sessionId, messages, 'append', reply);
      if (!reply?.hasMore || !messages.length) return 'afterId';
    }
    return 'afterId';
  };
  // A message the host cut to fit a small page (`cut`, newer hosts) is fetched whole once the
  // thread is open, alone with a large budget; mergeMessages swaps it in. Still cut, or the call
  // fails: the cut copy stays and the next copy tries again (the catch-up itself succeeded).
  const uncut = async () => {
    const id = state().messages[key]?.find(m => m.cut)?.id;
    if (!id || (background && !watched.get(deviceId)?.has(sessionId))) return;
    try {
      const reply = await fetchFor(deviceId, sessionId)({ afterId: id - 1, limit: 1, budget: WHOLE_BUDGET });
      store(deviceId, sessionId, pageMessages(reply), 'append');
    } catch (error) {
      console.warn('[connect] cut message refetch failed', error);
    }
  };
  const copy = serial(key, async () => { const how = await run(); await uncut(); return how; });
  copies.set(key, copy);
  const settle = (error: string | null) => {
    if (copies.get(key) !== copy) return; // a later copy owns the state now
    copies.delete(key);
    patch(s => {
      const { [key]: _, ...history } = s.history;
      return { history: error === null ? history : { ...history, [key]: error } };
    });
  };
  patch(s => ({ history: { ...s.history, [key]: null } }));
  // Unconfirmed prompts whose lost reply came before this copy started: it decides them.
  const deciding = [...(awaiting.get(key) ?? [])];
  return copy.then(how => {
    copiedAt.set(key, Date.now());
    settle(null);
    markCurrent(key, how);
    for (const id of deciding) decideUnconfirmed(deviceId, sessionId, id);
  }, (error: Error) => {
    settle(error?.message || 'Could not load this task.');
    throw error;
  });
}

/** Threads (by taskKey) whose last older page failed, for the thread screen to show; the next try clears it. */
export const useOlderFailed = create<Record<string, true>>(() => ({}));
const setOlderFailed = (key: string, failed: boolean) => useOlderFailed.setState(s => {
  const { [key]: _, ...rest } = s;
  return failed ? { ...rest, [key]: true } : rest;
}, true);

/** The page before the oldest message held, when the user scrolls near it. Hosts without
 * beforeId page forward from the start up to it. A failure sets `useOlderFailed` and leaves the
 * page to the next scroll or retry. */
function loadOlder(deviceId: string, sessionId: string): Promise<void> {
  const key = taskKey(deviceId, sessionId);
  if (state().older[key] !== 'more') return Promise.resolve();
  setOlderFailed(key, false);
  const setOlder = (value?: 'more' | 'loading') => patch(s => {
    const { [key]: _, ...rest } = s.older;
    return { older: value ? { ...rest, [key]: value } : rest };
  });
  setOlder('loading');
  return serial(key, async () => {
    const first = state().messages[key]?.[0]?.id;
    if (!first) return setOlder();
    const fetch = fetchFor(deviceId, sessionId);
    const { page, legacy: old } = await newestPage(fetch, deviceId, legacy, { beforeId: first, limit: OLDER, budget: CATCH_UP_BUDGET });
    if (!old && page) return store(deviceId, sessionId, pageMessages(page), 'prepend', page);
    store(deviceId, sessionId, await olderByAfterId(fetch, first, page, MAX_PAGES), 'prepend', { hasOlder: false });
  }).catch(() => {
    setOlder('more');
    setOlderFailed(key, true);
  });
}

/** Copies threads ahead in the background, one call at a time, held while a thread is open or a prompt sends. */
const prefetch = new PrefetchQueue(async key => {
  const at = key.indexOf('/');
  const [deviceId, sessionId] = [key.slice(0, at), key.slice(at + 1)];
  if (legacy.has(deviceId) && !(key in state().messages) && cachedLastId(key) === undefined) return;
  await loadMessages(deviceId, sessionId, PREFETCH_PAGES, true);
});

/** Queues the threads worth copying ahead from every online host's list: running, waiting, then the most recent. */
function schedulePrefetch() {
  const s = state();
  if (s.demo) return;
  const known = (key: string) => {
    const id = Math.max(lastId(s.messages[key]), cachedLastId(key) ?? 0);
    const at = copiedAt.get(key);
    return id || at ? { lastId: id, at: at ?? 0 } : undefined;
  };
  const open = new Set([...watched].flatMap(([host, ids]) => [...ids].map(id => taskKey(host, id))));
  const lists = Object.entries(s.tasks)
    .filter(([deviceId]) => s.devices.some(d => d.id === deviceId && d.online))
    // Without tail pages a first copy starts at the oldest messages: only cached threads catch up.
    .map(([deviceId, list]) => ({ deviceId, tasks: list.tasks.filter(t => !legacy.has(deviceId) || known(taskKey(deviceId, t.sessionId))) }));
  prefetch.replace(prefetchOrder(lists, known, Date.now()).filter(key => !open.has(key)));
}

/** Sign-out and account deletion: nothing of any thread stays in memory or on disk. */
function forgetThreads() {
  helloed.clear();
  onlineHosts.clear();
  // A sign-out leaves nothing of another account behind, including a restart it announced.
  patch({ restarting: {} });
  forgetCapabilities();
  forgetResends();
  prefetch.replace([]);
  warming.clear();
  copiedAt.clear();
  legacy.clear();
  clearThreads();
  clearBlobs();
  clearInbox();
  clearCursors();
}

function withTitle(s: ConnectState, host: string, sessionId: string, title: unknown): ConnectState['tasks'] {
  const list = s.tasks[host];
  if (!list || typeof title !== 'string' || !title) return s.tasks;
  return { ...s.tasks, [host]: { ...list, tasks: list.tasks.map(t => (t.sessionId === sessionId && t.title !== title ? { ...t, title } : t)) } };
}

// ---- Typed methods ----

/** Full lists in flight per host: presence, focus and pull to refresh share one call. */
const listing = new Map<string, Promise<TasksList>>();

function listTasks(deviceId: string, limit?: number): Promise<TasksList> {
  if (limit !== undefined) return fetchList(deviceId, limit);
  const running = listing.get(deviceId);
  if (running) return running;
  const next = fetchList(deviceId).finally(() => listing.delete(deviceId));
  listing.set(deviceId, next);
  return next;
}

/** A host's list; then (never before it) glances, icons, bots and prefetch, all background. */
async function fetchList(deviceId: string, limit?: number): Promise<TasksList> {
  const reply = await call<TasksList>(deviceId, 'tasks.list', limit === undefined ? {} : { limit });
  markStartup('list');
  const list = { tasks: Array.isArray(reply?.tasks) ? reply.tasks : [], projects: Array.isArray(reply?.projects) ? reply.projects : [] };
  patch(s => {
    // A task already waiting can be answered as soon as it opens; a run that ended while the
    // phone wasn't listening stops showing as working.
    const live = { ...s.live };
    for (const t of list.tasks) {
      const key = taskKey(deviceId, t.sessionId);
      const next = fromList(live[key], t.status, Array.isArray(t.pending) ? t.pending : undefined, t, teamRun(s.teams[key]));
      if (next) live[key] = next;
    }
    return { live, tasks: { ...s.tasks, [deviceId]: { ...list, loadedAt: Date.now() } } };
  });
  glance(deviceId, list.tasks.filter(t => active(t.status)).map(t => t.sessionId));
  void projectIcons(deviceId, list.tasks.map(t => t.projectId));
  if (!state().outdated[deviceId]) void listBots(deviceId).catch(() => undefined);
  schedulePrefetch();
  return list;
}

/** Lists the tasks of every online host whose list is older than `maxAgeMs`; failures wait for the next refresh. */
async function refreshLists(maxAgeMs = 0): Promise<void> {
  const s = state();
  if (!token || !socket.open || AppState.currentState !== 'active') return;
  const hosts = s.devices.filter(d => d.host && d.online && d.id !== s.deviceId).map(d => d.id);
  const loadedAt = Object.fromEntries(Object.entries(s.tasks).map(([id, list]) => [id, list.loadedAt]));
  await Promise.all(staleLists(hosts, loadedAt, Date.now(), maxAgeMs).map(id => listTasks(id).catch(() => undefined)));
}

/** Every LIST_ACTIVE_MS tick: lists refresh at that pace while a task runs, else every LIST_IDLE_MS. */
function pollLists() {
  const running = Object.values(state().live).some(l => l.status === 'running' || l.status === 'waiting');
  void refreshLists(running ? LIST_ACTIVE_MS - 1000 : LIST_IDLE_MS - 1000);
}

// Back in the foreground: catch up on lists and subscriptions (a socket that stayed open
// gets no presence frame; one that closed reconnects and catches up on presence).
AppState.addEventListener('change', next => {
  if (next !== 'active' || !socket.open) return;
  batchUntil = Date.now() + BATCH_WINDOW_MS;
  void refreshLists(LIST_FRESH_MS);
  void subscribeAll();
  rediscoverAll();
});

/** Hosts that answered 'Unknown method.' (older desktops): not asked again this session. */
const noIcons = new Set<string>();
const iconsAsking = new Set<string>();

/** Fetches the icons of these projects that are new or a day old, in batches; failures wait for the next call. */
async function projectIcons(deviceId: string, projectIds: string[]): Promise<void> {
  await loadIcons();
  if (noIcons.has(deviceId)) return;
  const due = dueIcons(useIcons.getState().cache, deviceId, projectIds, Date.now()).filter(id => !iconsAsking.has(`${deviceId}/${id}`));
  if (!due.length) return;
  due.forEach(id => iconsAsking.add(`${deviceId}/${id}`));
  try {
    for (const batch of chunks(due)) {
      const reply = await call<{ icons?: unknown }>(deviceId, 'projects.icons', { projectIds: batch }, TIMEOUT_MS, true);
      useIcons.setState(s => ({ cache: mergeIcons(s.cache, deviceId, batch, reply?.icons, Date.now()) }));
    }
  } catch (error) {
    if ((error as Error).message === 'Unknown method.') noIcons.add(deviceId);
  } finally {
    due.forEach(id => iconsAsking.delete(`${deviceId}/${id}`));
    void saveIcons();
  }
}

async function listProviders(deviceId: string, force = false): Promise<Provider[]> {
  const providers = await call<Provider[]>(deviceId, 'providers.list', { force });
  patch(s => ({ providers: { ...s.providers, [deviceId]: providers } }));
  return providers;
}

async function listModels(deviceId: string, provider: string, force = false): Promise<ProviderModel[]> {
  const models = await call<ProviderModel[]>(deviceId, 'providers.models', { provider, force });
  patch(s => ({ models: { ...s.models, [`${deviceId}/${provider}`]: models } }));
  return models;
}

/** Starts a task on the host (repo OR projectId) and watches it; `note` says when a busy
 * checkout made the host use a worktree instead. Every send carries the draft's `startId` (one is
 * made when none is given), so the host runs it once; a reply lost to a timeout or a dropped
 * connection becomes task.startStatus polls (start-retry.ts) instead of a failure. */
async function startTask(deviceId: string, params: StartParams): Promise<{ sessionId: string; note?: string; sent?: false; error?: string }> {
  if (!params.repo === !params.projectId) throw new Error('Choose a repository or a project.');
  const startId = params.startId ?? uuid();
  const reply = await followStart({
    start: () => call<StartReply>(deviceId, 'task.start', { ...params, startId }, START_TIMEOUT_MS),
    status: () => call(deviceId, 'task.startStatus', { startId }),
    canPoll: () => supports(capabilitiesOf(deviceId), 'task.startStatus') !== false,
    sleep: ms => new Promise(resolve => setTimeout(resolve, ms)),
    now: Date.now,
    maxMs: START_TIMEOUT_MS,
  });
  const { sessionId } = reply;
  watch(deviceId, [sessionId]);
  patch(s => ({ live: { ...s.live, [taskKey(deviceId, sessionId)]: { ...idleLive(), status: 'running', activity: 'Starting' } } }));
  return { sessionId, note: startNote(reply), ...unsentFields(reply) };
}

/** Applies `edit` to one task's sent list; unchanged → same object, an empty list is dropped. */
function editSent(all: ConnectState['sent'], key: string, edit: (sent: Sent[]) => Sent[]): ConnectState['sent'] {
  const list = all[key];
  if (!list) return all;
  const next = edit(list);
  if (next === list) return all;
  const { [key]: _, ...rest } = all;
  return next.length ? { ...rest, [key]: next } : rest;
}

/** A prompt whose reply was lost: the host may have it. Shown as "Unconfirmed" until a reload finds it. */
export interface Unconfirmed { unconfirmed: true }

/** How an unconfirmed prompt goes out again: `outbox` (task.send only) lets a host that dedupes
 * by `sendId` get it back through the outbox; `again` is the bubble's "Send again". */
interface Resend { outbox?: { images: readonly SendImage[] }; again: () => Promise<unknown> }

/** An unconfirmed task.send handed back to the outbox under its `sendId` (src/store/local.ts). */
export interface Requeued { id: string; deviceId: string; sessionId: string; text: string; images: readonly SendImage[] }

/** Unconfirmed prompts (by taskKey) waiting for a reload that started after their lost reply. */
const awaiting = new Map<string, Set<string>>();
/** Each unconfirmed prompt's way out again, and how often it went back to the outbox (by sendId). */
const resends = new Map<string, Resend>();
const resent = new Map<string, number>();
let requeue: ((entry: Requeued) => void) | null = null;

/** local.ts registers how an unconfirmed send goes back to the outbox. */
const onRequeue = (handler: ((entry: Requeued) => void) | null) => { requeue = handler; };

function stopAwaiting(key: string, id: string) {
  const ids = awaiting.get(key);
  ids?.delete(id);
  if (ids && !ids.size) awaiting.delete(key);
}

/** Forgets a prompt's resend state (sent again, discarded, or its stored copy turned up). */
function forgetResend(key: string, id: string) {
  stopAwaiting(key, id);
  resends.delete(id);
  resent.delete(id);
}

/** After a reload that started after `id`'s lost reply: still no stored copy and the task idle
 * means the host never ran it (`unconfirmedVerdict`): back to the outbox, or "Not delivered". */
function decideUnconfirmed(deviceId: string, sessionId: string, id: string) {
  const key = taskKey(deviceId, sessionId);
  const s = state();
  const entry = s.sent[key]?.find(e => e.id === id);
  if (!entry?.unconfirmed) return forgetResend(key, id);
  const status = s.live[key]?.status ?? s.tasks[deviceId]?.tasks.find(t => t.sessionId === sessionId)?.status;
  const resend = resends.get(id);
  const verdict = unconfirmedVerdict(entry, { idle: !active(status), dedupes: dedupesSends(deviceId), resendable: !!(resend?.outbox && requeue), resent: resent.get(id) ?? 0 });
  if (verdict === 'keep') return; // still running: its end (or the next reload) decides
  stopAwaiting(key, id);
  if (verdict === 'resend' && resend?.outbox && requeue) {
    resent.set(id, (resent.get(id) ?? 0) + 1);
    patch(st => ({ sent: editSent(st.sent, key, list => withoutSent(list, id)) }));
    requeue({ id, deviceId, sessionId, text: entry.text, images: resend.outbox.images });
    return;
  }
  patch(st => ({ sent: editSent(st.sent, key, list => undeliver(list, id)) }));
}

/** Sign-out, demo: no prompt is waiting to be decided. */
function forgetResends() {
  awaiting.clear();
  resends.clear();
  resent.clear();
}

/** "Discard" on a "Not delivered" bubble. */
function discardSent(deviceId: string, sessionId: string, id: string) {
  const key = taskKey(deviceId, sessionId);
  forgetResend(key, id);
  patch(s => ({ sent: editSent(s.sent, key, list => withoutSent(list, id)) }));
}

/** "Send again" on a "Not delivered" bubble: the same call under the same `sendId` (a steer goes
 * as a message: its run is over). Rejects as the send does; the bubble then shows the outcome. */
async function sendAgain(deviceId: string, sessionId: string, id: string): Promise<void> {
  const key = taskKey(deviceId, sessionId);
  const entry = state().sent[key]?.find(e => e.id === id);
  if (!entry) return;
  const again = resends.get(id)?.again;
  forgetResend(key, id);
  patch(s => ({ sent: editSent(s.sent, key, list => withoutSent(list, id)) }));
  // A steer goes as a new message under a new id (see steerTask), never under the steer's.
  await (again ? again() : sendMessage(deviceId, sessionId, entry.text, entry.state === 'steering' ? uuid() : id));
  void loadMessages(deviceId, sessionId).catch(() => undefined);
}

/**
 * Shows `text` in the transcript at once while `send` runs: kept (as queued if the host queued it)
 * until the stored copy replaces it, dropped if the host refused it. `send` gets the prompt's
 * `sendId` (the bubble's id; `sendId` reuses one, as the outbox does). A lost reply (timed out or
 * the connection dropped, or an older host's "waited too long" `DROPPED`, which an earlier copy may
 * have beaten; a newer host's `NOT_RUN` means it never ran) is sent once more under the same id when the host dedupes by it; if that
 * is lost too (or the host can't dedupe) the bubble stays as "Unconfirmed", the thread reloads to
 * settle it, and this resolves `{ unconfirmed: true }` instead of failing, so nobody sends it twice.
 */
async function optimistic<T>(deviceId: string, sessionId: string, text: string, initial: Sent['state'], send: (sendId: string) => Promise<T>, queued?: (reply: T) => boolean, sendId: string = uuid(), images?: readonly string[], resend?: (sendId: string) => Resend): Promise<T | Unconfirmed> {
  const key = taskKey(deviceId, sessionId);
  const entry: Sent = { id: sendId, text, state: initial, after: lastId(state().messages[key]), ...(images?.length && { images: [...images] }) };
  patch(s => ({ sent: { ...s.sent, [key]: [...(s.sent[key] ?? []).filter(e => e.id !== sendId), entry] } }));
  prefetch.hold(`send:${entry.id}`);
  const edit = (change: (e: Sent) => Sent | null) =>
    patch(s => ({ sent: editSent(s.sent, key, list => list.flatMap(e => (e.id === entry.id ? change(e) ?? [] : [e]))) }));
  const sent = (reply: T) => {
    if (queued?.(reply)) edit(e => ({ ...e, state: 'queued' }));
    return reply;
  };
  try {
    return sent(await send(sendId));
  } catch (error) {
    if (!promptMaybeRan(error)) {
      edit(() => null);
      throw error;
    }
    if (dedupesSends(deviceId)) {
      try {
        return sent(await send(sendId));
      } catch (again) {
        // The host answers a repeat with the first reply, so a refusal now means it never ran.
        if (!promptMaybeRan(again) && again instanceof Error && again.message !== OFFLINE && again.message !== NOT_CONNECTED && again.message !== RATE) {
          edit(() => null);
          throw again;
        }
      }
    }
    patch(s => ({ sent: editSent(s.sent, key, list => unconfirm(list, entry.id)) }));
    // The reload below decides it (decideUnconfirmed); later ones retry if it fails.
    resends.set(entry.id, resend?.(entry.id) ?? { again: () => optimistic(deviceId, sessionId, text, initial, send, queued, entry.id, images) });
    awaiting.set(key, new Set([...(awaiting.get(key) ?? []), entry.id]));
    void loadMessages(deviceId, sessionId).catch(() => undefined);
    return { unconfirmed: true };
  } finally {
    prefetch.release(`send:${entry.id}`);
  }
}

/** The image's bytes from this phone, or null once the file is gone. */
async function readImage(uri: string): Promise<string | null> {
  const file = new File(uri);
  return file.exists ? file.base64() : null;
}

/** The host's refusal when an image a message names expired or was lost there (images.rs `claim`). */
const IMAGE_MISSING = 'An image for this message is missing';
const imageMissing = (error: unknown) => error instanceof Error && error.message.includes(IMAGE_MISSING);

/** Uploads a send's images once (image.put in chunks); a retry of the same send reuses the ids.
 * `forget` drops them, for when the computer no longer has them. */
function imageUploader(deviceId: string, images: readonly SendImage[]): { ids: () => Promise<string[]>; forget: () => void } {
  let ids: Promise<string[]> | undefined;
  const caps = capabilitiesOf(deviceId);
  const deps = {
    read: readImage, put: (chunk: ImageChunk) => hostCall<{ imageId?: unknown }>(deviceId, 'image.put', chunk), uploadId: uuid, lost: maybeRan,
    imageChunk: attachLimits(caps?.kind === 'hello' ? caps.limits : undefined).imageChunk,
  };
  return {
    ids: () => (ids ??= uploadImages(images, deps).catch(error => { ids = undefined; throw error; })),
    forget: () => { ids = undefined; },
  };
}

/** Sends a prompt (`sendId`: the outbox entry's id, so a resend is run once). `images` upload
 * first, inside the send, so the bubble shows at once and an offline upload leaves it unsent. A
 * computer that lost the uploaded images (expired, restarted) refuses without running the send,
 * so they go up once more under the same sendId before the send fails. */
function sendMessage(deviceId: string, sessionId: string, text: string, sendId?: string, images: readonly SendImage[] = []): Promise<{ queued: boolean; unconfirmed?: true }> {
  const upload = images.length ? imageUploader(deviceId, images) : null;
  const deliver = async (id: string) => {
    const imageIds = upload ? await upload.ids() : undefined;
    return call<{ queued: boolean }>(deviceId, 'task.send', { sessionId, text, sendId: id, ...(imageIds && { imageIds }) });
  };
  const send = async (id: string) => {
    try {
      return await deliver(id);
    } catch (error) {
      if (!upload || !imageMissing(error)) throw error;
      upload.forget();
      return deliver(id);
    }
  };
  const resend = (id: string): Resend => ({ outbox: { images }, again: () => sendMessage(deviceId, sessionId, text, id, images) });
  return optimistic(deviceId, sessionId, text, 'sending', send, reply => !!reply?.queued, sendId, images.map(i => i.uri), resend)
    .then(reply => ('unconfirmed' in reply ? { queued: false, unconfirmed: true as const } : reply));
}
/** Edits one task's live view (and the list's status with it); returns the view before. */
function editLive(deviceId: string, sessionId: string, edit: (live: Live) => Live): Live {
  const key = taskKey(deviceId, sessionId);
  const before = state().live[key] ?? idleLive();
  patch(s => {
    const live = { ...s.live, [key]: edit(s.live[key] ?? idleLive()) };
    return { live, tasks: withStatuses(s, deviceId, live) };
  });
  return before;
}

/** Shows "Stopping…" at once; a refused stop puts the activity back. */
const stopTask = (deviceId: string, sessionId: string) => attempt(() => {
  const before = editLive(deviceId, sessionId, stopping);
  return () => editLive(deviceId, sessionId, live => unstopping(live, before.activity));
}, () => call<object>(deviceId, 'task.stop', { sessionId }));
/** The host saves a steer when the agent accepts it, before it answers. */
async function steerTask(deviceId: string, sessionId: string, text: string, sendId?: string) {
  // Not delivered means the run it steered is over: "Send again" sends it as a message, under a
  // fresh sendId: the host keys sends and steers alike, so the steer's id would answer the
  // remembered steer reply instead of running the message.
  const resend = (): Resend => ({ again: () => sendMessage(deviceId, sessionId, text, uuid()) });
  const reply = await optimistic(deviceId, sessionId, text, 'steering', id => call<object>(deviceId, 'task.steer', { sessionId, text, sendId: id }), undefined, sendId, undefined, resend);
  void loadMessages(deviceId, sessionId).catch(() => undefined);
  return reply;
}
/** The list shows the new settings at once; a refused change puts back what it set. */
function configureTask(deviceId: string, params: ConfigureParams) {
  const { sessionId, ...change } = params;
  const editTasks = (edit: (tasks: TaskSummary[]) => TaskSummary[]) => patch(s => {
    const list = s.tasks[deviceId];
    return list ? { tasks: { ...s.tasks, [deviceId]: { ...list, tasks: edit(list.tasks) } } } : {};
  });
  return attempt(() => {
    const task = state().tasks[deviceId]?.tasks.find(t => t.sessionId === sessionId);
    editTasks(tasks => configured(tasks, sessionId, change));
    const before = task ? { provider: task.provider, model: task.model, effort: task.effort, mode: task.mode } : null;
    return () => { if (before) editTasks(tasks => unconfigured(tasks, sessionId, change, before)); };
  }, () => call<object>(deviceId, 'task.configure', params));
}

/** An answered request leaves the live view at once (the card collapses), as on the desktop; a
 * refused answer brings it back. */
function answered(deviceId: string, sessionId: string, requestId: string, kind: 'approval_cancelled' | 'input_cancelled', send: () => Promise<object>) {
  return attempt(() => {
    const before = state().live[taskKey(deviceId, sessionId)];
    const request = before && [...before.approvals, ...before.inputs].find(r => r.requestId === requestId);
    editLive(deviceId, sessionId, live => applyEvent(live, { sessionId, kind, text: '', requestId }));
    return () => { if (before && request) editLive(deviceId, sessionId, live => unanswered(live, request, before)); };
  }, async () => {
    await send();
    return {};
  });
}
const respondApproval = (deviceId: string, sessionId: string, requestId: string, approve: boolean) =>
  answered(deviceId, sessionId, requestId, 'approval_cancelled', () => call(deviceId, 'approval.respond', { sessionId, requestId, approve }));
const respondInput = (deviceId: string, sessionId: string, requestId: string, response: unknown) =>
  answered(deviceId, sessionId, requestId, 'input_cancelled', () => call(deviceId, 'input.respond', { sessionId, requestId, response }));

// ---- Pull requests, changes and bots (newer hosts) ----

/** A call to a method older desktops lack: their 'Unknown method.' becomes an update note, and the host is remembered as outdated. */
async function newer<T>(deviceId: string, method: Method, params: unknown, timeoutMs?: number, background = false): Promise<T> {
  try {
    return await call<T>(deviceId, method, params, timeoutMs, background);
  } catch (error) {
    if ((error as Error).message !== UNKNOWN_METHOD) throw error;
    patch(s => ({ outdated: { ...s.outdated, [deviceId]: true } }));
    throw new Error(outdated(state().devices.find(d => d.id === deviceId)?.name ?? 'that computer'));
  }
}

// ---- Capabilities (host.hello) and feature calls ----


/** Asks every online host not yet asked what it serves (presence, the device list, demo seeding). */
function discoverAll() {
  const s = state();
  // An offline computer may come back updated (or with another grant): ask it again then.
  for (const d of s.devices) if (!d.online) { helloed.delete(d.id); forgetCapabilities(d.id); }
  if (!s.demo && !presence) return; // the socket's presence frame asks again
  for (const d of s.devices) if (d.host && d.online && d.id !== s.deviceId && !helloed.has(d.id)) void discover(d.id);
}

async function discover(deviceId: string): Promise<void> {
  helloed.add(deviceId);
  try {
    const caps = parseHello(await call(deviceId, 'host.hello', {}, TIMEOUT_MS, true));
    if (caps) setCapabilities(deviceId, caps);
    else helloed.delete(deviceId);
  } catch (error) {
    if (isLegacyHelloError((error as Error).message)) setCapabilities(deviceId, legacyCapabilities());
    else helloed.delete(deviceId); // offline, timed out or pending approval: asked again on the next presence
  }
}

/** Hosts being asked host.hello again (foreground, stale refusal): one ask at a time per host. */
const rehello = new Set<string>();

/** Asks a host already known host.hello again: its grant or Full access switch may have changed while
 * the socket stayed open. The cached capabilities stay until the new answer replaces them. */
function rediscover(deviceId: string) {
  if (rehello.has(deviceId) || !helloed.has(deviceId)) return;
  rehello.add(deviceId);
  void discover(deviceId).finally(() => rehello.delete(deviceId));
}

/** Back in the foreground: every online host already asked is asked again (an open socket gets no presence frame). */
function rediscoverAll() {
  const s = state();
  for (const d of s.devices) if (d.host && d.online && d.id !== s.deviceId) rediscover(d.id);
}

const computerName = (deviceId: string) => state().devices.find(d => d.id === deviceId)?.name ?? 'that computer';

/** `automatic`: a refresh or poll the user did not ask for, which never cuts a reconnect backoff short. */
export interface HostCallOptions { timeoutMs?: number; background?: boolean; automatic?: boolean }

/**
 * A call to a host method that older hosts may lack: the helper every src/connect/api/*.ts uses.
 * A host known (host.hello) not to serve `method` fails at once, without a round trip, and a host
 * that answers 'Unknown method.' has `method` recorded as missing; both throw
 * `outdated(<computer>)` ("Update PandaCode on <computer> to use this."). Unlike `newer`, this never
 * marks the whole host outdated for pulls and bots. `background` calls take turns per host.
 */
export async function hostCall<T>(deviceId: string, method: Method, params: unknown = {}, options: HostCallOptions = {}): Promise<T> {
  if (supports(capabilitiesOf(deviceId), method) === false) throw new Error(outdated(computerName(deviceId)));
  try {
    return await call<T>(deviceId, method, params, options.timeoutMs, options.background, options.automatic);
  } catch (error) {
    const message = (error as Error).message;
    // A switch or grant refusal the cached host.hello didn't predict: the computer changed it; ask again.
    if (refusalMeansStale(capabilitiesOf(deviceId), method, message)) rediscover(deviceId);
    if (message !== UNKNOWN_METHOD) throw error;
    markMissing(deviceId, method);
    throw new Error(outdated(computerName(deviceId)));
  }
}

const pullOf = (reply: { pull?: unknown } | undefined) => (reply?.pull && typeof reply.pull === 'object' ? reply.pull as PullDetail : null);
const setPull = (key: string, pull: PullDetail | null) => patch(s => ({ pulls: { ...s.pulls, [key]: pull } }));
/** Per task: the newest pull fetch's generation and, while it runs, its promise (store/git.ts `planPull`). */
const pullFlights = new Map<string, { generation: number; run?: Promise<PullDetail | null> }>();

/** The task's linked pull request, else one its turns opened (task.pullDetect links it). Cached per task unless
 * `force`, which always fetches anew: only the newest fetch writes the cache, so one begun before a merge,
 * review or create can't overwrite what came after. */
function loadPull(deviceId: string, sessionId: string, force = false): Promise<PullDetail | null> {
  const key = taskKey(deviceId, sessionId);
  const flight = pullFlights.get(key);
  const plan = planPull(key in state().pulls, force, flight && { generation: flight.generation, running: !!flight.run });
  if (plan.kind === 'cached') return Promise.resolve(state().pulls[key]);
  if (state().outdated[deviceId]) return Promise.resolve(null);
  if (plan.kind === 'join' && flight?.run) return flight.run;
  const generation = plan.kind === 'fetch' ? plan.generation : (flight?.generation ?? 0) + 1;
  const run = (async () => {
    try {
      const pull = pullOf(await newer(deviceId, 'task.pull', { sessionId })) ?? pullOf(await newer(deviceId, 'task.pullDetect', { sessionId }));
      if (pullCurrent(generation, pullFlights.get(key))) setPull(key, pull);
      return pull;
    } finally {
      if (pullCurrent(generation, pullFlights.get(key))) pullFlights.set(key, { generation });
    }
  })();
  pullFlights.set(key, { generation, run });
  return run;
}

async function pullDiff(deviceId: string, sessionId: string, path: string): Promise<Diff> {
  const reply = await newer<{ patch?: string; truncated?: boolean }>(deviceId, 'task.pullDiff', { sessionId, path });
  return { text: typeof reply?.patch === 'string' ? reply.patch : '', truncated: !!reply?.truncated };
}
async function mergePull(deviceId: string, sessionId: string, method: MergeMethod): Promise<void> {
  await newer(deviceId, 'task.pullMerge', { sessionId, method }, MERGE_TIMEOUT_MS);
  // The merge happened: a failed refresh must not read as a failed merge.
  await loadPull(deviceId, sessionId, true).catch(() => {
    const key = taskKey(deviceId, sessionId);
    const held = state().pulls[key];
    if (held) setPull(key, { ...held, state: 'merged', mergedAt: new Date().toISOString() });
  });
}

async function taskChanges(deviceId: string, sessionId: string): Promise<Changes> {
  const reply = await newer<Partial<Changes>>(deviceId, 'task.changes', { sessionId });
  return { branch: reply?.branch ?? '', ahead: reply?.ahead ?? 0, behind: reply?.behind ?? 0, files: Array.isArray(reply?.files) ? reply.files : [] };
}
async function taskDiff(deviceId: string, sessionId: string, path?: string, staged = false): Promise<Diff> {
  const reply = await newer<{ diff?: string; truncated?: boolean }>(deviceId, 'task.diff', { sessionId, ...(path ? { path } : {}), staged });
  return { text: typeof reply?.diff === 'string' ? reply.diff : '', truncated: !!reply?.truncated };
}

/** One host's bots; an older host has none (and isn't asked again). */
async function listBots(deviceId: string): Promise<Bot[]> {
  let bots: Bot[];
  try {
    const reply = await newer<{ bots?: Bot[] }>(deviceId, 'bots.list', {}, TIMEOUT_MS, true);
    bots = Array.isArray(reply?.bots) ? reply.bots.filter(b => typeof b?.id === 'string') : [];
  } catch (error) {
    if (!state().outdated[deviceId]) throw error;
    bots = [];
  }
  patch(s => ({ bots: { ...s.bots, [deviceId]: bots } }));
  return bots;
}

const editBot = (deviceId: string, botId: string, change: Partial<Bot>) =>
  patch(s => ({ bots: { ...s.bots, [deviceId]: (s.bots[deviceId] ?? []).map(b => (b.id === botId ? { ...b, ...change } : b)) } }));

/** The bot's desktop conversation (created on first use) → sessionId. */
async function botThread(deviceId: string, botId: string): Promise<string> {
  const known = state().bots[deviceId]?.find(b => b.id === botId)?.desktopSession;
  if (known) return known;
  const { sessionId } = await newer<{ sessionId: string }>(deviceId, 'bot.thread', { botId });
  editBot(deviceId, botId, { desktopSession: sessionId });
  void listTasks(deviceId).catch(() => undefined);
  return sessionId;
}

/** Sends through the bot (its brief and memories apply), shown at once in its conversation. */
const botMessage = (deviceId: string, botId: string, sessionId: string, text: string, sendId?: string) =>
  optimistic(deviceId, sessionId, text, 'sending', id => newer<{ sessionId: string }>(deviceId, 'bot.message', { botId, text, sendId: id }), undefined, sendId);

/** Shows paused/resumed at once; a refusal puts the bot back. */
async function pauseBot(deviceId: string, botId: string, paused: boolean): Promise<void> {
  await attempt(() => {
    const bot = state().bots[deviceId]?.find(b => b.id === botId);
    editBot(deviceId, botId, { paused, state: paused ? 'paused' : 'ready' });
    return () => { if (bot) patch(s => ({ bots: { ...s.bots, [deviceId]: unpaused(s.bots[deviceId] ?? [], botId, paused, bot) } })); };
  }, () => newer(deviceId, 'bot.pause', { botId, paused }));
  void listBots(deviceId).catch(() => undefined);
}

// ---- Teams (newer hosts) ----

/** Hosts without task.team, so one 'Unknown method.' doesn't mark pulls and bots outdated too. */
const teamless = new Set<string>();

/** The task's team (null: not an architect task), stored per task; 'outdated' on hosts without task.team. */
async function loadTeam(deviceId: string, sessionId: string): Promise<Team | null | 'outdated'> {
  const key = taskKey(deviceId, sessionId);
  if (teamless.has(deviceId)) {
    // This task may not have asked yet: without its entry the screen would wait for ever.
    if (state().teams[key] !== 'outdated') patch(s => ({ teams: { ...s.teams, [key]: 'outdated' } }));
    return 'outdated';
  }
  try {
    const team = decodeTeam(await call(deviceId, 'task.team', { sessionId }, TIMEOUT_MS, true));
    patch(s => ({ teams: { ...s.teams, [key]: team } }));
    return team;
  } catch (error) {
    if ((error as Error).message !== UNKNOWN_METHOD) throw error;
    teamless.add(deviceId);
    patch(s => ({ teams: { ...s.teams, [key]: 'outdated' } }));
    return 'outdated';
  }
}

/** Resumes a paused, failed or interrupted team. An older host only lacks this one method, so
 * unlike `newer` it does not mark the host outdated for pulls and bots. */
async function resumeTeam(deviceId: string, sessionId: string): Promise<void> {
  try {
    await call(deviceId, 'task.teamResume', { sessionId });
  } catch (error) {
    if ((error as Error).message !== UNKNOWN_METHOD) throw error;
    throw new Error(outdated(state().devices.find(d => d.id === deviceId)?.name ?? 'that computer'));
  }
  await loadTeam(deviceId, sessionId).catch(() => undefined);
}

/** Council: both methods answer the same snapshot `task.team` does, so the card updates from one
 * reply instead of a second round trip. `council: null` turns it off. */
async function setCouncil(deviceId: string, sessionId: string, council: CouncilConfig | null): Promise<Team | null | 'outdated'> {
  const reply = await call(deviceId, 'team.setCouncil', { sessionId, council }, TIMEOUT_MS);
  return storeCouncil(deviceId, sessionId, reply);
}

/** Accept and finish: this cycle's scores stand, and Council stays on. */
async function councilAccept(deviceId: string, sessionId: string): Promise<Team | null | 'outdated'> {
  const reply = await call(deviceId, 'team.councilAccept', { sessionId }, TIMEOUT_MS);
  return storeCouncil(deviceId, sessionId, reply);
}

/** Keeps the Card's snapshot from a Council call, and returns what was stored (the caller re-renders
 * from the store, so nothing here has to be kept twice). */
function storeCouncil(deviceId: string, sessionId: string, reply: unknown): Team | null | 'outdated' {
  const key = taskKey(deviceId, sessionId);
  const team = decodeTeam(reply);
  if (team) patch(s => ({ teams: { ...s.teams, [key]: team } }));
  return team;
}

const workerFetch = (deviceId: string, sessionId: string, workerId: string): Fetch => params =>
  call<MessagePage>(deviceId, 'task.workerMessages', { sessionId, workerId, ...params });

/** A team worker's transcript, oldest first: its newest page, or everything after `afterId`. */
const workerMessages = (deviceId: string, sessionId: string, workerId: string, afterId = 0): Promise<WorkerPage> =>
  afterId ? workerNewer(workerFetch(deviceId, sessionId, workerId), afterId, MAX_PAGES) : workerNewest(workerFetch(deviceId, sessionId, workerId), MAX_PAGES);

/** The page of a worker's transcript before `beforeId`. */
const olderWorkerMessages = (deviceId: string, sessionId: string, workerId: string, beforeId: number): Promise<WorkerPage> =>
  workerOlder(workerFetch(deviceId, sessionId, workerId), beforeId);

// ---- Attachments ----

const attachmentDeps: AttachmentDeps = {
  call: (deviceId, method, params) => call(deviceId, method, params, TIMEOUT_MS, true),
  // Below the thread's own message calls: wait for whatever is queued for it now.
  after: (deviceId, sessionId) => (queues.get(taskKey(deviceId, sessionId)) ?? Promise.resolve()).catch(() => undefined),
  // Above prefetch: it holds while any download waits.
  hold: () => prefetch.hold('attachments'),
  release: () => prefetch.release('attachments'),
  demo: id => (state().demo ? import('../demo-images.ts').then(m => m.demoImage(id)) : undefined),
};

/** A message attachment or workspace image as a file:// URI (see ./attachments.ts). */
const attachment = (deviceId: string, sessionId: string, source: Source, variant: Variant) =>
  fetchAttachment(attachmentDeps, deviceId, sessionId, source, variant);

/** The relay socket's connection quality (ui/ConnectionQuality.tsx). */
const connectionQuality = (): ConnectionQuality => socket.quality;
const subscribeQuality = (listener: QualityListener) => socket.subscribeQuality(listener);

export const connect = {
  init, signInStart, signInFinish, signInCancel, signOut,
  enterDemo, leaveDemo, deleteAccount,
  refreshDevices, revokeDevice,
  watch, unwatch, loadMessages, loadOlder, peek,
  listTasks, refreshLists, listProviders, listModels, startTask, projectIcons,
  sendMessage, stopTask, steerTask, configureTask, respondApproval, respondInput,
  loadPull, pullDiff, mergePull, taskChanges, taskDiff, listBots, botThread, botMessage, pauseBot,
  loadTeam, resumeTeam, setCouncil, councilAccept, workerMessages, olderWorkerMessages,
  attachment,
  dedupesSends, connectionQuality, subscribeQuality,
  sendAgain, discardSent, onRequeue,
};
