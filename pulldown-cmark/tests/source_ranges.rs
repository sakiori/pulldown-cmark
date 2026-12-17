// The source ranges the fork gives or corrects: of lists, items and task list markers, of
// every link reference definition, and of the destinations and titles of links.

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
fn list_range_starts_at_its_marker() {
    // Like a block quote, a list and its items start at the marker, not at the
    // indentation before it, and the list before them ends at the line's start.
    for (doc, expected) in [
        ("  * a\n  * b\n", vec![2..12, 2..6, 8..12]),
        ("   1) a\n", vec![3..8, 3..8]),
        ("  -\n", vec![2..4, 2..4]),
        ("  - [ ] a\n", vec![2..10, 2..10]),
        ("1. a\n\n  1. b\n", vec![0..13, 0..6, 8..13]),
        ("- a\n * b\n", vec![0..4, 0..4, 5..9, 5..9]),
        ("- a\n    * b\n", vec![0..12, 0..12, 8..12, 8..12]),
        (">   - a\n>   - b\n", vec![4..16, 4..8, 12..16]),
        ("  > - a\n", vec![4..8, 4..8]),
    ] {
        let ranges: Vec<_> = Parser::new_ext(doc, Options::ENABLE_TASKLISTS)
            .into_offset_iter()
            .filter_map(|(event, range)| match event {
                Event::Start(Tag::List(_) | Tag::Item) => Some(range),
                _ => None,
            })
            .collect();
        assert_eq!(ranges, expected, "{doc:?}");
    }
}

#[test]
fn list_offsets_end_before_link_reference_definitions() {
    // Every definition after the list used to be inside its range, except the last.
    for (doc, list) in [
        ("- a\n- b\n\n[x]: /u\n[y]: /v\n[z]: /w\n", "- a\n- b\n\n"),
        ("- a\n- b\n\n[x]: /u\n[y]: /v\nc\n", "- a\n- b\n\n"),
        ("> - a\n> - b\n>\n> [x]: /u\n> [y]: /v\n", "- a\n> - b\n>\n"),
    ] {
        let mut iter = Parser::new(doc).into_offset_iter();
        let ranges: Vec<_> = iter
            .by_ref()
            .filter_map(|(event, range)| match event {
                Event::Start(Tag::List(_) | Tag::Item) => Some(range),
                _ => None,
            })
            .collect();
        assert_eq!(&doc[ranges[0].clone()], list, "{doc:?}");
        assert_eq!(ranges[0].end, ranges.last().unwrap().end, "{doc:?}");
        for (_, def) in iter.reference_definitions().iter() {
            assert!(ranges[0].end <= def.span.start, "{doc:?}");
        }
    }
}

#[test]
fn repeated_link_reference_definition_offsets() {
    // The first definition of a label counts, but every definition has a range.
    let doc = "[x]: /a\n[X]: /b\n> [y]: /c\n\n[x]: /d 'e'\n";
    let mut iter = Parser::new(doc).into_offset_iter();
    iter.by_ref().for_each(drop);
    let defs = iter.reference_definitions();
    let all: Vec<_> = iter
        .source_reference_definitions()
        .iter()
        .map(|(label, def)| (label, &doc[def.span.clone()], def.dest.as_ref()))
        .collect();
    assert_eq!(
        all,
        [
            ("x", "[x]: /a", "/a"),
            ("X", "[X]: /b", "/b"),
            ("y", "[y]: /c", "/c"),
            ("x", "[x]: /d 'e'", "/d"),
        ]
    );
    assert_eq!(defs.get("x").unwrap().dest.as_ref(), "/a");
    assert_eq!(defs.iter().count(), 2);
}

fn link_span_slices<'a, CB: ParserCallbacks<'a>>(
    doc: &'a str,
    mut iter: OffsetIter<'a, CB>,
) -> Vec<(&'a str, Option<&'a str>)> {
    let mut slices = Vec::new();
    while let Some((event, _)) = iter.next() {
        if let Event::Start(Tag::Link { .. } | Tag::Image { .. }) = event {
            slices.push(iter.link_spans().map_or(("<none>", None), |spans| {
                (
                    &doc[spans.dest_span.clone()],
                    spans.title_span.clone().map(|title| &doc[title]),
                )
            }));
        }
    }
    slices
}

