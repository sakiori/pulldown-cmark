// How the fork reads wikilinks where it departs from upstream: what a wikilink closes, where
// its display text starts, and an escaped pipe in a table cell.

use pulldown_cmark::*;

#[test]
fn wikilink_pipe_inside_an_inline() {
    // The pipe splits the raw text even inside an autolink, a code span or
    // inline HTML, whose text after the pipe is the display text; an autolink
    // after the pipe is displayed whole.
    let link = |dest| {
        Event::Start(Tag::Link {
            link_type: LinkType::WikiLink { has_pothole: true },
            dest_url: CowStr::Borrowed(dest),
            title: CowStr::Borrowed(""),
            id: CowStr::Borrowed(""),
        })
    };
    let autolink = Event::Start(Tag::Link {
        link_type: LinkType::Autolink,
        dest_url: CowStr::Borrowed("to:|"),
        title: CowStr::Borrowed(""),
        id: CowStr::Borrowed(""),
    });
    for (input, expected) in [
        (
            "[[<to:|>]]",
            vec![(link("<to:"), 0..10), (Event::Text(">".into()), 7..8)],
        ),
        (
            "[[`a|b`]]",
            vec![(link("`a"), 0..9), (Event::Text("b`".into()), 5..7)],
        ),
        (
            r"[[a|\*b]]",
            vec![(link("a"), 0..9), (Event::Text("*b".into()), 5..7)],
        ),
        (
            "[[`a|b\0c`]]",
            vec![
                (link("`a"), 0..11),
                (Event::Text("b\u{FFFD}c`".into()), 5..9),
            ],
        ),
        (
            "[[a|<to:|>]]",
            vec![
                (link("a"), 0..12),
                (autolink, 4..10),
                (Event::Text("to:|".into()), 5..9),
            ],
        ),
    ] {
        let events: Vec<_> = Parser::new_ext(input, Options::ENABLE_WIKILINKS)
            .into_offset_iter()
            .filter(|(event, _)| matches!(event, Event::Start(Tag::Link { .. }) | Event::Text(_)))
            .collect();
        assert_eq!(events, expected, "{input:?}");
    }
}

#[test]
fn wikilink_escaped_pipe_in_a_table_cell() {
    // A table reads `\|` as `|` before the inlines, so it is the separator, and its
    // backslash lies in neither the target nor the display text. `\\|` reads as
    // `\|`, whose backslash is the target's, as outside a table.
    for (cell, dest, target, display, display_range) in [
        (r"[[page\|alias]]", "page", 2..6, "alias", 8..13),
        (r"![[page\|alias]]", "page", 3..7, "alias", 9..14),
        (r"[[page\|]]", "page", 2..6, "", 8..8),
        (r"[[page\\|alias]]", r"page\", 2..7, "alias", 9..14),
        (r"[[a\|b\|c]]", "a", 2..3, "b", 5..6),
        (r"[[https://a.b\|c]]", "https://a.b", 2..13, "c", 15..16),
        (r"[[a\|\|b]]", "a", 2..3, "|b", 6..8),
        (r"[[<to:a\|b\|c>]]", "<to:a", 2..7, "b", 9..10),
        (r"[[<a href=\|b\|c>]]", "<a href=", 2..10, "b", 12..13),
        ("[[`a\\|b\\|c`]]", "`a", 2..4, "b", 6..7),
    ] {
        for (input, at) in [
            (format!("| {cell} |\n|---|\n"), 2),
            (format!("| h |\n|---|\n| {cell} |\n"), 14),
        ] {
            let opts =
                Options::ENABLE_TABLES | Options::ENABLE_WIKILINKS | Options::ENABLE_AUTOLINKS;
            let mut events = Parser::new_ext(&input, opts).into_offset_iter();
            let (dest_url, range, dest_span) = events
                .by_ref()
                .find_map(|(event, range)| match event {
                    Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                        Some((dest_url, range))
                    }
                    _ => None,
                })
                .map(|(dest_url, range)| {
                    let span = events.link_spans().unwrap().dest_span.clone();
                    (dest_url, range, span)
                })
                .unwrap();
            assert_eq!(dest_url.as_ref(), dest, "{input:?}");
            assert_eq!(range, at..at + cell.len(), "{input:?}");
            assert_eq!(dest_span, at + target.start..at + target.end, "{input:?}");
            let (text, text_range) = events.next().unwrap();
            assert_eq!(text, Event::Text(display.into()), "{input:?}");
            assert_eq!(
                text_range,
                at + display_range.start..at + display_range.end,
                "{input:?}"
            );
        }
    }

    // The rest of a split inline reads its own `\|` the same way.
    for (cell, display) in [
        (r"[[<to:a\|b\|c>]]", ["b", "|c>"]),
        (r"[[<a href=\|b\|c>]]", ["b", "|c>"]),
        (r"[[`a\|b\|c`]]", ["b", "|c`"]),
    ] {
        let input = format!("| {cell} |\n|---|\n");
        let opts = Options::ENABLE_TABLES | Options::ENABLE_WIKILINKS;
        let texts: Vec<_> = Parser::new_ext(&input, opts)
            .into_offset_iter()
            .filter_map(|(event, range)| match event {
                Event::Text(text) => Some((text.into_string(), range)),
                _ => None,
            })
            .collect();
        let (first, second) = (&texts[0], &texts[1]);
        assert_eq!([first.0.as_str(), second.0.as_str()], display, "{input:?}");
        assert_eq!(first.1.end + 1, second.1.start, "{input:?}");
        assert_eq!(input[second.1.clone()], *second.0, "{input:?}");
    }
}

