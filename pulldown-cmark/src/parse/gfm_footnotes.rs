//! How the downstream fork reads a footnote reference beside other brackets, with
//! [`Options::ENABLE_FOOTNOTES`](crate::Options). This file is the fork's own. Upstream's
//! `handle_inline_pass1` passes what `scan_reference` found after a pair of brackets
//! through `footnote_beside_brackets`.

use super::{scan_link_label, ParserInner, RefScan, ReferenceLabel};
use crate::tree::TreeIndex;

impl<'input> ParserInner<'input> {
    /// Returns what the brackets from `open` to `close` and the label `scan_reference`
    /// found after them are, or `None` if the brackets make no link.
    pub(super) fn footnote_beside_brackets(
        &self,
        scan_result: RefScan<'input>,
        open: TreeIndex,
        close: TreeIndex,
    ) -> Option<RefScan<'input>> {
        if !self.options.has_gfm_footnotes() {
            return Some(scan_result);
        }
        match scan_result {
            // As on GitHub, a label no definition answers leaves `[^a]` a footnote
            // reference, and the brackets after it are read anew.
            RefScan::LinkLabel(label, _)
                if self.allocs.refdefs.get(&label).is_none()
                    && self.closes_defined_footnote(open, close) =>
            {
                Some(RefScan::UnexpectedFootnote)
            }
            // A footnote label after brackets makes no shortcut of them.
            RefScan::UnexpectedFootnote if !self.closes_defined_footnote(open, close) => None,
            other => Some(other),
        }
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
}
