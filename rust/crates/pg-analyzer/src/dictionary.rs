//! Dictionary packs: Hunspell evidence behind a PanGloss interface; no Spellbook type escapes.

use crate::detect::NgramProfile;
use crate::rewrite::lowercase_for_locale;
use crate::script::{scripts_from_bcp47, LetterScripts, ScriptTally};
use crate::text::{CaseForm, CasePolicy, SuggestionMethod};
use spellbook::Dictionary;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use unicode_normalization::UnicodeNormalization;
use unicode_script::Script;

/// Who a Dictionary pack is: language, source, content hash, version and licence.
#[derive(Clone, Debug)]
pub struct DictionaryIdentity {
    pub language: String,
    pub source_id: String,
    pub source_sha256: String,
    pub version: String,
    pub licence: String,
}

/// A loaded Dictionary pack: Hunspell `.aff`/`.dic` data and an optional word list.
pub struct DictionaryPack {
    pub(crate) identity: DictionaryIdentity,
    hunspell: Dictionary,
    word_list: BTreeSet<String>,
    pub(crate) ngrams: NgramProfile,
    /// Counts the words' scripts; absent when the language tag names one.
    script_tally: Option<ScriptTally>,
    scripts: HashSet<Script>,
    pub(crate) max_edit_distance: usize,
}

#[derive(Clone, Copy)]
enum MatchKind {
    Hunspell,
    WordList,
}

/// What one pack says about one Wordform.
pub(crate) enum Verdict {
    Accepted,
    /// In the pack's word list; the Hunspell dictionary did not accept it.
    Listed,
    /// No acceptance, with any correction candidates and their methods.
    Rejected(Vec<(String, SuggestionMethod)>),
    /// Rejected, and the suggestion search was not run because the word is over the bound.
    SuggestionsCapped,
}

impl DictionaryPack {
    /// Parse Hunspell data; malformed data is refused, never loaded partially.
    pub fn new(identity: DictionaryIdentity, aff: &str, dic: &str) -> Result<Self, String> {
        if identity.language.is_empty()
            || identity.source_id.is_empty()
            || identity.source_sha256.is_empty()
            || identity.version.is_empty()
            || identity.licence.is_empty()
        {
            return Err(
                "a Dictionary pack needs a language, source, hash, version and licence".into(),
            );
        }
        let (aff_norm, dic_norm) = remap_numeric_flag_zero(aff, dic);
        let hunspell = Dictionary::new(&aff_norm, &dic_norm)
            .map_err(|e| format!("Dictionary pack {}: {e}", identity.source_id))?;
        let mut ngrams = NgramProfile::default();
        let declared: HashSet<Script> =
            scripts_from_bcp47(&identity.language).into_iter().collect();
        let mut script_tally = declared.is_empty().then(ScriptTally::default);
        let mut letters = LetterScripts::new();
        for stem in dic_stems(dic) {
            ngrams.add(&stem);
            if let Some(tally) = &mut script_tally {
                tally.add(&mut letters, &stem);
            }
        }
        let scripts = script_tally.as_ref().map_or(declared, ScriptTally::scripts);
        Ok(Self {
            identity,
            hunspell,
            word_list: BTreeSet::new(),
            ngrams,
            scripts,
            script_tally,
            max_edit_distance: 2,
        })
    }

    /// Set the maximum Unicode scalar edit distance for classifying a suggestion as a bounded edit (default 2).
    pub fn with_max_edit_distance(mut self, max_edit_distance: usize) -> Self {
        self.max_edit_distance = max_edit_distance;
        self
    }

    /// Add word-list membership evidence. A word missing from the list is never rejected for it.
    pub fn with_word_list<I, S>(mut self, words: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut letters = LetterScripts::new();
        for word in words {
            let word: String = word.into();
            self.ngrams.add(&word);
            if let Some(tally) = &mut self.script_tally {
                tally.add(&mut letters, &word);
            }
            self.word_list.insert(word);
        }
        if let Some(tally) = &self.script_tally {
            self.scripts = tally.scripts();
        }
        self
    }

    /// The most edits a suggestion may be from the word, from the manifest's `max_edit_distance` (default 2).
    pub fn max_edit_distance(&self) -> usize {
        self.max_edit_distance
    }

    /// Who the pack is.
    pub fn identity(&self) -> &DictionaryIdentity {
        &self.identity
    }

    /// Read-only character trigram profile built from `.dic` stems and word list (or a future optional `#223` profile).
    pub fn ngrams(&self) -> &NgramProfile {
        &self.ngrams
    }

    /// The script subtag the language tag names; else the scripts at least 1% of the `.dic` stems and word-list entries that have a letter use, empty when none has a letter.
    pub fn scripts(&self) -> &HashSet<Script> {
        &self.scripts
    }

