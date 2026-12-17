//! Where a link's destination and title are in the source, and the link reference
//! definitions of a document as its source has them. This file is the downstream fork's
//! own. Upstream's scanners return what they return upstream; the ranges are found here,
//! from where a link or a definition starts, with upstream's scanners. Upstream's code
//! reaches this file where it has made a link (`set_dest`, `inline_link_spans` with `set`,
//! `set_reference_link_spans`), where the first pass has parsed a definition
//! (`push_source_refdef`), and in the field `source_links` of `Allocations`.

use alloc::vec::Vec;
use core::ops::Range;

use super::{
    skip_container_prefixes, Allocations, Item, ItemBody, LinkDef, LinkIndex, OffsetIter, Parser,
    ParserCallbacks, ParserInner, LINK_MAX_NESTED_PARENS,
};
use crate::{
    scanners::*,
    strings::CowStr,
    tree::{Tree, TreeIndex},
    Options,
};

/// Source ranges of the destination and title of a link, an image or a reference
/// definition, as given by [`OffsetIter::link_spans`] and
/// [`SourceRefDefs::link_spans`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LinkSpans {
    /// The destination as written, inside the `<` and `>` of an angle-bracketed
    /// destination or an autolink. An empty destination has an empty range where it is.
    /// For a wikilink, the page name.
    pub dest_span: Range<usize>,
    /// The title inside its delimiters, or `None` without a title.
    pub title_span: Option<Range<usize>>,
}

/// Every link reference definition of a document in source order, with the source ranges
/// of its destination and title.
///
/// Unlike [`RefDefs`](crate::RefDefs), this includes a definition whose label an earlier
/// definition already defined. Such a definition defines nothing, since links and
/// [`RefDefs::get`](crate::RefDefs::get) use the first one, but it is part of the source
/// all the same.
#[derive(Clone, Debug, Default)]
pub struct SourceRefDefs<'input>(Vec<(CowStr<'input>, LinkDef<'input>, LinkSpans)>);

impl<'input> SourceRefDefs<'input> {
    pub(crate) fn push(&mut self, label: CowStr<'input>, def: LinkDef<'input>, spans: LinkSpans) {
        self.0.push((label, def, spans));
    }

    /// Provides an iterator over every definition, in source order, as its label and
    /// what it defines.
    pub fn iter<'s>(&'s self) -> impl Iterator<Item = (&'s str, &'s LinkDef<'input>)> {
        self.0.iter().map(|(label, def, _)| (label.as_ref(), def))
    }

    /// Returns the source ranges of the destination and title of a definition of this
    /// document, such as one returned by [`iter`](Self::iter) or by
    /// [`RefDefs::get`](crate::RefDefs::get).
    pub fn link_spans(&self, def: &LinkDef<'_>) -> Option<&LinkSpans> {
        // Definitions are disjoint and recorded in source order, so their destinations are
        // sorted, and the first destination at or after the start of `def` is its own.
        let ix = self
            .0
            .partition_point(|(_, _, spans)| spans.dest_span.start < def.span.start);
        self.0
            .get(ix)
            .map(|(_, _, spans)| spans)
            .filter(|spans| spans.dest_span.end <= def.span.end)
    }
}

/// What the parser keeps for this file: the ranges of each link and the definitions.
#[derive(Clone, Default)]
pub(crate) struct SourceLinks<'input> {
    /// Indexed like the links of `Allocations`; `None` where the destination is not in
    /// the source.
    spans: Vec<Option<LinkSpans>>,
    refdefs: SourceRefDefs<'input>,
}

impl SourceLinks<'_> {
    /// Records the ranges of the link at `ix`, or that it has none.
    pub(super) fn set(&mut self, ix: LinkIndex, spans: Option<LinkSpans>) {
        if self.spans.len() <= ix.0 {
            self.spans.resize(ix.0 + 1, None);
        }
        self.spans[ix.0] = spans;
    }

    /// Records the range of the destination of the link at `ix`, which has no title: an
    /// autolink or a wikilink.
    pub(super) fn set_dest(&mut self, ix: LinkIndex, dest_span: Range<usize>) {
        let spans = LinkSpans {
            dest_span,
            title_span: None,
        };
        self.set(ix, Some(spans));
    }
}

