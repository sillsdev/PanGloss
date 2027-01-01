import type { PanGlossTransport } from "./types.js";

/** Maximum UTF-8 byte length of one request line accepted by `pangloss serve` (1 MiB). */
export declare const MAX_REQUEST_LINE_BYTES: 1_048_576;

/** Default `pangloss.serve` contract schema version. */
export declare const DEFAULT_SCHEMA_VERSION: 4;

export interface ServeTransportOptions {
  /** Executable to spawn (e.g. `"pangloss"` or a full path). */
  command: string;
  /** Arguments passed to `command` (e.g. `["serve", "--grammar", ...]`). */
  args?: readonly string[] | undefined;
  /** Optional working directory for the child process. */
  cwd?: string | undefined;
  /** Optional environment variables for the child process. */
  env?: NodeJS.ProcessEnv | undefined;
  /** Timeout waiting for the initial `ready` frame (default `60_000` ms). */
  readyTimeoutMs?: number | undefined;
  /** Per-request timeout after dispatch (default `120_000` ms; `0` disables). */
  requestTimeoutMs?: number | undefined;
  /** Grace window after `shutdown` before sending `SIGKILL` (default `5_000` ms). */
  disposeGraceMs?: number | undefined;
  /** Expected `ready.schemaVersion` (default `4`). */
  expectedSchemaVersion?: number | undefined;
  /** Receives stderr lines and transport diagnostics. */
  onLog?: ((line: string) => void) | undefined;
}

/**
 * Spawns a `pangloss serve` subprocess over stdio JSONL as a `PanGlossTransport`.
 */
export declare function createServeTransport(opts: ServeTransportOptions): PanGlossTransport;
