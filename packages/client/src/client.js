import { PanGlossError } from "./error.js";

/**
 * Thin typed client wrapping any `PanGlossTransport` (`serve` or `pg-wasm`).
 */
export class PanGlossClient {
  #nextId = 1;

  /**
   * @param {import("./types.d.ts").PanGlossTransport} transport
   */
  constructor(transport) {
    this.transport = transport;
  }

  get ready() {
    return this.transport.ready;
  }

  get alive() {
    return this.transport.alive;
  }

  start() {
    return this.transport.start();
  }

  /**
   * Returns true if the started session advertises `op` in `ready.capabilities`.
   * @param {string} op
   * @returns {boolean}
   */
  supportsOp(op) {
    return Array.isArray(this.transport.ready?.capabilities) &&
      this.transport.ready.capabilities.includes(op);
  }

  /**
   * Sends a typed request and resolves with the narrowed `OpAnswer<Op>`.
   * Rejects with `PanGlossError` on `"type": "error"` frames or transport failures.
   * Protocol cancellations return normally with `stopReason: "cancelled"`.
   *
   * @template {import("./types.d.ts").ServiceOp} Op
   * @param {Op} op
   * @param {import("./types.d.ts").OpParams<Op>} [params]
   * @param {import("./client.d.ts").CallOptions<Op>} [opts]
   * @returns {Promise<import("./types.d.ts").OpAnswer<Op>>}
   */
  async call(op, params, opts) {
    const response = await this.callRaw(op, params, opts);
    if (response.type === "error") {
      throw PanGlossError.fromBody(response);
    }
    if (response.type === "bye") {
      throw new PanGlossError("bad_reply", `Unexpected "bye" response for op "${op}"`);
    }
    if (response.type !== "result") {
      throw new PanGlossError(
        "bad_reply",
        `Unexpected response type "${String(response.type)}" for op "${op}"`,
      );
    }
    if (response.op !== op) {
      throw new PanGlossError(
        "bad_reply",
        `Expected response op "${op}", got "${String(response.op)}"`,
      );
    }
    const { type: _type, ...answer } = response;
    return /** @type {import("./types.d.ts").OpAnswer<Op>} */ (answer);
  }

  /**
   * Sends a typed request and returns the raw `Response` union without throwing
   * on `"type": "error"` frames. Transport failures still reject with `PanGlossError`.
   *
   * @template {import("./types.d.ts").ServiceOp} Op
   * @param {Op} op
   * @param {import("./types.d.ts").OpParams<Op>} [params]
   * @param {import("./client.d.ts").CallOptions<Op>} [opts]
   * @returns {Promise<import("./service-types.d.ts").Response>}
   */
  callRaw(op, params, opts) {
    const id = opts?.id ?? String(this.#nextId++);
    const request = /** @type {import("./service-types.d.ts").Request} */ ({
      ...(params ?? {}),
      id,
      op,
    });
    /** @type {import("./types.d.ts").TransportSendOptions} */
    const sendOpts = {};
    if (opts?.lane !== undefined) {
      sendOpts.lane = opts.lane;
    }
    if (opts?.signal !== undefined) {
      sendOpts.signal = opts.signal;
    }
    if (opts?.onPartial !== undefined) {
      sendOpts.onPartial = /** @type {NonNullable<import("./types.d.ts").TransportSendOptions["onPartial"]>} */ (
        opts.onPartial
      );
    }
    return this.transport.send(request, sendOpts);
  }

  dispose() {
    return this.transport.dispose();
  }
}

/**
 * Convenience factory creating a `PanGlossClient` over `transport`.
 * @param {import("./types.d.ts").PanGlossTransport} transport
 * @returns {PanGlossClient}
 */
export function createClient(transport) {
  return new PanGlossClient(transport);
}
