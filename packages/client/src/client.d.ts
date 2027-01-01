import type { Ready, Response } from "./service-types.js";
import type {
  OpAnswer,
  OpParams,
  OpPartial,
  PanGlossTransport,
  RequestLane,
  ServiceOp,
} from "./types.js";

export interface CallOptions<Op extends ServiceOp = ServiceOp> {
  lane?: RequestLane | undefined;
  signal?: AbortSignal | undefined;
  onPartial?: ((frame: OpPartial<Op>) => void) | undefined;
  /** Optional caller correlation id; defaults to monotonic `"1"`, `"2"`, ... */
  id?: string | undefined;
}

export declare class PanGlossClient {
  readonly transport: PanGlossTransport;
  constructor(transport: PanGlossTransport);

  get ready(): Ready | undefined;
  get alive(): boolean;
  start(): Promise<Ready>;
  supportsOp(op: string): boolean;

  /**
   * Sends a typed request and returns the narrowed `OpAnswer<Op>` payload.
   * Rejects with `PanGlossError` on `"type": "error"` frames or transport failures.
   */
  call<Op extends ServiceOp>(
    op: Op,
    ...args: {} extends OpParams<Op>
      ? [params?: OpParams<Op> | undefined, opts?: CallOptions<Op> | undefined]
      : [params: OpParams<Op>, opts?: CallOptions<Op> | undefined]
  ): Promise<OpAnswer<Op>>;

  /** Same call, returning the raw `Response` union without throwing on `"type": "error"`. */
  callRaw<Op extends ServiceOp>(
    op: Op,
    ...args: {} extends OpParams<Op>
      ? [params?: OpParams<Op> | undefined, opts?: CallOptions<Op> | undefined]
      : [params: OpParams<Op>, opts?: CallOptions<Op> | undefined]
  ): Promise<Response>;

  dispose(): Promise<void>;
}

export declare function createClient(transport: PanGlossTransport): PanGlossClient;
