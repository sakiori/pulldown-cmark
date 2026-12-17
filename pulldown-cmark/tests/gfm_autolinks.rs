// Tests for GFM extended autolinks (`Options::ENABLE_AUTOLINKS`). The spec
// examples are those of "Autolinks (extension)" in the GitHub Flavored Markdown
// spec 0.29; the other expectations follow GitHub's renderer, cmark-gfm.

#![cfg(feature = "html")]

use pulldown_cmark::{html, Event, LinkType, Options, Parser, Tag, TagEnd};

fn gfm() -> Options {
    Options::ENABLE_AUTOLINKS
        | Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
}

fn render(input: &str, options: Options) -> String {
    let mut out = String::new();
    html::push_html(&mut out, Parser::new_ext(input, options));
    out
}

fn assert_html(input: &str, expected: &str) {
    assert_eq!(render(input, gfm()), expected, "input: {input:?}");
}

/// Every link as its range, type and destination; its text must be the range.
fn links(input: &str) -> Vec<String> {
    let mut links = vec![];
    let mut open = vec![];
    for (event, range) in Parser::new_ext(input, gfm()).into_offset_iter() {
        match event {
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => open.push((
                format!("{range:?} {link_type:?} {dest_url}"),
                range,
                String::new(),
            )),
            Event::Text(text) => {
                if let Some(link) = open.last_mut() {
                    link.2.push_str(&text);
                }
            }
            Event::End(TagEnd::Link) => {
                let (link, range, text) = open.pop().unwrap();
                assert_eq!(text, input[range].replace('\0', "\u{fffd}"));
                links.push(link);
            }
            _ => {}
        }
    }
    links
}

#[test]
fn gfm_spec_example_1() {
    assert_html(
        "www.commonmark.org\n",
        "<p><a href=\"http://www.commonmark.org\">www.commonmark.org</a></p>\n",
    );
}

#[test]
fn gfm_spec_example_2() {
    assert_html(
        "Visit www.commonmark.org/help for more information.\n",
        "<p>Visit <a href=\"http://www.commonmark.org/help\">www.commonmark.org/help</a> for more information.</p>\n",
    );
}

#[test]
fn gfm_spec_example_3() {
    assert_html(
        "Visit www.commonmark.org.\n\nVisit www.commonmark.org/a.b.\n",
        "<p>Visit <a href=\"http://www.commonmark.org\">www.commonmark.org</a>.</p>\n\
         <p>Visit <a href=\"http://www.commonmark.org/a.b\">www.commonmark.org/a.b</a>.</p>\n",
    );
}

#[test]
fn gfm_spec_example_4() {
    assert_html(
        "www.google.com/search?q=Markup+(business)\n\n\
         www.google.com/search?q=Markup+(business)))\n\n\
         (www.google.com/search?q=Markup+(business))\n\n\
         (www.google.com/search?q=Markup+(business)\n",
        "<p><a href=\"http://www.google.com/search?q=Markup+(business)\">www.google.com/search?q=Markup+(business)</a></p>\n\
         <p><a href=\"http://www.google.com/search?q=Markup+(business)\">www.google.com/search?q=Markup+(business)</a>))</p>\n\
         <p>(<a href=\"http://www.google.com/search?q=Markup+(business)\">www.google.com/search?q=Markup+(business)</a>)</p>\n\
         <p>(<a href=\"http://www.google.com/search?q=Markup+(business)\">www.google.com/search?q=Markup+(business)</a></p>\n",
    );
}

#[test]
fn gfm_spec_example_5() {
    assert_html(
        "www.google.com/search?q=(business))+ok\n",
        "<p><a href=\"http://www.google.com/search?q=(business))+ok\">www.google.com/search?q=(business))+ok</a></p>\n",
    );
}

