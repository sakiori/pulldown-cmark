//! The link reference definitions of a document as its source has them. This file is the
//! downstream fork's own; upstream's [`RefDefs`](crate::RefDefs) holds what a label
//! resolves to.

use alloc::vec::Vec;

use crate::{
    parse::{LinkDef, LinkSpans},
    strings::CowStr,
};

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
