// Copyright 2017 Google Inc. All rights reserved.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.

//! Tree-based two pass parser.

use alloc::{borrow::ToOwned, boxed::Box, collections::VecDeque, string::String, vec::Vec};
use core::{
    cell::Cell,
    cmp::{max, min},
    iter::FusedIterator,
    num::NonZeroUsize,
    ops::{Index, Range},
};
#[cfg(all(feature = "std", not(feature = "hashbrown")))]
use std::collections::HashMap;

#[cfg(feature = "hashbrown")]
use hashbrown::HashMap;
use unicase::UniCase;

use crate::{
    firstpass::run_first_pass,
    linklabel::{scan_link_label_rest, FootnoteLabel, LinkLabel, ReferenceLabel},
    scanners::*,
    source_refdefs::SourceRefDefs,
    strings::CowStr,
    tree::{Tree, TreeIndex},
    utils::Either,
    Alignment, BlockQuoteKind, CodeBlockKind, ContainerKind, Event, HeadingLevel, LinkType,
    MetadataBlockKind, Options, Tag, TagEnd,
};

// Allowing arbitrary depth nested parentheses inside link destinations
// can create denial of service vulnerabilities if we're not careful.
// The simplest countermeasure is to limit their depth, which is
// explicitly allowed by the spec as long as the limit is at least 3:
// https://spec.commonmark.org/0.29/#link-destination
pub(crate) const LINK_MAX_NESTED_PARENS: usize = 32;

#[derive(Debug, Default, Clone)]
pub(crate) struct Item {
    pub start: usize,
    pub end: usize,
    pub body: ItemBody,
}

#[derive(Debug, PartialEq, Clone, Default)]
pub(crate) enum ItemBody {
    // These are possible inline items, need to be resolved in second pass.

    // repeats, can_open, can_close
    MaybeEmphasis(usize, bool, bool),
    // can_open, can_close, brace context
    MaybeMath(bool, bool, u8),
    // quote byte, can_open, can_close
    MaybeSmartQuote(u8, bool, bool),
    MaybeCode(usize, bool), // number of backticks, preceded by backslash
    MaybeHtml,
    MaybeLinkOpen,
    // bool indicates whether or not the preceding section could be a reference
    MaybeLinkClose(bool),
    MaybeImage,
    // the start of a GFM extended autolink: `www.`, `scheme://` or `local@`
    MaybeAutolink,
    // text in front of `_` delimiters that may start the local part of an email
    MaybeEmailLocalPart,

    // These are inline items after resolution.
    Emphasis,
    Strong,
    Strikethrough,
    Highlight,
    Superscript,
    Subscript,
    Math(CowIndex, bool), // true for display math
    Code(CowIndex),
    Link(LinkIndex),
    Image(LinkIndex),
    FootnoteReference(CowIndex),
    TaskListMarker(bool), // true for checked

    // These are also inline items.
    InlineHtml,
    OwnedInlineHtml(CowIndex),
    SynthesizeText(CowIndex),
    SynthesizeChar(char),
    Html,
    Text {
        backslash_escaped: bool,
    },
    SoftBreak,
    // true = is backlash
    HardBreak(bool),

    // Dummy node at the top of the tree - should not be used otherwise!
    #[default]
    Root,

    // These are block items.
    Paragraph,
    TightParagraph,
    Rule,
    Heading(HeadingLevel, Option<HeadingIndex>), // heading level
    FencedCodeBlock(CowIndex),
    IndentCodeBlock,
    HtmlBlock,
    BlockQuote(Option<BlockQuoteKind>),
    Container(u8, ContainerKind, CowIndex), // (fence length, specific renderer, descriptor used in renderer)
    // is_tight|last_line_empty, list character, list start index
    List(Cell<ListFlags>, u8, u64),
    ListItem(usize), // indent level
    FootnoteDefinition(CowIndex),
    MetadataBlock(MetadataBlockKind),

    // Definition lists
    DefinitionList(Cell<ListFlags>),
    // gets turned into either a paragraph or a definition list title,
    // depending on whether there's a definition after it
    MaybeDefinitionListTitle,
    DefinitionListTitle,
    DefinitionListDefinition(usize),

    // Tables
    Table(AlignmentIndex),
    TableHead,
    TableRow,
    TableCell,
}

impl ItemBody {
    fn is_maybe_inline(&self) -> bool {
        use ItemBody::*;
        matches!(
            *self,
            MaybeEmphasis(..)
                | MaybeMath(..)
                | MaybeSmartQuote(..)
                | MaybeCode(..)
                | MaybeHtml
                | MaybeLinkOpen
                | MaybeLinkClose(..)
                | MaybeImage
                | MaybeAutolink
                | MaybeEmailLocalPart
        )
    }
    fn is_inline(&self) -> bool {
        use ItemBody::*;
        matches!(
            *self,
            MaybeEmphasis(..)
                | MaybeMath(..)
                | MaybeSmartQuote(..)
                | MaybeCode(..)
                | MaybeHtml
                | MaybeLinkOpen
                | MaybeLinkClose(..)
                | MaybeImage
                | MaybeAutolink
                | MaybeEmailLocalPart
                | Emphasis
                | Strong
                | Strikethrough
                | Highlight
                | Math(..)
                | Code(..)
                | Link(..)
                | Image(..)
                | FootnoteReference(..)
                | TaskListMarker(..)
                | InlineHtml
                | OwnedInlineHtml(..)
                | SynthesizeText(..)
                | SynthesizeChar(..)
                | Html
                | Text { .. }
                | SoftBreak
                | HardBreak(..)
        )
    }
}

bitflags::bitflags! {
    /// Option struct containing flags for enabling extra features
    /// that are not part of the CommonMark spec.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub(crate) struct ListFlags: u8 {
        const IS_TIGHT = 1;
        const LAST_LINE_EMPTY = 1 << 1;
    }
}

#[derive(Debug)]
pub struct BrokenLink<'a> {
    pub span: core::ops::Range<usize>,
    pub link_type: LinkType,
    pub reference: CowStr<'a>,
}

/// Markdown event iterator.
pub struct Parser<'input, CB = DefaultParserCallbacks> {
    callbacks: CB,
    inner: ParserInner<'input>,
}

// Inner state for `Parser`, extracted so that it can remain generic over the callback without
// re-compiling complex logic for each instantiation of the generic type.
struct ParserInner<'input> {
    text: &'input str,
    options: Options,
    tree: Tree<Item>,
    allocs: Allocations<'input>,
    html_scan_guard: HtmlScanGuard,

    // https://github.com/pulldown-cmark/pulldown-cmark/issues/844
    // Consider this example:
    //
    //     [x]: xxx...
    //     [x]
    //     [x]
    //     [x]
    //
    // Which expands to this HTML:
    //
    //     <a href="xxx...">x</a>
    //     <a href="xxx...">x</a>
    //     <a href="xxx...">x</a>
    //
    // This is quadratic growth, because it's filling in the area of a square.
    // To prevent this, track how much it's expanded and limit it.
    link_ref_expansion_limit: usize,

    // used by inline passes. store them here for reuse
    inline_stack: InlineStack,
    link_stack: LinkStack,
    wikilink_stack: LinkStack,
    code_delims: CodeDelims,
    math_delims: MathDelims,
}

impl<'input, CB> core::fmt::Debug for Parser<'input, CB> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        // Only print the fields that have public types.
        f.debug_struct("Parser")
            .field("text", &self.inner.text)
            .field("options", &self.inner.options)
            .field("callbacks", &..)
            .finish()
    }
}

impl<'a> BrokenLink<'a> {
    /// Moves the link into version with a static lifetime.
    ///
    /// The `reference` member is cloned to a Boxed or Inline version.
    pub fn into_static(self) -> BrokenLink<'static> {
        BrokenLink {
            span: self.span,
            link_type: self.link_type,
            reference: self.reference.into_string().into(),
        }
    }
}

impl<'input> Parser<'input, DefaultParserCallbacks> {
    /// Creates a new event iterator for a markdown string without any options enabled.
    pub fn new(text: &'input str) -> Self {
        Self::new_ext(text, Options::empty())
    }

    /// Creates a new event iterator for a markdown string with given options.
    pub fn new_ext(text: &'input str, options: Options) -> Self {
        Self::new_with_callbacks(text, options, DefaultParserCallbacks)
    }
}

impl<'input, CB: ParserCallbacks<'input>> Parser<'input, CB> {
    /// Creates a new event iterator for markdown text with given options and callbacks.
    ///
    /// ```
    /// # use pulldown_cmark::{BrokenLink, CowStr, Event, Options, Parser, ParserCallbacks, Tag};
    /// struct CustomCallbacks;
    /// impl<'input> ParserCallbacks<'input> for CustomCallbacks {
    ///     fn handle_broken_link(
    ///         &mut self,
    ///         link: BrokenLink<'input>,
    ///     ) -> Option<(CowStr<'input>, CowStr<'input>)> {
    ///         Some(("https://target".into(), link.reference))
    ///     }
    /// }
    ///
    /// let mut parser =
    ///     Parser::new_with_callbacks("[broken]", Options::empty(), CustomCallbacks);
    ///
    /// assert!(matches!(
    ///     parser.nth(1),
    ///     Some(Event::Start(Tag::Link { .. }))
    /// ));
    /// ```
    ///
    /// See the [`ParserCallbacks`] trait for a list of callbacks that can be overridden.
    pub fn new_with_callbacks(text: &'input str, options: Options, callbacks: CB) -> Self {
        let (mut tree, allocs) = run_first_pass(text, options);
        tree.reset();
        let inline_stack = Default::default();
        let link_stack = Default::default();
        let wikilink_stack = Default::default();
        let html_scan_guard = Default::default();
        Parser {
            callbacks,

            inner: ParserInner {
                text,
                options,
                tree,
                allocs,
                inline_stack,
                link_stack,
                wikilink_stack,
                html_scan_guard,
                // always allow 100KiB
                link_ref_expansion_limit: text.len().max(100_000),
                code_delims: CodeDelims::new(),
                math_delims: MathDelims::new(),
            },
        }
    }

    /// Returns a reference to the internal `RefDefs` object, which provides access
    /// to the internal map of reference definitions.
    pub fn reference_definitions(&self) -> &RefDefs<'input> {
        &self.inner.allocs.refdefs
    }

    /// Returns every link reference definition of the document in source order, with
    /// the source ranges of its destination and title.
    pub fn source_reference_definitions(&self) -> &SourceRefDefs<'input> {
        &self.inner.allocs.source_refdefs
    }

    /// Consumes the event iterator and produces an iterator that produces
    /// `(Event, Range)` pairs, where the `Range` value maps to the corresponding
    /// range in the markdown source.
    pub fn into_offset_iter(self) -> OffsetIter<'input, CB> {
        OffsetIter { parser: self }
    }
}

impl<'input, F> Parser<'input, BrokenLinkCallback<F>> {
    /// In case the parser encounters any potential links that have a broken
    /// reference (e.g `[foo]` when there is no `[foo]: ` entry at the bottom)
    /// the provided callback will be called with the reference name,
    /// and the returned pair will be used as the link URL and title if it is not
    /// `None`.
    ///
    /// This constructor is provided for backwards compatibility.
    /// This and other callbacks can also be customized with [`Parser::new_with_callbacks`].
    pub fn new_with_broken_link_callback(
        text: &'input str,
        options: Options,
        broken_link_callback: Option<F>,
    ) -> Self
    where
        F: FnMut(BrokenLink<'input>) -> Option<(CowStr<'input>, CowStr<'input>)>,
    {
        Self::new_with_callbacks(text, options, BrokenLinkCallback(broken_link_callback))
    }
}

impl<'input> ParserInner<'input> {
    /// Use a link label to fetch a type, url, and title.
    ///
    /// This function enforces the [`link_ref_expansion_limit`].
    /// If it returns Some, it also consumes some of the fuel.
    /// If we're out of fuel, it immediately returns None.
    ///
    /// The URL and title are found in the [`RefDefs`] map.
    /// If they're not there, and a callback was provided by the user,
    /// `handle_broken_link` will be invoked and given the opportunity
    /// to provide a fallback.
    ///
    /// The link type (that's "link" or "image") depends on the usage site, and
    /// is provided by the caller of this function.
    /// This function returns a new one because, if it has to invoke a callback
    /// to find the information, the link type is [mapped to an unknown type].
    ///
    /// [mapped to an unknown type]: crate::LinkType::to_unknown
    /// [`link_ref_expansion_limit`]: Self::link_ref_expansion_limit
    fn fetch_link_type_url_title(
        &mut self,
        link_label: CowStr<'input>,
        span: Range<usize>,
        link_type: LinkType,
        callbacks: &mut dyn ParserCallbacks<'input>,
    ) -> Option<(LinkType, CowStr<'input>, CowStr<'input>)> {
        if self.link_ref_expansion_limit == 0 {
            return None;
        }

        let (link_type, url, title) = self
            .allocs
            .refdefs
            .get(link_label.as_ref())
            .map(|matching_def| {
                // found a matching definition!
                let title = matching_def
                    .title
                    .as_ref()
                    .cloned()
                    .unwrap_or_else(|| "".into());
                let url = matching_def.dest.clone();
                (link_type, url, title)
            })
            .or_else(|| {
                // Construct a BrokenLink struct, which will be passed to the callback
                let broken_link = BrokenLink {
                    span,
                    link_type,
                    reference: link_label,
                };

                callbacks
                    .handle_broken_link(broken_link)
                    .map(|(url, title)| (link_type.to_unknown(), url, title))
            })?;

        // Limit expansion from link references.
        // This isn't a problem for footnotes, because multiple references to the same one
        // reuse the same node, but links/images get their HREF/SRC copied.
        self.link_ref_expansion_limit = self
            .link_ref_expansion_limit
            .saturating_sub(url.len() + title.len());

        Some((link_type, url, title))
    }

    /// Handle inline markup.
    ///
    /// When the parser encounters any item indicating potential inline markup, all
    /// inline markup passes are run on the remainder of the chain.
    ///
    /// Note: there's some potential for optimization here, but that's future work.
    fn handle_inline(&mut self, callbacks: &mut dyn ParserCallbacks<'input>) {
        let email_autolinks = self.handle_inline_pass1(callbacks);
        self.handle_emphasis_and_hard_break();
        if email_autolinks {
            self.handle_email_autolinks();
        }
    }