impl Allocations<'_> {
    /// Gives the link at `ix`, a reference whose id is the label it resolved to, the ranges
    /// of that label's definition. It gets none if its destination came from a callback.
    pub(super) fn set_reference_link_spans(&mut self, ix: LinkIndex) {
        let def = self.refdefs.get(&self.links[ix.0].3);
        let spans = def.and_then(|def| self.source_links.refdefs.link_spans(def));
        let spans = spans.cloned();
        self.source_links.set(ix, spans);
    }
}

/// Skips what may stand between two parts of a link or of a definition, as upstream's
/// `scan_inline_link` and `scan_refdef` do for one they accept: whitespace with at most
/// one line ending, and after it the prefixes of the containers the line is in.
fn skip_separator(tree: &Tree<Item>, options: Options, bytes: &[u8], mut ix: usize) -> usize {
    ix += scan_while(&bytes[ix..], is_ascii_whitespace_no_nl);
    if let Some(eol) = scan_eol(&bytes[ix..]) {
        ix += eol;
        ix += skip_container_prefixes(tree, &bytes[ix..], options);
    }
    ix + scan_while(&bytes[ix..], is_ascii_whitespace_no_nl)
}

/// Whether `open..=close` are the delimiters of a title.
fn delimits_title(bytes: &[u8], open: usize, close: usize) -> bool {
    open < close
        && matches!(
            (bytes[open], bytes[close]),
            (b'"', b'"') | (b'\'', b'\'') | (b'(', b')')
        )
}

impl<'input> ParserInner<'input> {
    /// Returns the ranges of the destination and title of the inline link that
    /// `scan_inline_link` accepted after the `]` at `close`, and that ends at `end`. It
    /// follows that function's steps up to the title.
    pub(super) fn inline_link_spans(
        &self,
        text: &'input str,
        close: TreeIndex,
        end: usize,
    ) -> Option<LinkSpans> {
        let bytes = text.as_bytes();
        let skip = |ix| skip_separator(&self.tree, self.options, bytes, ix);
        let spans = (|| {
            // past the `(`
            let ix = skip(self.tree[close].item.end + 1);
            let (dest_length, dest) = scan_link_dest(text, ix, LINK_MAX_NESTED_PARENS)?;
            let dest_start = ix + usize::from(bytes.get(ix) == Some(&b'<'));
            // What follows is the `)` that ends the link or a title. Between a title and
            // that `)` stands only a separator: whitespace and the `>` of block quotes,
            // none of which ends a title.
            let ix = skip(ix + dest_length);
            let title_span = if ix == end - 1 {
                None
            } else {
                let is_separator = |c| is_ascii_whitespace(c) || c == b'>';
                let title_end = end - 2 - scan_rev_while(&bytes[..end - 1], is_separator);
                delimits_title(bytes, ix, title_end).then_some(ix + 1..title_end)
            };
            (title_span.is_some() || ix == end - 1).then_some(LinkSpans {
                dest_span: dest_start..dest_start + dest.len(),
                title_span,
            })
        })();
        // These steps are a copy of upstream's, which has just accepted the link.
        debug_assert!(
            spans.is_some(),
            "the ranges of an inline link ending at {end}"
        );
        spans
    }
}

impl<'input> Allocations<'input> {
    /// In the first pass, records the definition it has just parsed, `def` of `label`,
    /// with the ranges of its destination and title. `tree` is as it was when the
    /// definition was scanned, so that the containers of its lines are the same.
    pub(crate) fn push_source_refdef(
        &mut self,
        tree: &Tree<Item>,
        options: Options,
        text: &'input str,
        label: &CowStr<'input>,
        def: &LinkDef<'input>,
    ) {
        let spans = refdef_spans(tree, options, text, def);
        // These steps are a copy of upstream's, which has just accepted the definition.
        debug_assert!(
            spans.is_some(),
            "the ranges of the definition at {:?}",
            def.span
        );
        if let Some(spans) = spans {
            let refdefs = &mut self.source_links.refdefs;
            refdefs.push(label.clone(), def.clone(), spans);
        }
    }
}