    /// Whole percent of `word`'s trigrams held by this pack's profile; 0 for forms shorter than [`crate::MIN_NGRAM_CHARS`].
    pub fn ngram_coverage_percent(&self, word: &str) -> usize {
        self.ngrams.coverage_percent(word)
    }

    /// Whether the pack accepts `word` exactly as written: Hunspell accepts it, or the word list holds it (as written or lowercase).
    pub fn accepts(&self, word: &str) -> bool {
        self.match_exact(word).is_some()
    }

    /// Whether the pack accepts `word` under `case_policy` (trying NFC then NFD on each candidate form), returning the form that matched.
    pub fn accepts_with_policy(&self, word: &str, case_policy: CasePolicy) -> Option<CaseForm> {
        self.match_with_policy(word, case_policy)
            .map(|(form, _)| form)
    }

    fn lowercase(&self, word: &str) -> String {
        lowercase_for_locale(word, Some(&self.identity.language))
    }

    fn match_exact(&self, form: &str) -> Option<MatchKind> {
        if self.hunspell.check(form) {
            Some(MatchKind::Hunspell)
        } else if self.word_list.contains(form) || self.word_list.contains(&self.lowercase(form)) {
            Some(MatchKind::WordList)
        } else {
            None
        }
    }

    fn match_normalized(&self, form: &str) -> Option<MatchKind> {
        // Packs are not normalised; a published one is NFC nearly always, so the NFC form is asked first.
        let nfc: String = form.nfc().collect();
        if let Some(kind) = self.match_exact(&nfc) {
            return Some(kind);
        }
        let nfd: String = form.nfd().collect();
        if nfd != nfc {
            if let Some(kind) = self.match_exact(&nfd) {
                return Some(kind);
            }
        }
        if form != nfc && form != nfd {
            return self.match_exact(form);
        }
        None
    }

    fn match_with_policy(
        &self,
        word: &str,
        case_policy: CasePolicy,
    ) -> Option<(CaseForm, MatchKind)> {
        if let Some(kind) = self.match_normalized(word) {
            return Some((CaseForm::Written, kind));
        }
        if case_policy == CasePolicy::WrittenThenLower {
            let lower = self.lowercase(word);
            if lower != word {
                if let Some(kind) = self.match_normalized(&lower) {
                    return Some((CaseForm::Lowercase, kind));
                }
            }
        }
        None
    }

    /// Spellbook's corrections for a rejected `word`, best first, without how each was found (one search); `None` when it is over `max_chars`.
    pub fn suggest_words(&self, word: &str, max_chars: usize) -> Option<Vec<String>> {
        if word.chars().count() > max_chars {
            return None;
        }
        let mut found = Vec::new();
        self.hunspell.suggest(word, &mut found);
        found.retain(|s| s != word);
        Some(found)
    }

    /// Spellbook's corrections for a rejected `word`, best first, each with how it was found (a second search labels them); `None` when it is over `max_chars`.
    pub fn suggest(&self, word: &str, max_chars: usize) -> Option<Vec<(String, SuggestionMethod)>> {
        if word.chars().count() > max_chars {
            return None;
        }
        let mut found = Vec::new();
        self.hunspell.suggest(word, &mut found);
        found.retain(|s| s != word);
        if found.is_empty() {
            return Some(Vec::new());
        }
        let mut without_fallback = Vec::new();
        self.hunspell
            .suggester()
            .with_ngram_suggestions(false)
            .suggest(word, &mut without_fallback);
        Some(
            found
                .into_iter()
                .map(|candidate| {
                    let method = if !without_fallback.contains(&candidate) {
                        SuggestionMethod::NgramFallback
                    } else if edit_distance(word, &candidate) <= self.max_edit_distance {
                        SuggestionMethod::EditDistance
                    } else {
                        SuggestionMethod::HunspellRule
                    };
                    (candidate, method)
                })
                .collect(),
        )
    }

    /// `suggestions` is `Some(max_chars)` when corrections are wanted; a longer word is not searched.
    pub(crate) fn check_with_policy(
        &self,
        word: &str,
        case_policy: CasePolicy,
        suggestions: Option<usize>,
    ) -> Verdict {
        if let Some((_, kind)) = self.match_with_policy(word, case_policy) {
            return match kind {
                MatchKind::Hunspell => Verdict::Accepted,
                MatchKind::WordList => Verdict::Listed,
            };
        }
        let Some(max_chars) = suggestions else {
            return Verdict::Rejected(Vec::new());
        };
        let nfc: String = word.nfc().collect();
        match self.suggest(&nfc, max_chars) {
            None => Verdict::SuggestionsCapped,
            Some(found) => Verdict::Rejected(found),
        }
    }
}