    /// Handle inline HTML, code spans, and links.
    ///
    /// This function handles both inline HTML and code spans, because they have
    /// the same precedence. It also handles links, even though they have lower
    /// precedence, because the URL of links must not be processed.
    ///
    /// Returns whether email autolink markers are left to resolve after emphasis.
    fn handle_inline_pass1(&mut self, callbacks: &mut dyn ParserCallbacks<'input>) -> bool {
        let mut email_autolinks = false;
        let mut cur = self.tree.cur();
        let mut prev = None;

        let block_end = self.tree[self.tree.peek_up().unwrap()].item.end;
        let block_text = &self.text[..block_end];
        // A heading's range also holds its closing sequence or underline; its inlines don't.
        // Only a form feed or vertical tab after them is content, as in cmark-gfm.
        let content_end = if self.options.contains(Options::ENABLE_AUTOLINKS) {
            let mut last = cur;
            while let Some(next) = last.and_then(|ix| self.tree[ix].next) {
                last = Some(next);
            }
            let inlines_end = last.map_or(block_end, |ix| self.tree[ix].item.end);
            self.text[inlines_end..block_end]
                .split(['\n', '\r'])
                .next()
                .and_then(|line| line.rfind(['\x0b', '\x0c']))
                .map_or(inlines_end, |offset| inlines_end + offset + 1)
        } else {
            block_end
        };
        let block_content = self.text[..content_end].trim_end_matches([' ', '\t', '\n', '\r']);

        while let Some(mut cur_ix) = cur {
            match self.tree[cur_ix].item.body {
                ItemBody::MaybeHtml => {
                    let next = self.tree[cur_ix].next;
                    let autolink = if let Some(next_ix) = next {
                        scan_autolink(
                            block_text,
                            self.tree[next_ix].item.start,
                            self.tree.is_in_table(),
                        )
                    } else {
                        None
                    };

                    if let Some((ix, uri, link_type)) = autolink {
                        let node = scan_nodes_to_ix(&self.tree, next, ix);
                        let (uri, text_node) =
                            self.make_autolink_text(uri, self.tree[cur_ix].item.start + 1, ix - 1);
                        let link_ix =
                            self.allocs
                                .allocate_link(link_type, uri, "".into(), "".into());
                        let dest_span = self.tree[cur_ix].item.start + 1..ix - 1;
                        self.allocs.set_link_spans(
                            link_ix,
                            LinkSpans {
                                dest_span,
                                title_span: None,
                            },
                        );
                        self.tree[cur_ix].item.body = ItemBody::Link(link_ix);
                        self.tree[cur_ix].item.end = ix;
                        self.tree[cur_ix].next = node;
                        self.tree[cur_ix].child = Some(text_node);
                        prev = cur;
                        cur = node;
                        if let Some(node_ix) = cur {
                            self.tree[node_ix].item.start = max(self.tree[node_ix].item.start, ix);
                        }
                        continue;
                    } else {
                        let inline_html = next.and_then(|next_ix| {
                            self.scan_inline_html(block_text, self.tree[next_ix].item.start)
                        });
                        if let Some((html, ix)) = inline_html {
                            let node = scan_nodes_to_ix(&self.tree, next, ix);
                            // Tables are parsed as-if `\|` were changed to `|` in a discrete
                            // pass, which the event's text shows and its range does not.
                            let html = if self.tree.is_in_table() && html.contains("\\|") {
                                html.replace("\\|", "|").into()
                            } else {
                                html
                            };
                            self.tree[cur_ix].item.body = match html {
                                // unchanged: rendered straight from the input
                                CowStr::Borrowed(_) => ItemBody::InlineHtml,
                                owned => ItemBody::OwnedInlineHtml(
                                    self.allocs.allocate_cow(CowStr::from_replace_nuls(owned)),
                                ),
                            };
                            self.tree[cur_ix].item.end = ix;
                            self.tree[cur_ix].next = node;
                            prev = cur;
                            cur = node;
                            if let Some(node_ix) = cur {
                                self.tree[node_ix].item.start =
                                    max(self.tree[node_ix].item.start, ix);
                            }
                            continue;
                        }
                    }
                    self.tree[cur_ix].item.body = ItemBody::Text {
                        backslash_escaped: false,
                    };
                }
                ItemBody::MaybeMath(can_open, _can_close, brace_context) => {
                    if !can_open {
                        self.tree[cur_ix].item.body = ItemBody::Text {
                            backslash_escaped: false,
                        };
                        prev = cur;
                        cur = self.tree[cur_ix].next;
                        continue;
                    }
                    let is_display = self.tree[cur_ix].next.map_or(false, |next_ix| {
                        matches!(
                            self.tree[next_ix].item.body,
                            ItemBody::MaybeMath(_can_open, _can_close, _brace_context)
                        )
                    });
                    let result = if self.math_delims.is_populated() {
                        // we have previously scanned all math environment delimiters,
                        // so we can reuse that work
                        self.math_delims
                            .find(&self.tree, cur_ix, is_display, brace_context)
                    } else {
                        // we haven't previously scanned all math delimiters,
                        // so walk the AST
                        let mut scan = self.tree[cur_ix].next;
                        if is_display {
                            // a display delimiter, `$$`, is actually two delimiters
                            // skip the second one
                            scan = self.tree[scan.unwrap()].next;
                        }
                        let mut invalid = false;
                        while let Some(scan_ix) = scan {
                            if let ItemBody::MaybeMath(_can_open, can_close, delim_brace_context) =
                                self.tree[scan_ix].item.body
                            {
                                let delim_is_display =
                                    self.tree[scan_ix].next.map_or(false, |next_ix| {
                                        matches!(
                                            self.tree[next_ix].item.body,
                                            ItemBody::MaybeMath(
                                                _can_open,
                                                _can_close,
                                                _brace_context
                                            )
                                        )
                                    });
                                if !invalid && delim_brace_context == brace_context {
                                    if (!is_display && can_close)
                                        || (is_display && delim_is_display)
                                    {
                                        // This will skip ahead past everything we
                                        // just inserted. Needed for correctness to
                                        // ensure that a new scan is done after this item.
                                        self.math_delims.clear();
                                        break;
                                    } else {
                                        // Math cannot contain $, so the current item
                                        // is invalid. Keep scanning to fill math_delims.
                                        invalid = true;
                                    }
                                }
                                self.math_delims.insert(
                                    delim_is_display,
                                    delim_brace_context,
                                    scan_ix,
                                    can_close,
                                );
                            }
                            scan = self.tree[scan_ix].next;
                        }
                        scan
                    };

                    if let Some(scan_ix) = result {
                        self.make_math_span(cur_ix, scan_ix);
                    } else {
                        self.tree[cur_ix].item.body = ItemBody::Text {
                            backslash_escaped: false,
                        };
                    }
                }
                ItemBody::MaybeCode(mut search_count, preceded_by_backslash) => {
                    if preceded_by_backslash {
                        search_count -= 1;
                        if search_count == 0 {
                            self.tree[cur_ix].item.body = ItemBody::Text {
                                backslash_escaped: false,
                            };
                            prev = cur;
                            cur = self.tree[cur_ix].next;
                            continue;
                        }
                    }

                    if self.code_delims.is_populated() {
                        // we have previously scanned all codeblock delimiters,
                        // so we can reuse that work
                        if let Some(scan_ix) = self.code_delims.find(cur_ix, search_count) {
                            self.make_code_span(cur_ix, scan_ix, preceded_by_backslash);
                        } else {
                            self.tree[cur_ix].item.body = ItemBody::Text {
                                backslash_escaped: false,
                            };
                        }
                    } else {
                        // we haven't previously scanned all codeblock delimiters,
                        // so walk the AST
                        let mut scan = if search_count > 0 {
                            self.tree[cur_ix].next
                        } else {
                            None
                        };
                        while let Some(scan_ix) = scan {
                            if let ItemBody::MaybeCode(delim_count, _) =
                                self.tree[scan_ix].item.body
                            {
                                if search_count == delim_count {
                                    self.make_code_span(cur_ix, scan_ix, preceded_by_backslash);
                                    self.code_delims.clear();
                                    break;
                                } else {
                                    self.code_delims.insert(delim_count, scan_ix);
                                }
                            }
                            scan = self.tree[scan_ix].next;
                        }
                        if scan.is_none() {
                            self.tree[cur_ix].item.body = ItemBody::Text {
                                backslash_escaped: false,
                            };
                        }
                    }
                }
                ItemBody::MaybeLinkOpen => {
                    self.tree[cur_ix].item.body = ItemBody::Text {
                        backslash_escaped: false,
                    };
                    let link_open_doubled = self.tree[cur_ix]
                        .next
                        .map(|ix| self.tree[ix].item.body == ItemBody::MaybeLinkOpen)
                        .unwrap_or(false);
                    if self.options.contains(Options::ENABLE_WIKILINKS) && link_open_doubled {
                        self.wikilink_stack.push(LinkStackEl {
                            node: cur_ix,
                            ty: LinkStackTy::Link,
                        });
                    }
                    self.link_stack.push(LinkStackEl {
                        node: cur_ix,
                        ty: LinkStackTy::Link,
                    });
                }
                ItemBody::MaybeImage => {
                    self.tree[cur_ix].item.body = ItemBody::Text {
                        backslash_escaped: false,
                    };
                    let link_open_doubled = self.tree[cur_ix]
                        .next
                        .map(|ix| self.tree[ix].item.body == ItemBody::MaybeLinkOpen)
                        .unwrap_or(false);
                    if self.options.contains(Options::ENABLE_WIKILINKS) && link_open_doubled {
                        self.wikilink_stack.push(LinkStackEl {
                            node: cur_ix,
                            ty: LinkStackTy::Image,
                        });
                    }
                    self.link_stack.push(LinkStackEl {
                        node: cur_ix,
                        ty: LinkStackTy::Image,
                    });
                }
                ItemBody::MaybeLinkClose(could_be_ref) => {
                    self.tree[cur_ix].item.body = ItemBody::Text {
                        backslash_escaped: false,
                    };
                    let tos_link = self.link_stack.pop();
                    if self.options.contains(Options::ENABLE_WIKILINKS)
                        && self.tree[cur_ix]
                            .next
                            .map(|ix| {
                                matches!(self.tree[ix].item.body, ItemBody::MaybeLinkClose(..))
                            })
                            .unwrap_or(false)
                    {
                        if let Some(node) = self.handle_wikilink(block_text, cur_ix, prev) {
                            prev = Some(node);
                            cur = self.tree[node].next;
                            continue;
                        }
                    }
                    if let Some(tos) = tos_link {
                        // skip rendering if already in a link, unless its an
                        // image
                        if tos.ty != LinkStackTy::Image
                            && matches!(
                                self.tree[self.tree.peek_up().unwrap()].item.body,
                                ItemBody::Link(..)
                            )
                        {
                            continue;
                        }
                        if tos.ty == LinkStackTy::Disabled {
                            continue;
                        }
                        let next = self.tree[cur_ix].next;
                        if let Some((next_ix, url, title, spans)) =
                            self.scan_inline_link(block_text, self.tree[cur_ix].item.end, next)
                        {
                            let next_node = scan_nodes_to_ix(&self.tree, next, next_ix);
                            if let Some(prev_ix) = prev {
                                self.tree[prev_ix].next = None;
                            }
                            cur = Some(tos.node);
                            cur_ix = tos.node;
                            let link_ix =
                                self.allocs
                                    .allocate_link(LinkType::Inline, url, title, "".into());
                            self.allocs.set_link_spans(link_ix, spans);
                            self.tree[cur_ix].item.body = if tos.ty == LinkStackTy::Image {
                                ItemBody::Image(link_ix)
                            } else {
                                ItemBody::Link(link_ix)
                            };
                            self.tree[cur_ix].child = self.tree[cur_ix].next;
                            self.tree[cur_ix].next = next_node;
                            self.tree[cur_ix].item.end = next_ix;
                            if let Some(next_node_ix) = next_node {
                                self.tree[next_node_ix].item.start =
                                    max(self.tree[next_node_ix].item.start, next_ix);
                            }

                            if tos.ty == LinkStackTy::Link {
                                self.disable_all_links();
                            }
                            self.close_wikilinks_in(tos.node);
                        } else {
                            // ok, so its not an inline link. maybe it is a reference
                            // to a defined link?
                            let scan_result =
                                scan_reference(&self.tree, block_text, cur_ix, self.options);
                            // As on GitHub, a label no definition answers leaves `[^a]` a
                            // footnote reference, and the brackets after it are read anew.
                            let scan_result = match scan_result {
                                RefScan::LinkLabel(label, _)
                                    if self.options.has_gfm_footnotes()
                                        && self.allocs.refdefs.get(&label).is_none()
                                        && self.closes_defined_footnote(tos.node, cur_ix) =>
                                {
                                    RefScan::UnexpectedFootnote
                                }
                                other => other,
                            };
                            // A footnote label after brackets makes no shortcut of them.
                            if matches!(scan_result, RefScan::UnexpectedFootnote)
                                && self.options.has_gfm_footnotes()
                                && !self.closes_defined_footnote(tos.node, cur_ix)
                            {
                                continue;
                            }
                            // A collapsed reference (`[label][]`) extends through the
                            // trailing `[]`, unlike a shortcut (`[label]`). Remember the
                            // end of that `[]` so the emitted span (and the span handed
                            // to the broken-link callback) covers the whole construct,
                            // matching how full references (`[label][ref]`) are handled.
                            let collapsed_end = if let RefScan::Collapsed(_, end) = &scan_result {
                                Some(*end)
                            } else {
                                None
                            };
                            let (node_after_link, link_type) = match scan_result {
                                // [label][reference]
                                RefScan::LinkLabel(_, end_ix) => {
                                    // Toggle reference viability of the last closing bracket,
                                    // so that we can skip it on future iterations in case
                                    // it fails in this one. In particular, we won't call
                                    // the broken link callback twice on one reference.
                                    let reference_close_node = if let Some(node) =
                                        scan_nodes_to_ix(&self.tree, next, end_ix - 1)
                                    {
                                        node
                                    } else {
                                        continue;
                                    };
                                    self.tree[reference_close_node].item.body =
                                        ItemBody::MaybeLinkClose(false);
                                    let next_node = self.tree[reference_close_node].next;

                                    (next_node, LinkType::Reference)
                                }
                                // [reference][]
                                RefScan::Collapsed(next_node, _) => {
                                    // This reference has already been tried, and it's not
                                    // valid. Skip it.
                                    if !could_be_ref {
                                        continue;
                                    }
                                    (next_node, LinkType::Collapsed)
                                }
                                // [shortcut]
                                //
                                // [shortcut]: /blah
                                RefScan::Failed | RefScan::UnexpectedFootnote => {
                                    if !could_be_ref {
                                        continue;
                                    }
                                    (next, LinkType::Shortcut)
                                }
                            };

                            // FIXME: references and labels are mixed in the naming of variables
                            // below. Disambiguate!

                            // (label, source_ix end)
                            let label: Option<(ReferenceLabel<'input>, usize)> = match scan_result {
                                RefScan::LinkLabel(l, end_ix) => {
                                    Some((ReferenceLabel::Link(l), end_ix))
                                }
                                RefScan::Collapsed(..)
                                | RefScan::Failed
                                | RefScan::UnexpectedFootnote => {
                                    // No label? maybe it is a shortcut reference
                                    let label_start = self.tree[tos.node].item.end - 1;
                                    let label_end = self.tree[cur_ix].item.end;
                                    scan_link_label(
                                        &self.tree,
                                        &self.text[label_start..label_end],
                                        self.options,
                                    )
                                    .map(|(ix, label)| (label, label_start + ix))
                                    .filter(|(_, end)| *end == label_end)
                                }
                            };

                            let id = match &label {
                                Some(
                                    (ReferenceLabel::Link(l), _) | (ReferenceLabel::Footnote(l), _),
                                ) => l.clone(),
                                None => "".into(),
                            };

                            // see if it's a footnote reference
                            if let Some((ReferenceLabel::Footnote(l), end)) = label {
                                let footref = self.allocs.allocate_cow(l);
                                if let Some(def) = self
                                    .allocs
                                    .footdefs
                                    .get_mut(self.allocs.cows[footref.0].to_owned())
                                {
                                    def.use_count += 1;
                                }
                                if !self.options.has_gfm_footnotes()
                                    || self.allocs.footdefs.contains(&self.allocs.cows[footref.0])
                                {
                                    // If this came from a MaybeImage, then the `!` prefix
                                    // isn't part of the footnote reference.
                                    let footnote_ix = if tos.ty == LinkStackTy::Image {
                                        self.tree[tos.node].next = Some(cur_ix);
                                        self.tree[tos.node].child = None;
                                        self.tree[tos.node].item.body =
                                            ItemBody::SynthesizeChar('!');
                                        self.tree[cur_ix].item.start =
                                            self.tree[tos.node].item.start + 1;
                                        self.tree[tos.node].item.end =
                                            self.tree[tos.node].item.start + 1;
                                        cur_ix
                                    } else {
                                        tos.node
                                    };
                                    // use `next` instead of `node_after_link` because
                                    // node_after_link is calculated for a [collapsed][] link,
                                    // which footnotes don't support.
                                    self.tree[footnote_ix].next = next;
                                    self.tree[footnote_ix].child = None;
                                    self.tree[footnote_ix].item.body =
                                        ItemBody::FootnoteReference(footref);
                                    self.tree[footnote_ix].item.end = end;
                                    prev = Some(footnote_ix);
                                    cur = next;
                                    continue;
                                }
                            } else if let Some((ReferenceLabel::Link(link_label), end)) = label {
                                if let Some((def_link_type, url, title)) = self
                                    .fetch_link_type_url_title(
                                        link_label,
                                        (self.tree[tos.node].item.start)
                                            ..collapsed_end.unwrap_or(end),
                                        link_type,
                                        callbacks,
                                    )
                                {
                                    // `None` if the destination came from a callback
                                    let def_spans = self.allocs.refdefs.get(&id);
                                    let def_spans = def_spans
                                        .and_then(|def| self.allocs.source_refdefs.link_spans(def))
                                        .cloned();
                                    let link_ix =
                                        self.allocs.allocate_link(def_link_type, url, title, id);
                                    if let Some(spans) = def_spans {
                                        self.allocs.set_link_spans(link_ix, spans);
                                    }
                                    self.tree[tos.node].item.body = if tos.ty == LinkStackTy::Image
                                    {
                                        ItemBody::Image(link_ix)
                                    } else {
                                        ItemBody::Link(link_ix)
                                    };
                                    let label_node = self.tree[tos.node].next;

                                    // lets do some tree surgery to add the link to the tree
                                    // 1st: skip the label node and close node
                                    self.tree[tos.node].next = node_after_link;

                                    // then, if it exists, add the label node as a child to the link node
                                    if label_node != cur {
                                        self.tree[tos.node].child = label_node;

                                        // finally: disconnect list of children
                                        if let Some(prev_ix) = prev {
                                            self.tree[prev_ix].next = None;
                                        }
                                    }

                                    self.tree[tos.node].item.end = collapsed_end.unwrap_or(end);

                                    // set up cur so next node will be node_after_link
                                    cur = Some(tos.node);
                                    cur_ix = tos.node;

                                    if tos.ty == LinkStackTy::Link {
                                        self.disable_all_links();
                                    }
                                    self.close_wikilinks_in(tos.node);
                                }
                            }
                        }
                    }
                }
                ItemBody::MaybeAutolink => {
                    email_autolinks |= self.handle_extended_autolink(block_content, cur_ix);
                }
                _ => {}
            }
            prev = cur;
            cur = self.tree[cur_ix].next;
        }
        self.link_stack.clear();
        self.wikilink_stack.clear();
        self.code_delims.clear();
        self.math_delims.clear();
        email_autolinks
    }

