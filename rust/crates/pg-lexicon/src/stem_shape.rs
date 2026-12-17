//! How root-like a string is: a character trigram model with an end marker, built from a grammar's own roots.

use std::collections::{HashMap, HashSet};

use pg_grammar::model::Grammar;
use unicode_normalization::UnicodeNormalization;

/// The model stops taking roots once its tables hold this many entries, which bounds its size (about 8 MB) however large the lexicon is.
const MAX_ENTRIES: usize = 400_000;
/// Longest root, in characters, the model learns from.
const MAX_ROOT_CHARS: usize = 64;
/// Distinct characters the model tells apart; any further character shares one symbol.
const MAX_ALPHABET: usize = 1024;

const ORDER: usize = 3;
const START: u16 = 0;
const END: u16 = 1;
const OTHER: u16 = 2;

/// `-ln P(string)` under an interpolated (Witten-Bell) character trigram over a set of roots; a string's end is a symbol, so length is priced.
#[derive(Debug, Clone)]
pub struct StemShape {
    symbols: HashMap<char, u16>,
    /// Context (up to two symbols) to its token count and distinct-successor count.
    contexts: HashMap<u32, (u32, u32)>,
    /// (context, symbol) to count.
    counts: HashMap<u64, u32>,
    /// Distinct characters seen, plus the two markers.
    vocabulary: f64,
    roots: usize,
    /// How many roots end in each character (NFC).
    finals: HashMap<char, u32>,
    min_symbol_cost: f64,
}

/// The context's length in the top bits, then its symbols, 15 bits each.
fn context_key(context: &[u16]) -> u32 {
    context
        .iter()
        .fold(0, |key, &symbol| (key << 15) | u32::from(symbol))
        | ((context.len() as u32) << 30)
}

fn count_key(context: u32, symbol: u16) -> u64 {
    (u64::from(context) << 16) | u64::from(symbol)
}

impl StemShape {
    /// The model of `roots`, each in NFC; roots past the size bound are left out, so the model is a function of the order of `roots`.
    pub fn from_roots<S: AsRef<str>>(roots: impl IntoIterator<Item = S>) -> Self {
        let mut shape = Self {
            symbols: HashMap::new(),
            contexts: HashMap::new(),
            counts: HashMap::new(),
            vocabulary: 2.0,
            roots: 0,
            finals: HashMap::new(),
            min_symbol_cost: 0.0,
        };
        let mut seen: HashSet<char> = HashSet::new();
        for root in roots {
            if shape.counts.len() + shape.contexts.len() > MAX_ENTRIES {
                break;
            }
            let root: String = root.as_ref().nfc().collect();
            if root.is_empty() || root.chars().count() > MAX_ROOT_CHARS {
                continue;
            }
            for ch in root.chars() {
                if seen.insert(ch) {
                    shape.vocabulary += 1.0;
                }
            }
            let mut text = vec![START; ORDER - 1];
            text.extend(root.chars().map(|ch| shape.symbol_for_training(ch)));
            text.push(END);
            for at in ORDER - 1..text.len() {
                for len in 0..ORDER {
                    let context = context_key(&text[at - len..at]);
                    let count = shape
                        .counts
                        .entry(count_key(context, text[at]))
                        .or_insert(0);
                    if *count == 0 {
                        shape.contexts.entry(context).or_insert((0, 0)).1 += 1;
                    }
                    *count += 1;
                    shape.contexts.entry(context).or_insert((0, 0)).0 += 1;
                }
            }
            if let Some(last) = root.chars().last() {
                *shape.finals.entry(last).or_insert(0) += 1;
            }
            shape.roots += 1;
        }
        shape.min_symbol_cost = shape.least_symbol_cost();
        shape
    }

