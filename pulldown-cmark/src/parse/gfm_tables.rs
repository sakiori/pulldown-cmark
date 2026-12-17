//! What the downstream fork adds to GFM tables, [`Options::ENABLE_TABLES`](crate::Options):
//! an escaped pipe in a cell inside an autolink or inline HTML, and a delimiter row that
//! starts with a list-item marker. This file is the fork's own. Upstream's
//! `handle_inline_pass1` calls `cell_autolink_text` and `cell_html`, and upstream's
//! `scan_table_head` calls [`starts_list_item`]. The escaped pipe inside a wikilink is in
//! `wikilinks.rs`.

use super::{Item, ItemBody, ParserInner};
use crate::{strings::CowStr, tree::TreeIndex};

/// Whether a line that could be a delimiter row starts a list item instead: a `-`
/// followed by a space or tab starts one, which interrupts the paragraph before the line
/// can be a delimiter row. GFM reads `a | b` over `- | -` as a paragraph and a list item.
pub(crate) fn starts_list_item(row: &[u8]) -> bool {
    row.first() == Some(&b'-') && matches!(row.get(1), Some(b' ' | b'\t'))
}

impl<'input> ParserInner<'input> {
    /// Returns the text of inline HTML as its event gives it. Tables are parsed as-if `\|`
    /// were changed to `|` in a discrete pass, which the event's text shows and its range
    /// does not.
    pub(super) fn cell_html(&self, html: CowStr<'input>) -> CowStr<'input> {
        if self.tree.is_in_table() && html.contains("\\|") {
            html.replace("\\|", "|").into()
        } else {
            html
        }
    }

    /// Returns the destination and text of a `<...>` autolink, given as upstream makes
    /// them: `text_node` is one text item over the address, which holds no NUL. In a
    /// table cell with an escaped pipe they are made again by
    /// [`Self::make_autolink_text`].
    pub(super) fn cell_autolink_text(
        &mut self,
        dest_url: CowStr<'input>,
        text_node: TreeIndex,
    ) -> (CowStr<'input>, TreeIndex) {
        let Item { start, end, .. } = self.tree[text_node].item;
        if self.tree.is_in_table() && self.text[start..end].contains("\\|") {
            self.make_autolink_text(dest_url, start, end)
        } else {
            (dest_url, text_node)
        }
    }

    /// Makes the text of an autolink over `start..end`, returned with its destination.
    /// Tables are parsed as-if `\|` were changed to `|` in a discrete pass, so the
    /// backslash of a cell's `\|` lies in the link's range but in neither of these.
    pub(super) fn make_autolink_text(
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
}