    /// Handles a wikilink.
    ///
    /// This function may bail early in case the link is malformed, so this
    /// acts as a control flow guard. Returns the link node if a wikilink was
    /// found and created.
    fn handle_wikilink(
        &mut self,
        block_text: &'input str,
        cur_ix: TreeIndex,
        mut prev: Option<TreeIndex>,
    ) -> Option<TreeIndex> {
        let next_ix = self.tree[cur_ix].next.unwrap();
        // this is a wikilink closing delim, try popping from
        // the wikilink stack
        if let Some(tos) = self.wikilink_stack.pop() {
            if tos.ty == LinkStackTy::Disabled {
                return None;
            }
            // fetches the beginning of the wikilink body
            let Some(body_node) = self.tree[tos.node].next.and_then(|ix| self.tree[ix].next) else {
                // skip if no next node exists, like at end of input
                return None;
            };
            let start_ix = self.tree[body_node].item.start;
            let end_ix = self.tree[cur_ix].item.start;
            // bail early in case the link is malformed: on some inputs the
            // body can begin at or after the closing delimiter, which would
            // otherwise underflow the length below and invert the slice.
            if end_ix <= start_ix {
                return None;
            }
            let wikilink = match scan_wikilink_pipe(
                block_text,
                start_ix, // bounded by closing tag
                end_ix - start_ix,
            ) {
                Some((rest, wikitext)) => {
                    // Tables are parsed as-if `\|` were changed to `|` in a discrete pass,
                    // so a pipe in a cell is escaped and its backslash is not in the target.
                    let wikitext = if self.tree.is_in_table() {
                        wikitext.strip_suffix('\\').unwrap_or(wikitext)
                    } else {
                        wikitext
                    };
                    // bail early if the wikiname would be empty
                    if wikitext.is_empty() {
                        return None;
                    }
                    // [[WikiName|rest]]
                    if rest >= end_ix {
                        // Empty display text: the `|` is immediately followed
                        // by `]]`. Create a zero-length synthetic node so the
                        // anchor has no content, rather than accidentally
                        // capturing the closing `]` delimiter.
                        let body_node = self.tree.create_node(Item {
                            start: rest,
                            end: rest,
                            body: ItemBody::Text {
                                backslash_escaped: false,
                            },
                        });
                        Some((true, body_node, wikitext))
                    } else {
                        let body_node = scan_nodes_to_ix(&self.tree, Some(body_node), rest);
                        if let Some(body_node) = body_node {
                            // The pipe is found in the raw text, so it can be
                            // inside a code span, an autolink or inline HTML;
                            // only its text after the pipe is displayed then.
                            let item = &mut self.tree[body_node].item;
                            if item.start < rest && !matches!(item.body, ItemBody::Text { .. }) {
                                self.tree[body_node].child = None;
                                let last = self.make_raw_text(body_node, rest);
                                if prev == Some(body_node) {
                                    prev = Some(last);
                                }
                            }
                            // break node so passes can actually format
                            // the display text; one that starts after the pipe, past
                            // the backslash of an escape, already starts there
                            let item = &mut self.tree[body_node].item;
                            item.start = item.start.max(rest);

                            Some((true, body_node, wikitext))
                        } else {
                            None
                        }
                    }
                }
                None => {
                    let wikitext = &block_text[start_ix..end_ix];
                    // bail early if the wikiname would be empty
                    if wikitext.is_empty() {
                        return None;
                    }
                    let body_node = self.tree.create_node(Item {
                        start: start_ix,
                        end: end_ix,
                        body: ItemBody::Text {
                            backslash_escaped: false,
                        },
                    });
                    if wikitext.contains('\0') {
                        self.tree[body_node].item.body = ItemBody::SynthesizeText(
                            self.allocs
                                .allocate_cow(CowStr::from_replace_nuls(wikitext)),
                        );
                    }
                    Some((false, body_node, wikitext))
                }
            };

            if let Some((has_pothole, body_node, wikiname)) = wikilink {
                let link_ix = self.allocs.allocate_link(
                    LinkType::WikiLink { has_pothole },
                    CowStr::from_replace_nuls(wikiname),
                    "".into(),
                    "".into(),
                );
                let dest_span = start_ix..start_ix + wikiname.len();
                self.allocs.set_link_spans(
                    link_ix,
                    LinkSpans {
                        dest_span,
                        title_span: None,
                    },
                );
                if let Some(prev_ix) = prev {
                    self.tree[prev_ix].next = None;
                }
                if tos.ty == LinkStackTy::Image {
                    self.tree[tos.node].item.body = ItemBody::Image(link_ix);
                } else {
                    self.tree[tos.node].item.body = ItemBody::Link(link_ix);
                }
                self.tree[tos.node].child = Some(body_node);
                self.tree[tos.node].next = self.tree[next_ix].next;
                self.tree[tos.node].item.end = end_ix + 2;
                self.disable_all_links();
                // The deepest wikilink takes precedence. `disable_all_links`
                // leaves image openers alone, so drop the enclosing `![[` too,
                // or each of them would rescan this body as its own target.
                self.wikilink_stack.clear();
                // The first `]` popped one opener; the wikilink's own and any
                // unclosed ones inside it are closed too, or a later `]` would
                // match them as if they were still open.
                while self
                    .link_stack
                    .inner
                    .last()
                    .is_some_and(|el| el.node >= tos.node)
                {
                    self.link_stack.pop();
                }
                return Some(tos.node);
            }
        }

        None
    }

    /// Whether the brackets from `open` to `close` are a reference to a defined footnote.
    fn closes_defined_footnote(&self, open: TreeIndex, close: TreeIndex) -> bool {
        let start = self.tree[open].item.end - 1;
        let end = self.tree[close].item.end;
        matches!(
            scan_link_label(&self.tree, &self.text[start..end], self.options),
            Some((ix, ReferenceLabel::Footnote(label)))
                if start + ix == end && self.allocs.footdefs.contains(&label)
        )
    }

    /// Makes the raw text of `node` from `start` on into text items. In a table they go
    /// around the backslash of each `\|`, which it reads as `|` in a discrete pass.
    /// Returns the last item.
    fn make_raw_text(&mut self, node: TreeIndex, start: usize) -> TreeIndex {
        let text = self.text;
        let in_table = self.tree.is_in_table();
        let end = self.tree[node].item.end;
        let next = self.tree[node].next;
        let (mut cur, mut piece_start) = (node, start);
        loop {
            let backslash = in_table
                .then(|| text[piece_start..end].find("\\|"))
                .flatten()
                .map(|offset| piece_start + offset);
            if backslash == Some(piece_start) {
                piece_start += 1;
                continue;
            }
            let piece_end = backslash.unwrap_or(end);
            let piece = &text[piece_start..piece_end];
            self.tree[cur].item.start = piece_start;
            self.tree[cur].item.end = piece_end;
            self.tree[cur].item.body = if piece.contains('\0') {
                ItemBody::SynthesizeText(self.allocs.allocate_cow(CowStr::from_replace_nuls(piece)))
            } else {
                ItemBody::Text {
                    backslash_escaped: false,
                }
            };
            let Some(backslash) = backslash else {
                return cur;
            };
            let rest = self.tree.create_node(Item {
                start: backslash + 1,
                end,
                body: ItemBody::Text {
                    backslash_escaped: false,
                },
            });
            self.tree[cur].next = Some(rest);
            self.tree[rest].next = next;
            cur = rest;
            piece_start = backslash + 1;
        }
    }

    /// Resolves a `www.` or URL autolink marker left by the first pass. Like a
    /// `<...>` autolink, the link takes the place of the inline items its address
    /// spans, so emphasis or code delimiters inside the address are never parsed;
    /// items resolved before it, such as a code span, have already consumed the
    /// marker. As in cmark-gfm, nothing is autolinked inside the brackets of a
    /// potential link or image. Email markers are left for
    /// [`Self::handle_email_autolinks`], and `true` returned for them.
    fn handle_extended_autolink(&mut self, block_content: &'input str, cur_ix: TreeIndex) -> bool {
        let start = self.tree[cur_ix].item.start;
        let marker_end = self.tree[cur_ix].item.end;
        let autolink = if self.text.as_bytes()[marker_end - 1] == b'@' {
            return true;
        } else if !self.link_stack.inner.is_empty() || marker_end > block_content.len() {
            // past the end of the block are only items of a link or image that
            // was formed around an earlier one's opener
            None
        } else {
            scan_extended_autolink(block_content, start, marker_end)
        };
        self.make_extended_autolink(cur_ix, autolink);
        false
    }

    /// Resolves email autolink markers once links and emphasis are resolved. As
    /// in cmark-gfm, which finds email addresses in the text nodes left by inline
    /// parsing, an address lies in plain text outside a link's text: `_a@b.cd_` is
    /// an emphasised link, while an unmatched `_` invalidates `a@b.cd_` and
    /// starts `_a@b.cd`.
    fn handle_email_autolinks(&mut self) {
        let text = self.text;
        let in_link = matches!(
            self.tree[self.tree.peek_up().unwrap()].item.body,
            ItemBody::Link(..) | ItemBody::Image(..)
        );
        let mut chains = Vec::new();
        let mut cur = self.tree.cur();
        // the first node and the end of the text before `cur` that an email's
        // local part can extend over: unmatched `_` delimiters and the local-part
        // text the first pass split off in front of them
        let mut local_run: Option<(TreeIndex, usize)> = None;
        loop {
            let Some(mut cur_ix) = cur else {
                cur = chains.pop();
                local_run = None;
                if cur.is_none() {
                    break;
                }
                continue;
            };
            let item = &self.tree[cur_ix].item;
            let local_run_before = local_run.filter(|&(_, end)| end == item.start);
            local_run = None;
            match item.body {
                ItemBody::MaybeAutolink | ItemBody::MaybeEmailLocalPart if in_link => {
                    self.make_extended_autolink(cur_ix, None);
                }
                ItemBody::MaybeAutolink => {
                    let marker_end = item.end;
                    if let Some((first, _)) = local_run_before {
                        self.tree[first].item.end = marker_end;
                        self.tree[first].item.body = ItemBody::MaybeAutolink;
                        self.tree[first].next = self.tree[cur_ix].next;
                        cur_ix = first;
                    }
                    // The domain is in the text after the `@`, which can run into
                    // the local part of another address but not past its `@`.
                    let mut text_end = marker_end;
                    let mut next = self.tree[cur_ix].next;
                    while let Some(ix) = next.filter(|&ix| self.tree[ix].item.start == text_end) {
                        match self.tree[ix].item.body {
                            ItemBody::Text { .. } | ItemBody::MaybeEmailLocalPart => {
                                next = self.tree[ix].next;
                            }
                            ItemBody::MaybeAutolink => next = None,
                            _ => break,
                        }
                        text_end = self.tree[ix].item.end;
                    }
                    let autolink = scan_extended_autolink(
                        &text[..text_end],
                        self.tree[cur_ix].item.start,
                        marker_end,
                    );
                    self.make_extended_autolink(cur_ix, autolink);
                }
                ItemBody::MaybeEmailLocalPart => {
                    let first = local_run_before.map_or(cur_ix, |(first, _)| first);
                    local_run = Some((first, item.end));
                    self.tree[cur_ix].item.body = ItemBody::Text {
                        backslash_escaped: false,
                    };
                }
                ItemBody::Text { .. } if text.as_bytes()[item.start..item.end] == *b"_" => {
                    let first = local_run_before.map_or(cur_ix, |(first, _)| first);
                    local_run = Some((first, item.end));
                }
                // their text was in brackets, where nothing is autolinked
                ItemBody::Link(..) | ItemBody::Image(..) => {}
                _ => chains.extend(self.tree[cur_ix].child),
            }
            cur = self.tree[cur_ix].next;
        }
    }

