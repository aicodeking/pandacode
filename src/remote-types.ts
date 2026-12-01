/* Shapes of the PandaCode Connect commands and events (docs/remote-access.md). */
export interface RemoteStatus {
  configured: boolean; signedIn: boolean; account?: { login: string; avatarUrl?: string };
  device: { id: string; name: string; fingerprint: string }; hostEnabled: boolean; notifyEnabled: boolean; remoteFullAccess: boolean; connected: boolean;
  /** The relay in use: PandaCode Connect (GitHub) or a PandaOS server's own relay. Absent from older builds. */
  relay?: RemoteRelay;
  /** A Connect to PandaOS pairing is waiting for browser approval. */
  relayConnecting?: boolean;
}
/** `remote_status().relay` (docs/ipc.md, Connect to PandaOS). `address` is null for PandaCode Connect. */
export interface RemoteRelay { kind: 'connect' | 'pandaos'; name: string; via: 'https' | 'http' | 'ssh'; address: string | null }
/** `remote_relay_connect_start({ endpoint })`: an https address (a bare host means https), or an SSH tunnel. */
export type RemoteRelayEndpoint = { kind: 'url'; url: string } | { kind: 'ssh'; host: string; user: string; port: number };
/** The pairing `remote_relay_connect_start` began; the native side has already tried to open `url` (`opened`). */
export interface RemoteRelayStart { requestId: string; url: string; expiresIn: number; name: string; via: RemoteRelay['via']; opened: boolean }
export interface RemoteDevice { id: string; name: string; platform: string; fingerprint: string; host: boolean; online: boolean; lastSeen: number | string | null; current: boolean }
export interface RemoteSignIn { userCode: string; verificationUri: string; expiresIn: number }
export interface RemoteHost {
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  listen(name: string, callback: (event: any) => void): Promise<() => void>;
  notify(text: string): void;
  notifyError?(text: string): void;
  openUrl(url: string): Promise<void>;
  /** Chooses this computer under Run on (the computer menu of a new task); absent where the app cannot. */
  runOn?(deviceId: string, name: string): void;
  /** Opens the Connect to PandaOS dialog; absent where the app cannot. */
  connectPandaOs?(trigger?: HTMLElement | null): void;
}
/** A computer the Run on menu can show, including an offline last-seen row. */
export interface RemoteTarget { deviceId: string; name: string; platform: string; online: boolean; lastSeen: number | string | null }
/** `remote_repo_check`: how GitHub compares with this computer's checkout. `repo` is null without a GitHub remote. */
export interface RemoteRepoCheck { repo: string | null; branch: string; ahead: number; dirty: boolean; pushed: boolean }
