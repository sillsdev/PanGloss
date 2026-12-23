#include "pangloss.h"
#include <type_traits>

static_assert(std::is_standard_layout<HcResultBuf>::value, "result buffer must be C layout");
static_assert(std::is_standard_layout<HcError>::value, "error must be C layout");

extern "C" void pangloss_header_cpp_smoke() {
    auto load = &hc_grammar_load;
    auto open = &hc_service_open;
    auto call = &hc_service_call;
    auto release = &hc_service_free;
    auto json = &hc_analyze_word_json;
    auto generate_json = &hc_generate_words_json;
    auto guide = &hc_classification_guide_answer_json;
    (void)load; (void)open; (void)call; (void)release;
    (void)json; (void)generate_json; (void)guide;
}

int main() {
    pangloss_header_cpp_smoke();
    return 0;
}
