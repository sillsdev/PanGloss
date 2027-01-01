import type { PanGlossTransport } from "./types.js";

/** Minimal structural match for `PanGlossSession` and `PanGlossGrammar`. */
export interface WasmSessionLike {
  ready(): string;
  call(requestJson: string, onPartial?: ((frameJson: string) => void) | null): string;
  callWithCancel?(
    requestJson: string,
    cancelView?: Int32Array | null,
    onPartial?: ((frameJson: string) => void) | null,
  ): string;
  free?(): void;
}

/** Minimal structural match for `PanGlossSessionBuilder` (`wasm-bindgen` consuming methods). */
export interface WasmSessionBuilderLike<S extends WasmSessionLike = WasmSessionLike> {
  addPack(bytes: Uint8Array, languageOverride?: string | null): WasmSessionBuilderLike<S>;
  addGrammarXml(xml: string, languageOverride?: string | null): WasmSessionBuilderLike<S>;
  addDictionary(
    language: string,
    aff: string,
    dic: string,
    pgdictJson: string,
    wordList?: string | null,
  ): WasmSessionBuilderLike<S>;
  withSources(sourcesJson: string): WasmSessionBuilderLike<S>;
  withTextPolicy(textPolicyToml: string): WasmSessionBuilderLike<S>;
  withoutWorkLimits(): WasmSessionBuilderLike<S>;
  withWordMemCapMib(mib: number): WasmSessionBuilderLike<S>;
  withDocumentStatsLimits(maxBytes: number, maxDocs: number): WasmSessionBuilderLike<S>;
  build(): S;
}

export interface WasmSessionModuleLike<S extends WasmSessionLike = WasmSessionLike> {
  PanGlossSessionBuilder: new () => WasmSessionBuilderLike<S>;
}

export interface WasmPackInput {
  bytes: Uint8Array;
  language?: string | null | undefined;
}

export interface WasmGrammarXmlInput {
  xml: string;
  language?: string | null | undefined;
}

export interface WasmDictionaryInput {
  language: string;
  aff: string;
  dic: string;
  pgdictJson: string;
  wordList?: string | null | undefined;
}

export interface WasmDocumentStatsLimitsInput {
  maxBytes: number;
  maxDocs: number;
}

export interface OpenWasmSessionInputs {
  packs?: ReadonlyArray<Uint8Array | WasmPackInput> | undefined;
  grammarsXml?: ReadonlyArray<string | WasmGrammarXmlInput> | undefined;
  dictionaries?: ReadonlyArray<WasmDictionaryInput> | undefined;
  sourcesJson?: string | undefined;
  textPolicyToml?: string | undefined;
  wordMemCapMib?: number | undefined;
  withoutWorkLimits?: boolean | undefined;
  documentStatsLimits?: WasmDocumentStatsLimitsInput | undefined;
}

export interface WasmTransportOptions {
  /** Expected `ready.schemaVersion` (default `4`). */
  expectedSchemaVersion?: number | undefined;
  /** Shared `Int32Array` view (or getter) polled by `session.callWithCancel`. */
  cancelView?: Int32Array | (() => Int32Array | null | undefined) | null | undefined;
  /** Receives diagnostic messages if an `onPartial` frame fails to parse or throws. */
  onLog?: ((message: string) => void) | undefined;
}

/**
 * Wraps a synchronous `pg-wasm` session behind the async `PanGlossTransport` contract.
 */
export declare function createWasmTransport(
  session: WasmSessionLike,
  opts?: WasmTransportOptions,
): PanGlossTransport;

/**
 * Opens a `PanGlossSession` via `mod.PanGlossSessionBuilder`.
 */
export declare function openWasmSession<S extends WasmSessionLike = WasmSessionLike>(
  mod: WasmSessionModuleLike<S>,
  inputs: OpenWasmSessionInputs,
): S;