    /// Turns an extended autolink marker into the link scanned from it, or into
    /// text if there is none.
    fn make_extended_autolink(
        &mut self,
        cur_ix: TreeIndex,
        autolink: Option<(usize, CowStr<'input>, LinkType)>,
    ) {
        let start = self.tree[cur_ix].item.start;
        let marker_end = self.tree[cur_ix].item.end;
        let next = self.tree[cur_ix].next;
        let Some((end, dest_url, link_type)) = autolink else {
            self.tree[cur_ix].item.body = ItemBody::Text {
                backslash_escaped: false,
            };
            if let Some(next_ix) = next.filter(|&ix| {
                self.tree[ix].item.start == marker_end
                    && self.tree[ix].item.body
                        == ItemBody::Text {
                            backslash_escaped: false,
                        }
            }) {
                self.tree[cur_ix].item.end = self.tree[next_ix].item.end;
                self.tree[cur_ix].next = self.tree[next_ix].next;
            }
            return;
        };

        let node_after = if end < marker_end {
            // `www..` links only `www`
            let rest = self.tree.create_node(Item {
                start: end,
                end: marker_end,
                body: ItemBody::Text {
                    backslash_escaped: false,
                },
            });
            self.tree[rest].next = next;
            Some(rest)
        } else {
            let mut node = scan_nodes_to_ix(&self.tree, next, end);
            if let Some(node_ix) = node.filter(|&ix| self.tree[ix].item.start < end) {
                // What is left of an item the link ends in, such as the `;` of
                // `&#123;`, is text; a hard break whose backslash ends the link is
                // a soft break, as in cmark-gfm. The local part of the next email
                // address starts after this one.
                let bytes = self.text.as_bytes();
                let item = &mut self.tree[node_ix].item;
                let at = item.end - 1;
                let mut local_start = None;
                match item.body {
                    ItemBody::HardBreak(_) => item.body = ItemBody::SoftBreak,
                    // it can still extend the next email address
                    ItemBody::MaybeEmailLocalPart => {}
                    ItemBody::MaybeAutolink if bytes[at] == b'@' => {
                        local_start = Some(scan_email_local_part(bytes, end, at).0);
                    }
                    _ => {
                        item.body = ItemBody::Text {
                            backslash_escaped: false,
                        };
                    }
                }
                item.start = end;
                match local_start {
                    Some(local_start) if local_start == at => {
                        item.body = ItemBody::Text {
                            backslash_escaped: false,
                        };
                    }
                    Some(local_start) if local_start > end => {
                        item.start = local_start;
                        let text_ix = self.tree.create_node(Item {
                            start: end,
                            end: local_start,
                            body: ItemBody::Text {
                                backslash_escaped: false,
                            },
                        });
                        self.tree[text_ix].next = Some(node_ix);
                        node = Some(text_ix);
                    }
                    _ => {}
                }
            }
            node
        };
        let (dest_url, text_node) = self.make_autolink_text(dest_url, start, end);
        let link_ix = self
            .allocs
            .allocate_link(link_type, dest_url, "".into(), "".into());
        self.allocs.set_link_spans(
            link_ix,
            LinkSpans {
                dest_span: start..end,
                title_span: None,
            },
        );
        self.tree[cur_ix].item.body = ItemBody::Link(link_ix);
        self.tree[cur_ix].item.end = end;
        self.tree[cur_ix].child = Some(text_node);
        self.tree[cur_ix].next = node_after;
    }

    /// Makes the text of an autolink over `start..end`, returned with its destination.
    /// Tables are parsed as-if `\|` were changed to `|` in a discrete pass, so the
    /// backslash of a cell's `\|` lies in the link's range but in neither of these.
    fn make_autolink_text(
        &mut self,
        dest_url: CowStr<'input>,
        start: usize,
        end: usize,
    ) -> (CowStr<'input>, TreeIndex) {
        let in_table = self.tree.is_in_table();
        let dest_url = if in_table && dest_url.contains("\\|") {
            dest_url.replace("\\|", "|").into()
        } else {
            dest_url
        };
        let text = self.text;
        let (mut first, mut last) = (None, None);
        let mut piece_start = start;
        while piece_start < end {
            let backslash = in_table
                .then(|| text[piece_start..end].find("\\|"))
                .flatten()
                .map(|offset| piece_start + offset);
            let piece_end = backslash.unwrap_or(end);
            if piece_start < piece_end {
                let piece = &text[piece_start..piece_end];
                let body = if piece.contains('\0') {
                    ItemBody::SynthesizeText(
                        self.allocs.allocate_cow(CowStr::from_replace_nuls(piece)),
                    )
                } else {
                    ItemBody::Text {
                        backslash_escaped: false,
                    }
                };
                let node = self.tree.create_node(Item {
                    start: piece_start,
                    end: piece_end,
                    body,
                });
                match last {
                    Some(last) => self.tree[last].next = Some(node),
                    None => first = Some(node),
                }
                last = Some(node);
            }
            piece_start = backslash.map_or(end, |backslash| backslash + 1);
        }
        (dest_url, first.unwrap())
    }

    fn handle_emphasis_and_hard_break(&mut self) {
        let mut prev = None;
        let mut prev_ix: TreeIndex;
        let mut cur = self.tree.cur();

        let mut single_quote_open: Option<TreeIndex> = None;
        let mut double_quote_open: bool = false;

        while let Some(mut cur_ix) = cur {
            match self.tree[cur_ix].item.body {
                ItemBody::MaybeEmphasis(mut count, can_open, can_close) => {
                    let run_length = count;
                    let c = self.text.as_bytes()[self.tree[cur_ix].item.start];
                    let both = can_open && can_close;
                    if can_close {
                        // Subscripts read tilde runs by their own rule.
                        let gfm_tildes =
                            c == b'~' && !self.options.contains(Options::ENABLE_SUBSCRIPT);
                        'outer: while let Some(el) = if gfm_tildes {
                            self.inline_stack
                                .find_tilde_match(&mut self.tree, run_length, both)
                        } else {
                            self.inline_stack
                                .find_match(&mut self.tree, c, run_length, both)
                        } {
                            let match_count = min(count, el.count);
                            // start, end are tree node indices
                            let mut end = cur_ix - 1;
                            let mut start = el.start + el.count;

                            // work from the inside out
                            while start > el.start + el.count - match_count {
                                let inc = if start > el.start + el.count - match_count + 1 {
                                    2
                                } else {
                                    1
                                };
                                let ty = if c == b'~' {
                                    if inc == 2 {
                                        if self.options.contains(Options::ENABLE_STRIKETHROUGH) {
                                            Some(ItemBody::Strikethrough)
                                        } else {
                                            None
                                        }
                                    } else {
                                        if self.options.contains(Options::ENABLE_SUBSCRIPT) {
                                            Some(ItemBody::Subscript)
                                        } else if self
                                            .options
                                            .contains(Options::ENABLE_STRIKETHROUGH)
                                        {
                                            Some(ItemBody::Strikethrough)
                                        } else {
                                            None
                                        }
                                    }
                                } else if c == b'^' {
                                    if self.options.contains(Options::ENABLE_SUPERSCRIPT) {
                                        Some(ItemBody::Superscript)
                                    } else {
                                        None
                                    }
                                } else if c == b'=' {
                                    if inc == 2 && self.options.contains(Options::ENABLE_HIGHLIGHT)
                                    {
                                        Some(ItemBody::Highlight)
                                    } else {
                                        None
                                    }
                                } else if inc == 2 {
                                    Some(ItemBody::Strong)
                                } else {
                                    Some(ItemBody::Emphasis)
                                };

                                if let Some(ty) = ty {
                                    // have a match!
                                    let root = start - inc;
                                    end = end + inc;
                                    self.tree[root].item.body = ty;
                                    self.tree[root].item.end = self.tree[end].item.end;
                                    self.tree[root].child = Some(start);
                                    self.tree[root].next = None;
                                    start = root;
                                    if let Some(prev_ix) = prev {
                                        self.tree[prev_ix].next = None;
                                    }
                                } else {
                                    self.tree[el.start].item.body = ItemBody::Text {
                                        backslash_escaped: false,
                                    };
                                    continue 'outer;
                                }
                            }

                            // set next for top most emph level
                            prev_ix = el.start + el.count - match_count;
                            prev = Some(prev_ix);
                            cur = self.tree[cur_ix + match_count - 1].next;
                            self.tree[prev_ix].next = cur;

                            if el.count > match_count {
                                self.inline_stack.push(InlineEl {
                                    start: el.start,
                                    count: el.count - match_count,
                                    run_length: el.run_length,
                                    c: el.c,
                                    both: el.both,
                                })
                            }
                            count -= match_count;
                            if count > 0 {
                                cur_ix = cur.unwrap();
                            } else {
                                break;
                            }
                        }
                    }
                    if count > 0 {
                        if can_open {
                            self.inline_stack.push(InlineEl {
                                start: cur_ix,
                                run_length,
                                count,
                                c,
                                both,
                            });
                        } else {
                            for i in 0..count {
                                self.tree[cur_ix + i].item.body = ItemBody::Text {
                                    backslash_escaped: false,
                                };
                            }
                        }
                        prev_ix = cur_ix + count - 1;
                        prev = Some(prev_ix);
                        cur = self.tree[prev_ix].next;
                    }
                }
                ItemBody::MaybeSmartQuote(c, can_open, can_close) => {
                    self.tree[cur_ix].item.body = match c {
                        b'\'' => {
                            if let (Some(open_ix), true) = (single_quote_open, can_close) {
                                self.tree[open_ix].item.body = ItemBody::SynthesizeChar('‘');
                                single_quote_open = None;
                            } else if can_open {
                                single_quote_open = Some(cur_ix);
                            }
                            ItemBody::SynthesizeChar('’')
                        }
                        _ /* double quote */ => {
                            if can_close && double_quote_open {
                                double_quote_open = false;
                                ItemBody::SynthesizeChar('”')
                            } else {
                                if can_open && !double_quote_open {
                                    double_quote_open = true;
                                }
                                ItemBody::SynthesizeChar('“')
                            }
                        }
                    };
                    prev = cur;
                    cur = self.tree[cur_ix].next;
                }
                ItemBody::HardBreak(true) => {
                    // A backslash at the end of a block is not a hard break. The last item of
                    // an inline container's children (a link's text) is not the end of the
                    // block: this pass also runs on those children.
                    let in_inline = self
                        .tree
                        .peek_up()
                        .is_some_and(|up| self.tree[up].item.body.is_inline());
                    if self.tree[cur_ix].next.is_none() && !in_inline {
                        self.tree[cur_ix].item.body = ItemBody::SynthesizeChar('\\');
                    }
                    prev = cur;
                    cur = self.tree[cur_ix].next;
                }
                _ => {
                    prev = cur;
                    cur = self.tree[cur_ix].next;
                }
            }
        }
        self.inline_stack.pop_all(&mut self.tree);
    }

    fn disable_all_links(&mut self) {
        self.link_stack.disable_all_links();
        self.wikilink_stack.disable_all_links();
    }

    /// Drops the wikilink openers from `node` on, which a link or image opened at
    /// `node` encloses: a `]]` after it can't close a wikilink inside it. (Forming
    /// a link disables the other wikilink openers, but not those of embeds.)
    fn close_wikilinks_in(&mut self, node: TreeIndex) {
        while self
            .wikilink_stack
            .inner
            .last()
            .is_some_and(|el| el.node >= node)
        {
            self.wikilink_stack.pop();
        }
    }

    /// Returns next byte index, url and title.
    fn scan_inline_link(
        &self,
        underlying: &'input str,
        mut ix: usize,
        node: Option<TreeIndex>,
    ) -> Option<(usize, CowStr<'input>, CowStr<'input>, LinkSpans)> {
        if underlying.as_bytes().get(ix) != Some(&b'(') {
            return None;
        }
        ix += 1;

        let scan_separator = |ix: &mut usize| {
            let start = *ix;
            *ix += scan_while(&underlying.as_bytes()[*ix..], is_ascii_whitespace_no_nl);
            if let Some(bl) = scan_eol(&underlying.as_bytes()[*ix..]) {
                *ix += bl;
                *ix += skip_container_prefixes(
                    &self.tree,
                    &underlying.as_bytes()[*ix..],
                    self.options,
                );
            }
            *ix += scan_while(&underlying.as_bytes()[*ix..], is_ascii_whitespace_no_nl);
            *ix - start
        };

        scan_separator(&mut ix);

        let (dest_length, dest) = scan_link_dest(underlying, ix, LINK_MAX_NESTED_PARENS)?;
        let dest_start = ix + usize::from(underlying.as_bytes().get(ix) == Some(&b'<'));
        let dest_span = dest_start..dest_start + dest.len();
        let dest = unescape(dest, self.tree.is_in_table());
        ix += dest_length;

        let title_sep = scan_separator(&mut ix);

        let mut title_span = None;
        let title = if let Some((bytes_scanned, t)) = self.scan_link_title(underlying, ix, node) {
            if title_sep == 0 {
                return None;
            }
            title_span = Some(ix + 1..ix + bytes_scanned - 1);
            ix += bytes_scanned;
            scan_separator(&mut ix);
            t
        } else {
            "".into()
        };
        if underlying.as_bytes().get(ix) != Some(&b')') {
            return None;
        }
        ix += 1;

        Some((
            ix,
            dest,
            title,
            LinkSpans {
                dest_span,
                title_span,
            },
        ))
    }

    // returns (bytes scanned, title cow)
    fn scan_link_title(
        &self,
        text: &'input str,
        start_ix: usize,
        node: Option<TreeIndex>,
    ) -> Option<(usize, CowStr<'input>)> {
        let bytes = text.as_bytes();
        let open = match bytes.get(start_ix) {
            Some(b @ b'\'') | Some(b @ b'\"') | Some(b @ b'(') => *b,
            _ => return None,
        };
        let close = if open == b'(' { b')' } else { open };

        let mut title = String::new();
        let mut mark = start_ix + 1;
        let mut i = start_ix + 1;

        while i < bytes.len() {
            let c = bytes[i];

            if c == close {
                let cow = if mark == 1 {
                    (i - start_ix + 1, CowStr::from_replace_nuls(&text[mark..i]))
                } else {
                    title.push_str(&text[mark..i]);
                    (i - start_ix + 1, CowStr::from_replace_nuls(title))
                };

                return Some(cow);
            }
            if c == open {
                return None;
            }

            if c == b'\n' || c == b'\r' {
                if let Some(node_ix) = scan_nodes_to_ix(&self.tree, node, i + 1) {
                    if self.tree[node_ix].item.start > i {
                        title.push_str(&text[mark..i]);
                        title.push('\n');
                        i = self.tree[node_ix].item.start;
                        mark = i;
                        // The next node may start after a backslash escape (the first pass
                        // drops the backslash from the text): the escaped character is part of
                        // the title, so it can't close it.
                        if let ItemBody::Text {
                            backslash_escaped: true,
                        } = self.tree[node_ix].item.body
                        {
                            i += 1;
                        }
                        continue;
                    }
                }
            }
            if c == b'&' {
                if let (n, Some(value)) = scan_entity(&bytes[i..]) {
                    title.push_str(&text[mark..i]);
                    title.push_str(&value);
                    i += n;
                    mark = i;
                    continue;
                }
            }
            if self.tree.is_in_table()
                && c == b'\\'
                && i + 2 < bytes.len()
                && bytes[i + 1] == b'\\'
                && bytes[i + 2] == b'|'
            {
                // this runs if there are an even number of pipes in a table
                // if it's odd, then it gets parsed as normal
                title.push_str(&text[mark..i]);
                i += 2;
                mark = i;
            }
            if c == b'\\' && i + 1 < bytes.len() && is_ascii_punctuation(bytes[i + 1]) {
                title.push_str(&text[mark..i]);
                i += 1;
                mark = i;
            }

            i += 1;
        }

        None
    }

    fn make_math_span(&mut self, open: TreeIndex, mut close: TreeIndex) {
        let start_is_display = self.tree[open].next.filter(|&next_ix| {
            next_ix != close
                && matches!(
                    self.tree[next_ix].item.body,
                    ItemBody::MaybeMath(_can_open, _can_close, _brace_context)
                )
        });
        let end_is_display = self.tree[close].next.filter(|&next_ix| {
            matches!(
                self.tree[next_ix].item.body,
                ItemBody::MaybeMath(_can_open, _can_close, _brace_context)
            )
        });
        let is_display = start_is_display.is_some() && end_is_display.is_some();
        if is_display {
            // This unwrap() can't panic, because if the next variable were None, end_is_display would be None
            close = self.tree[close].next.unwrap();
            self.tree[open].next = Some(close);
            self.tree[open].item.end += 1;
            self.tree[close].item.start -= 1;
        } else {
            if self.tree[open].item.end == self.tree[close].item.start {
                // inline math spans cannot be empty
                self.tree[open].item.body = ItemBody::Text {
                    backslash_escaped: false,
                };
                return;
            }
            self.tree[open].next = Some(close);
        }
        let span_start = self.tree[open].item.end;
        let span_end = self.tree[close].item.start;

        let spanned_text = &self.text[span_start..span_end];
        let spanned_bytes = spanned_text.as_bytes();
        let mut buf: Option<String> = None;

        let mut start_ix = 0;
        let mut ix = 0;
        while ix < spanned_bytes.len() {
            let c = spanned_bytes[ix];
            if c == b'\r' || c == b'\n' {
                ix += 1;
                let buf = buf.get_or_insert_with(|| String::with_capacity(spanned_bytes.len()));
                buf.push_str(&spanned_text[start_ix..ix]);
                ix += skip_container_prefixes(&self.tree, &spanned_bytes[ix..], self.options);
                start_ix = ix;
            } else if c == b'\\'
                && spanned_bytes.get(ix + 1) == Some(&b'|')
                && self.tree.is_in_table()
            {
                let buf = buf.get_or_insert_with(|| String::with_capacity(spanned_bytes.len()));
                buf.push_str(&spanned_text[start_ix..ix]);
                buf.push('|');
                ix += 2;
                start_ix = ix;
            } else {
                ix += 1;
            }
        }

        let cow = if let Some(mut buf) = buf {
            buf.push_str(&spanned_text[start_ix..]);
            CowStr::from_replace_nuls(buf)
        } else {
            CowStr::from_replace_nuls(spanned_text)
        };

        self.tree[open].item.body = ItemBody::Math(self.allocs.allocate_cow(cow), is_display);
        self.tree[open].item.end = self.tree[close].item.end;
        self.tree[open].next = self.tree[close].next;
    }

