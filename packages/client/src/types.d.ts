export * from "./service-types.js";

import type { Answer1, ErrorCode, Ready, Request, Response } from "./service-types.js";

/** Every service op defined by the generated contract. */
export type ServiceOp = Request["op"];

/** The full wire request union member for one op. */
export type OpRequest<Op extends ServiceOp> = Extract<Request, { op: Op }>;

/** Caller-supplied parameters for one op (everything except `id` and `op`). */
export type OpParams<Op extends ServiceOp> = Omit<OpRequest<Op>, "id" | "op">;

/** Envelope metadata attached to every `Answer` response. */
export interface AnswerMeta {
  id: string;
  grammarId?: string | null;
  configHash?: string | null;
}

/** Narrowed answer payload for one op (without the outer `type` discriminator). */
export type OpAnswer<Op extends ServiceOp> = AnswerMeta & Extract<Answer1, { op: Op }>;

/** A `partial` frame for one op. */
export type OpPartial<Op extends ServiceOp> = OpAnswer<Op> & { type: "partial" };

/** A final `result` frame for one op. */
export type OpResult<Op extends ServiceOp> = OpAnswer<Op> & { type: "result" };

/** Priority hint for serial transports such as `serve`. */
export type RequestLane = "interactive" | "background";

export interface TransportSendOptions {
  /** Serial transports dispatch `interactive` ahead of queued `background`. */
  lane?: RequestLane | undefined;
  /** Aborts a queued request or cancels an in-flight request natively. */
  signal?: AbortSignal | undefined;
  /** Receives `type: "partial"` frames before the final `Response` settles. */
  onPartial?: ((frame: AnswerMeta & Answer1 & { type: "partial" }) => void) | undefined;
}

export interface PanGlossTransport {
  /** Parsed `ready` record once started; `undefined` before `start()`. */
  readonly ready: Ready | undefined;
  /** True while the backing process or WASM session is usable. */
  readonly alive: boolean;
  /** Opens/attaches the session and resolves with `ready`. */
  start(): Promise<Ready>;
  /**
   * Sends one request (already stamped with `id` and `op`) and resolves with its
   * final `Response` (`"result"`, `"error"`, or `"bye"`). Transport failures reject
   * with `PanGlossError`.
   */
  send(request: Request, opts?: TransportSendOptions): Promise<Response>;
  /** Closes cleanly (cancels/drains in-flight work where supported). Idempotent. */
  dispose(): Promise<void>;
}

/** Client-side transport and `serve` fatal error codes beyond the wire `ErrorCode` union. */
export type TransportErrorCode =
  | "already_started"
  | "not_started"
  | "spawn_failed"
  | "ready_timeout"
  | "request_timeout"
  | "schema_mismatch"
  | "usage"
  | "grammar_load_failed"
  | "exited"
  | "disposed"
  | "cancelled"
  | "bad_reply";

/** Closed union of wire and transport error codes carried by `PanGlossError`. */
export type PanGlossErrorCode = ErrorCode | TransportErrorCode;