#[test]
fn wikilink_closes_its_brackets() {
    // The wikilink's own opener used to stay open, so a later `](c)` turned the
    // embed into an image of `c`, and a stale `[` took the `]` of an image.
    for (input, expected) in [
        ("![[a]] b](c)", vec![("a", 0..6)]),
        ("![x [[a]] y](z)", vec![("z", 0..15), ("a", 4..9)]),
        ("[x [[a]] y](z)", vec![("a", 3..8)]),
    ] {
        let links: Vec<_> = Parser::new_ext(input, Options::ENABLE_WIKILINKS)
            .into_offset_iter()
            .filter_map(|(event, range)| match event {
                Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                    Some((dest_url, range))
                }
                _ => None,
            })
            .collect();
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(dest, range)| (CowStr::Borrowed(dest), range))
            .collect();
        assert_eq!(links, expected, "{input:?}");
    }
}

#[test]
fn wikilink_opened_inside_an_image() {
    // A `[[` inside the text of an image or a link can't be closed after it; the
    // wikilink used to reach from inside it past its end, taking `x<b>z` along.
    let events: Vec<_> = Parser::new_ext("[![[]z] ]()]]", Options::ENABLE_WIKILINKS)
        .into_offset_iter()
        .filter(|(event, _)| matches!(event, Event::Start(_)))
        .map(|(_, range)| range)
        .collect();
    assert_eq!(events, [0..13, 0..11]);

    let input = "![[[].]c]()]]x<b>z";
    let events: Vec<_> = Parser::new_ext(input, Options::ENABLE_WIKILINKS)
        .into_offset_iter()
        .filter(|(event, _)| !matches!(event, Event::Text(_)))
        .collect();
    let image = Event::Start(Tag::Image {
        link_type: LinkType::Inline,
        dest_url: CowStr::Borrowed(""),
        title: CowStr::Borrowed(""),
        id: CowStr::Borrowed(""),
    });
    assert_eq!(
        events,
        [
            (Event::Start(Tag::Paragraph), 0..18),
            (image, 0..11),
            (Event::End(TagEnd::Image), 0..11),
            (Event::InlineHtml(CowStr::Borrowed("<b>")), 14..17),
            (Event::End(TagEnd::Paragraph), 0..18),
        ]
    );
}

#[test]
fn wikilink_opened_inside_a_reference_image() {
    // An image that a reference forms encloses the `[[` its text starts with, as an
    // inline image does, so the `]]` after it closes no wikilink around it.
    let input = "![[r]a][r][a]]]\n\n[r]: /u\n[a]: /v";
    let links: Vec<_> = Parser::new_ext(input, Options::ENABLE_WIKILINKS)
        .into_offset_iter()
        .filter_map(|(event, range)| match event {
            Event::Start(Tag::Link { link_type, .. } | Tag::Image { link_type, .. }) => {
                Some((link_type, range))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        links,
        [
            (LinkType::Reference, 0..10),
            (LinkType::Shortcut, 2..5),
            (LinkType::Shortcut, 10..13),
        ]
    );
}