    /// Make a code span.
    ///
    /// Both `open` and `close` are matching MaybeCode items.
    fn make_code_span(&mut self, open: TreeIndex, close: TreeIndex, preceding_backslash: bool) {
        let span_start = self.tree[open].item.end;
        let span_end = self.tree[close].item.start;
        let mut buf: Option<String> = None;

        let spanned_text = &self.text[span_start..span_end];
        let spanned_bytes = spanned_text.as_bytes();
        let mut start_ix = 0;
        let mut ix = 0;
        while ix < spanned_bytes.len() {
            let c = spanned_bytes[ix];
            if c == b'\r' || c == b'\n' {
                let buf = buf.get_or_insert_with(|| String::with_capacity(spanned_bytes.len()));
                buf.push_str(&spanned_text[start_ix..ix]);
                buf.push(' ');
                ix += scan_eol(&spanned_bytes[ix..]).unwrap_or(1);
                ix += skip_container_prefixes(&self.tree, &spanned_bytes[ix..], self.options);
                // A paragraph continuation line has its leading spaces and tabs stripped.
                ix += scan_while(&spanned_bytes[ix..], |c| c == b' ' || c == b'\t');
                start_ix = ix;
            } else if c == b'\\'
                && spanned_bytes.get(ix + 1) == Some(&b'|')
                && self.tree.is_in_table()
            {
                let buf = buf.get_or_insert_with(|| String::with_capacity(spanned_bytes.len()));
                buf.push_str(&spanned_text[start_ix..ix]);
                buf.push('|');
                ix += 2;
                start_ix = ix;
            } else {
                ix += 1;
            }
        }

        let (opening, closing, all_spaces) = {
            let s = if let Some(buf) = &mut buf {
                buf.push_str(&spanned_text[start_ix..]);
                &buf[..]
            } else {
                spanned_text
            };
            (
                s.as_bytes().first() == Some(&b' '),
                s.as_bytes().last() == Some(&b' '),
                s.bytes().all(|b| b == b' '),
            )
        };

        let cow: CowStr<'input> = if !all_spaces && opening && closing {
            if let Some(mut buf) = buf {
                if !buf.is_empty() {
                    buf.remove(0);
                    buf.pop();
                }
                CowStr::from_replace_nuls(buf)
            } else {
                CowStr::from_replace_nuls(&spanned_text[1..(spanned_text.len() - 1).max(1)])
            }
        } else if let Some(buf) = buf {
            CowStr::from_replace_nuls(buf)
        } else {
            CowStr::from_replace_nuls(spanned_text)
        };

        if preceding_backslash {
            self.tree[open].item.body = ItemBody::Text {
                backslash_escaped: true,
            };
            self.tree[open].item.end = self.tree[open].item.start + 1;
            self.tree[open].next = Some(close);
            self.tree[close].item.body = ItemBody::Code(self.allocs.allocate_cow(cow));
            self.tree[close].item.start = self.tree[open].item.start + 1;
        } else {
            self.tree[open].item.body = ItemBody::Code(self.allocs.allocate_cow(cow));
            self.tree[open].item.end = self.tree[close].item.end;
            self.tree[open].next = self.tree[close].next;
        }
    }

    /// On success, returns the inline html and the byte offset after it. The html is borrowed
    /// from `text` unless container prefixes had to be removed from its continuation lines.
    fn scan_inline_html(
        &mut self,
        text: &'input str,
        ix: usize,
    ) -> Option<(CowStr<'input>, usize)> {
        let bytes = text.as_bytes();
        let c = *bytes.get(ix)?;
        if c == b'!' {
            let tree = &self.tree;
            let options = self.options;
            let end = scan_inline_html_comment(bytes, ix + 1, &mut self.html_scan_guard, &|b| {
                skip_container_prefixes(tree, b, options)
            })?;
            Some((self.strip_container_prefixes(&text[ix - 1..end]), end))
        } else if c == b'?' {
            let end = scan_inline_html_processing(bytes, ix + 1, &mut self.html_scan_guard)?;
            Some((self.strip_container_prefixes(&text[ix - 1..end]), end))
        } else {
            let (span, i) = scan_html_block_inner(
                // Subtract 1 to include the < character
                &bytes[(ix - 1)..],
                Some(&|bytes| skip_container_prefixes(&self.tree, bytes, self.options)),
            )?;
            let end = i + ix - 1;
            // `scan_html_block_inner` leaves its buffer empty when nothing was skipped.
            let html = if span.is_empty() {
                CowStr::Borrowed(&text[ix - 1..end])
            } else {
                String::from_utf8(span).expect("invalid utf8").into()
            };
            Some((html, end))
        }
    }

    /// An inline HTML span that runs over several lines, without the container prefixes (`>`,
    /// list indentation) at the start of its continuation lines. Borrowed if there are none.
    /// Every cut is next to an ASCII byte (a line ending, or a prefix's space or `>`), so the
    /// pieces stay on char boundaries.
    fn strip_container_prefixes(&self, span: &'input str) -> CowStr<'input> {
        let bytes = span.as_bytes();
        let mut buffer = String::new();
        let mut last = 0;
        let mut i = 0;
        while let Some(n) = memchr::memchr2(b'\n', b'\r', &bytes[i..]) {
            i += n;
            let skipped = if let Some(eol) = scan_eol(&bytes[i..]) {
                i += eol;
                skip_container_prefixes(&self.tree, &bytes[i..], self.options)
            } else {
                // not a line break
                i += 1;
                0
            };
            if skipped > 0 {
                buffer.push_str(&span[last..i]);
                i += skipped;
                last = i;
            }
        }
        if last == 0 {
            CowStr::Borrowed(span)
        } else {
            buffer.push_str(&span[last..]);
            buffer.into()
        }
    }
}

/// Returns number of containers scanned.
pub(crate) fn scan_containers(
    tree: &Tree<Item>,
    line_start: &mut LineStart<'_>,
    options: Options,
    update_flags: bool,
) -> usize {
    let mut i = 0;
    let mut spine_iter = tree.walk_spine();
    for &node_ix in &mut spine_iter {
        match tree[node_ix].item.body {
            // This fix is lifted, almost verbatim,
            // from https://github.com/commonmark/cmark/pull/520/changes
            ItemBody::List(ref list_flags, _, _) | ItemBody::DefinitionList(ref list_flags)
                if update_flags =>
            {
                // Avoid quadratic behavior caused by deeply nested lists
                // for each blank line.
                if line_start.is_at_eol() {
                    if list_flags.get().contains(ListFlags::LAST_LINE_EMPTY)
                        && line_start.remaining_space() == 0
                    {
                        // Finish early if we encounter multiple blank lines.
                        // If the previous line was blank, then we know that this
                        // container has no children unless those children
                        // use indented lines to nest (in other words, blockquote
                        // and blockquote-like children aren't nested in here).
                        // Therefore, every child of this list will pass.
                        return tree.spine_len();
                    } else {
                        list_flags.set(list_flags.get() | ListFlags::LAST_LINE_EMPTY);
                    }
                } else {
                    list_flags.set(list_flags.get() & !ListFlags::LAST_LINE_EMPTY);
                }
            }
            ItemBody::BlockQuote(..) => {
                let save = line_start.clone();
                let indent = line_start.scan_space_upto(4);
                if indent >= 4 || !line_start.scan_blockquote_marker() {
                    *line_start = save;
                    break;
                }
            }
            ItemBody::ListItem(indent) => {
                let save = line_start.clone();
                if !line_start.scan_space(indent) && !line_start.is_at_eol() {
                    *line_start = save;
                    break;
                }
            }
            ItemBody::DefinitionListDefinition(indent) => {
                let save = line_start.clone();
                if !line_start.scan_space(indent) && !line_start.is_at_eol() {
                    *line_start = save;
                    break;
                }
            }
            ItemBody::FootnoteDefinition(..) if options.has_gfm_footnotes() => {
                let save = line_start.clone();
                if !line_start.scan_space(4) && !line_start.is_at_eol() {
                    *line_start = save;
                    break;
                }
            }
            _ => (),
        }
        i += 1;
    }
    for &node_ix in &mut spine_iter {
        if let ItemBody::List(ref list_flags, _, _) | ItemBody::DefinitionList(ref list_flags) =
            tree[node_ix].item.body
        {
            list_flags.set(list_flags.get() & !ListFlags::LAST_LINE_EMPTY);
        }
    }
    i
}

pub(crate) fn skip_container_prefixes(tree: &Tree<Item>, bytes: &[u8], options: Options) -> usize {
    let mut line_start = LineStart::new(bytes);
    let _ = scan_containers(tree, &mut line_start, options, false);
    line_start.bytes_scanned()
}

impl Tree<Item> {
    pub(crate) fn append_text(&mut self, start: usize, end: usize, backslash_escaped: bool) {
        if end > start {
            if let Some(ix) = self.cur() {
                if matches!(self[ix].item.body, ItemBody::Text { .. }) && self[ix].item.end == start
                {
                    self[ix].item.end = end;
                    return;
                }
            }
            self.append(Item {
                start,
                end,
                body: ItemBody::Text { backslash_escaped },
            });
        }
    }
    /// Returns true if the current node is inside a table.
    ///
    /// If `cur` is an ItemBody::Table, it would return false,
    /// but since the `TableRow` and `TableHead` and `TableCell`
    /// are children of the table, anything doing inline parsing
    /// doesn't need to care about that.
    pub(crate) fn is_in_table(&self) -> bool {
        fn might_be_in_table(item: &Item) -> bool {
            item.body.is_inline()
                || matches!(item.body, |ItemBody::TableHead| ItemBody::TableRow
                    | ItemBody::TableCell)
        }
        for &ix in self.walk_spine().rev() {
            if matches!(self[ix].item.body, ItemBody::Table(_)) {
                return true;
            }
            if !might_be_in_table(&self[ix].item) {
                return false;
            }
        }
        false
    }
}

#[derive(Copy, Clone, Debug)]
struct InlineEl {
    /// offset of tree node
    start: TreeIndex,
    /// number of delimiters available for matching
    count: usize,
    /// length of the run that these delimiters came from
    run_length: usize,
    /// b'*', b'_', or b'~'
    c: u8,
    /// can both open and close
    both: bool,
}

#[derive(Debug, Clone, Default)]
struct InlineStack {
    stack: Vec<InlineEl>,
    // Lower bounds for matching indices in the stack. For example
    // a strikethrough delimiter will never match with any element
    // in the stack with index smaller than
    // `lower_bounds[InlineStack::TILDES]`.
    lower_bounds: [usize; 11],
}

impl InlineStack {
    /// These are indices into the lower bounds array.
    /// Not both refers to the property that the delimiter can not both
    /// be opener as a closer.
    const UNDERSCORE_NOT_BOTH: usize = 0;
    const ASTERISK_NOT_BOTH: usize = 1;
    const ASTERISK_BASE: usize = 2;
    const TILDES: usize = 5;
    const UNDERSCORE_BASE: usize = 6;
    const CIRCUMFLEXES: usize = 9;
    const EQUALS: usize = 10;

    fn pop_all(&mut self, tree: &mut Tree<Item>) {
        for el in self.stack.drain(..) {
            for i in 0..el.count {
                tree[el.start + i].item.body = ItemBody::Text {
                    backslash_escaped: false,
                };
            }
        }
        self.lower_bounds = [0; 11];
    }

    fn get_lowerbound(&self, c: u8, count: usize, both: bool) -> usize {
        if c == b'_' {
            let mod3_lower = self.lower_bounds[InlineStack::UNDERSCORE_BASE + count % 3];
            if both {
                mod3_lower
            } else {
                min(
                    mod3_lower,
                    self.lower_bounds[InlineStack::UNDERSCORE_NOT_BOTH],
                )
            }
        } else if c == b'*' {
            let mod3_lower = self.lower_bounds[InlineStack::ASTERISK_BASE + count % 3];
            if both {
                mod3_lower
            } else {
                min(
                    mod3_lower,
                    self.lower_bounds[InlineStack::ASTERISK_NOT_BOTH],
                )
            }
        } else if c == b'^' {
            self.lower_bounds[InlineStack::CIRCUMFLEXES]
        } else if c == b'=' {
            self.lower_bounds[InlineStack::EQUALS]
        } else {
            self.lower_bounds[InlineStack::TILDES]
        }
    }

    fn set_lowerbound(&mut self, c: u8, count: usize, both: bool, new_bound: usize) {
        if c == b'_' {
            self.lower_bounds[InlineStack::UNDERSCORE_BASE + count % 3] = new_bound;
            if !both {
                self.lower_bounds[InlineStack::UNDERSCORE_NOT_BOTH] = new_bound;
            }
        } else if c == b'*' {
            self.lower_bounds[InlineStack::ASTERISK_BASE + count % 3] = new_bound;
            if !both {
                self.lower_bounds[InlineStack::ASTERISK_NOT_BOTH] = new_bound;
            }
        } else if c == b'^' {
            self.lower_bounds[InlineStack::CIRCUMFLEXES] = new_bound;
        } else if c == b'=' {
            self.lower_bounds[InlineStack::EQUALS] = new_bound;
        } else {
            self.lower_bounds[InlineStack::TILDES] = new_bound;
        }
    }

    fn truncate(&mut self, new_bound: usize) {
        self.stack.truncate(new_bound);
        for lower_bound in &mut self.lower_bounds {
            if *lower_bound > new_bound {
                *lower_bound = new_bound;
            }
        }
    }

    fn find_match(
        &mut self,
        tree: &mut Tree<Item>,
        c: u8,
        run_length: usize,
        both: bool,
    ) -> Option<InlineEl> {
        let lowerbound = min(self.stack.len(), self.get_lowerbound(c, run_length, both));
        let res = self.stack[lowerbound..]
            .iter()
            .cloned()
            .enumerate()
            .rfind(|(_, el)| {
                if (c == b'~' || c == b'^' || c == b'=') && run_length != el.run_length {
                    return false;
                }
                el.c == c
                    && (!both && !el.both
                        || (run_length + el.run_length) % 3 != 0
                        || run_length % 3 == 0)
            });

        if let Some((matching_ix, matching_el)) = res {
            let matching_ix = matching_ix + lowerbound;
            for el in &self.stack[(matching_ix + 1)..] {
                for i in 0..el.count {
                    tree[el.start + i].item.body = ItemBody::Text {
                        backslash_escaped: false,
                    };
                }
            }
            self.truncate(matching_ix);
            Some(matching_el)
        } else {
            self.set_lowerbound(c, run_length, both, self.stack.len());
            None
        }
    }

    /// As in cmark-gfm, a tilde run pairs with the nearest run the rule of three allows, and
    /// when that one's length differs, it and the runs after it stop being delimiters.
    fn find_tilde_match(
        &mut self,
        tree: &mut Tree<Item>,
        run_length: usize,
        both: bool,
    ) -> Option<InlineEl> {
        let lowerbound = min(
            self.stack.len(),
            self.get_lowerbound(b'~', run_length, both),
        );
        let mut seen = false;
        let found = self.stack[lowerbound..].iter().rposition(|el| {
            seen |= el.c == b'~';
            el.c == b'~'
                && (!both && !el.both
                    || (run_length + el.run_length) % 3 != 0
                    || run_length % 3 == 0)
        });
        let Some(found) = found else {
            if !seen {
                self.set_lowerbound(b'~', run_length, both, self.stack.len());
            }
            return None;
        };
        let matching_ix = lowerbound + found;
        let matching_el = self.stack[matching_ix].clone();
        let matches = matching_el.run_length == run_length;
        let first_literal = if matches {
            matching_ix + 1
        } else {
            matching_ix
        };
        for el in &self.stack[first_literal..] {
            for i in 0..el.count {
                tree[el.start + i].item.body = ItemBody::Text {
                    backslash_escaped: false,
                };
            }
        }
        self.truncate(matching_ix);
        matches.then_some(matching_el)
    }

    fn trim_lower_bound(&mut self, ix: usize) {
        self.lower_bounds[ix] = self.lower_bounds[ix].min(self.stack.len());
    }