#[test]
fn link_destination_and_title_offsets() {
    for (doc, expected) in [
        ("[a](/u \"t\")", vec![("/u", Some("t"))]),
        ("[a](<b c> 'd')", vec![("b c", Some("d"))]),
        ("![i](/p (t))", vec![("/p", Some("t"))]),
        ("[a]() [b](<>)", vec![("", None), ("", None)]),
        ("> [a](/u \"x\n> y\")", vec![("/u", Some("x\n> y"))]),
        (
            "<http://a/b> <me@x.org>",
            vec![("http://a/b", None), ("me@x.org", None)],
        ),
        ("[![i](/p)](/u)", vec![("/u", None), ("/p", None)]),
        (
            "[a][x] [x][] [x] ![x]\n\n[x]: <d e> 't'",
            vec![("d e", Some("t")); 4],
        ),
        (
            "a | b\n-|-\n[c](/u\\|v \"t\") | d",
            vec![("/u\\|v", Some("t"))],
        ),
    ] {
        let iter = parser_with_extensions(doc).into_offset_iter();
        assert_eq!(link_span_slices(doc, iter), expected, "{doc:?}");
    }

    let doc = "[[Page|text]] [[Other]]";
    let iter = Parser::new_ext(doc, Options::ENABLE_WIKILINKS).into_offset_iter();
    assert_eq!(
        link_span_slices(doc, iter),
        [("Page", None), ("Other", None)]
    );

    // A destination that comes from a callback is not in the source.
    let doc = "[a] [b]\n\n[b]: /u";
    let iter = Parser::new_with_broken_link_callback(
        doc,
        Options::empty(),
        Some(|_: BrokenLink<'_>| Some(("/v".into(), "".into()))),
    )
    .into_offset_iter();
    assert_eq!(
        link_span_slices(doc, iter),
        [("<none>", None), ("/u", None)]
    );

    // The innermost link or image that is open.
    let doc = "[![i](/p) a](/u)";
    let mut iter = Parser::new(doc).into_offset_iter();
    let mut dests = Vec::new();
    while let Some((event, _)) = iter.next() {
        let dest = iter.link_spans().map(|spans| &doc[spans.dest_span.clone()]);
        dests.push((event, dest));
    }
    let dests: Vec<_> = dests
        .into_iter()
        .filter(|(event, _)| !matches!(event, Event::Start(Tag::Paragraph)))
        .map(|(_, dest)| dest)
        .collect();
    assert_eq!(
        dests,
        [
            Some("/u"),
            Some("/p"),
            Some("/p"),
            Some("/u"),
            Some("/u"),
            None,
            None
        ]
    );
}

#[test]
fn link_ranges_past_a_block_quote_prefix() {
    // A link or a definition goes on in the next line of a block quote, past its `>`: before
    // a destination, and between a title and the `)` that ends the link.
    for (doc, dest, title) in [
        (">[](b \"\"\n>)", 4..5, Some(7..7)),
        (">[](\n>)", 6..6, None),
    ] {
        let mut iter = Parser::new(doc).into_offset_iter();
        let mut spans = Vec::new();
        while let Some((event, _)) = iter.next() {
            if let Event::Start(Tag::Link { .. }) = event {
                spans.push(iter.link_spans().cloned());
            }
        }
        let expected = (dest, title);
        let spans: Vec<_> = spans
            .into_iter()
            .map(|spans| spans.map(|spans| (spans.dest_span, spans.title_span)))
            .collect();
        assert_eq!(spans, [Some(expected)], "{doc:?}");
    }

    // A definition goes on likewise before its destination and, past a tab as well, before
    // its title.
    for (doc, dest, title) in [
        (">[a]:\n>b", 7..8, None),
        (">[a]: b\n>\t\"t\"", 6..7, Some(11..12)),
        ("[a]: b\t\"t\"", 5..6, Some(8..9)),
    ] {
        let parser = Parser::new(doc);
        let definitions = parser.source_reference_definitions();
        let spans: Vec<_> = definitions
            .iter()
            .map(|(_, definition)| definitions.link_spans(definition).cloned())
            .map(|spans| spans.map(|spans| (spans.dest_span, spans.title_span)))
            .collect();
        assert_eq!(spans, [Some((dest, title))], "{doc:?}");
    }
}

#[test]
fn link_reference_definition_destination_and_title_offsets() {
    let doc = "[a]: /u\n[b]:\n  <c d>\n  \"e\n  f\"\n> [g]: h (i)\n";
    let mut iter = Parser::new(doc).into_offset_iter();
    iter.by_ref().for_each(drop);
    let defs = iter.reference_definitions();
    let source_defs = iter.source_reference_definitions();
    let slices: Vec<_> = ["a", "b", "g"]
        .into_iter()
        .map(|label| {
            let spans = source_defs.link_spans(defs.get(label).unwrap()).unwrap();
            (
                &doc[spans.dest_span.clone()],
                spans.title_span.clone().map(|title| &doc[title]),
            )
        })
        .collect();
    assert_eq!(
        slices,
        [("/u", None), ("c d", Some("e\n  f")), ("h", Some("i"))]
    );
}

#[test]
fn task_list_marker_offsets_inside_parent() {
    // In a loose item the marker is the first child of the paragraph, whose range
    // used to begin after it.
    for (doc, parent) in [
        ("- [ ] a\n\n- [x] b\n", ["[ ] a\n", "[x] b\n"]),
        ("- [ ] a\n- [x] b\n", ["- [ ] a\n", "- [x] b\n"]),
        ("> - [ ] *a*\n>\n> - [x] b", ["[ ] *a*\n", "[x] b"]),
        ("* [ ]\n  a\n* [x]\n  b\n", ["* [ ]\n  a\n", "* [x]\n  b\n"]),
    ] {
        let mut stack = Vec::new();
        let mut parents = Vec::new();
        for (event, range) in parser_with_extensions(doc).into_offset_iter() {
            match event {
                Event::Start(_) => stack.push(range),
                Event::End(_) => {
                    stack.pop();
                }
                Event::TaskListMarker(_) => {
                    let enclosing = stack.last().unwrap();
                    assert!(enclosing.start <= range.start && range.end <= enclosing.end);
                    assert!(doc[range].starts_with('['));
                    parents.push(&doc[enclosing.clone()]);
                }
                _ => {}
            }
        }
        assert_eq!(parents, parent, "{doc:?}");
    }
}

#[test]
fn definitions_and_their_ranges_with_case_sensitive_labels() {
    // Whether labels fold case decides which definition a link takes, never which
    // definitions are listed or where their destinations are.
    for (prefix, doc) in [
        ("", "[x]: /1\n[X]: /2\n[x]: /3\n\n[x] [X]\n"),
        ("> ", "> [x]: /1\n> [X]: /2\n> [x]: /3\n>\n> [x] [X]\n"),
        ("- ", "- [x]: /1\n  [X]: /2\n  [x]: /3\n\n  [x] [X]\n"),
    ] {
        for (options, linked, labels) in [
            (Options::empty(), ["/1", "/1"], 1),
            (Options::CASE_SENSITIVE_REFDEF, ["/1", "/2"], 2),
        ] {
            let mut iter = Parser::new_ext(doc, options).into_offset_iter();
            let mut links = Vec::new();
            while let Some((event, _)) = iter.next() {
                if let Event::Start(Tag::Link { dest_url, .. }) = event {
                    let spans = iter.link_spans().unwrap();
                    links.push((dest_url.into_string(), &doc[spans.dest_span.clone()]));
                }
            }
            let expected: Vec<_> = linked
                .iter()
                .map(|dest| (dest.to_string(), *dest))
                .collect();
            assert_eq!(links, expected, "{prefix:?} {options:?}");

            let source_defs = iter.source_reference_definitions();
            let all: Vec<_> = source_defs
                .iter()
                .map(|(label, def)| {
                    let spans = source_defs.link_spans(def).unwrap();
                    (label, def.dest.as_ref(), &doc[spans.dest_span.clone()])
                })
                .collect();
            assert_eq!(
                all,
                [("x", "/1", "/1"), ("X", "/2", "/2"), ("x", "/3", "/3")],
                "{prefix:?} {options:?}"
            );
            assert_eq!(iter.reference_definitions().iter().count(), labels);
        }
    }
}
