#!/usr/bin/env python3
"""Minimal ctypes smoke: a host adds a stem and an accepted word through PanGloss's service calls."""

import ctypes
import json
import pathlib
import sys


class Buffer(ctypes.Structure):
    _fields_ = [("data", ctypes.POINTER(ctypes.c_uint8)), ("len", ctypes.c_size_t), ("cap", ctypes.c_size_t)]


class Error(ctypes.Structure):
    _fields_ = [("code", ctypes.c_int32), ("_pad", ctypes.c_int32), ("message", Buffer)]


def require(condition: bool, message: str) -> None:
    if not condition:
        raise RuntimeError(message)


def main() -> None:
    if len(sys.argv) != 3:
        raise SystemExit("usage: python_ctypes_smoke.py LIBRARY GRAMMAR_XML")
    lib = ctypes.CDLL(str(pathlib.Path(sys.argv[1]).resolve()))
    grammar = pathlib.Path(sys.argv[2]).read_bytes()
    handle = ctypes.c_void_p()
    error = Error()

    lib.hc_grammar_load.argtypes = [ctypes.POINTER(ctypes.c_uint8), ctypes.c_size_t, ctypes.POINTER(ctypes.c_void_p), ctypes.POINTER(Error)]
    lib.hc_grammar_load.restype = ctypes.c_int32
    lib.hc_grammar_free.argtypes = [ctypes.c_void_p]
    lib.hc_buf_free.argtypes = [ctypes.POINTER(Buffer)]
    source = (ctypes.c_uint8 * len(grammar)).from_buffer_copy(grammar)
    code = lib.hc_grammar_load(source, len(grammar), ctypes.byref(handle), ctypes.byref(error))
    if code != 0:
        message = ctypes.string_at(error.message.data, error.message.len).decode() if error.message.data else ""
        if error.message.data:
            lib.hc_buf_free(ctypes.byref(error.message))
        raise RuntimeError(f"grammar load failed ({code}): {message}")
    if error.message.data:
        lib.hc_buf_free(ctypes.byref(error.message))

    lib.hc_service_open.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.POINTER(ctypes.c_void_p), ctypes.c_void_p, ctypes.POINTER(Error)]
    lib.hc_service_open.restype = ctypes.c_int32
    lib.hc_service_call.argtypes = [ctypes.c_void_p, ctypes.POINTER(ctypes.c_uint8), ctypes.c_size_t, ctypes.POINTER(Buffer)]
    lib.hc_service_call.restype = ctypes.c_int32
    lib.hc_service_free.argtypes = [ctypes.c_void_p]

    service = ctypes.c_void_p()

    def call(op: str, **members: object) -> dict:
        encoded = json.dumps({"id": op, "op": op, **members}).encode()
        data = (ctypes.c_uint8 * len(encoded)).from_buffer_copy(encoded)
        out = Buffer()
        status = lib.hc_service_call(service, data, len(encoded), ctypes.byref(out))
        if status != 0 or not out.data:
            raise RuntimeError(f"{op} transport failure: {status}")
        try:
            response = json.loads(ctypes.string_at(out.data, out.len))
        finally:
            lib.hc_buf_free(ctypes.byref(out))
        require(response["type"] == "result", f"{op} refused: {response}")
        return response

    def status_of(word: str) -> str:
        return call("check", checks=[{"word": word}])["results"][0]["status"]

    def document(signatures: list, entries: list) -> dict:
        return {"schemaVersion": 2, "grammarName": "LexiconToy", "sourceGrammarFingerprint": "sha256_any",
                "glossLanguage": "en", "signatures": signatures, "entries": entries}

    try:
        require(lib.hc_service_open(handle, None, 0, ctypes.byref(service), None, ctypes.byref(error)) == 0, "service open failed")
        stem_class = call("inventory")["stemClasses"][0]
        stem_class.pop("info")
        stem_class.pop("properNoun", None)
        entry = {"id": "pgl_BwcHBwcHBwcHBwcHBwcHBw", "stem": "nupa", "gloss": "host smoke", "signatures": [stem_class["id"]],
                 "dateCreated": "2026-01-01 00:00:00.000", "dateModified": "2026-01-01 00:00:00.000",
                 "authority": "supplied", "state": "active"}
        require(status_of("nupasi") != "accepted", "the stem is accepted before it is added")
        added = call("lexicon", document=document([stem_class], [entry]))
        require(added["changed"] is True and added["inactive"] == [], f"the stem was not added: {added}")
        require(status_of("nupasi") == "accepted", "inflected added stem not found")
        require(status_of("kitabu") != "accepted", "the word is accepted before it is listed")
        call("wordLists", document='format = "pangloss-word-lists/v2"\nlanguage = "en"\naccepted = ["kitabu"]\nignored = []\n')
        require(status_of("kitabu") == "accepted", "accepted word not honoured")
        call("lexicon", document=document([], []))
        require(status_of("nupasi") != "accepted", "removed stem is still accepted")
    finally:
        lib.hc_service_free(service)
        lib.hc_grammar_free(handle)


if __name__ == "__main__":
    main()