    fn push(&mut self, el: InlineEl) {
        if el.c == b'~' {
            self.trim_lower_bound(InlineStack::TILDES);
        } else if el.c == b'^' {
            self.trim_lower_bound(InlineStack::CIRCUMFLEXES);
        } else if el.c == b'=' {
            self.trim_lower_bound(InlineStack::EQUALS);
        }
        self.stack.push(el)
    }
}

#[derive(Debug, Clone)]
enum RefScan<'a> {
    // label, source ix of label end
    LinkLabel(CowStr<'a>, usize),
    // the next node index, and the source ix of the end of the `[]`
    Collapsed(Option<TreeIndex>, usize),
    UnexpectedFootnote,
    Failed,
}

/// Skips forward within a block to a node which spans (ends inclusive) the given
/// index into the source.
fn scan_nodes_to_ix(
    tree: &Tree<Item>,
    mut node: Option<TreeIndex>,
    ix: usize,
) -> Option<TreeIndex> {
    while let Some(node_ix) = node {
        if tree[node_ix].item.end <= ix {
            node = tree[node_ix].next;
        } else {
            break;
        }
    }
    node
}

/// Scans an inline link label, which cannot be interrupted.
/// Returns number of bytes (including brackets) and label on success.
fn scan_link_label<'text>(
    tree: &Tree<Item>,
    text: &'text str,
    options: Options,
) -> Option<(usize, ReferenceLabel<'text>)> {
    let bytes = text.as_bytes();
    if bytes.len() < 2 || bytes[0] != b'[' {
        return None;
    }
    let linebreak_handler = |bytes: &[u8]| Some(skip_container_prefixes(tree, bytes, options));
    if options.contains(Options::ENABLE_FOOTNOTES)
        && b'^' == bytes[1]
        && bytes.get(2) != Some(&b']')
    {
        let linebreak_handler: &dyn Fn(&[u8]) -> Option<usize> = if options.has_gfm_footnotes() {
            &|_| None
        } else {
            &linebreak_handler
        };
        if let Some((byte_index, cow)) =
            scan_link_label_rest(&text[2..], linebreak_handler, tree.is_in_table())
        {
            return Some((byte_index + 2, ReferenceLabel::Footnote(cow)));
        }
    }
    let (byte_index, cow) =
        scan_link_label_rest(&text[1..], &linebreak_handler, tree.is_in_table())?;
    Some((byte_index + 1, ReferenceLabel::Link(cow)))
}

fn scan_reference<'b>(
    tree: &Tree<Item>,
    text: &'b str,
    cur_ix: TreeIndex,
    options: Options,
) -> RefScan<'b> {
    let start = tree[cur_ix].item.end;
    let tail = &text.as_bytes()[start..];

    if tail.starts_with(b"[]") {
        let next_ix = match tree[cur_ix].next {
            Some(next_ix) if tree[next_ix].item.start == tree[cur_ix].item.end => next_ix,
            _ => return RefScan::Failed,
        };
        // TODO: this unwrap is sus and should be looked at closer
        let closing_node = tree[next_ix].next.unwrap();
        RefScan::Collapsed(tree[closing_node].next, tree[closing_node].item.end)
    } else {
        let label = scan_link_label(tree, &text[start..], options);
        match label {
            Some((ix, ReferenceLabel::Link(label))) => RefScan::LinkLabel(label, start + ix),
            Some((_ix, ReferenceLabel::Footnote(_label))) => RefScan::UnexpectedFootnote,
            None => RefScan::Failed,
        }
    }
}

#[derive(Clone, Default)]
struct LinkStack {
    inner: Vec<LinkStackEl>,
    disabled_ix: usize,
}

impl LinkStack {
    fn push(&mut self, el: LinkStackEl) {
        self.inner.push(el);
    }

    fn pop(&mut self) -> Option<LinkStackEl> {
        let el = self.inner.pop();
        self.disabled_ix = core::cmp::min(self.disabled_ix, self.inner.len());
        el
    }

    fn clear(&mut self) {
        self.inner.clear();
        self.disabled_ix = 0;
    }

    fn disable_all_links(&mut self) {
        for el in &mut self.inner[self.disabled_ix..] {
            if el.ty == LinkStackTy::Link {
                el.ty = LinkStackTy::Disabled;
            }
        }
        self.disabled_ix = self.inner.len();
    }
}

#[derive(Clone, Debug)]
struct LinkStackEl {
    node: TreeIndex,
    ty: LinkStackTy,
}

#[derive(PartialEq, Clone, Debug)]
enum LinkStackTy {
    Link,
    Image,
    Disabled,
}

/// Contains the destination URL, title and source span of a reference definition.
#[derive(Clone, Debug)]
pub struct LinkDef<'a> {
    pub dest: CowStr<'a>,
    pub title: Option<CowStr<'a>>,
    pub span: Range<usize>,
}

impl<'a> LinkDef<'a> {
    pub fn into_static(self) -> LinkDef<'static> {
        LinkDef {
            dest: self.dest.into_static(),
            title: self.title.map(|s| s.into_static()),
            span: self.span,
        }
    }
}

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

/// Contains the destination URL, title and source span of a reference definition.
#[derive(Clone, Debug)]
pub struct FootnoteDef {
    pub use_count: usize,
}

/// Tracks tree indices of code span delimiters of each length. It should prevent
/// quadratic scanning behaviours by providing (amortized) constant time lookups.
struct CodeDelims {
    inner: HashMap<usize, VecDeque<TreeIndex>>,
    seen_first: bool,
}

impl CodeDelims {
    fn new() -> Self {
        Self {
            inner: Default::default(),
            seen_first: false,
        }
    }

    fn insert(&mut self, count: usize, ix: TreeIndex) {
        if self.seen_first {
            self.inner.entry(count).or_default().push_back(ix);
        } else {
            // Skip the first insert, since that delimiter will always
            // be an opener and not a closer.
            self.seen_first = true;
        }
    }

    fn is_populated(&self) -> bool {
        !self.inner.is_empty()
    }

    fn find(&mut self, open_ix: TreeIndex, count: usize) -> Option<TreeIndex> {
        while let Some(ix) = self.inner.get_mut(&count)?.pop_front() {
            if ix > open_ix {
                return Some(ix);
            }
        }
        None
    }

    fn clear(&mut self) {
        self.inner.clear();
        self.seen_first = false;
    }
}

/// Tracks brace contexts and delimiter length for math delimiters.
/// Provides amortized constant-time lookups.
struct MathDelims {
    inner: HashMap<u8, VecDeque<(TreeIndex, bool, bool)>>,
}

impl MathDelims {
    fn new() -> Self {
        Self {
            inner: Default::default(),
        }
    }

    fn insert(
        &mut self,
        delim_is_display: bool,
        brace_context: u8,
        ix: TreeIndex,
        can_close: bool,
    ) {
        self.inner
            .entry(brace_context)
            .or_default()
            .push_back((ix, can_close, delim_is_display));
    }

    fn is_populated(&self) -> bool {
        !self.inner.is_empty()
    }

    fn find(
        &mut self,
        tree: &Tree<Item>,
        open_ix: TreeIndex,
        is_display: bool,
        brace_context: u8,
    ) -> Option<TreeIndex> {
        while let Some((ix, can_close, delim_is_display)) =
            self.inner.get_mut(&brace_context)?.pop_front()
        {
            if ix <= open_ix || (is_display && tree[open_ix].next == Some(ix)) {
                continue;
            }
            let can_close = can_close && tree[open_ix].item.end != tree[ix].item.start;
            if (!is_display && can_close) || (is_display && delim_is_display) {
                return Some(ix);
            }
            // if we can't use it, leave it in the queue as a tombstone for the next
            // thing that tries to match it
            self.inner
                .get_mut(&brace_context)?
                .push_front((ix, can_close, delim_is_display));
            break;
        }
        None
    }

    fn clear(&mut self) {
        self.inner.clear();
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(crate) struct LinkIndex(usize);

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(crate) struct CowIndex(usize);

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(crate) struct AlignmentIndex(usize);

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(crate) struct HeadingIndex(NonZeroUsize);

#[derive(Clone)]
pub(crate) struct Allocations<'a> {
    pub refdefs: RefDefs<'a>,
    pub footdefs: FootnoteDefs<'a>,
    links: Vec<(LinkType, CowStr<'a>, CowStr<'a>, CowStr<'a>)>,
    /// Indexed like `links`; `None` where the destination is not in the source.
    link_spans: Vec<Option<LinkSpans>>,
    pub source_refdefs: SourceRefDefs<'a>,
    cows: Vec<CowStr<'a>>,
    alignments: Vec<Vec<Alignment>>,
    headings: Vec<HeadingAttributes<'a>>,
}

/// Used by the heading attributes extension.
#[derive(Clone)]
pub(crate) struct HeadingAttributes<'a> {
    pub id: Option<CowStr<'a>>,
    pub classes: Vec<CowStr<'a>>,
    pub attrs: Vec<(CowStr<'a>, Option<CowStr<'a>>)>,
}

/// Keeps track of the reference definitions defined in the document.
#[derive(Clone, Debug)]
pub enum RefDefs<'input> {
    CaseSensitive(HashMap<LinkLabel<'input>, LinkDef<'input>>),
    CaseInsensitive(HashMap<UniCase<LinkLabel<'input>>, LinkDef<'input>>),
}

/// Keeps track of the footnote definitions defined in the document.
#[derive(Clone, Debug)]
pub enum FootnoteDefs<'input> {
    CaseSensitive(HashMap<FootnoteLabel<'input>, FootnoteDef>),
    CaseInsensitive(HashMap<UniCase<FootnoteLabel<'input>>, FootnoteDef>),
}

impl<'input, 'b, 's> RefDefs<'input>
where
    's: 'b,
{
    /// Performs a lookup on reference label using unicode case folding.
    pub fn get(&'s self, key: &'b str) -> Option<&'b LinkDef<'input>> {
        match self {
            RefDefs::CaseSensitive(map) => map.get(&CowStr::from_replace_nuls(key)),
            RefDefs::CaseInsensitive(map) => map.get(&UniCase::new(CowStr::from_replace_nuls(key))),
        }
    }

    /// Provides an iterator over all the document's reference definitions.
    pub fn iter(&'s self) -> impl Iterator<Item = (&'s str, &'s LinkDef<'input>)> {
        match self {
            RefDefs::CaseSensitive(map) => Either::Left(map.iter().map(|(k, v)| (k.as_ref(), v))),
            RefDefs::CaseInsensitive(map) => {
                Either::Right(map.iter().map(|(k, v)| (k.as_ref(), v)))
            }
        }
    }

    /// Insert, if it doesn't exist, an entry.
    pub fn insert_if_not_set(
        &'_ mut self,
        label: CowStr<'input>,
        link_def: LinkDef<'input>,
    ) -> &mut LinkDef<'input> {
        match self {
            RefDefs::CaseSensitive(map) => map.entry(label).or_insert(link_def),
            RefDefs::CaseInsensitive(map) => map.entry(UniCase::new(label)).or_insert(link_def),
        }
    }
}

impl<'input, 'b, 's> FootnoteDefs<'input>
where
    's: 'b,
{
    /// Performs a lookup on reference label using unicode case folding.
    pub fn contains(&'s self, key: &'b str) -> bool {
        match self {
            FootnoteDefs::CaseSensitive(map) => map.contains_key(&CowStr::from_replace_nuls(key)),
            FootnoteDefs::CaseInsensitive(map) => {
                map.contains_key(&UniCase::new(CowStr::from_replace_nuls(key)))
            }
        }
    }
    /// Performs a lookup on reference label using unicode case folding.
    pub fn get_mut(&'s mut self, key: CowStr<'input>) -> Option<&'s mut FootnoteDef> {
        match self {
            FootnoteDefs::CaseSensitive(map) => map.get_mut(&CowStr::from_replace_nuls(key)),
            FootnoteDefs::CaseInsensitive(map) => {
                map.get_mut(&UniCase::new(CowStr::from_replace_nuls(key)))
            }
        }
    }
    /// Insert, wrapping in UniCase if needed.
    pub fn insert(&mut self, label: CowStr<'input>, def: FootnoteDef) {
        match self {
            FootnoteDefs::CaseSensitive(map) => map.insert(label, def),
            FootnoteDefs::CaseInsensitive(map) => map.insert(UniCase::new(label), def),
        };
    }
}

impl<'a> Allocations<'a> {
    pub fn new(options: Options) -> Self {
        Self {
            refdefs: if options.contains(Options::CASE_SENSITIVE_REFDEF) {
                RefDefs::CaseSensitive(Default::default())
            } else {
                RefDefs::CaseInsensitive(Default::default())
            },
            footdefs: if options.contains(Options::CASE_SENSITIVE_REFDEF) {
                FootnoteDefs::CaseSensitive(Default::default())
            } else {
                FootnoteDefs::CaseInsensitive(Default::default())
            },
            links: Vec::with_capacity(128),
            link_spans: Vec::new(),
            source_refdefs: SourceRefDefs::default(),
            cows: Vec::new(),
            alignments: Vec::new(),
            headings: Vec::new(),
        }
    }

    pub fn allocate_cow(&mut self, cow: CowStr<'a>) -> CowIndex {
        let ix = self.cows.len();
        self.cows.push(cow);
        CowIndex(ix)
    }

    pub fn allocate_link(
        &mut self,
        ty: LinkType,
        url: CowStr<'a>,
        title: CowStr<'a>,
        id: CowStr<'a>,
    ) -> LinkIndex {
        let ix = self.links.len();
        self.links.push((ty, url, title, id));
        LinkIndex(ix)
    }

    pub fn allocate_alignment(&mut self, alignment: Vec<Alignment>) -> AlignmentIndex {
        let ix = self.alignments.len();
        self.alignments.push(alignment);
        AlignmentIndex(ix)
    }

    pub fn allocate_heading(&mut self, attrs: HeadingAttributes<'a>) -> HeadingIndex {
        let ix = self.headings.len();
        self.headings.push(attrs);
        // This won't panic. `self.headings.len()` can't be `usize::MAX` since
        // such a long Vec cannot fit in memory.
        let ix_nonzero = NonZeroUsize::new(ix.wrapping_add(1)).expect("too many headings");
        HeadingIndex(ix_nonzero)
    }

    pub fn take_cow(&mut self, ix: CowIndex) -> CowStr<'a> {
        core::mem::replace(&mut self.cows[ix.0], "".into())
    }

    pub fn set_link_spans(&mut self, ix: LinkIndex, spans: LinkSpans) {
        if self.link_spans.len() <= ix.0 {
            self.link_spans.resize(ix.0 + 1, None);
        }
        self.link_spans[ix.0] = Some(spans);
    }

    pub fn link_spans(&self, ix: LinkIndex) -> Option<&LinkSpans> {
        self.link_spans.get(ix.0)?.as_ref()
    }

    pub fn take_link(&mut self, ix: LinkIndex) -> (LinkType, CowStr<'a>, CowStr<'a>, CowStr<'a>) {
        let default_link = (LinkType::ShortcutUnknown, "".into(), "".into(), "".into());
        core::mem::replace(&mut self.links[ix.0], default_link)
    }

    pub fn take_alignment(&mut self, ix: AlignmentIndex) -> Vec<Alignment> {
        core::mem::take(&mut self.alignments[ix.0])
    }
}

impl<'a> Index<CowIndex> for Allocations<'a> {
    type Output = CowStr<'a>;

    fn index(&self, ix: CowIndex) -> &Self::Output {
        self.cows.index(ix.0)
    }
}

impl<'a> Index<LinkIndex> for Allocations<'a> {
    type Output = (LinkType, CowStr<'a>, CowStr<'a>, CowStr<'a>);

    fn index(&self, ix: LinkIndex) -> &Self::Output {
        self.links.index(ix.0)
    }
}

impl<'a> Index<AlignmentIndex> for Allocations<'a> {
    type Output = Vec<Alignment>;

    fn index(&self, ix: AlignmentIndex) -> &Self::Output {
        self.alignments.index(ix.0)
    }
}

impl<'a> Index<HeadingIndex> for Allocations<'a> {
    type Output = HeadingAttributes<'a>;