#[test]
fn gfm_spec_example_6() {
    assert_html(
        "www.google.com/search?q=commonmark&hl=en\n\nwww.google.com/search?q=commonmark&hl;\n",
        "<p><a href=\"http://www.google.com/search?q=commonmark&amp;hl=en\">www.google.com/search?q=commonmark&amp;hl=en</a></p>\n\
         <p><a href=\"http://www.google.com/search?q=commonmark\">www.google.com/search?q=commonmark</a>&amp;hl;</p>\n",
    );
}

#[test]
fn gfm_spec_example_7() {
    assert_html(
        "www.commonmark.org/he<lp\n",
        "<p><a href=\"http://www.commonmark.org/he\">www.commonmark.org/he</a>&lt;lp</p>\n",
    );
}

#[test]
fn gfm_spec_example_8() {
    assert_html(
        "http://commonmark.org\n\n\
         (Visit https://encrypted.google.com/search?q=Markup+(business))\n\n\
         Anonymous FTP is available at ftp://foo.bar.baz.\n",
        "<p><a href=\"http://commonmark.org\">http://commonmark.org</a></p>\n\
         <p>(Visit <a href=\"https://encrypted.google.com/search?q=Markup+(business)\">https://encrypted.google.com/search?q=Markup+(business)</a>)</p>\n\
         <p>Anonymous FTP is available at <a href=\"ftp://foo.bar.baz\">ftp://foo.bar.baz</a>.</p>\n",
    );
}

#[test]
fn gfm_spec_example_9() {
    assert_html(
        "foo@bar.baz\n",
        "<p><a href=\"mailto:foo@bar.baz\">foo@bar.baz</a></p>\n",
    );
}

#[test]
fn gfm_spec_example_10() {
    assert_html(
        "hello@mail+xyz.example isn't valid, but hello+xyz@mail.example is.\n",
        "<p>hello@mail+xyz.example isn't valid, but <a href=\"mailto:hello+xyz@mail.example\">hello+xyz@mail.example</a> is.</p>\n",
    );
}

#[test]
fn gfm_spec_example_11() {
    assert_html(
        "a.b-c_d@a.b\n\na.b-c_d@a.b.\n\na.b-c_d@a.b-\n\na.b-c_d@a.b_\n",
        "<p><a href=\"mailto:a.b-c_d@a.b\">a.b-c_d@a.b</a></p>\n\
         <p><a href=\"mailto:a.b-c_d@a.b\">a.b-c_d@a.b</a>.</p>\n\
         <p>a.b-c_d@a.b-</p>\n\
         <p>a.b-c_d@a.b_</p>\n",
    );
}

#[test]
fn events_have_the_address_as_range() {
    let input = "x www.a.org/p, https://b.org/q. foo@c.org mailto:d@e.org xmpp:f@g.org/r";
    assert_eq!(
        links(input),
        vec![
            "2..13 Autolink http://www.a.org/p",
            "15..30 Autolink https://b.org/q",
            "32..41 Email foo@c.org",
            "42..56 Autolink mailto:d@e.org",
            "57..71 Autolink xmpp:f@g.org/r",
        ]
    );
    let events: Vec<_> = Parser::new_ext("www.a.org", gfm()).collect();
    assert!(matches!(
        &events[1],
        Event::Start(Tag::Link { title, id, .. }) if title.is_empty() && id.is_empty()
    ));
}

#[test]
fn delimiters_in_an_address_are_not_emphasis() {
    let input = "see https://example.org/a_b_ for details";
    assert_eq!(links(input), ["4..27 Autolink https://example.org/a_b"]);
    assert_html(
        input,
        "<p>see <a href=\"https://example.org/a_b\">https://example.org/a_b</a>_ for details</p>\n",
    );
    assert_html(
        "www.a.org/*x*/`y`/~~z~~/[w]",
        "<p><a href=\"http://www.a.org/*x*/%60y%60/~~z~~/%5Bw%5D\">www.a.org/*x*/`y`/~~z~~/[w]</a></p>\n",
    );
}

