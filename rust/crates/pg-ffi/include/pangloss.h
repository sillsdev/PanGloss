#ifndef PANGLOSS_H
#define PANGLOSS_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef void *HcGrammarHandle;
typedef void *HcClassificationGuideHandle;
typedef struct { uint8_t *data; size_t len; size_t cap; } HcResultBuf;
typedef struct { int32_t code; int32_t _pad; HcResultBuf message; } HcError;

enum {
    HC_OK = 0,
    HC_ERR_UTF8 = 1,
    HC_ERR_GRAMMAR_LOAD = 2,
    HC_ERR_NULL_ARG = 3,
    HC_ERR_PANIC = 4,
    HC_ERR_INVALID_ARG = 5
};

int32_t hc_abi_version(void); /* 6: hc_service_open takes a sources JSON object (spelling marks).
                                  5: the binary parse ABI is gone; hc_service_* replaces it.
                                  4: per-word cap is a work cap. 3: guesser opt-in pair (removed in 5). */
int32_t hc_grammar_load(const uint8_t *xml_utf8, size_t len, HcGrammarHandle *out, HcError *error);
void hc_grammar_free(HcGrammarHandle handle);
void hc_buf_free(HcResultBuf *buf);

/* The one way to parse. A service shares the session of the grammar it was opened on, so the grammar
 * may be freed before the service; do not free a service while a call on it is in flight. Calls from many threads on one service are fine.
 * To stop a call, send {"op":"cancel","target":<its id>} from another thread; it is answered at once and the target returns stopReason "cancelled".
 * hc_service_open takes one UTF-8 JSON object of sources, {"spellingMarks":[<pangloss-spelling-marks/v1 document>, ...]}
 * (NULL or length 0 means none; a malformed source, or marks for a language no spelling source holds, fails the open with HC_ERR_INVALID_ARG).
 * The marks belong to the service, so services opened on one grammar may hold different marks; they are no part of grammarId or configHash.
 * hc_service_open writes the UTF-8 `ready` JSON record to `ready` (free it with hc_buf_free; may be NULL);
 * read `capabilities` and `schemaVersion` from it (this library offers no `screen` op, and its `suggest` and `classify` answer without a screen). hc_service_call takes one request JSON object (the same
 * object `pangloss serve` reads per line, see docs/formats/serve-protocol.md) and writes one response JSON
 * object to `out`. A refusal or failure of the request is a response ("type":"error") returned with HC_OK; a
 * nonzero code means the call itself was unusable (HC_ERR_NULL_ARG, HC_ERR_UTF8, HC_ERR_PANIC) and `out` is empty. */
typedef void *HcServiceHandle;
int32_t hc_service_open(HcGrammarHandle grammar, const uint8_t *sources_json, size_t sources_len, HcServiceHandle *out, HcResultBuf *ready, HcError *error);
int32_t hc_service_call(HcServiceHandle service, const uint8_t *request_json, size_t len, HcResultBuf *out);
void hc_service_free(HcServiceHandle service);

/* All request strings are length-delimited UTF-8 and need not be NUL-terminated. JSON calls
 * return a PanGloss-owned UTF-8 envelope: {"ok":true,"value":...} or
 * {"ok":false,"error":{"code":...,"message":...,"details":...}}. Free every nonempty
 * output with hc_buf_free. Empty output is reserved for a transport error. */
#define HC_GRAMMAR_JSON_FN(name) int32_t name(HcGrammarHandle, const uint8_t *, size_t, HcResultBuf *)
HC_GRAMMAR_JSON_FN(hc_lexicon_catalog_json);
HC_GRAMMAR_JSON_FN(hc_lexicon_add_json);
HC_GRAMMAR_JSON_FN(hc_lexicon_get_json);
HC_GRAMMAR_JSON_FN(hc_lexicon_list_json);
HC_GRAMMAR_JSON_FN(hc_lexicon_search_json);
HC_GRAMMAR_JSON_FN(hc_lexicon_update_json);
HC_GRAMMAR_JSON_FN(hc_lexicon_remove_json);
HC_GRAMMAR_JSON_FN(hc_lexicon_clear_json);
HC_GRAMMAR_JSON_FN(hc_lexicon_set_gloss_language_json);
HC_GRAMMAR_JSON_FN(hc_lexicon_set_authority_json);
/* import_json refuses a document with an unknown key at any depth and leaves the lexicon unchanged. */
HC_GRAMMAR_JSON_FN(hc_lexicon_import_json);
HC_GRAMMAR_JSON_FN(hc_lexicon_export_json);
HC_GRAMMAR_JSON_FN(hc_classification_matrix_json);
HC_GRAMMAR_JSON_FN(hc_analyze_word_json);
/* Request: {"revision": <analyze revision>, "analysis": <complete structured analysis>}.
 * Value retains revision/analysis plus words and completion="notAssessed". The existing
 * synthesis owner does not publish completion; guessed generation is unsupported. */
HC_GRAMMAR_JSON_FN(hc_generate_words_json);
#undef HC_GRAMMAR_JSON_FN

int32_t hc_classification_guide_new_json(const uint8_t *, size_t, HcClassificationGuideHandle *, HcResultBuf *);
#define HC_GUID_JSON_FN(name) int32_t name(HcClassificationGuideHandle, const uint8_t *, size_t, HcResultBuf *)
HC_GUID_JSON_FN(hc_classification_guide_answer_json);
HC_GUID_JSON_FN(hc_classification_guide_undo_json);
HC_GUID_JSON_FN(hc_classification_guide_remaining_json);
HC_GUID_JSON_FN(hc_classification_guide_next_json);
HC_GUID_JSON_FN(hc_classification_guide_useful_json);
HC_GUID_JSON_FN(hc_classification_guide_selection_json);
#undef HC_GUID_JSON_FN
void hc_classification_guide_free(HcClassificationGuideHandle);

#ifdef __cplusplus
}
#endif
#endif