    /// The model of a grammar's stem, bound stem and root entries (every entry of an HC XML grammar, which has no morph type), with `added` stems counted as roots.
    pub fn of_grammar<'a>(grammar: &'a Grammar, added: impl IntoIterator<Item = &'a str>) -> Self {
        let own = grammar
            .entries
            .iter()
            .filter(|entry| entry.is_root_morph())
            .filter_map(|entry| entry.allomorphs.first())
            .map(|allomorph| allomorph.shape.text.as_str());
        Self::from_roots(own.chain(added))
    }

    fn symbol_for_training(&mut self, ch: char) -> u16 {
        if let Some(&symbol) = self.symbols.get(&ch) {
            return symbol;
        }
        if self.symbols.len() >= MAX_ALPHABET {
            return OTHER;
        }
        let symbol = OTHER + 1 + self.symbols.len() as u16;
        self.symbols.insert(ch, symbol);
        symbol
    }

    /// How many roots the model learned from.
    pub fn roots(&self) -> usize {
        self.roots
    }

    /// Whether at least `min_share` of the roots the model learned from end in `last` (NFC).
    pub fn ends_roots(&self, last: char, min_share: f64) -> bool {
        self.roots > 0
            && self
                .finals
                .get(&last)
                .is_some_and(|&n| f64::from(n) >= min_share * self.roots as f64)
    }

    /// Bytes the tables hold, counting each hash table at its capacity.
    pub fn bytes(&self) -> usize {
        let table = |capacity: usize, entry: usize| capacity * (entry + 1);
        table(self.symbols.capacity(), std::mem::size_of::<(char, u16)>())
            + table(
                self.contexts.capacity(),
                std::mem::size_of::<(u32, (u32, u32))>(),
            )
            + table(self.counts.capacity(), std::mem::size_of::<(u64, u32)>())
    }

    /// The least `-ln P` any one symbol of any string has: every string of `n` characters costs at least `(n + 1)` times this.
    pub fn min_symbol_cost(&self) -> f64 {
        self.min_symbol_cost
    }

    fn probability(&self, context: &[u16], symbol: u16) -> f64 {
        let mut p = 1.0 / self.vocabulary;
        for len in 0..ORDER.min(context.len() + 1) {
            let key = context_key(&context[context.len() - len..]);
            let Some(&(tokens, successors)) = self.contexts.get(&key) else {
                continue;
            };
            let tokens = f64::from(tokens);
            let weight = tokens / (tokens + f64::from(successors));
            let seen = self
                .counts
                .get(&count_key(key, symbol))
                .copied()
                .unwrap_or(0);
            p = weight * f64::from(seen) / tokens + (1.0 - weight) * p;
        }
        p
    }

    /// `-ln P(text)` in nats, `text` in NFC.
    pub fn cost(&self, text: &str) -> f64 {
        let mut symbols = vec![START; ORDER - 1];
        symbols.extend(
            text.chars()
                .map(|ch| self.symbols.get(&ch).copied().unwrap_or(OTHER)),
        );
        symbols.push(END);
        (ORDER - 1..symbols.len())
            .map(|at| {
                -self
                    .probability(&symbols[at - (ORDER - 1)..at], symbols[at])
                    .ln()
            })
            .sum()
    }

    /// The most probable any symbol is in any context: contexts the tables hold, each also with its longest order absent, since a context unseen at one order backs off to the next.
    fn least_symbol_cost(&self) -> f64 {
        let mut most: f64 = 1.0 / self.vocabulary;
        for &key in self.counts.keys() {
            let history = Self::history((key >> 16) as u32);
            let symbol = (key & 0xffff) as u16;
            most = most.max(self.probability(&history, symbol));
            if history.len() == 2 {
                most = most.max(self.probability(&history[1..], symbol));
            }
        }
        -most.ln()
    }

    fn history(key: u32) -> Vec<u16> {
        let symbol = |shift: u32| ((key >> shift) & 0x7fff) as u16;
        match key >> 30 {
            0 => Vec::new(),
            1 => vec![symbol(0)],
            _ => vec![symbol(15), symbol(0)],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::StemShape;

    fn shape() -> StemShape {
        StemShape::from_roots([
            "kitabu", "kitanda", "kikapu", "kisu", "mtoto", "mtu", "mkono",
        ])
    }

    #[test]
    fn a_string_made_of_the_roots_own_letters_costs_less_than_one_that_is_not() {
        let shape = shape();
        assert!(shape.cost("kitabu") < shape.cost("zqxwvj"));
        assert!(shape.cost("kitu") < shape.cost("tukiki") * 1.5);
    }

    #[test]
    fn the_end_marker_prices_length() {
        let shape = shape();
        assert!(shape.cost("kitabuki") > shape.cost("kitabu"));
        assert!(shape.cost("kitabu") < shape.cost("kitab"));
    }

    #[test]
    fn no_string_costs_less_per_symbol_than_the_stop_bound() {
        let shape = shape();
        for text in ["", "k", "kitabu", "mtoto", "zz", "kikapukapu"] {
            let symbols = (text.chars().count() + 1) as f64;
            assert!(shape.cost(text) >= symbols * shape.min_symbol_cost() - 1e-9);
        }
    }

    #[test]
    fn the_tables_stop_growing_at_their_bound() {
        let mut state = 7u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 33) as u32
        };
        let roots: Vec<String> = (0..120_000)
            .map(|_| {
                (0..8)
                    .map(|_| char::from_u32(0x4e00 + next() % 400).unwrap())
                    .collect()
            })
            .collect();
        let shape = StemShape::from_roots(&roots);
        assert!(shape.roots() < roots.len());
        assert!(shape.bytes() < 16 << 20, "{} bytes", shape.bytes());
    }

    #[test]
    fn no_roots_give_the_same_cost_to_every_string_of_a_length() {
        let shape = StemShape::from_roots(Vec::<&str>::new());
        assert_eq!(shape.roots(), 0);
        assert!((shape.cost("abc") - shape.cost("xyz")).abs() < 1e-12);
    }
}