    fn index(&self, ix: HeadingIndex) -> &Self::Output {
        self.headings.index(ix.0.get() - 1)
    }
}

/// A struct containing information on the reachability of certain inline HTML
/// elements. In particular, for cdata elements (`<![CDATA[`), processing
/// elements (`<?`) and declarations (`<!DECLARATION`). The respectives usizes
/// represent the indices before which a scan will always fail and can hence
/// be skipped.
#[derive(Clone, Default)]
pub(crate) struct HtmlScanGuard {
    pub cdata: usize,
    pub processing: usize,
    pub declaration: usize,
    pub comment: usize,
}

/// Trait to customize [`Parser`] behavior with callbacks. See [`Parser::new_with_callbacks`].
///
/// All methods have a default implementation, so you can choose which ones to override.
pub trait ParserCallbacks<'input> {
    /// Potentially provide a custom definition for a broken link.
    ///
    /// In case the parser encounters any potential links that have a broken
    /// reference (e.g `[foo]` when there is no `[foo]: ` entry at the bottom)
    /// this callback will be called with information about the reference,
    /// and the returned pair will be used as the link URL and title if it is not
    /// `None`.
    fn handle_broken_link(
        &mut self,
        #[allow(unused_variables)] link: BrokenLink<'input>,
    ) -> Option<(CowStr<'input>, CowStr<'input>)> {
        None
    }
}

/// Wrapper to implement [`ParserCallbacks::handle_broken_link`] with a closure.
///
/// Used internally by [`Parser::new_with_broken_link_callback`].
#[allow(missing_debug_implementations)]
pub struct BrokenLinkCallback<F>(Option<F>);

impl<'input, F> ParserCallbacks<'input> for BrokenLinkCallback<F>
where
    F: FnMut(BrokenLink<'input>) -> Option<(CowStr<'input>, CowStr<'input>)>,
{
    fn handle_broken_link(
        &mut self,
        link: BrokenLink<'input>,
    ) -> Option<(CowStr<'input>, CowStr<'input>)> {
        self.0.as_mut().and_then(|cb| cb(link))
    }
}

impl<'input> ParserCallbacks<'input> for Box<dyn ParserCallbacks<'input>> {
    fn handle_broken_link(
        &mut self,
        link: BrokenLink<'input>,
    ) -> Option<(CowStr<'input>, CowStr<'input>)> {
        (**self).handle_broken_link(link)
    }
}

/// [Parser] callbacks that do nothing.
///
/// Used when no custom callbacks are provided.
#[allow(missing_debug_implementations)]
pub struct DefaultParserCallbacks;

impl<'input> ParserCallbacks<'input> for DefaultParserCallbacks {}

/// Markdown event and source range iterator.
///
/// Generates tuples where the first element is the markdown event and the second
/// is a the corresponding range in the source string.
///
/// Constructed from a `Parser` using its
/// [`into_offset_iter`](struct.Parser.html#method.into_offset_iter) method.
#[derive(Debug)]
pub struct OffsetIter<'a, CB> {
    parser: Parser<'a, CB>,
}

impl<'a, CB: ParserCallbacks<'a>> OffsetIter<'a, CB> {
    /// Returns a reference to the internal reference definition tracker.
    pub fn reference_definitions(&self) -> &RefDefs<'a> {
        self.parser.reference_definitions()
    }

    /// Returns every link reference definition of the document in source order, with
    /// the source ranges of its destination and title.
    pub fn source_reference_definitions(&self) -> &SourceRefDefs<'a> {
        self.parser.source_reference_definitions()
    }

    /// Returns the source ranges of the destination and title of the innermost link or
    /// image that has started and not yet ended: the one whose [`Event::Start`] was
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
            ItemBody::Link(ix) | ItemBody::Image(ix) => inner.allocs.link_spans(ix),
            _ => None,
        }
    }
}

impl<'a, CB: ParserCallbacks<'a>> Iterator for OffsetIter<'a, CB> {
    type Item = (Event<'a>, Range<usize>);

    fn next(&mut self) -> Option<Self::Item> {
        self.parser
            .inner
            .next_event_range(&mut self.parser.callbacks)
    }
}

impl<'a, CB: ParserCallbacks<'a>> Iterator for Parser<'a, CB> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        self.inner
            .next_event_range(&mut self.callbacks)
            .map(|(event, _range)| event)
    }
}

impl<'a, CB: ParserCallbacks<'a>> FusedIterator for Parser<'a, CB> {}

impl<'input> ParserInner<'input> {
    fn next_event_range(
        &mut self,
        callbacks: &mut dyn ParserCallbacks<'input>,
    ) -> Option<(Event<'input>, Range<usize>)> {
        match self.tree.cur() {
            None => {
                let ix = self.tree.pop()?;
                let ix = if matches!(self.tree[ix].item.body, ItemBody::TightParagraph) {
                    // tight paragraphs emit nothing
                    self.tree.next_sibling(ix);
                    return self.next_event_range(callbacks);
                } else {
                    ix
                };
                let tag_end = body_to_tag_end(&self.tree[ix].item.body);
                self.tree.next_sibling(ix);
                let span = self.tree[ix].item.start..self.tree[ix].item.end;
                debug_assert!(span.start <= span.end);
                Some((Event::End(tag_end), span))
            }
            Some(cur_ix) => {
                let cur_ix = if matches!(self.tree[cur_ix].item.body, ItemBody::TightParagraph) {
                    // tight paragraphs emit nothing
                    self.tree.push();
                    self.tree.cur().unwrap()
                } else {
                    cur_ix
                };
                if self.tree[cur_ix].item.body.is_maybe_inline() {
                    self.handle_inline(callbacks);
                }

                let item = self.tree[cur_ix].item.clone();
                let event = item_to_event(&item, self.text, &mut self.allocs);
                if let Event::Start(..) = event {
                    self.tree.push();
                } else {
                    self.tree.next_sibling(cur_ix);
                }
                debug_assert!(item.start <= item.end);
                Some((event, item.start..item.end))
            }
        }
    }
}

fn body_to_tag_end(body: &ItemBody) -> TagEnd {
    match *body {
        ItemBody::Paragraph => TagEnd::Paragraph,
        ItemBody::Emphasis => TagEnd::Emphasis,
        ItemBody::Superscript => TagEnd::Superscript,
        ItemBody::Subscript => TagEnd::Subscript,
        ItemBody::Strong => TagEnd::Strong,
        ItemBody::Strikethrough => TagEnd::Strikethrough,
        ItemBody::Highlight => TagEnd::Highlight,
        ItemBody::Link(..) => TagEnd::Link,
        ItemBody::Image(..) => TagEnd::Image,
        ItemBody::Heading(level, _) => TagEnd::Heading(level),
        ItemBody::IndentCodeBlock | ItemBody::FencedCodeBlock(..) => TagEnd::CodeBlock,
        ItemBody::Container(_, kind, _) => TagEnd::ContainerBlock(kind),
        ItemBody::BlockQuote(kind) => TagEnd::BlockQuote(kind),
        ItemBody::HtmlBlock => TagEnd::HtmlBlock,
        ItemBody::List(_, c, _) => {
            let is_ordered = c == b'.' || c == b')';
            TagEnd::List(is_ordered)
        }
        ItemBody::ListItem(_) => TagEnd::Item,
        ItemBody::TableHead => TagEnd::TableHead,
        ItemBody::TableCell => TagEnd::TableCell,
        ItemBody::TableRow => TagEnd::TableRow,
        ItemBody::Table(..) => TagEnd::Table,
        ItemBody::FootnoteDefinition(..) => TagEnd::FootnoteDefinition,
        ItemBody::MetadataBlock(kind) => TagEnd::MetadataBlock(kind),
        ItemBody::DefinitionList(_) => TagEnd::DefinitionList,
        ItemBody::DefinitionListTitle => TagEnd::DefinitionListTitle,
        ItemBody::DefinitionListDefinition(_) => TagEnd::DefinitionListDefinition,
        _ => panic!("unexpected item body {:?}", body),
    }
}

fn item_to_event<'a>(item: &Item, text: &'a str, allocs: &mut Allocations<'a>) -> Event<'a> {
    let tag = match item.body {
        ItemBody::Text { .. } => return Event::Text(text[item.start..item.end].into()),
        ItemBody::Code(cow_ix) => return Event::Code(allocs.take_cow(cow_ix)),
        ItemBody::SynthesizeText(cow_ix) => {
            return Event::Text(allocs.take_cow(cow_ix));
        }
        ItemBody::SynthesizeChar(c) => return Event::Text(c.into()),
        ItemBody::HtmlBlock => Tag::HtmlBlock,
        ItemBody::Html => {
            return Event::Html(CowStr::from_replace_nuls(&text[item.start..item.end]));
        }
        ItemBody::InlineHtml => {
            return Event::InlineHtml(CowStr::from_replace_nuls(&text[item.start..item.end]));
        }
        ItemBody::OwnedInlineHtml(cow_ix) => return Event::InlineHtml(allocs.take_cow(cow_ix)),
        ItemBody::SoftBreak => return Event::SoftBreak,
        ItemBody::HardBreak(_) => return Event::HardBreak,
        ItemBody::FootnoteReference(cow_ix) => {
            return Event::FootnoteReference(allocs.take_cow(cow_ix))
        }
        ItemBody::TaskListMarker(checked) => return Event::TaskListMarker(checked),
        ItemBody::Rule => return Event::Rule,
        ItemBody::Paragraph => Tag::Paragraph,
        ItemBody::Emphasis => Tag::Emphasis,
        ItemBody::Superscript => Tag::Superscript,
        ItemBody::Subscript => Tag::Subscript,
        ItemBody::Strong => Tag::Strong,
        ItemBody::Strikethrough => Tag::Strikethrough,
        ItemBody::Highlight => Tag::Highlight,
        ItemBody::Link(link_ix) => {
            let (link_type, dest_url, title, id) = allocs.take_link(link_ix);
            Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }
        }
        ItemBody::Image(link_ix) => {
            let (link_type, dest_url, title, id) = allocs.take_link(link_ix);
            Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }
        }
        ItemBody::Heading(level, Some(heading_ix)) => {
            let HeadingAttributes { id, classes, attrs } = allocs.index(heading_ix);
            Tag::Heading {
                level,
                id: id.clone(),
                classes: classes.clone(),
                attrs: attrs.clone(),
            }
        }
        ItemBody::Heading(level, None) => Tag::Heading {
            level,
            id: None,
            classes: Vec::new(),
            attrs: Vec::new(),
        },
        ItemBody::FencedCodeBlock(cow_ix) => {
            Tag::CodeBlock(CodeBlockKind::Fenced(allocs.take_cow(cow_ix)))
        }
        ItemBody::IndentCodeBlock => Tag::CodeBlock(CodeBlockKind::Indented),
        ItemBody::Container(_, kind, cow_ix) => Tag::ContainerBlock(kind, allocs.take_cow(cow_ix)),
        ItemBody::BlockQuote(kind) => Tag::BlockQuote(kind),
        ItemBody::List(_, c, listitem_start) => {
            if c == b'.' || c == b')' {
                Tag::List(Some(listitem_start))
            } else {
                Tag::List(None)
            }
        }
        ItemBody::ListItem(_) => Tag::Item,
        ItemBody::TableHead => Tag::TableHead,
        ItemBody::TableCell => Tag::TableCell,
        ItemBody::TableRow => Tag::TableRow,
        ItemBody::Table(alignment_ix) => Tag::Table(allocs.take_alignment(alignment_ix)),
        ItemBody::FootnoteDefinition(cow_ix) => Tag::FootnoteDefinition(allocs.take_cow(cow_ix)),
        ItemBody::MetadataBlock(kind) => Tag::MetadataBlock(kind),
        ItemBody::Math(cow_ix, is_display) => {
            return if is_display {
                Event::DisplayMath(allocs.take_cow(cow_ix))
            } else {
                Event::InlineMath(allocs.take_cow(cow_ix))
            }
        }
        ItemBody::DefinitionList(_) => Tag::DefinitionList,
        ItemBody::DefinitionListTitle => Tag::DefinitionListTitle,
        ItemBody::DefinitionListDefinition(_) => Tag::DefinitionListDefinition,
        _ => panic!("unexpected item body {:?}", item.body),
    };

    Event::Start(tag)
}

#[cfg(test)]
mod test {
    use alloc::{borrow::ToOwned, string::ToString, vec::Vec};

    use super::*;
    use crate::tree::Node;