#[test]
fn emphasis_around_an_address() {
    assert_html(
        "*https://a.org* _www.b.org/_ **c@d.org** _e@f.org_ ~~www.g.org~~",
        "<p><em><a href=\"https://a.org\">https://a.org</a></em> \
         <em><a href=\"http://www.b.org/\">www.b.org/</a></em> \
         <strong><a href=\"mailto:c@d.org\">c@d.org</a></strong> \
         <em><a href=\"mailto:e@f.org\">e@f.org</a></em> \
         <del><a href=\"http://www.g.org\">www.g.org</a></del></p>\n",
    );
    // As on GitHub, a closing `_` right after the host is an underscore in its
    // last segment, which makes the domain invalid unless it ends the block.
    assert_html(
        "_www.b.org_ _https://a.org_",
        "<p><em>www.b.org</em> <em><a href=\"https://a.org\">https://a.org</a></em></p>\n",
    );
    assert_html("_https://a.org_ x", "<p><em>https://a.org</em> x</p>\n");
}

#[test]
fn not_in_code_spans_html_or_link_brackets() {
    assert_html(
        "`https://a.org` <span title=\"www.b.org\">x</span> <https://c.org>",
        "<p><code>https://a.org</code> <span title=\"www.b.org\">x</span> \
         <a href=\"https://c.org\">https://c.org</a></p>\n",
    );
    assert_html(
        "[https://a.org](/u) [see www.b.org][r] ![c@d.org](i.png) [x *e@f.org*](/v) [www.g.org\n\n[r]: /r",
        "<p><a href=\"/u\">https://a.org</a> <a href=\"/r\">see www.b.org</a> \
         <img src=\"i.png\" alt=\"c@d.org\" /> <a href=\"/v\">x <em>e@f.org</em></a> [www.g.org</p>\n",
    );
    // a closed bracket no longer counts
    assert_html(
        "[x] www.a.org",
        "<p>[x] <a href=\"http://www.a.org\">www.a.org</a></p>\n",
    );
    // email addresses are found in text, so only a link's text keeps them out
    assert_html(
        "[a@b.cd] [e@f.gh",
        "<p>[<a href=\"mailto:a@b.cd\">a@b.cd</a>] [<a href=\"mailto:e@f.gh\">e@f.gh</a></p>\n",
    );
}

#[test]
fn unmatched_underscores_are_text_of_an_email() {
    assert_html(
        "_a@b.cd x_y@z.ab __c@d.ef",
        "<p><a href=\"mailto:_a@b.cd\">_a@b.cd</a> <a href=\"mailto:x_y@z.ab\">x_y@z.ab</a> \
         <a href=\"mailto:__c@d.ef\">__c@d.ef</a></p>\n",
    );
    // As on GitHub, the local part reaches back over an unmatched `_` run.
    assert_eq!(links("x a._x@y.z"), ["2..10 Email a._x@y.z"]);
    assert_html(
        "x a._._b@c.de",
        "<p>x <a href=\"mailto:a._._b@c.de\">a._._b@c.de</a></p>\n",
    );
    assert_html(
        "x a._@b.cd",
        "<p>x <a href=\"mailto:a._@b.cd\">a._@b.cd</a></p>\n",
    );
    // but not over emphasis
    assert_html(
        "*a.b*_x@y.z _a.b_.x@y.z",
        "<p><em>a.b</em><a href=\"mailto:_x@y.z\">_x@y.z</a> \
         <em>a.b</em><a href=\"mailto:.x@y.z\">.x@y.z</a></p>\n",
    );
    // nor past the address before it
    assert_html(
        "a@b.c.d._x@y.z",
        "<p><a href=\"mailto:a@b.c.d\">a@b.c.d</a><a href=\"mailto:._x@y.z\">._x@y.z</a></p>\n",
    );
    // an unmatched `_` after the domain makes it invalid
    assert_html("a_b@c.de_", "<p>a_b@c.de_</p>\n");
}

