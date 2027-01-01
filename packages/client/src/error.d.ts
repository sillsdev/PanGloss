import type { ErrorBody } from "./service-types.js";
import type { PanGlossErrorCode } from "./types.js";

export interface PanGlossErrorInit {
  hint?: string | undefined;
  details?: Record<string, unknown> | undefined;
  cause?: unknown;
}

/**
 * Error thrown by `PanGlossClient.call()` for wire `"type": "error"` responses
 * and by transports for local lifecycle, framing, or timeout failures.
 */
export declare class PanGlossError extends Error {
  readonly code: PanGlossErrorCode;
  readonly hint?: string | undefined;
  readonly details?: Record<string, unknown> | undefined;
  constructor(code: PanGlossErrorCode, message: string, init?: PanGlossErrorInit);
  static fromBody(body: ErrorBody): PanGlossError;
}
