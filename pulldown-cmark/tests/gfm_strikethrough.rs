// How tilde runs pair, each reading GitHub's, by its Markdown API in `gfm` mode.

#![cfg(feature = "html")]

use pulldown_cmark::{html, Options, Parser};

#[test]
fn a_tilde_run_pairs_with_the_nearest_run_it_can() {
    for (input, expected) in [
        // An opener of another length in between leaves both literal.
        ("~~see ~/foo~~ tail", "~~see ~/foo~~ tail"),
        ("~~about ~5 min~~", "~~about ~5 min~~"),
        (
            "~This ~~is stricken~ but this is not~~",
            "~This ~~is stricken~ but this is not~~",
        ),
        ("~~a ~b~~ c~~", "<del>a ~b~~ c</del>"),
        ("~a ~~b~ ~~c~~ d", "~a ~~b~ <del>c</del> d"),
        ("~a ~~b~ c~", "<del>a ~~b~ c</del>"),
        // A run that can also close is passed over, by the rule of three.
        ("~~foo~bar~~ tail", "<del>foo~bar</del> tail"),
        ("~~a~b c~~", "<del>a~b c</del>"),
        ("~a~~b~", "<del>a~~b</del>"),
        ("a~~b~c", "a~~b~c"),
        // Runs nest and follow one another.
        ("~a ~~b~~ c~", "<del>a <del>b</del> c</del>"),
        ("~~a ~b~ c~~", "<del>a <del>b</del> c</del>"),
        ("~~a~b~c~~", "<del>a<del>b</del>c</del>"),
        ("~a~b~c~", "<del>a</del>b<del>c</del>"),
        // Lengths must match.
        ("~~a~~~", "~~a~~~"),
        ("~a~~", "~a~~"),
    ] {
        let mut out = String::new();
        html::push_html(
            &mut out,
            Parser::new_ext(input, Options::ENABLE_STRIKETHROUGH),
        );
        assert_eq!(out, format!("<p>{expected}</p>\n"), "input: {input:?}");
    }
}