// Spellbook 0.4.2 has no interior mutability and `check`/`suggest` take `&self`, so a pack is shared without a lock; a change breaks this build.
const _: fn() = || {
    fn shared<T: Send + Sync>() {}
    shared::<DictionaryPack>();
};

fn edit_distance(word: &str, candidate: &str) -> usize {
    let candidate: Vec<char> = candidate.chars().collect();
    let mut row: Vec<usize> = (0..=candidate.len()).collect();
    for (i, left) in word.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, &right) in candidate.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (diagonal + usize::from(left != right)).min(1 + above.min(row[j]));
            diagonal = above;
        }
    }
    row[candidate.len()]
}

/// Stems of a `.dic` body, tolerating a BOM, a missing count line and `\/` inside a stem.
fn dic_stems(dic: &str) -> Vec<String> {
    let dic = dic.strip_prefix('\u{feff}').unwrap_or(dic);
    let mut lines = dic.lines().peekable();
    if lines
        .peek()
        .is_some_and(|l| !l.trim().is_empty() && l.trim().bytes().all(|b| b.is_ascii_digit()))
    {
        lines.next();
    }
    lines
        .filter_map(|line| {
            let mut stem = String::new();
            let mut chars = line.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '\\' if chars.peek() == Some(&'/') => {
                        stem.push('/');
                        chars.next();
                    }
                    '/' | '\t' | ' ' => break,
                    _ => stem.push(c),
                }
            }
            (!stem.is_empty()).then_some(stem)
        })
        .collect()
}

const SINGLE_FLAG_DIRECTIVES: &[&str] = &[
    "NEEDAFFIX",
    "FORBIDDENWORD",
    "KEEPCASE",
    "NOSUGGEST",
    "ONLYINCOMPOUND",
    "COMPOUNDFLAG",
    "COMPOUNDBEGIN",
    "COMPOUNDMIDDLE",
    "COMPOUNDEND",
    "COMPOUNDPERMITFLAG",
    "COMPOUNDFORBIDFLAG",
    "COMPOUNDROOT",
    "FORCEUCASE",
    "CIRCUMFIX",
    "SUBSTANDARD",
    "WARN",
    "PSEUDOROOT",
    "LEMMA_PRESENT",
];

struct UsedNumericFlags {
    bits: [u64; 1024],
}

impl UsedNumericFlags {
    fn new() -> Self {
        Self { bits: [0; 1024] }
    }

    fn insert(&mut self, flag: u16) {
        self.bits[(flag / 64) as usize] |= 1u64 << (flag % 64);
    }

    fn contains(&self, flag: u16) -> bool {
        (self.bits[(flag / 64) as usize] & (1u64 << (flag % 64))) != 0
    }

    fn pick_unused(&self) -> Option<u16> {
        // Reserve 65535 (hidden homonym) and Hunspell defaults 65510/65511.
        (1..u16::MAX)
            .rev()
            .find(|&flag| flag != 65510 && flag != 65511 && !self.contains(flag))
    }
}

/// Remap numeric flag `0` to an unused flag when `.aff` declares `FLAG num` and uses `0`.
fn remap_numeric_flag_zero<'a>(aff: &'a str, dic: &'a str) -> (Cow<'a, str>, Cow<'a, str>) {
    if !declares_flag_num(aff) {
        return (Cow::Borrowed(aff), Cow::Borrowed(dic));
    }
    let mut used = UsedNumericFlags::new();
    let aff_has_zero = scan_aff_flags(aff, &mut used);
    let dic_has_zero = scan_dic_flags(dic, &mut used);
    if !aff_has_zero && !dic_has_zero {
        return (Cow::Borrowed(aff), Cow::Borrowed(dic));
    }
    let Some(replacement) = used.pick_unused() else {
        return (Cow::Borrowed(aff), Cow::Borrowed(dic));
    };
    let replacement = replacement.to_string();
    let new_aff = if aff_has_zero {
        Cow::Owned(rewrite_aff_flag_zero(aff, &replacement))
    } else {
        Cow::Borrowed(aff)
    };
    let new_dic = if dic_has_zero {
        Cow::Owned(rewrite_dic_flag_zero(dic, &replacement))
    } else {
        Cow::Borrowed(dic)
    };
    (new_aff, new_dic)
}

fn split_bom(text: &str) -> (&str, &str) {
    match text.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", text),
    }
}

fn split_eol(raw_line: &str) -> (&str, &str) {
    if let Some(s) = raw_line.strip_suffix("\r\n") {
        (s, "\r\n")
    } else if let Some(s) = raw_line.strip_suffix('\n') {
        (s, "\n")
    } else {
        (raw_line, "")
    }
}

