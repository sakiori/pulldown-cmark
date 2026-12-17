// Constructs the fork reads as GitHub does where upstream reads them otherwise: a delimiter
// row that starts a list item, an escaped pipe in a cell's inline HTML, a footnote reference
// beside brackets, and how tilde runs flank.

use std::ops::Range;

use pulldown_cmark::*;

fn parser_with_extensions(text: &str) -> Parser<'_> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_FOOTNOTES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_SUPERSCRIPT);
    opts.insert(Options::ENABLE_SUBSCRIPT);
    opts.insert(Options::ENABLE_TASKLISTS);

    Parser::new_ext(text, opts)
}

#[test]
fn list_item_is_not_a_table_delimiter_row() {
    let doc = "a | b\n- | -\nx | yy\n";
    let blocks: Vec<_> = parser_with_extensions(doc)
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::Start(tag @ (Tag::Paragraph | Tag::List(_) | Tag::Item | Tag::Table(_))) => {
                Some((tag, &doc[range]))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        blocks,
        [
            (Tag::Paragraph, "a | b\n"),
            (Tag::List(None), "- | -\nx | yy\n"),
            (Tag::Item, "- | -\nx | yy\n"),
        ]
    );
}

#[test]
fn inline_html_escaped_pipe_in_a_table_cell() {
    // A table reads `\|` as `|` before the inlines, so raw HTML in a cell holds a
    // pipe where it is written with a backslash; its range stays what is written.
    for (cell, html) in [
        (r"<a href=\|b>", "<a href=|b>"),
        (r#"<a href="x\|y\|z">"#, r#"<a href="x|y|z">"#),
        (r"<a href=\\|b>", r"<a href=\|b>"),
        (r"<!-- a\|b -->", "<!-- a|b -->"),
        (r"<?a\|b?>", "<?a|b?>"),
    ] {
        let input = format!("| h |\n|---|\n| {cell} |\n");
        let events: Vec<_> = Parser::new_ext(&input, Options::ENABLE_TABLES)
            .into_offset_iter()
            .filter(|(event, _)| matches!(event, Event::InlineHtml(_)))
            .collect();
        let at = input.find('<').unwrap();
        assert_eq!(
            events,
            [(Event::InlineHtml(html.into()), at..at + cell.len())],
            "{input:?}"
        );
    }

    // Outside a table the backslash stays.
    let events: Vec<_> = Parser::new(r"a <a href=\|d>")
        .into_offset_iter()
        .filter(|(event, _)| matches!(event, Event::InlineHtml(_)))
        .collect();
    assert_eq!(events, [(Event::InlineHtml(r"<a href=\|d>".into()), 2..14)]);
}

#[test]
fn footnote_reference_before_a_bracket() {
    // As GitHub reads it: a label no definition answers leaves the footnote reference,
    // and what follows is read anew. A label that is defined makes a link of it.
    let refs = |input: &str| -> Vec<_> {
        Parser::new_ext(input, Options::ENABLE_FOOTNOTES)
            .into_offset_iter()
            .filter(|(event, _)| {
                matches!(
                    event,
                    Event::FootnoteReference(_) | Event::Start(Tag::Link { .. })
                )
            })
            .map(|(event, range)| match event {
                Event::FootnoteReference(label) => (format!("^{label}"), range),
                Event::Start(Tag::Link { dest_url, .. }) => (dest_url.into_string(), range),
                _ => unreachable!(),
            })
            .collect()
    };
    let pair = |text: &str, range: Range<usize>| (text.to_string(), range);
    assert_eq!(
        refs("[^1][l](u)\n\n[^1]: n\n"),
        [pair("^1", 0..4), pair("u", 4..10)]
    );
    assert_eq!(
        refs("x[^1][l](u) y\n\n[^1]: n\n"),
        [pair("^1", 1..5), pair("u", 5..11)]
    );
    assert_eq!(refs("[^1][l]\n\n[^1]: n\n"), [pair("^1", 0..4)]);
    assert_eq!(refs("[^1][r]\n\n[r]: /v\n\n[^1]: n\n"), [pair("/v", 0..7)]);
    assert_eq!(refs("[^1](u)\n\n[^1]: n\n"), [pair("u", 0..7)]);
    assert_eq!(refs("[^x][l](u)\n"), [pair("u", 4..10)]);
    // A footnote label after brackets makes no shortcut of them.
    assert_eq!(
        refs("[r][^1] x\n\n[r]: /v\n\n[^1]: n\n"),
        [pair("^1", 3..7)]
    );
    assert_eq!(
        refs("![r][^1] x\n\n[r]: /i.png\n\n[^1]: n\n"),
        [pair("^1", 4..8)]
    );
    assert_eq!(refs("[r][^9] x\n\n[r]: /v\n"), []);
    assert_eq!(
        refs("[^1][^2]\n\n[^1]: n\n\n[^2]: m\n"),
        [pair("^1", 0..4), pair("^2", 4..8)]
    );
}

#[test]
fn tildes_flank_as_on_github() {
    // Each reading is GitHub's. A run beside punctuation needs whitespace or
    // punctuation on its other side, as for `*`; beside a word it can be intraword.
    for (input, struck) in [
        ("~~a~~b", Some("a")),
        ("a~~b~~c", Some("b")),
        ("~~(a)~~ b", Some("(a)")),
        ("~~a,~~b", None),
        ("a~~,b~~", None),
        ("x~~(y)~~z", None),
        ("~~(a)~~b", None),
        ("~~a ~~", None),
        ("~~ a~~", None),
        ("H~2~O", Some("2")),
        ("a~b~c", Some("b")),
        ("word~e~", Some("e")),
        ("~e~word", Some("e")),
        ("~e~ b", Some("e")),
        ("~5 and ~6", None),
    ] {
        let events: Vec<_> = Parser::new_ext(input, Options::ENABLE_STRIKETHROUGH).collect();
        let start = events
            .iter()
            .position(|event| *event == Event::Start(Tag::Strikethrough));
        let text = start.map(|start| match &events[start + 1] {
            Event::Text(text) => text.as_ref(),
            other => panic!("{other:?}"),
        });
        assert_eq!(text, struck, "{input:?}");
    }
}
