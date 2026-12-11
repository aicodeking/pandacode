import { MAX_NAME_CHARS, MAX_PLATFORM_CHARS } from "./limits.ts";

export interface DeviceInput {
  id: string;
  name: string;
  platform: string;
  publicKey: string;
}

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/**
 * Characters a device name or platform may not hold: C0 and C1 controls (U+0000-U+001F, U+007F-U+009F) and the
 * bidi/format controls that can reorder or hide text where it is shown (U+061C ALM, U+200E LRM, U+200F RLM,
 * U+202A-U+202E embeddings and overrides, U+2066-U+2069 isolates). An approval page or an admin listing that
 * shows "evil\u202Eyppah" must not read as another device's name.
 */
const CONTROL = /[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]/;
const CONTROL_ALL = new RegExp(CONTROL.source, "g");

/** Whether `s` holds a character `parseDevice` refuses in a name or platform. */
export const hasUnsafeText = (s: string): boolean => CONTROL.test(s);

/**
 * `s` for a terminal or log line: every character `parseDevice` refuses becomes a visible `\u{XXXX}`, so a
 * record stored before this check (or any other untrusted text) cannot reorder or hide what is printed.
 */
export const displayText = (s: unknown): string =>
  String(s ?? "").replace(CONTROL_ALL, (c) => `\\u{${(c.codePointAt(0) ?? 0).toString(16).toUpperCase().padStart(4, "0")}}`);

export const isUuid = (v: unknown): v is string => typeof v === "string" && UUID.test(v);

/** Standard base64 that decodes to exactly 32 bytes (canonical form). */
export function isPublicKey(v: unknown): v is string {
  if (typeof v !== "string" || v.length !== 44) return false;
  try {
    return btoa(atob(v)) === v && atob(v).length === 32;
  } catch {
    return false;
  }
}

const text = (v: unknown, max: number): v is string =>
  typeof v === "string" && v.trim().length > 0 && [...v].length <= max && !CONTROL.test(v);

export function parseDevice(v: unknown): DeviceInput | string {
  if (typeof v !== "object" || v === null) return "device is required";
  const d = v as Record<string, unknown>;
  if (!isUuid(d.id)) return "device id must be a UUID";
  if (!text(d.name, MAX_NAME_CHARS)) return `device name must be 1-${MAX_NAME_CHARS} characters`;
  if (!text(d.platform, MAX_PLATFORM_CHARS)) return `platform must be 1-${MAX_PLATFORM_CHARS} characters`;
  if (!isPublicKey(d.publicKey)) return "publicKey must be a base64 32-byte key";
  return { id: d.id.toLowerCase(), name: d.name.trim(), platform: d.platform.trim(), publicKey: d.publicKey };
}