fn parse_numeric_flag(token: &str) -> Option<u16> {
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    token.parse::<u16>().ok()
}

fn first_four_tokens(line: &str) -> ([(usize, usize); 4], usize, bool) {
    let mut spans = [(0, 0); 4];
    let mut count = 0;
    let mut start = None;
    for (idx, ch) in line.char_indices() {
        if ch.is_whitespace() {
            if let Some(s) = start.take() {
                if count == 4 {
                    return (spans, 4, true);
                }
                spans[count] = (s, idx);
                count += 1;
            }
        } else if start.is_none() {
            start = Some(idx);
        }
    }
    if let Some(s) = start {
        if count == 4 {
            return (spans, 4, true);
        }
        spans[count] = (s, line.len());
        count += 1;
    }
    (spans, count, false)
}

fn declares_flag_num(aff: &str) -> bool {
    let (_, body) = split_bom(aff);
    let mut flag_num = false;
    for line in body.lines() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        let (spans, count, _) = first_four_tokens(line);
        if count >= 2 && &line[spans[0].0..spans[0].1] == "FLAG" {
            flag_num = &line[spans[1].0..spans[1].1] == "num";
        }
    }
    flag_num
}

enum AffixLine {
    Header,
    Rule {
        cont_start: Option<usize>,
    },
    SingleFlagDirective,
    CompoundRuleRow,
    CompoundPatternRow {
        first_flag: Option<usize>,
        second_flag: Option<usize>,
    },
    Other,
}

fn flag_after_slash(line: &str, span: (usize, usize)) -> Option<usize> {
    line[span.0..span.1]
        .find('/')
        .map(|i| span.0 + i + 1)
        .filter(|&start| start < span.1)
}

fn classify_aff_line<'a>(
    line: &'a str,
    spans: &[(usize, usize); 4],
    count: usize,
    remaining_rows: &mut Option<(&'a str, usize)>,
) -> AffixLine {
    let kw = &line[spans[0].0..spans[0].1];
    if let Some((active_kw, rows)) = remaining_rows.as_mut() {
        if kw == *active_kw {
            *rows -= 1;
            if *rows == 0 {
                *remaining_rows = None;
            }
            return match kw {
                "SFX" | "PFX" => AffixLine::Rule {
                    cont_start: (count >= 4)
                        .then(|| flag_after_slash(line, spans[3]))
                        .flatten(),
                },
                "COMPOUNDRULE" => AffixLine::CompoundRuleRow,
                "CHECKCOMPOUNDPATTERN" => AffixLine::CompoundPatternRow {
                    first_flag: flag_after_slash(line, spans[1]),
                    second_flag: (count >= 3)
                        .then(|| flag_after_slash(line, spans[2]))
                        .flatten(),
                },
                _ => AffixLine::Other,
            };
        }
        *remaining_rows = None;
    }
    if (kw == "SFX" || kw == "PFX") && count == 4 {
        let cross = &line[spans[2].0..spans[2].1];
        let row_count = &line[spans[3].0..spans[3].1];
        if matches!(cross, "Y" | "N") {
            if let Ok(n) = row_count.parse::<usize>() {
                if n > 0 {
                    *remaining_rows = Some((kw, n));
                }
                return AffixLine::Header;
            }
        }
    }
    if (kw == "COMPOUNDRULE" || kw == "CHECKCOMPOUNDPATTERN") && count >= 2 {
        if let Ok(n) = line[spans[1].0..spans[1].1].parse::<usize>() {
            if n > 0 {
                *remaining_rows = Some((kw, n));
            }
            return AffixLine::Other;
        }
    }
    if SINGLE_FLAG_DIRECTIVES.contains(&kw) {
        AffixLine::SingleFlagDirective
    } else {
        AffixLine::Other
    }
}

fn scan_flag_list(flags: &str, used: &mut UsedNumericFlags) -> bool {
    let mut has_zero = false;
    for part in flags.split(',') {
        if let Some(flag) = parse_numeric_flag(part) {
            used.insert(flag);
            if flag == 0 {
                has_zero = true;
            }
        }
    }
    has_zero
}

fn scan_compound_rule(expr: &str, used: &mut UsedNumericFlags) -> bool {
    let mut has_zero = false;
    let mut rest = expr;
    while let Some(open) = rest.find('(') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(')') else {
            break;
        };
        if let Some(flag) = parse_numeric_flag(&after_open[..close]) {
            used.insert(flag);
            has_zero |= flag == 0;
        }
        rest = &after_open[close + 1..];
    }
    has_zero
}