#[test]
fn an_address_takes_the_items_after_its_start() {
    // a code span opened inside an address belongs to the address
    assert_html(
        "https://a.org/`x` y`",
        "<p><a href=\"https://a.org/%60x%60\">https://a.org/`x`</a> y`</p>\n",
    );
    // a code span opened before it takes it
    assert_html(
        "`x https://a.org/` y`",
        "<p><code>x https://a.org/</code> y`</p>\n",
    );
    assert_html(
        "https://a.org/&#123; https://a.org/&amp;",
        "<p><a href=\"https://a.org/&amp;#123\">https://a.org/&amp;#123</a>; \
         <a href=\"https://a.org/\">https://a.org/</a>&amp;</p>\n",
    );
    // the backslash of a hard break is part of the address
    assert_html(
        "https://a.org/x\\\nnext",
        "<p><a href=\"https://a.org/x%5C\">https://a.org/x\\</a>\nnext</p>\n",
    );
}

#[test]
fn www_needs_a_boundary_and_a_domain() {
    assert_html(
        "x.www.a.org (www.b.org) *www.c.org* xwww.d.org WWW.e.org www.f www.g_h.i www.j.k_l www.m_n.o.p",
        "<p>x.www.a.org (<a href=\"http://www.b.org\">www.b.org</a>) \
         <em><a href=\"http://www.c.org\">www.c.org</a></em> xwww.d.org WWW.e.org \
         <a href=\"http://www.f\">www.f</a> www.g_h.i www.j.k_l <a href=\"http://www.m_n.o.p\">www.m_n.o.p</a></p>\n",
    );
    assert_html(
        "> quote\n>www.a.org\n\n- [ ] www.b.org\n\n# www.c.org",
        "<blockquote>\n<p>quote\n<a href=\"http://www.a.org\">www.a.org</a></p>\n</blockquote>\n\
         <ul>\n<li><input disabled=\"\" type=\"checkbox\"/>\n<a href=\"http://www.b.org\">www.b.org</a></li>\n</ul>\n\
         <h1><a href=\"http://www.c.org\">www.c.org</a></h1>\n",
    );
}