    // TODO: move these tests to tests/html.rs?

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
    #[cfg(target_pointer_width = "64")]
    fn node_size() {
        let node_size = core::mem::size_of::<Node<Item>>();
        assert_eq!(48, node_size);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn body_size() {
        let body_size = core::mem::size_of::<ItemBody>();
        assert_eq!(16, body_size);
    }

    #[test]
    fn single_open_fish_bracket() {
        // dont crash
        assert_eq!(3, Parser::new("<").count());
    }

    #[test]
    fn lone_hashtag() {
        // dont crash
        assert_eq!(2, Parser::new("#").count());
    }

    #[test]
    fn lots_of_backslashes() {
        // dont crash
        Parser::new("\\\\\r\r").count();
        Parser::new("\\\r\r\\.\\\\\r\r\\.\\").count();
    }

    #[test]
    fn issue_1030() {
        let mut opts = Options::empty();
        opts.insert(Options::ENABLE_WIKILINKS);

        let parser = Parser::new_ext("For a new ferrari, [[Wikientry|click here]]!", opts);

        let offsets = parser
            .into_offset_iter()
            .map(|(_ev, range)| range)
            .collect::<Vec<_>>();
        let expected_offsets = vec![
            (0..44),  // Paragraph START
            (0..19),  // `For a new ferrari, `
            (19..43), // Wikilink START
            (31..41), // `click here`
            (19..43), // Wikilink END
            (43..44), // `!`
            (0..44),  // Paragraph END
        ];
        assert_eq!(offsets, expected_offsets);
    }

    #[test]
    fn issue_320() {
        // dont crash
        parser_with_extensions(":\r\t> |\r:\r\t> |\r").count();
    }

    #[test]
    fn issue_319() {
        // dont crash
        parser_with_extensions("|\r-]([^|\r-]([^").count();
        parser_with_extensions("|\r\r=][^|\r\r=][^car").count();
    }

    #[test]
    fn issue_303() {
        // dont crash
        parser_with_extensions("[^\r\ra]").count();
        parser_with_extensions("\r\r]Z[^\x00\r\r]Z[^\x00").count();
    }

    #[test]
    fn issue_313() {
        // dont crash
        parser_with_extensions("*]0[^\r\r*]0[^").count();
        parser_with_extensions("[^\r> `][^\r> `][^\r> `][").count();
    }

    #[test]
    fn issue_311() {
        // dont crash
        parser_with_extensions("\\\u{0d}-\u{09}\\\u{0d}-\u{09}").count();
    }

    #[test]
    fn issue_283() {
        let input = core::str::from_utf8(b"\xf0\x9b\xb2\x9f<td:^\xf0\x9b\xb2\x9f").unwrap();
        // dont crash
        parser_with_extensions(input).count();
    }

    #[test]
    fn issue_289() {
        // dont crash
        parser_with_extensions("> - \\\n> - ").count();
        parser_with_extensions("- \n\n").count();
    }

    #[test]
    fn issue_306() {
        // dont crash
        parser_with_extensions("*\r_<__*\r_<__*\r_<__*\r_<__").count();
    }

    #[test]
    fn issue_305() {
        // dont crash
        parser_with_extensions("_6**6*_*").count();
    }

    #[test]
    fn another_emphasis_panic() {
        parser_with_extensions("*__#_#__*").count();
    }

    #[test]
    fn offset_iter() {
        let event_offsets: Vec<_> = Parser::new("*hello* world")
            .into_offset_iter()
            .map(|(_ev, range)| range)
            .collect();
        let expected_offsets = vec![(0..13), (0..7), (1..6), (0..7), (7..13), (0..13)];
        assert_eq!(expected_offsets, event_offsets);
    }

    #[test]
    fn issue_1142_deflist_offset_is_char_boundary() {
        // Title `%`, definition whose text is combining acute U+0301, then a
        // TAB-indented second definition. The second definition's start used
        // to land inside the combining character.
        let doc = "%\n:\u{301}\n\t:";
        let mut opts = Options::empty();
        opts.insert(Options::ENABLE_DEFINITION_LIST);
        for (_event, range) in Parser::new_ext(doc, opts).into_offset_iter() {
            let _ = &doc[range];
        }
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
    fn issue_983_tab_indented_list_offsets() {
        // A nested list indented with a TAB could start on the previous line:
        // inside the code block in the issue's input, or inside `漢` in the
        // definition list below. With spaces it starts on its own line.
        for (doc, expected_starts) in [
            (
                "*     indented code block\n\t+ nested list\n",
                [0, 0, 27, 27],
            ),
            (
                "*     indented code block\n  + nested list\n",
                [0, 0, 28, 28],
            ),
            ("- a\r\n\t1. b\r\n", [0, 0, 6, 6]),
            ("> - a\n>\t- b\n", [2, 2, 8, 8]),
        ] {
            let starts: Vec<_> = Parser::new(doc)
                .into_offset_iter()
                .filter_map(|(event, range)| match event {
                    Event::Start(Tag::List(_) | Tag::Item) => Some(range.start),
                    _ => None,
                })
                .collect();
            assert_eq!(starts, expected_starts, "{doc:?}");
        }

        for (doc, expected_starts) in [("a\n:\n\t漢\n\t- o\n", [0, 0, 2, 10, 10])] {
            let starts: Vec<_> = Parser::new_ext(doc, Options::ENABLE_DEFINITION_LIST)
                .into_offset_iter()
                .filter_map(|(event, range)| match event {
                    Event::Start(
                        Tag::List(_)
                        | Tag::Item
                        | Tag::DefinitionList
                        | Tag::DefinitionListTitle
                        | Tag::DefinitionListDefinition,
                    ) => Some(range.start),
                    _ => None,
                })
                .collect();
            assert_eq!(starts, expected_starts, "{doc:?}");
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
    fn reference_link_offsets() {
        let range =
            Parser::new("# H1\n[testing][Some reference]\n\n[Some reference]: https://github.com")
                .into_offset_iter()
                .filter_map(|(ev, range)| match ev {
                    Event::Start(
                        Tag::Link {
                            link_type: LinkType::Reference,
                            ..
                        },
                        ..,
                    ) => Some(range),
                    _ => None,
                })
                .next()
                .unwrap();
        assert_eq!(5..30, range);
    }

    #[test]
    fn collapsed_link_offsets() {
        // A collapsed reference link (`[foo][]`) must span the trailing `[]`,
        // like a full reference link, rather than stopping at the label.
        let range = Parser::new("[foo][]\n\n[foo]: /url")
            .into_offset_iter()
            .filter_map(|(ev, range)| match ev {
                Event::Start(
                    Tag::Link {
                        link_type: LinkType::Collapsed,
                        ..
                    },
                    ..,
                ) => Some(range),
                _ => None,
            })
            .next()
            .unwrap();
        assert_eq!(0..7, range);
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

    #[test]
    fn issue_1131_code_span_strips_continuation_indent() {
        // The leading spaces and tabs of a paragraph continuation line are not
        // part of the code span content, and CRLF is a single line ending. The
        // span's range still covers the source from backtick to backtick.
        for (doc, code, range) in [
            ("`` a\n  `b`\n  ``", "a `b`", 0..15),
            ("`a\n\t b`", "a b", 0..7),
            ("`a\r\n   b`", "a b", 0..9),
            ("> `a\r\n>   b`", "a b", 2..12),
        ] {
            let spans: Vec<_> = Parser::new(doc)
                .into_offset_iter()
                .filter_map(|(ev, range)| match ev {
                    Event::Code(code) => Some((code.to_string(), range)),
                    _ => None,
                })
                .collect();
            assert_eq!(vec![(code.to_string(), range)], spans, "{doc:?}");
        }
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
    fn footnote_offsets() {
        let range = parser_with_extensions("Testing this[^1] out.\n\n[^1]: Footnote.")
            .into_offset_iter()
            .filter_map(|(ev, range)| match ev {
                Event::FootnoteReference(..) => Some(range),
                _ => None,
            })
            .next()
            .unwrap();
        assert_eq!(12..16, range);
    }

    #[test]
    fn footnote_offsets_exclamation() {
        let mut immediately_before_footnote = None;
        let range = parser_with_extensions("Testing this![^1] out.\n\n[^1]: Footnote.")
            .into_offset_iter()
            .filter_map(|(ev, range)| match ev {
                Event::FootnoteReference(..) => Some(range),
                _ => {
                    immediately_before_footnote = Some((ev, range));
                    None
                }
            })
            .next()
            .unwrap();
        assert_eq!(13..17, range);
        if let (Event::Text(exclamation), range_exclamation) =
            immediately_before_footnote.as_ref().unwrap()
        {
            assert_eq!("!", &exclamation[..]);
            assert_eq!(&(12..13), range_exclamation);
        } else {
            panic!("what came first, then? {immediately_before_footnote:?}");
        }
    }

    #[test]
    fn table_offset() {
        let markdown = "a\n\nTesting|This|Outtt\n--|:--:|--:\nSome Data|Other data|asdf";
        let event_offset = parser_with_extensions(markdown)
            .into_offset_iter()
            .map(|(_ev, range)| range)
            .nth(3)
            .unwrap();
        let expected_offset = 3..59;
        assert_eq!(expected_offset, event_offset);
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
    fn table_cell_span() {
        let markdown = "a|b|c\n--|--|--\na|  |c";
        let event_offset = parser_with_extensions(markdown)
            .into_offset_iter()
            .filter_map(|(ev, span)| match ev {
                Event::Start(Tag::TableCell) => Some(span),
                _ => None,
            })
            .nth(4)
            .unwrap();
        let expected_offset_start = "a|b|c\n--|--|--\na|".len();
        assert_eq!(
            expected_offset_start..(expected_offset_start + 2),
            event_offset
        );
    }

    #[test]
    fn offset_iter_issue_378() {
        let event_offsets: Vec<_> = Parser::new("a [b](c) d")
            .into_offset_iter()
            .map(|(_ev, range)| range)
            .collect();
        let expected_offsets = vec![(0..10), (0..2), (2..8), (3..4), (2..8), (8..10), (0..10)];
        assert_eq!(expected_offsets, event_offsets);
    }

    #[test]
    fn offset_iter_issue_404() {
        let event_offsets: Vec<_> = Parser::new("###\n")
            .into_offset_iter()
            .map(|(_ev, range)| range)
            .collect();
        let expected_offsets = vec![(0..4), (0..4)];
        assert_eq!(expected_offsets, event_offsets);
    }

    // FIXME: add this one regression suite
    #[cfg(feature = "html")]
    #[test]
    fn link_def_at_eof() {
        let test_str = "[My site][world]\n\n[world]: https://vincentprouillet.com";
        let expected = "<p><a href=\"https://vincentprouillet.com\">My site</a></p>\n";

        let mut buf = String::new();
        crate::html::push_html(&mut buf, Parser::new(test_str));
        assert_eq!(expected, buf);
    }

    #[cfg(feature = "html")]
    #[test]
    fn no_footnote_refs_without_option() {
        let test_str = "a [^a]\n\n[^a]: yolo";
        let expected = "<p>a <a href=\"yolo\">^a</a></p>\n";

        let mut buf = String::new();
        crate::html::push_html(&mut buf, Parser::new(test_str));
        assert_eq!(expected, buf);
    }

    #[cfg(feature = "html")]
    #[test]
    fn ref_def_at_eof() {
        let test_str = "[test]:\\";
        let expected = "";

        let mut buf = String::new();
        crate::html::push_html(&mut buf, Parser::new(test_str));
        assert_eq!(expected, buf);
    }

    #[cfg(feature = "html")]
    #[test]
    fn ref_def_cr_lf() {
        let test_str = "[a]: /u\r\n\n[a]";
        let expected = "<p><a href=\"/u\">a</a></p>\n";

        let mut buf = String::new();
        crate::html::push_html(&mut buf, Parser::new(test_str));
        assert_eq!(expected, buf);
    }

    #[cfg(feature = "html")]
    #[test]
    fn no_dest_refdef() {
        let test_str = "[a]:";
        let expected = "<p>[a]:</p>\n";

        let mut buf = String::new();
        crate::html::push_html(&mut buf, Parser::new(test_str));
        assert_eq!(expected, buf);
    }

    #[test]
    fn broken_links_called_only_once() {
        for &(markdown, expected) in &[
            ("See also [`g()`][crate::g].", 1),
            ("See also [`g()`][crate::g][].", 1),
            ("[brokenlink1] some other node [brokenlink2]", 2),
        ] {
            let mut times_called = 0;
            let callback = &mut |_broken_link: BrokenLink| {
                times_called += 1;
                None
            };
            let parser =
                Parser::new_with_broken_link_callback(markdown, Options::empty(), Some(callback));
            for _ in parser {}
            assert_eq!(times_called, expected);
        }
    }

    #[test]
    fn simple_broken_link_callback() {
        let test_str = "This is a link w/o def: [hello][world]";
        let mut callback = |broken_link: BrokenLink| {
            assert_eq!("world", broken_link.reference.as_ref());
            assert_eq!(&test_str[broken_link.span], "[hello][world]");
            let url = "YOLO".into();
            let title = "SWAG".to_owned().into();
            Some((url, title))
        };
        let parser =
            Parser::new_with_broken_link_callback(test_str, Options::empty(), Some(&mut callback));
        let mut link_tag_count = 0;
        for (typ, url, title, id) in parser.filter_map(|event| match event {
            Event::Start(tag) => match tag {
                Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    id,
                } => Some((link_type, dest_url, title, id)),
                _ => None,
            },
            _ => None,
        }) {
            link_tag_count += 1;
            assert_eq!(typ, LinkType::ReferenceUnknown);
            assert_eq!(url.as_ref(), "YOLO");
            assert_eq!(title.as_ref(), "SWAG");
            assert_eq!(id.as_ref(), "world");
        }
        assert!(link_tag_count > 0);
    }

    #[test]
    fn code_block_kind_check_fenced() {
        let parser = Parser::new("hello\n```test\ntadam\n```");
        let mut found = 0;
        for (ev, _range) in parser.into_offset_iter() {
            match ev {
                Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(syntax))) => {
                    assert_eq!(syntax.as_ref(), "test");
                    found += 1;
                }
                _ => {}
            }
        }
        assert_eq!(found, 1);
    }

    #[test]
    fn code_block_kind_check_indented() {
        let parser = Parser::new("hello\n\n    ```test\n    tadam\nhello");
        let mut found = 0;
        for (ev, _range) in parser.into_offset_iter() {
            match ev {
                Event::Start(Tag::CodeBlock(CodeBlockKind::Indented)) => {
                    found += 1;
                }
                _ => {}
            }
        }
        assert_eq!(found, 1);
    }

    #[test]
    fn ref_defs() {
        let input = r###"[a B c]: http://example.com
[another]: https://google.com

text

[final ONE]: http://wikipedia.org
"###;
        let mut parser = Parser::new(input);

        assert!(parser.reference_definitions().get("a b c").is_some());
        assert!(parser.reference_definitions().get("nope").is_none());

        if let Some(_event) = parser.next() {
            // testing keys with shorter lifetimes than parser and its input
            let s = "final one".to_owned();
            let link_def = parser.reference_definitions().get(&s).unwrap();
            let span = &input[link_def.span.clone()];
            assert_eq!(span, "[final ONE]: http://wikipedia.org");
        }
    }

    #[test]
    fn common_lifetime_patterns_allowed<'b>() {
        let temporary_str = String::from("xyz");

        // NOTE: this is a limitation of Rust, it doesn't allow putting lifetime parameters on the closure itself.
        // Hack it by attaching the lifetime to the test function instead.
        // TODO: why is the `'b` lifetime required at all? Changing it to `'_` breaks things :(
        let mut closure = |link: BrokenLink<'b>| Some(("#".into(), link.reference));

        fn function(link: BrokenLink<'_>) -> Option<(CowStr<'_>, CowStr<'_>)> {
            Some(("#".into(), link.reference))
        }

        for _ in Parser::new_with_broken_link_callback(
            "static lifetime",
            Options::empty(),
            Some(&mut closure),
        ) {}
        /* This fails to compile. Because the closure can't say `for <'a> fn(BrokenLink<'a>) ->
         * CowStr<'a>` and has to use the enclosing `'b` lifetime parameter, `temporary_str` lives
         * shorter than `'b`. I think this is unlikely to occur in real life, and if it does, the
         * fix is simple: move it out to a function that allows annotating the lifetimes.
         */
        //for _ in Parser::new_with_broken_link_callback(&temporary_str, Options::empty(), Some(&mut callback)) {
        //}

        for _ in Parser::new_with_broken_link_callback(
            "static lifetime",
            Options::empty(),
            Some(&mut function),
        ) {}
        for _ in Parser::new_with_broken_link_callback(
            &temporary_str,
            Options::empty(),
            Some(&mut function),
        ) {}
    }

    #[test]
    fn inline_html_inside_blockquote() {
        // Regression for #960
        let input = "> <foo\n> bar>";
        let events: Vec<_> = Parser::new(input).collect();
        let expected = [
            Event::Start(Tag::BlockQuote(None)),
            Event::Start(Tag::Paragraph),
            Event::InlineHtml(CowStr::Boxed("<foo\nbar>".to_string().into())),
            Event::End(TagEnd::Paragraph),
            Event::End(TagEnd::BlockQuote(None)),
        ];
        assert_eq!(&events, &expected);
    }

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
                .filter(|(event, _)| {
                    matches!(event, Event::Start(Tag::Link { .. }) | Event::Text(_))
                })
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
    fn wikilink_has_pothole() {
        let input = "[[foo]] [[bar|baz]]";
        let events: Vec<_> = Parser::new_ext(input, Options::ENABLE_WIKILINKS).collect();
        let expected = [
            Event::Start(Tag::Paragraph),
            Event::Start(Tag::Link {
                link_type: LinkType::WikiLink { has_pothole: false },
                dest_url: CowStr::Borrowed("foo"),
                title: CowStr::Borrowed(""),
                id: CowStr::Borrowed(""),
            }),
            Event::Text(CowStr::Borrowed("foo")),
            Event::End(TagEnd::Link),
            Event::Text(CowStr::Borrowed(" ")),
            Event::Start(Tag::Link {
                link_type: LinkType::WikiLink { has_pothole: true },
                dest_url: CowStr::Borrowed("bar"),
                title: CowStr::Borrowed(""),
                id: CowStr::Borrowed(""),
            }),
            Event::Text(CowStr::Borrowed("baz")),
            Event::End(TagEnd::Link),
            Event::End(TagEnd::Paragraph),
        ];
        assert_eq!(&events, &expected);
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
    fn wikilink_no_event_blowup() {
        // Regression: handle_wikilink reused an existing tree node as
        // the wikilink's child without terminating that node's `next`
        // chain.  The `next` chain threaded through the closing `]]`
        // into the content after the wikilink, so the EventIter
        // visited that tail content both as children (via child ptr)
        // and as siblings (via next ptr). Adversarial repeated
        // `[[|]]` patterns compounded exponentially.
        let one = "[[[[^(\n|]]]]=]]]]]]]]\n".repeat(1);
        let eight = "[[[[^(\n|]]]]=]]]]]]]]\n".repeat(8);

        let n1 = Parser::new_ext(&one, Options::ENABLE_WIKILINKS).count();
        let n8 = Parser::new_ext(&eight, Options::ENABLE_WIKILINKS).count();

        assert!(
            n8 <= n1 * 20,
            "Event count should scale linearly with input length; \
             got {n1} events for 1× and {n8} events for 8× ({}× ratio, expected ≤20×)",
            n8 / n1.max(1)
        );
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

    #[test]
    fn issue_1154() {
        // If a `_` that can only close finds no opener, a `_` of the same length
        // that can also open won't find one either, so its bound can go up too.
        let mut tree = Tree::with_capacity(4);
        let mut stack = InlineStack::default();
        for _ in 0..3 {
            let start = tree.append(Item {
                start: 0,
                end: 1,
                body: ItemBody::Text {
                    backslash_escaped: false,
                },
            });
            stack.push(InlineEl {
                start,
                count: 1,
                run_length: 1,
                c: b'*',
                both: false,
            });
        }
        assert!(stack.find_match(&mut tree, b'_', 1, false).is_none());
        assert_eq!(3, stack.get_lowerbound(b'_', 1, false));
        assert_eq!(3, stack.get_lowerbound(b'_', 1, true));
    }
}