fn append_rewritten_compound_rule(out: &mut String, expr: &str, replacement: &str) -> bool {
    let mut changed = false;
    let mut rest = expr;
    while let Some(open) = rest.find('(') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find(')') else {
            break;
        };
        out.push_str(&rest[..open + 1]);
        let inner = &after_open[..close];
        if parse_numeric_flag(inner) == Some(0) {
            out.push_str(replacement);
            changed = true;
        } else {
            out.push_str(inner);
        }
        out.push(')');
        rest = &after_open[close + 1..];
    }
    out.push_str(rest);
    changed
}

fn scan_aff_flags(aff: &str, used: &mut UsedNumericFlags) -> bool {
    let (_, body) = split_bom(aff);
    let mut has_zero = false;
    let mut remaining_rows = None;
    for line in body.lines() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        let (spans, count, _) = first_four_tokens(line);
        if count < 2 {
            continue;
        }
        match classify_aff_line(line, &spans, count, &mut remaining_rows) {
            AffixLine::Header | AffixLine::SingleFlagDirective => {
                if let Some(flag) = parse_numeric_flag(&line[spans[1].0..spans[1].1]) {
                    used.insert(flag);
                    has_zero |= flag == 0;
                }
            }
            AffixLine::Rule { cont_start } => {
                if let Some(flag) = parse_numeric_flag(&line[spans[1].0..spans[1].1]) {
                    used.insert(flag);
                    has_zero |= flag == 0;
                }
                if let Some(start) = cont_start {
                    has_zero |= scan_flag_list(&line[start..spans[3].1], used);
                }
            }
            AffixLine::CompoundRuleRow => {
                has_zero |= scan_compound_rule(&line[spans[1].0..spans[1].1], used);
            }
            AffixLine::CompoundPatternRow {
                first_flag,
                second_flag,
            } => {
                for (flag_start, token_end) in [(first_flag, spans[1].1), (second_flag, spans[2].1)]
                {
                    if let Some(start) = flag_start {
                        if let Some(flag) = parse_numeric_flag(&line[start..token_end]) {
                            used.insert(flag);
                            has_zero |= flag == 0;
                        }
                    }
                }
            }
            AffixLine::Other => {}
        }
    }
    has_zero
}

fn append_rewritten_flag_list(out: &mut String, flags: &str, replacement: &str) {
    for (i, part) in flags.split(',').enumerate() {
        if i > 0 {
            out.push(',');
        }
        if parse_numeric_flag(part) == Some(0) {
            out.push_str(replacement);
        } else {
            out.push_str(part);
        }
    }
}

fn rewrite_aff_flag_zero(aff: &str, replacement: &str) -> String {
    let (bom, body) = split_bom(aff);
    let mut out = String::with_capacity(aff.len());
    out.push_str(bom);
    let mut remaining_rows = None;
    for raw_line in body.split_inclusive('\n') {
        let (line, eol) = split_eol(raw_line);
        if line.trim_start().starts_with('#') {
            out.push_str(raw_line);
            continue;
        }
        let (spans, count, _) = first_four_tokens(line);
        if count < 2 {
            out.push_str(raw_line);
            continue;
        }
        let mut cursor = 0;
        match classify_aff_line(line, &spans, count, &mut remaining_rows) {
            AffixLine::Header | AffixLine::SingleFlagDirective => {
                if parse_numeric_flag(&line[spans[1].0..spans[1].1]) == Some(0) {
                    out.push_str(&line[..spans[1].0]);
                    out.push_str(replacement);
                    cursor = spans[1].1;
                }
            }
            AffixLine::Rule { cont_start } => {
                if parse_numeric_flag(&line[spans[1].0..spans[1].1]) == Some(0) {
                    out.push_str(&line[..spans[1].0]);
                    out.push_str(replacement);
                    cursor = spans[1].1;
                }
                if let Some(start) = cont_start {
                    let cont = &line[start..spans[3].1];
                    if cont.split(',').any(|p| parse_numeric_flag(p) == Some(0)) {
                        out.push_str(&line[cursor..start]);
                        append_rewritten_flag_list(&mut out, cont, replacement);
                        cursor = spans[3].1;
                    }
                }
            }
            AffixLine::CompoundRuleRow => {
                let expr = &line[spans[1].0..spans[1].1];
                let mut rewritten = String::with_capacity(expr.len());
                if append_rewritten_compound_rule(&mut rewritten, expr, replacement) {
                    out.push_str(&line[..spans[1].0]);
                    out.push_str(&rewritten);
                    cursor = spans[1].1;
                }
            }
            AffixLine::CompoundPatternRow {
                first_flag,
                second_flag,
            } => {
                for (flag_start, token_end) in [(first_flag, spans[1].1), (second_flag, spans[2].1)]
                {
                    if let Some(start) = flag_start {
                        if parse_numeric_flag(&line[start..token_end]) == Some(0) {
                            out.push_str(&line[cursor..start]);
                            out.push_str(replacement);
                            cursor = token_end;
                        }
                    }
                }
            }
            AffixLine::Other => {}
        }
        out.push_str(&line[cursor..]);
        out.push_str(eol);
    }
    out
}

