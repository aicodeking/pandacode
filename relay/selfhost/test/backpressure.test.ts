import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { describe, test } from "node:test";
import WebSocket from "ws";
import { MAX_RECIPIENT_BUFFERED_BYTES } from "../config.ts";
import { createHub } from "../hub.ts";
import type { State, Store } from "../store.ts";
import { makeClock, makeDevice } from "./helpers.ts";

/**
 * Per-recipient backpressure (hub.ts `hasRoom`): a forwarded frame is never queued on a socket that already holds
 * MAX_RECIPIENT_BUFFERED_BYTES unsent; the sender gets `undeliverable` (reason "rate") with its ref instead.
 * A fake socket stands in for `ws` so `bufferedAmount` (what a non-reading peer grows) is set exactly.
 */

class FakeSocket extends EventEmitter {
  readyState: number = WebSocket.OPEN;
  bufferedAmount = 0;
  readonly sent: string[] = [];
  send(data: string) { this.sent.push(data); }
  close() { this.readyState = WebSocket.CLOSED; }
  frames() { return this.sent.filter((m) => m !== "pong").map((m) => JSON.parse(m)); }
  receive(frame: unknown) { this.emit("message", Buffer.from(JSON.stringify(frame)), false); }
}

function memoryStore(): Store {
  let state: State = { version: 1, relayId: "r", sessionSecret: "s", connectSecret: "c", devices: [], push: [] };
  return { path: ":memory:", get: () => state, update(fn) { state = fn(state); return state; } };
}

function setup() {
  const hub = createHub(memoryStore(), makeClock().now);
  const sender = makeDevice("Laptop");
  const reader = makeDevice("Phone", "ios");
  for (const d of [sender, reader]) assert.equal(hub.register(d).ok, true);
  const from = new FakeSocket();
  const to = new FakeSocket();
  hub.join(from as unknown as WebSocket, sender.id, null);
  hub.join(to as unknown as WebSocket, reader.id, null);
  return { from, to, reader };
}

const forwarded = (s: FakeSocket) => s.frames().filter((f) => f.from !== undefined);
const refusals = (s: FakeSocket) => s.frames().filter((f) => f.kind === "undeliverable");

describe("per-recipient backpressure", () => {
  test("a recipient with room gets the frame", () => {
    const { from, to, reader } = setup();
    from.receive({ to: reader.id, body: "hello", ref: "r1" });
    assert.equal(forwarded(to).length, 1);
    assert.deepEqual(refusals(from), []);
  });

  test("a recipient over the cap is skipped and the sender is told undeliverable/rate with its ref", () => {
    const { from, to, reader } = setup();
    to.bufferedAmount = MAX_RECIPIENT_BUFFERED_BYTES;
    from.receive({ to: reader.id, body: "x", ref: "r2" });
    assert.equal(forwarded(to).length, 0, "nothing more is queued on a socket at the cap");
    assert.deepEqual(refusals(from), [{ kind: "undeliverable", to: reader.id, ref: "r2", reason: "rate" }]);
  });

  test("the frame's own size counts toward the cap", () => {
    const { from, to, reader } = setup();
    const body = "y".repeat(1024);
    to.bufferedAmount = MAX_RECIPIENT_BUFFERED_BYTES - 512;
    from.receive({ to: reader.id, body, ref: "r3" });
    assert.equal(forwarded(to).length, 0);
    assert.equal(refusals(from).length, 1);
  });

  test("delivery resumes once the recipient drains", () => {
    const { from, to, reader } = setup();
    to.bufferedAmount = MAX_RECIPIENT_BUFFERED_BYTES + 1;
    from.receive({ to: reader.id, body: "a", ref: "r4" });
    to.bufferedAmount = 0;
    from.receive({ to: reader.id, body: "b", ref: "r5" });
    assert.deepEqual(forwarded(to).map((f) => f.body), ["b"]);
    assert.deepEqual(refusals(from).map((f) => f.ref), ["r4"]);
  });
});
