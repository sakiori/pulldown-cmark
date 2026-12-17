//! Tilde runs as cmark-gfm reads them, for [`Options::ENABLE_STRIKETHROUGH`] without a
//! dialect that reads tildes otherwise. This file is the downstream fork's own. In the
//! first pass, upstream's `delim_run_can_open` and `delim_run_can_close` return what
//! [`can_open`] and [`can_close`] decide, before their own rules for tildes; among the
//! inline items, `handle_emphasis_and_hard_break` finds the opener of a closing run with
//! `find_delim_match`.

use core::cmp::min;

use super::{InlineEl, InlineStack, Item, ItemBody, ParserInner};
use crate::{scanners::is_punctuation, tree::Tree, Options};

/// Whether upstream's rules read this run: any run but one of tildes, and tildes when
/// subscripts or CJK-friendly emphasis are on, which read them by rules of their own.
fn is_upstreams(delim: u8, options: Options) -> bool {
    delim != b'~'
        || options.intersects(Options::ENABLE_SUBSCRIPT | Options::ENABLE_CJK_FRIENDLY_EMPHASIS)
}

/// Whether a tilde run between `prev_char` and `next_char` can open, or `None` for a run
/// upstream's rules read. As in GFM, a tilde run of any length flanks as `*` does, so it
/// can open inside a word.
pub(crate) fn can_open(
    delim: u8,
    prev_char: char,
    next_char: char,
    options: Options,
) -> Option<bool> {
    if is_upstreams(delim, options) {
        return None;
    }
    Some(!is_punctuation(next_char) || prev_char.is_whitespace() || is_punctuation(prev_char))
}

/// Whether a tilde run between `prev_char` and `next_char` can close, or `None` for a run
/// upstream's rules read.
pub(crate) fn can_close(
    delim: u8,
    prev_char: char,
    next_char: char,
    options: Options,
) -> Option<bool> {
    if is_upstreams(delim, options) {
        return None;
    }
    Some(!is_punctuation(prev_char) || next_char.is_whitespace() || is_punctuation(next_char))
}

impl ParserInner<'_> {
    /// Finds the opener that the closing run of `c` matches: by upstream's `find_match`,
    /// except for a tilde run, which pairs as in cmark-gfm unless subscripts, which read
    /// tilde runs by their own rule, are on.
    pub(super) fn find_delim_match(
        &mut self,
        c: u8,
        run_length: usize,
        both: bool,
    ) -> Option<InlineEl> {
        if c == b'~' && !self.options.contains(Options::ENABLE_SUBSCRIPT) {
            self.inline_stack
                .find_tilde_match(&mut self.tree, run_length, both)
        } else {
            self.inline_stack
                .find_match(&mut self.tree, c, run_length, both)
        }
    }
}

impl InlineStack {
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
}