fn is_dic_count_line(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit())
}

fn is_morph_separator(after_space: &str) -> bool {
    let mut chars = after_space.trim_start().chars();
    chars.next().is_some_and(char::is_lowercase)
        && chars.next().is_some_and(char::is_lowercase)
        && chars.next() == Some(':')
}

fn dic_flag_span(line: &str) -> Option<(usize, usize)> {
    let trim_offset = line.len() - line.trim_start().len();
    let trimmed = &line[trim_offset..];
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('/') {
        return None;
    }
    let mut chars = trimmed.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        match ch {
            '\\' if chars.peek().is_some_and(|&(_, next)| next == '/') => {
                chars.next();
            }
            '\t' => return None,
            ' ' if is_morph_separator(&trimmed[idx + 1..]) => return None,
            '/' if idx != 0 => {
                let start = trim_offset + idx + 1;
                let end = line[start..]
                    .find(char::is_whitespace)
                    .map_or(line.len(), |offset| start + offset);
                return Some((start, end));
            }
            _ => {}
        }
    }
    None
}

fn scan_dic_flags(dic: &str, used: &mut UsedNumericFlags) -> bool {
    let (_, body) = split_bom(dic);
    let mut has_zero = false;
    let mut lines = body.lines().peekable();
    if lines.peek().is_some_and(|l| is_dic_count_line(l)) {
        lines.next();
    }
    for line in lines {
        if let Some((start, end)) = dic_flag_span(line) {
            has_zero |= scan_flag_list(&line[start..end], used);
        }
    }
    has_zero
}

