import { CODE_FAILURE_WINDOW_MS, MAX_CODE_FAILURES, MAX_LIMITER_KEYS, type RateLimits, SUBNET_48_FACTOR } from "./config.ts";

/** Fixed-window counters, one per key. Memory is bounded: past MAX_LIMITER_KEYS live keys, new keys are refused. */
export interface Limiter {
  /** True when the call is allowed (and counted). */
  hit(key: string): boolean;
}

export function createLimiter(limit: number, windowMs: number, now: () => number, maxKeys = MAX_LIMITER_KEYS): Limiter {
  let windows = new Map<string, { count: number; resetAt: number }>();
  const prune = (t: number) => {
    windows = new Map([...windows].filter(([, w]) => w.resetAt > t));
  };
  return {
    hit(key) {
      const t = now();
      const current = windows.get(key);
      if (!current || current.resetAt <= t) {
        if (!current && windows.size >= maxKeys) prune(t);
        if (!current && windows.size >= maxKeys) return false;
        windows.set(key, { count: 1, resetAt: t + windowMs });
        return limit >= 1;
      }
      if (current.count >= limit) return false;
      windows.set(key, { count: current.count + 1, resetAt: current.resetAt });
      return true;
    },
  };
}

/**
 * The /48 an IPv6 client key (`<listener>:<a>:<b>:<c>:<d>::/64`, http.ts `clientKey`) belongs to, or null
 * for anything else (IPv4, a placeholder peer).
 */
export function subnet48Key(key: string): string | null {
  const m = /^([a-z-]+):([0-9a-f]{1,4}:[0-9a-f]{1,4}:[0-9a-f]{1,4}):[0-9a-f]{1,4}::\/64$/.exec(key);
  return m ? `${m[1]}:${m[2]}::/48` : null;
}

/**
 * The network a client key belongs to, for the pending-request caps: an IPv6 /64 key's /48, an IPv4 key's
 * /24 (`<listener>:a.b.c.0/24`), anything else (a placeholder peer such as the tunnel) the key itself.
 */
export function subnetKey(key: string): string {
  const v4 = /^([a-z-]+):(\d{1,3}\.\d{1,3}\.\d{1,3})\.\d{1,3}$/.exec(key);
  return v4 ? `${v4[1]}:${v4[2]}.0/24` : subnet48Key(key) ?? key;
}

/**
 * Checked in order, each spending only when the ones before allowed the call: per /48 (IPv6 only), per
 * client key, then global. One site usually holds a whole /48, i.e. 65,536 /64 keys: the /48 budget
 * (SUBNET_48_FACTOR times the per-key one) bounds how many fresh keys it can add to the table in a window,
 * so it can neither fill the bounded key table nor drain the global budget alone.
 */
export function createIpLimiter(spec: { perIp: number; global: number; windowMs: number }, now: () => number): (ip: string) => boolean {
  const perSubnet = createLimiter(spec.perIp * SUBNET_48_FACTOR, spec.windowMs, now);
  const perIp = createLimiter(spec.perIp, spec.windowMs, now);
  const global = createLimiter(spec.global, spec.windowMs, now);
  return (ip) => {
    const subnet = subnet48Key(ip);
    return (subnet === null || perSubnet.hit(subnet)) && perIp.hit(ip) && global.hit("all");
  };
}

/** Wrong-answer counting per key (e.g. per client address): after `max` failures in one window the key is blocked. */
export interface FailureCounter {
  blocked(key: string): boolean;
  /** Records one failure; true when that made the key blocked. */
  fail(key: string): boolean;
}

export function createFailureCounter(max: number, windowMs: number, now: () => number, maxKeys = MAX_LIMITER_KEYS): FailureCounter {
  let windows = new Map<string, { count: number; resetAt: number }>();
  const live = (key: string, t: number) => {
    const w = windows.get(key);
    return w && w.resetAt > t ? w : undefined;
  };
  return {
    blocked(key) {
      return (live(key, now())?.count ?? 0) >= max;
    },
    fail(key) {
      const t = now();
      const current = live(key, t);
      if (!current && windows.size >= maxKeys) windows = new Map([...windows].filter(([, w]) => w.resetAt > t));
      // Memory bound reached with every entry live: count the failure as blocking rather than forget it.
      if (!current && windows.size >= maxKeys) return true;
      const count = (current?.count ?? 0) + 1;
      windows = new Map(windows).set(key, { count, resetAt: current?.resetAt ?? t + windowMs });
      return count >= max;
    },
  };
}

/**
 * One set of client budgets: auth and poll limiters (per client key, then global) and the wrong-code
 * counter. The relay keeps one set per listener (and one for connect-secret tunnel traffic), each with
 * its own global bucket and its own key tables, so a flood on one listener never spends another's.
 */
export interface ClientBudgets {
  readonly auth: (key: string) => boolean;
  readonly poll: (key: string) => boolean;
  readonly codeFailures: FailureCounter;
}

export const createClientBudgets = (limits: RateLimits, now: () => number): ClientBudgets => ({
  auth: createIpLimiter(limits.auth, now),
  poll: createIpLimiter(limits.poll, now),
  codeFailures: createFailureCounter(MAX_CODE_FAILURES, CODE_FAILURE_WINDOW_MS, now),
});