/// Returns the ranges of the destination and title of a definition the first pass accepted,
/// following the steps of its `scan_refdef`, or `None` if they do not end where it ended.
fn refdef_spans(
    tree: &Tree<Item>,
    options: Options,
    text: &str,
    def: &LinkDef<'_>,
) -> Option<LinkSpans> {
    let bytes = text.as_bytes();
    // The label ends at the first `]` no backslash escapes, and `:` follows it.
    let mut ix = def.span.start + 1;
    while *bytes.get(ix)? != b']' {
        ix += 1 + usize::from(bytes[ix] == b'\\');
    }
    let ix = skip_separator(tree, options, bytes, ix + 2);
    let (dest_length, dest) = scan_link_dest(text, ix, LINK_MAX_NESTED_PARENS)?;
    let dest_start = ix + usize::from(bytes.get(ix) == Some(&b'<'));
    let dest_end = ix + dest_length;
    // A title is the last thing in a definition.
    let title_span = if def.title.is_some() {
        let open = skip_separator(tree, options, bytes, dest_end);
        if !delimits_title(bytes, open, def.span.end - 1) {
            return None;
        }
        Some(open + 1..def.span.end - 1)
    } else if dest_end == def.span.end {
        None
    } else {
        return None;
    };
    Some(LinkSpans {
        dest_span: dest_start..dest_start + dest.len(),
        title_span,
    })
}

impl<'input, CB: ParserCallbacks<'input>> Parser<'input, CB> {
    /// Returns every link reference definition of the document in source order, with
    /// the source ranges of its destination and title.
    pub fn source_reference_definitions(&self) -> &SourceRefDefs<'input> {
        &self.inner.allocs.source_links.refdefs
    }
}

impl<'a, CB: ParserCallbacks<'a>> OffsetIter<'a, CB> {
    /// Returns every link reference definition of the document in source order, with
    /// the source ranges of its destination and title.
    pub fn source_reference_definitions(&self) -> &SourceRefDefs<'a> {
        self.parser.source_reference_definitions()
    }

    /// Returns the source ranges of the destination and title of the innermost link or
    /// image that has started and not yet ended: the one whose [`Event::Start`](crate::Event::Start) was
    /// returned last, or that encloses the event returned last.
    ///
    /// For a reference link or image, these are the ranges in its definition. Returns
    /// `None` outside links and images, and for a link whose destination does not come
    /// from the source but from a [`ParserCallbacks::handle_broken_link`] callback.
    ///
    /// ```
    /// use pulldown_cmark::{Event, Parser, Tag};
    ///
    /// let text = "[a](<b c> 'd') and [e]\n\n[e]: f";
    /// let mut iter = Parser::new(text).into_offset_iter();
    /// let mut ranges = Vec::new();
    /// while let Some((event, _)) = iter.next() {
    ///     if let Event::Start(Tag::Link { .. }) = event {
    ///         let spans = iter.link_spans().unwrap();
    ///         ranges.push((
    ///             &text[spans.dest_span.clone()],
    ///             spans.title_span.clone().map(|title| &text[title]),
    ///         ));
    ///     }
    /// }
    /// assert_eq!(ranges, [("b c", Some("d")), ("f", None)]);
    /// ```
    pub fn link_spans(&self) -> Option<&LinkSpans> {
        // After a start event the tree has descended into the started item, so the top of
        // its spine is the innermost open item.
        let inner = &self.parser.inner;
        match inner.tree[inner.tree.peek_up()?].item.body {
            ItemBody::Link(ix) | ItemBody::Image(ix) => {
                inner.allocs.source_links.spans.get(ix.0)?.as_ref()
            }
            _ => None,
        }
    }
}
