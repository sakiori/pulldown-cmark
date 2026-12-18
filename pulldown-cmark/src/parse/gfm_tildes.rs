//! Tilde runs as cmark-gfm reads them, for [`Options::ENABLE_STRIKETHROUGH`], with one
//! known difference in how they pair: GitHub strikes `~~a *a~a b* c~ d~~` through, and
//! this file leaves its tildes literal, which the last test of
//! `pulldown-cmark/tests/gfm_strikethrough.rs` states. Runs flank
//! this way unless subscripts or CJK-friendly emphasis are on, and pair this way unless
//! subscripts are on, so with CJK-friendly emphasis alone they flank by its rules and
//! still pair by this file's. This file is the downstream fork's own. In the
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
    /// except for a tilde run, which pairs by this file's rule unless subscripts, which
    /// read tilde runs by their own rule, are on.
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

/// For each kind of closing tilde run, the index in the inline stack below which no run
/// pairs with it. The rule of three tells the kinds apart by the run's length modulo 3
/// and by whether the run can also open, which is all a closing run brings to it. Upstream
/// keeps such bounds for `*` and `_` in `InlineStack::lower_bounds`, and one for tildes of
/// every length, which fits its rule that only runs of the same length pair.
#[derive(Debug, Clone, Default)]
pub(super) struct TildeBounds([usize; 6]);

impl InlineStack {
    /// As in cmark-gfm, but for the difference the file's first comment names, a tilde run
    /// pairs with the nearest run the rule of three allows, and when that one's length
    /// differs, it and the runs after it stop being delimiters.
    fn find_tilde_match(
        &mut self,
        tree: &mut Tree<Item>,
        run_length: usize,
        both: bool,
    ) -> Option<InlineEl> {
        // Upstream's bound for tildes serves as a mark here: this function leaves it at
        // the length of the stack, and upstream lowers every bound when it cuts the stack,
        // so it is now the length below which the stack is as this function last left it.
        // A bound above it speaks of runs that are gone.
        let unchanged = min(self.stack.len(), self.get_lowerbound(b'~', 0, true));
        for bound in &mut self.tilde_bounds.0 {
            *bound = min(*bound, unchanged);
        }
        let kind = run_length % 3 + 3 * usize::from(both);
        let lowerbound = self.tilde_bounds.0[kind];
        let found = self.stack[lowerbound..].iter().rposition(|el| {
            el.c == b'~'
                && (!both && !el.both
                    || (run_length + el.run_length) % 3 != 0
                    || run_length % 3 == 0)
        });
        let matching_el = found.and_then(|found| {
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
        });
        if found.is_none() {
            // No run of the stack pairs with a run of this kind, nor will one while it
            // stays there: the next such run looks only at what is pushed from here on.
            self.tilde_bounds.0[kind] = self.stack.len();
        }
        self.set_lowerbound(b'~', 0, true, self.stack.len());
        matching_el
    }
}
