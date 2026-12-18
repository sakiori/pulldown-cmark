// How tilde runs pair. Each reading is GitHub's, by its Markdown API in `gfm` mode, except
// the last test's, which is not GitHub's.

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

#[test]
fn a_tilde_run_pairs_after_the_open_runs_it_passed_over_are_gone() {
    // `a~a` pairs with none of the runs open before it, which the parser remembers. What
    // it remembers holds no longer than those runs stay open: once emphasis, a link or
    // the end of the paragraph has closed them, `b~` pairs with the `~` opened since. The
    // last case is a run of another kind, which what was remembered says nothing about.
    for (input, expected) in [
        (
            "*x ~~a a~a* ~b b~c",
            "<p><em>x ~~a a~a</em> <del>b b</del>c</p>\n",
        ),
        (
            "[~~a a~a](x) ~b b~c",
            "<p><a href=\"x\">~~a a~a</a> <del>b b</del>c</p>\n",
        ),
        (
            "~~a a~a\n\n~b b~c",
            "<p>~~a a~a</p>\n<p><del>b b</del>c</p>\n",
        ),
        ("~~a a~a b~~", "<p><del>a a~a b</del></p>\n"),
    ] {
        let mut out = String::new();
        html::push_html(
            &mut out,
            Parser::new_ext(input, Options::ENABLE_STRIKETHROUGH),
        );
        assert_eq!(out, expected, "input: {input:?}");
    }
}

#[test]
fn a_tilde_run_that_cannot_open_is_not_bound_by_one_that_can() {
    // `a~a` can open and close and pairs with none of the open runs, which the parser
    // remembers for runs of that kind alone. `c~` is as long and cannot open, so the rule
    // of three lets it reach the `~~`, and as their lengths differ, both stay literal and
    // `d~~` finds no run to pair with: the reading the parser had before it remembered
    // anything. It is not GitHub's, which strikes the whole paragraph through.
    let mut out = String::new();
    html::push_html(
        &mut out,
        Parser::new_ext("~~a *a~a b* c~ d~~", Options::ENABLE_STRIKETHROUGH),
    );
    assert_eq!(out, "<p>~~a <em>a~a b</em> c~ d~~</p>\n");
}