fn rewrite_dic_flag_zero(dic: &str, replacement: &str) -> String {
    let (bom, body) = split_bom(dic);
    let mut out = String::with_capacity(dic.len());
    out.push_str(bom);
    let mut first = true;
    for raw_line in body.split_inclusive('\n') {
        let (line, eol) = split_eol(raw_line);
        if first {
            first = false;
            if is_dic_count_line(line) {
                out.push_str(raw_line);
                continue;
            }
        }
        if let Some((start, end)) = dic_flag_span(line) {
            let flags = &line[start..end];
            if flags.split(',').any(|p| parse_numeric_flag(p) == Some(0)) {
                out.push_str(&line[..start]);
                append_rewritten_flag_list(&mut out, flags, replacement);
                out.push_str(&line[end..]);
                out.push_str(eol);
                continue;
            }
        }
        out.push_str(raw_line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{dic_stems, remap_numeric_flag_zero, DictionaryIdentity, DictionaryPack};
    use std::borrow::Cow;

    fn test_pack(aff: &str, dic: &str) -> DictionaryPack {
        DictionaryPack::new(
            DictionaryIdentity {
                language: "tr".into(),
                source_id: "test".into(),
                source_sha256: "00".repeat(32),
                version: "1".into(),
                licence: "MIT".into(),
            },
            aff,
            dic,
        )
        .unwrap()
    }

    #[test]
    fn stems_survive_bom_escaped_slash_flags_and_morphology() {
        let dic = "\u{feff}4\nthe/S\nand\\/or\ncat\tpo:noun\n\n";
        assert_eq!(dic_stems(dic), ["the", "and/or", "cat"]);
    }

    #[test]
    fn a_dic_without_a_count_line_keeps_its_first_stem() {
        assert_eq!(dic_stems("the\nword\n"), ["the", "word"]);
    }

    #[test]
    fn flag_num_zero_sfx_accepts_base_and_inflected() {
        let aff = "SET UTF-8\nFLAG num\nSFX 0 N 1\nSFX 0 0 eminle .\n";
        let dic = "1\nyedi/0,42\n";
        let pack = test_pack(aff, dic);
        assert!(pack.accepts("yedi"));
        assert!(pack.accepts("yedieminle"));
        assert!(!pack.accepts("yedixyz"));
    }

    #[test]
    fn flag_num_zero_continuation_preserves_strip_zero() {
        let aff = "SET UTF-8\nFLAG num\nSFX 0 N 1\nSFX 0 0 def .\nSFX 1 N 1\nSFX 1 0 abc/0 .\n";
        let dic = "1\nstem/1\n";
        let (new_aff, new_dic) = remap_numeric_flag_zero(aff, dic);
        assert_eq!(
            new_aff.as_ref(),
            "SET UTF-8\nFLAG num\nSFX 65534 N 1\nSFX 65534 0 def .\nSFX 1 N 1\nSFX 1 0 abc/65534 .\n"
        );
        assert!(matches!(new_dic, Cow::Borrowed(_)));
        let pack = test_pack(aff, dic);
        assert!(pack.accepts("stem"));
        assert!(pack.accepts("stemabc"));
        assert!(pack.accepts("stemabcdef"));
        assert!(!pack.accepts("stemdef"));
    }

    #[test]
    fn flag_num_zero_dic_escaped_slash_and_morph_fields() {
        let aff = "SET UTF-8\nFLAG num\nSFX 0 N 1\nSFX 0 0 em .\n";
        let dic = "3\r\na\\/b/0\tpo:noun\r\nc\\/d/1,0 po:verb\r\ne\\/f\tpo:noun\r\n";
        let (new_aff, new_dic) = remap_numeric_flag_zero(aff, dic);
        assert_eq!(
            new_aff.as_ref(),
            "SET UTF-8\nFLAG num\nSFX 65534 N 1\nSFX 65534 0 em .\n"
        );
        assert_eq!(
            new_dic.as_ref(),
            "3\r\na\\/b/65534\tpo:noun\r\nc\\/d/1,65534 po:verb\r\ne\\/f\tpo:noun\r\n"
        );
        let pack = test_pack(aff, dic);
        assert!(pack.accepts("a/b"));
        assert!(pack.accepts("a/bem"));
        assert!(pack.accepts("c/dem"));
    }

    #[test]
    fn flag_num_zero_single_flag_directive() {
        let aff = "SET UTF-8\nFLAG num\nFORBIDDENWORD 0\n";
        let dic = "2\nbad/0\ngood\n";
        let (new_aff, new_dic) = remap_numeric_flag_zero(aff, dic);
        assert_eq!(
            new_aff.as_ref(),
            "SET UTF-8\nFLAG num\nFORBIDDENWORD 65534\n"
        );
        assert_eq!(new_dic.as_ref(), "2\nbad/65534\ngood\n");
        let pack = test_pack(aff, dic);
        assert!(pack.accepts("good"));
        assert!(!pack.accepts("bad"));
    }

    #[test]
    fn non_flag_num_dictionary_is_borrowed_untouched() {
        let aff = "SET UTF-8\nFORBIDDENWORD 0\nSFX 0 N 1\nSFX 0 0 s .\n";
        let dic = "1\nword/0\n";
        let (new_aff, new_dic) = remap_numeric_flag_zero(aff, dic);
        assert!(matches!(new_aff, Cow::Borrowed(_)));
        assert!(matches!(new_dic, Cow::Borrowed(_)));
        assert!(std::ptr::eq(new_aff.as_ref(), aff));
        assert!(std::ptr::eq(new_dic.as_ref(), dic));
    }

    #[test]
    fn flag_num_without_flag_zero_is_borrowed_untouched() {
        let aff = "SET UTF-8\nFLAG num\nSFX 1 N 1\nSFX 1 0 s .\n";
        let dic = "1\nword/1\n";
        let (new_aff, new_dic) = remap_numeric_flag_zero(aff, dic);
        assert!(matches!(new_aff, Cow::Borrowed(_)));
        assert!(matches!(new_dic, Cow::Borrowed(_)));
    }

    #[test]
    fn flag_num_zero_skips_used_and_reserved_flags() {
        let aff = "SET UTF-8\nFLAG num\nSFX 0 N 1\nSFX 0 0 a .\nSFX 65534 N 1\nSFX 65534 0 b .\n";
        let dic = "1\nx/0,65534\n";
        let (new_aff, new_dic) = remap_numeric_flag_zero(aff, dic);
        assert!(new_aff.contains("SFX 65533 N 1\nSFX 65533 0 a .\n"));
        assert!(new_dic.contains("x/65533,65534\n"));
        let pack = test_pack(aff, dic);
        assert!(pack.accepts("xa"));
        assert!(pack.accepts("xb"));
    }

    #[test]
    fn flag_num_zero_exhausted_returns_borrowed() {
        let mut used = super::UsedNumericFlags::new();
        used.insert(0);
        for flag in 1..u16::MAX {
            if flag != 65510 && flag != 65511 {
                used.insert(flag);
            }
        }
        assert_eq!(used.pick_unused(), None);
    }

    #[test]
    fn flag_num_zero_compound_rule() {
        let aff = concat!(
            "SET UTF-8\n",
            "FLAG num\n",
            "COMPOUNDMIN 1\n",
            "COMPOUNDRULE 2\n",
            "COMPOUNDRULE (0)(1)\n",
            "COMPOUNDRULE (65534)(1)\n",
        );
        let dic = "2\nfoo/0\nbar/1\n";
        let (new_aff, new_dic) = remap_numeric_flag_zero(aff, dic);
        assert_eq!(
            new_aff.as_ref(),
            concat!(
                "SET UTF-8\n",
                "FLAG num\n",
                "COMPOUNDMIN 1\n",
                "COMPOUNDRULE 2\n",
                "COMPOUNDRULE (65533)(1)\n",
                "COMPOUNDRULE (65534)(1)\n",
            )
        );
        assert_eq!(new_dic.as_ref(), "2\nfoo/65533\nbar/1\n");
        let pack = test_pack(aff, dic);
        assert!(pack.accepts("foobar"));
        assert!(!pack.accepts("barfoo"));
    }

    #[test]
    fn flag_num_zero_compound_pattern() {
        let aff = concat!(
            "SET UTF-8\n",
            "FLAG num\n",
            "COMPOUNDMIN 1\n",
            "COMPOUNDFLAG 2\n",
            "CHECKCOMPOUNDPATTERN 1\n",
            "CHECKCOMPOUNDPATTERN 0/0 b/1\n",
        );
        let dic = "3\nfoo/0,2\nbar/1,2\ndar/1,2\n";
        let (new_aff, new_dic) = remap_numeric_flag_zero(aff, dic);
        assert_eq!(
            new_aff.as_ref(),
            concat!(
                "SET UTF-8\n",
                "FLAG num\n",
                "COMPOUNDMIN 1\n",
                "COMPOUNDFLAG 2\n",
                "CHECKCOMPOUNDPATTERN 1\n",
                "CHECKCOMPOUNDPATTERN 0/65534 b/1\n",
            )
        );
        assert_eq!(new_dic.as_ref(), "3\nfoo/65534,2\nbar/1,2\ndar/1,2\n");
        let pack = test_pack(aff, dic);
        assert!(pack.accepts("foodar"));
        assert!(!pack.accepts("foobar"));
    }

    #[test]
    fn flag_num_zero_pfx_and_null_affix_cont() {
        let aff_exact = "SET UTF-8\nFLAG num\nSFX 0 N 1\nSFX 0 0 0/0 .\n";
        let (rewritten, _) = remap_numeric_flag_zero(aff_exact, "1\nx/0\n");
        assert_eq!(
            rewritten.as_ref(),
            "SET UTF-8\nFLAG num\nSFX 65534 N 1\nSFX 65534 0 0/65534 .\n"
        );

        let aff = concat!(
            "SET UTF-8\n",
            "FLAG num\n",
            "PFX 0 N 1\n",
            "PFX 0 0 pre .\n",
            "SFX 0 N 1\n",
            "SFX 0 0 suf .\n",
            "SFX 1 N 1\n",
            "SFX 1 0 0/0 .\n",
        );
        let dic = "2\nword/0\nstem/1\n";
        let pack = test_pack(aff, dic);
        assert!(pack.accepts("preword"));
        assert!(pack.accepts("wordsuf"));
        assert!(pack.accepts("stemsuf"));
    }

    #[test]
    fn flag_num_zero_dic_multiword_and_comments() {
        let aff = "SET UTF-8\nFLAG num\nSFX 0 N 1\nSFX 0 0 s .\n";
        let dic = concat!(
            "4\n",
            "  foo bar/0\n",
            "  # comment/0\n",
            "/ comment/0\n",
            "baz/0 po:noun\n",
            "qux po:noun/0\n",
        );
        let (_, new_dic) = remap_numeric_flag_zero(aff, dic);
        assert_eq!(
            new_dic.as_ref(),
            concat!(
                "4\n",
                "  foo bar/65534\n",
                "  # comment/0\n",
                "/ comment/0\n",
                "baz/65534 po:noun\n",
                "qux po:noun/0\n",
            )
        );
        let pack = test_pack(aff, dic);
        assert!(pack.accepts("baz"));
        assert!(pack.accepts("bazs"));
    }

    #[test]
    fn flag_num_with_trailing_comment() {
        let aff = "SET UTF-8\nFLAG num # comment\nSFX 0 N 1\nSFX 0 0 s .\n";
        let dic = "1\nword/0\n";
        let (new_aff, new_dic) = remap_numeric_flag_zero(aff, dic);
        assert_eq!(
            new_aff.as_ref(),
            "SET UTF-8\nFLAG num # comment\nSFX 65534 N 1\nSFX 65534 0 s .\n"
        );
        assert_eq!(new_dic.as_ref(), "1\nword/65534\n");
        let pack = test_pack(aff, dic);
        assert!(pack.accepts("word"));
        assert!(pack.accepts("words"));
    }
}
