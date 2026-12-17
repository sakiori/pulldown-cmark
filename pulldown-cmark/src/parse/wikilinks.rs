//! What the downstream fork adds to wikilinks, [`Options::ENABLE_WIKILINKS`](crate::Options):
//! which brackets a wikilink closes, a display text that starts inside a code span, an
//! autolink or inline HTML, and a target before an escaped pipe in a table cell. This file is
//! the fork's own. Upstream's `handle_wikilink` calls `wikilink_target`,
//! `wikilink_text_start` and `close_links_in`, and `handle_inline_pass1` calls
//! `close_wikilinks_in` where it has formed a link or an image.

use super::{Item, ItemBody, ParserInner};
use crate::{strings::CowStr, tree::TreeIndex};

impl<'input> ParserInner<'input> {
    /// Returns the target of a wikilink from the text before its pipe. Tables are parsed
    /// as-if `\|` were changed to `|` in a discrete pass, so a pipe in a cell is escaped
    /// and its backslash is not in the target.
    pub(super) fn wikilink_target(&self, wikitext: &'input str) -> &'input str {
        if self.tree.is_in_table() {
            wikitext.strip_suffix('\\').unwrap_or(wikitext)
        } else {
            wikitext
        }
    }

    /// Returns where the display text of a wikilink starts in `body_node`, the item that
    /// holds `rest`, the end of the pipe. The pipe is found in the raw text, so it can be
    /// inside a code span, an autolink or inline HTML; only its text after the pipe is
    /// displayed then, and `prev`, if it was that item, becomes its last text item. An
    /// item that starts after the pipe, past the backslash of an escape, starts there.
    pub(super) fn wikilink_text_start(
        &mut self,
        body_node: TreeIndex,
        rest: usize,
        prev: &mut Option<TreeIndex>,
    ) -> usize {
        let item = &mut self.tree[body_node].item;
        if item.start < rest && !matches!(item.body, ItemBody::Text { .. }) {
            self.tree[body_node].child = None;
            let last = self.make_raw_text(body_node, rest);
            if *prev == Some(body_node) {
                *prev = Some(last);
            }
        }
        self.tree[body_node].item.start.max(rest)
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

    /// Closes the link openers from `node` on, where a wikilink was formed. The first `]`
    /// popped one opener; the wikilink's own and any unclosed ones inside it are closed
    /// too, or a later `]` would match them as if they were still open.
    pub(super) fn close_links_in(&mut self, node: TreeIndex) {
        while self
            .link_stack
            .inner
            .last()
            .is_some_and(|el| el.node >= node)
        {
            self.link_stack.pop();
        }
    }

    /// Drops the wikilink openers from `node` on, which a link or image opened at
    /// `node` encloses: a `]]` after it can't close a wikilink inside it. (Forming
    /// a link disables the other wikilink openers, but not those of embeds.)
    pub(super) fn close_wikilinks_in(&mut self, node: TreeIndex) {
        while self
            .wikilink_stack
            .inner
            .last()
            .is_some_and(|el| el.node >= node)
        {
            self.wikilink_stack.pop();
        }
    }
}
