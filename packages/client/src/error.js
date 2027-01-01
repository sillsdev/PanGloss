const BODY_RESERVED_KEYS = new Set(["type", "id", "code", "message", "hint"]);

/**
 * Error thrown by `PanGlossClient.call()` for wire `"type": "error"` responses
 * and by transports for local lifecycle, framing, or timeout failures.
 */
export class PanGlossError extends Error {
  /**
   * @param {import("./types.d.ts").PanGlossErrorCode} code
   * @param {string} message
   * @param {import("./error.d.ts").PanGlossErrorInit} [init]
   */
  constructor(code, message, init) {
    const hasCause = init !== undefined && "cause" in init && init.cause !== undefined;
    super(message, hasCause ? { cause: init.cause } : undefined);
    this.name = "PanGlossError";
    this.code = code;
    if (init?.hint !== undefined) {
      this.hint = init.hint;
    }
    if (init?.details !== undefined) {
      this.details = init.details;
    }
  }

  /**
   * Construct a `PanGlossError` from a wire `ErrorBody`, preserving extra fields
   * (`reason`, `supported`, `language`, `line`, `column`, etc.) in `details`.
   * @param {import("./service-types.d.ts").ErrorBody} body
   * @returns {PanGlossError}
   */
  static fromBody(body) {
    /** @type {Record<string, unknown>} */
    const details = {};
    let hasDetails = false;
    for (const [key, value] of Object.entries(body)) {
      if (!BODY_RESERVED_KEYS.has(key)) {
        details[key] = value;
        hasDetails = true;
      }
    }
    /** @type {import("./error.d.ts").PanGlossErrorInit} */
    const init = {};
    if (typeof body.hint === "string") {
      init.hint = body.hint;
    }
    if (hasDetails) {
      init.details = details;
    }
    return new PanGlossError(body.code, body.message, init);
  }
}