#[test]
fn domain_rules() {
    // Each reading is cmark-gfm's, by GitHub's Markdown API in `gfm` mode; its `markdown`
    // mode also runs an autolinker of its own over the text. A domain is read up to the first
    // character that is not ASCII or not allowed in a host. `www.`'s period is its first.
    for (input, expected) in [
        // nothing else is needed after `www.`, even a period, but something is
        ("www.x", r#"<a href="http://www.x">www.x</a>"#),
        ("a www.x b", r#"a <a href="http://www.x">www.x</a> b"#),
        ("(www.x) y", r#"(<a href="http://www.x">www.x</a>) y"#),
        ("www.x-y z", r#"<a href="http://www.x-y">www.x-y</a> z"#),
        ("www.-x y", r#"<a href="http://www.-x">www.-x</a> y"#),
        ("www.x/ y", r#"<a href="http://www.x/">www.x/</a> y"#),
        (r"www.x\y z", r#"<a href="http://www.x%5Cy">www.x\y</a> z"#),
        (r"www.\x y", r#"<a href="http://www.%5Cx">www.\x</a> y"#),
        ("www.x? y", r#"<a href="http://www.x">www.x</a>? y"#),
        ("www.x. y", r#"<a href="http://www.x">www.x</a>. y"#),
        ("www.a.", r#"<a href="http://www.a">www.a</a>."#),
        ("www.", "www."),
        ("x www.", "x www."),
        ("www. x", r#"<a href="http://www">www</a>. x"#),
        ("www.. x", r#"<a href="http://www">www</a>.. x"#),
        ("*www.*", r#"<em><a href="http://www">www</a>.</em>"#),
        // no underscore in the last two segments
        ("www.x_y z", "www.x_y z"),
        ("www.x_ y", "www.x_ y"),
        ("www._x y", "www._x y"),
        ("www.x_y.z w", "www.x_y.z w"),
        (
            "www.a_b.c.d e",
            r#"<a href="http://www.a_b.c.d">www.a_b.c.d</a> e"#,
        ),
        ("https://x_ y", "https://x_ y"),
        ("https://x_y.z w", "https://x_y.z w"),
        // but the last byte of the block's content is not looked at
        ("www.x_", r#"<a href="http://www.x">www.x</a>_"#),
        ("www.ab_", r#"<a href="http://www.ab">www.ab</a>_"#),
        ("https://x_", r#"<a href="https://x">https://x</a>_"#),
        ("www.x_y", "www.x_y"),
        ("www.a_b.c.", "www.a_b.c."),
        ("https://a_b.c.", "https://a_b.c."),
        ("www.x_.", "www.x_."),
        // and no boundary but those of the spec makes a `www.` link
        (",www.x.org y", ",www.x.org y"),
        (
            "www.a_b.c. d",
            r#"<a href="http://www.a_b.c">www.a_b.c</a>. d"#,
        ),
        ("www.x_|b", "www.x_|b"),
        (
            "www.x_ a@b.cd",
            r#"www.x_ <a href="mailto:a@b.cd">a@b.cd</a>"#,
        ),
        (
            "www.a_b@c.de",
            r#"<a href="mailto:www.a_b@c.de">www.a_b@c.de</a>"#,
        ),
        // nor anything from the first character that is not ASCII
        ("www.é y", r#"<a href="http://www.%C3%A9">www.é</a> y"#),
        (
            "www.é_x y",
            r#"<a href="http://www.%C3%A9_x">www.é_x</a> y"#,
        ),
        ("www.x_é y", "www.x_é y"),
        // nor anything after the eleventh period
        ("www.1.2.3.4.5.6.7.8.9.a_b c", "www.1.2.3.4.5.6.7.8.9.a_b c"),
        (
            "www.1.2.3.4.5.6.7.8.9.10.a_b c",
            r#"<a href="http://www.1.2.3.4.5.6.7.8.9.10.a_b">www.1.2.3.4.5.6.7.8.9.10.a_b</a> c"#,
        ),
    ] {
        assert_html(input, &format!("<p>{expected}</p>\n"));
    }
    assert_html("www.\nb", "<p><a href=\"http://www\">www</a>.\nb</p>\n");
    // A block's content leaves out a heading's closing sequence and underline, and keeps
    // a form feed, which is no whitespace to an address either.
    for (input, expected) in [
        ("www.\n===", "<h1>www.</h1>"),
        ("# www. #", "<h1>www.</h1>"),
        ("www.a_b.c.\n---", "<h2>www.a_b.c.</h2>"),
        (
            "# www.x_ #",
            r#"<h1><a href="http://www.x">www.x</a>_</h1>"#,
        ),
        ("# www.x_", r#"<h1><a href="http://www.x">www.x</a>_</h1>"#),
        (
            "www.x_\n===",
            r#"<h1><a href="http://www.x">www.x</a>_</h1>"#,
        ),
        (
            "www.x_\n---",
            r#"<h2><a href="http://www.x">www.x</a>_</h2>"#,
        ),
        // a backslash passes over the next byte, and a second one ends the domain
        (
            r"www.a\\_b c",
            r#"<p><a href="http://www.a%5C%5C_b">www.a\\_b</a> c</p>"#,
        ),
        ("www.y_\x0c", "<p>www.y_</p>"),
        (
            "www.a\x0cb c",
            "<p><a href=\"http://www.a%0Cb\">www.a\x0cb</a> c</p>",
        ),
    ] {
        assert_html(input, &format!("{expected}\n"));
    }
    let cell = |html: &str| {
        format!("<table><thead><tr><th>h</th></tr></thead><tbody>\n<tr><td>{html}</td></tr>\n</tbody></table>\n")
    };
    assert_html("| h |\n|---|\n| www. |\n", &cell("www."));
    assert_html(
        "| h |\n|---|\n| www.x |\n",
        &cell(r#"<a href="http://www.x">www.x</a>"#),
    );
    assert_html(
        "| h |\n|---|\n| www.x_ |\n",
        &cell(r#"<a href="http://www.x">www.x</a>_"#),
    );
}

#[test]
fn url_schemes() {
    assert_html(
        "HTTPS://a.org xhttp://b.org 1http://c.org http://localhost https:// http://-d.org gopher://e.org",
        "<p><a href=\"HTTPS://a.org\">HTTPS://a.org</a> xhttp://b.org \
         1<a href=\"http://c.org\">http://c.org</a> <a href=\"http://localhost\">http://localhost</a> \
         https:// http://-d.org gopher://e.org</p>\n",
    );
}

#[test]
fn email_schemes_and_boundaries() {
    assert_html(
        "at:a@b.org mmmailto:c@d.org mailto:e@f.org/x xmpp:g@h.org/i.j. k@l.org/m@n.org o@p.org1",
        "<p>at:<a href=\"mailto:a@b.org\">a@b.org</a> mmmailto:<a href=\"mailto:c@d.org\">c@d.org</a> \
         <a href=\"mailto:e@f.org\">mailto:e@f.org</a>/x \
         <a href=\"xmpp:g@h.org/i.j\">xmpp:g@h.org/i.j</a>. \
         <a href=\"mailto:k@l.org\">k@l.org</a>/<a href=\"mailto:m@n.org\">m@n.org</a> o@p.org1</p>\n",
    );
}

#[test]
fn in_table_cells() {
    assert_html(
        "| a | b |\n| --- | --- |\n| https://a.org www.b.org | c@d.org |\n",
        "<table><thead><tr><th>a</th><th>b</th></tr></thead><tbody>\n<tr>\
         <td><a href=\"https://a.org\">https://a.org</a> <a href=\"http://www.b.org\">www.b.org</a></td>\
         <td><a href=\"mailto:c@d.org\">c@d.org</a></td></tr>\n</tbody></table>\n",
    );
}

#[test]
fn nul_is_replaced() {
    assert_eq!(
        links("https://a.org/\0x"),
        ["0..16 Autolink https://a.org/\u{fffd}x"]
    );
}

#[test]
fn off_without_the_option() {
    let input = "www.a.org https://b.org c@d.org\n";
    let plain = "<p>www.a.org https://b.org c@d.org</p>\n";
    assert_eq!(render(input, Options::empty()), plain);
    assert_eq!(render(input, gfm() - Options::ENABLE_AUTOLINKS), plain);
}

#[test]
fn not_an_address_keeps_its_text_whole() {
    let events: Vec<_> = Parser::new_ext("[see https://a.org]", gfm()).collect();
    assert_eq!(
        events,
        vec![
            Event::Start(Tag::Paragraph),
            Event::Text("[".into()),
            Event::Text("see ".into()),
            Event::Text("https://a.org".into()),
            Event::Text("]".into()),
            Event::End(TagEnd::Paragraph),
        ]
    );
}

/// The text and destination of every extended autolink with `options`.
fn autolinks(input: &str, options: Options) -> Vec<(String, String)> {
    let (mut links, mut open) = (vec![], vec![]);
    for (event, range) in Parser::new_ext(input, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Link {
                link_type: LinkType::Autolink | LinkType::Email,
                dest_url,
                ..
            }) if !input[range.clone()].starts_with('<') => {
                open.push(Some((input[range].to_string(), dest_url.to_string())))
            }
            Event::Start(Tag::Link { .. }) => open.push(None),
            Event::End(TagEnd::Link) => links.extend(open.pop().unwrap()),
            _ => {}
        }
    }
    links
}

#[test]
fn addresses_after_other_inlines() {
    let options = Options::ENABLE_AUTOLINKS
        | Options::ENABLE_WIKILINKS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH
        | Options::ENABLE_STRIKETHROUGH;
    let www = || vec![("www.a.org".to_string(), "http://www.a.org".to_string())];
    for input in [
        "[[Page]] www.a.org",
        "[[Page|text]] www.a.org",
        "![[s.pdf]] www.a.org",
        "[[Page]]\nwww.a.org",
        "www.a.org [[Page]]",
        "[^1] www.a.org\n\n[^1]: x",
        "$x$ www.a.org",
        "<b>x</b> www.a.org",
        "~~x~~ www.a.org",
        "[x](/u) www.a.org",
        "![x](/u) www.a.org",
    ] {
        assert_eq!(autolinks(input, options), www(), "input: {input:?}");
    }
    for (input, link) in [
        ("[[Page]] https://a.org", ("https://a.org", "https://a.org")),
        (
            "![[s.pdf]] https://a.org",
            ("https://a.org", "https://a.org"),
        ),
        ("[[Page]] a@b.co", ("a@b.co", "a@b.co")),
    ] {
        let link = (link.0.to_string(), link.1.to_string());
        assert_eq!(autolinks(input, options), [link], "input: {input:?}");
    }
    // a wikilink's own target is never autolinked, and an open `[` still counts
    assert_eq!(autolinks("[[www.a.org]] [x www.b.org", options), []);
}

#[test]
fn addresses_in_an_image_around_a_wikilink_opener() {
    // An image formed around a wikilink's opener nests items past its end; the
    // addresses among them must not be read past the image.
    let options = Options::ENABLE_WIKILINKS | Options::ENABLE_AUTOLINKS;
    for input in ["![[[].]c]()]]x@y.z", "![[[].]c]()]]https://a.org"] {
        Parser::new_ext(input, options).for_each(drop);
    }
}

#[test]
fn link_spans_are_the_address() {
    let input = "www.a.org/p, https://b.org/q. c@d.org mailto:e@f.org xmpp:g@h.org/r";
    let mut iter = Parser::new_ext(input, gfm()).into_offset_iter();
    let mut spans = vec![];
    while let Some((event, range)) = iter.next() {
        if let Event::Start(Tag::Link { .. }) = event {
            let link_spans = iter.link_spans().cloned().unwrap();
            assert_eq!(link_spans.dest_span, range);
            assert_eq!(link_spans.title_span, None);
            spans.push(&input[link_spans.dest_span]);
        }
    }
    assert_eq!(
        spans,
        [
            "www.a.org/p",
            "https://b.org/q",
            "c@d.org",
            "mailto:e@f.org",
            "xmpp:g@h.org/r"
        ]
    );
}

/// The links and text of `input` from byte `at` on, as they read at their ranges.
fn read_from(input: &str, at: usize) -> Vec<String> {
    let mut read = vec![];
    let mut iter = Parser::new_ext(input, gfm()).into_offset_iter();
    while let Some((event, range)) = iter.next() {
        let start = range.start.wrapping_sub(at);
        let end = range.end.wrapping_sub(at);
        match event {
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                ..
            }) => {
                let span = iter.link_spans().unwrap().dest_span.clone();
                let span = &input[span];
                read.push(format!("{start}..{end} {link_type:?} {dest_url} {span}"));
            }
            Event::Text(text) if range.start >= at && !text.is_empty() => {
                read.push(format!("{start}..{end} {text}"));
            }
            _ => {}
        }
    }
    read
}

#[test]
fn an_escaped_pipe_in_a_table_cell() {
    // A table reads `\|` as `|` before the inlines, so an address in a cell has a pipe
    // where it is written with a backslash: not in its destination or text, but in its
    // range and its address as written. Each reading is GitHub's, by its Markdown API.
    for (cell, expected) in [
        (
            r"https://x.org/a\|b",
            &[
                r"0..18 Autolink https://x.org/a|b https://x.org/a\|b",
                "0..15 https://x.org/a",
                "16..18 |b",
            ][..],
        ),
        (
            r"www.x.org/a\|b\|c",
            &[
                r"0..17 Autolink http://www.x.org/a|b|c www.x.org/a\|b\|c",
                "0..11 www.x.org/a",
                "12..14 |b",
                "15..17 |c",
            ],
        ),
        (
            r"https://x.org/a\|",
            &[
                r"0..17 Autolink https://x.org/a| https://x.org/a\|",
                "0..15 https://x.org/a",
                "16..17 |",
            ],
        ),
        // `\\|` reads as `\|`, and an address keeps a backslash
        (
            r"https://x.org/a\\|b",
            &[
                r"0..19 Autolink https://x.org/a\|b https://x.org/a\\|b",
                r"0..16 https://x.org/a\",
                "17..19 |b",
            ],
        ),
        (
            r"https://x.org/a\|b@c.de",
            &[
                r"0..23 Autolink https://x.org/a|b@c.de https://x.org/a\|b@c.de",
                "0..15 https://x.org/a",
                "16..23 |b@c.de",
            ],
        ),
        (
            r"<https://x.org/a\|b>",
            &[
                r"0..20 Autolink https://x.org/a|b https://x.org/a\|b",
                "1..16 https://x.org/a",
                "17..19 |b",
            ],
        ),
        (
            r"<a\|b@x.org>",
            &[
                r"0..12 Email a|b@x.org a\|b@x.org",
                "1..2 a",
                "3..11 |b@x.org",
            ],
        ),
        (
            r"<\|b@x.org>",
            &[r"0..11 Email |b@x.org \|b@x.org", "2..10 |b@x.org"],
        ),
        // a pipe is in no bare email address: it ends one and starts another's text
        (
            r"a@x.org\|b",
            &["0..7 Email a@x.org a@x.org", "0..7 a@x.org", "8..10 |b"],
        ),
        (
            r"a\|b@x.org",
            &[
                "0..1 a",
                "2..3 |",
                "3..10 Email b@x.org b@x.org",
                "3..10 b@x.org",
            ],
        ),
    ] {
        let body = format!("| h |\n|---|\n| {cell} |\n");
        assert_eq!(read_from(&body, 14), expected, "{body:?}");
        let head = format!("| {cell} |\n|---|\n");
        assert_eq!(read_from(&head, 2), expected, "{head:?}");
    }

    // Outside a table the backslash stays in an address.
    for (input, expected) in [
        (
            r"https://x.org/a\|b",
            &[
                r"0..18 Autolink https://x.org/a\|b https://x.org/a\|b",
                r"0..18 https://x.org/a\|b",
            ][..],
        ),
        (
            r"<https://x.org/a\|b>",
            &[
                r"0..20 Autolink https://x.org/a\|b https://x.org/a\|b",
                r"1..19 https://x.org/a\|b",
            ],
        ),
        (r"<a\|b@x.org>", &["0..1 <", "1..2 a"]),
    ] {
        let read = read_from(input, 0);
        assert_eq!(read[..expected.len()], *expected, "{input:?}");
    }
}

#[test]
fn the_option_shares_its_bit_with_no_other() {
    // Upstream numbers its options in order, and a later one could take this bit.
    let others = Options::all()
        .iter_names()
        .filter(|(name, _)| *name != "ENABLE_AUTOLINKS");
    for (name, option) in others {
        // `ENABLE_GFM` and the like may be unions of other options, never of this one.
        assert!(!option.contains(Options::ENABLE_AUTOLINKS), "{name}");
    }
}
