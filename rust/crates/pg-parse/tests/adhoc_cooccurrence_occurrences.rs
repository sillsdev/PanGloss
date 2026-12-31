//! Ad hoc exclusions count a split morph once and a repeated key at every occurrence.

use pg_grammar::load;
use pg_parse::{Morpher, ParseOptions};

fn any(id: &str, max: i32) -> String {
    format!("<PhoneticSequence id=\"{id}\"><OptionalSegmentSequence min=\"1\" max=\"{max}\"><SimpleContext naturalClass=\"ncAny\" /></OptionalSegmentSequence></PhoneticSequence>")
}

fn affix(id: &str, inputs: &str, output: &str) -> String {
    format!("<MorphologicalRule id=\"{id}\" multipleApplication=\"2\"><Name>{id}</Name><MorphologicalSubrules><MorphologicalSubrule id=\"sub_{id}\"><MorphologicalInput>{inputs}</MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>{id}</MorphemeId></MorphologicalRule>")
}

fn suffix(id: &str, form: &str) -> String {
    let output = format!("<CopyFromInput index=\"{id}_s\" /><InsertSegments><PhoneticShape>+{form}</PhoneticShape></InsertSegments>");
    affix(id, &any(&format!("{id}_s"), -1), &output)
}

/// Root `mat`, infix `n` after its first segment, suffixes `ka`, `la` and `ma`, and one exclusion.
fn parses(word: &str, key: &str, other: &str, adjacency: &str) -> Vec<String> {
    let segments: String = ["a", "k", "l", "m", "n", "t"]
        .iter()
        .map(|c| format!("<SegmentDefinition id=\"c_{c}\"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>"))
        .collect();
    let infix = affix(
        "mI",
        &(any("first", 1) + &any("rest", -1)),
        "<CopyFromInput index=\"first\" /><InsertSegments><PhoneticShape>n</PhoneticShape></InsertSegments><CopyFromInput index=\"rest\" />",
    );
    let rules = infix + &suffix("mK", "ka") + &suffix("mL", "la") + &suffix("mF", "ma");
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><!DOCTYPE HermitCrabInput SYSTEM \"HermitCrabInput.dtd\"><HermitCrabInput><Language><Name>AdhocOccurrences</Name><PartsOfSpeech><PartOfSpeech id=\"pos\"><Name>n</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id=\"t1\"><Name>Main</Name><SegmentDefinitions>{segments}</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=\"bPlus\"><Representations><Representation>+</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable><NaturalClasses><FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass></NaturalClasses><Strata><Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"mI mK mL mF\"><Name>Main</Name><MorphologicalRuleDefinitions>{rules}</MorphologicalRuleDefinitions><LexicalEntries><LexicalEntry id=\"eR\" partOfSpeech=\"pos\"><Allomorphs><Allomorph id=\"aR\"><PhoneticShape>mat</PhoneticShape></Allomorph></Allomorphs><MorphemeId>R</MorphemeId></LexicalEntry></LexicalEntries></Stratum></Strata><MorphemeCoOccurrenceRules><MorphemeCoOccurrenceRule type=\"exclude\" primaryMorpheme=\"{key}\" otherMorphemes=\"{other}\" adjacency=\"{adjacency}\" /></MorphemeCoOccurrenceRules></Language></HermitCrabInput>"
    );
    let grammar = std::sync::Arc::new(load(&xml).expect("load"));
    Morpher::new(grammar, usize::MAX)
        .parse_word_opts(word, &ParseOptions::default())
        .analyses
        .into_iter()
        .map(|analysis| analysis.0)
        .collect()
}

#[test]
fn a_root_split_by_an_infix_is_listed_once() {
    // `mnat` lists root, infix: the root's second piece is not an occurrence after the infix.
    let infixed = vec!["R+mI".to_string()];
    assert_eq!(parses("mnat", "mI", "eR", "adjacentToRight"), infixed);
    assert_eq!(parses("mnat", "mI", "eR", "somewhereToRight"), infixed);
    assert!(parses("mnat", "mI", "eR", "adjacentToLeft").is_empty());
    assert!(parses("mnat", "mI", "eR", "somewhereToLeft").is_empty());
    assert!(parses("mnat", "mI", "eR", "anywhere").is_empty());
}

#[test]
fn every_occurrence_of_a_repeated_key_is_checked() {
    // `matkalaka` is R K L K: L stands right of the first K and left of the second.
    for adjacency in [
        "adjacentToLeft",
        "adjacentToRight",
        "somewhereToLeft",
        "somewhereToRight",
        "anywhere",
    ] {
        assert!(
            parses("matkalaka", "mK", "mL", adjacency).is_empty(),
            "{adjacency}"
        );
    }
    // With both keys on one side of L, the other side stays allowed.
    assert!(!parses("matkakala", "mK", "mL", "adjacentToLeft").is_empty());
    assert!(!parses("matkakala", "mK", "mL", "somewhereToLeft").is_empty());
    assert!(!parses("matlakaka", "mK", "mL", "adjacentToRight").is_empty());
    assert!(!parses("matlakaka", "mK", "mL", "somewhereToRight").is_empty());
}

#[test]
fn a_repeated_other_is_seen_beside_the_key() {
    // `matlakala` is R L K L: L stands right of R, and again farther on.
    assert!(parses("matlakala", "eR", "mL", "adjacentToRight").is_empty());
    // `matlamalaka` is R L F L K: L stands left of K, and again farther off.
    assert!(parses("matlamalaka", "mK", "mL", "adjacentToLeft").is_empty());
    // With no L beside the key the word stays.
    assert!(!parses("matkalamala", "eR", "mL", "adjacentToRight").is_empty());
    assert!(!parses("matlamalamaka", "mK", "mL", "adjacentToLeft").is_empty());
}
