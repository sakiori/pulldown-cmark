//! GitHub Flavored Markdown extended autolinks, [`Options::ENABLE_AUTOLINKS`]. This file is
//! the downstream fork's own. Upstream's code reaches it at these points: the first pass
//! stops at [`marker_bytes`] and calls [`append_marker`] there, and the inline pass calls
//! `autolink_content` once for a block, `handle_extended_autolink` at each marker and
//! `handle_email_autolinks` after emphasis. `gfm_tables.rs`, another file of the fork's,
//! calls `make_autolink_text`.

use alloc::{string::String, vec::Vec};

use super::{scan_nodes_to_ix, Item, ItemBody, ParserInner};
use crate::{
    scanners::*,
    strings::CowStr,
    tree::{Tree, TreeIndex},
    LinkType, Options,
};

/// The bytes the first pass stops at to look for the marker of an extended autolink.
pub(crate) fn marker_bytes(options: &Options) -> &'static [u8] {
    if options.contains(Options::ENABLE_AUTOLINKS) {
        b"w:@"
    } else {
        b""
    }
}

/// In the first pass, at one of the [`marker_bytes`] at `ix` in a line that starts at
/// `line_start`: appends the marker of the extended autolink that may begin around it,
/// after the text since `begin_text`, and moves `begin_text` past it. Returns the number
/// of bytes after `ix` the marker took.
pub(crate) fn append_marker(
    tree: &mut Tree<Item>,
    text: &str,
    line_start: usize,
    ix: usize,
    begin_text: &mut usize,
    backslash_escaped: &mut bool,
) -> usize {
    let bytes = text.as_bytes();
    if bytes[ix] == b'w' && !bytes[ix..].starts_with(b"www.") {
        return 0;
    }
    let Some((marker_start, marker_end)) =
        scan_extended_autolink_marker(text, line_start, *begin_text, ix)
    else {
        return 0;
    };
    tree.append_text(*begin_text, marker_start, *backslash_escaped);
    *backslash_escaped = false;
    let before = tree.cur();
    tree.append(Item {
        start: marker_start,
        end: marker_end,
        body: ItemBody::MaybeAutolink,
    });
    if bytes[ix] == b'@' && marker_start == *begin_text {
        split_email_local_part(tree, bytes, before, *begin_text);
    }
    *begin_text = marker_end;
    marker_end - ix - 1
}

/// Before an email address whose local part starts right after `_` delimiters
/// ending at `ix`, splits the local-part text in front of the delimiters off its
/// text node, as far back as it goes over further `_` delimiters. If they stay
/// unmatched, inline parsing joins it to the address, the way GitHub's renderer
/// finds addresses in text that unmatched delimiters are part of. `last` is the
/// node before the address, which is appended first: emphasis parsing expects
/// the node after delimiters to have the next index.
fn split_email_local_part(
    tree: &mut Tree<Item>,
    bytes: &[u8],
    mut last: Option<TreeIndex>,
    ix: usize,
) {
    let mut run_end = ix;
    while let Some(last_ix) = last {
        let is_underscore = |item: &Item| {
            matches!(item.body, ItemBody::MaybeEmphasis(..)) && bytes[item.start] == b'_'
        };
        if !is_underscore(&tree[last_ix].item) || tree[last_ix].item.end != run_end {
            return;
        }
        let mut first = last_ix;
        while first.get() > 1
            && is_underscore(&tree[first - 1].item)
            && tree[first - 1].item.end == tree[first].item.start
        {
            first = first - 1;
        }
        let text_ix = first - 1;
        let text = &tree[text_ix].item;
        if tree[text_ix].next != Some(first)
            || !matches!(text.body, ItemBody::Text { .. })
            || text.end != tree[first].item.start
        {
            return;
        }
        let (start, text_start) = (text.start, text.end);
        let (local_start, _, _) = scan_email_local_part(bytes, start, text_start);
        if local_start == text_start {
            return;
        }
        if local_start > start {
            let local_ix = tree.create_node(Item {
                start: local_start,
                end: text_start,
                body: ItemBody::MaybeEmailLocalPart,
            });
            tree[local_ix].next = Some(first);
            tree[text_ix].next = Some(local_ix);
            tree[text_ix].item.end = local_start;
            return;
        }
        tree[text_ix].item.body = ItemBody::MaybeEmailLocalPart;
        run_end = start;
        last = Some(text_ix - 1).filter(|&ix| ix.get() > 0 && tree[ix].next == Some(text_ix));
    }
}

impl<'input> ParserInner<'input> {
    /// The text an extended autolink of the block whose inline items start at `first` can
    /// reach: up to the end of the block's content, without its trailing whitespace.
    pub(super) fn autolink_content(
        &self,
        first: Option<TreeIndex>,
        block_end: usize,
    ) -> &'input str {
        // A heading's range also holds its closing sequence or underline; its inlines don't.
        // Only a form feed or vertical tab after them is content, as in cmark-gfm.
        let content_end = if self.options.contains(Options::ENABLE_AUTOLINKS) {
            let mut last = first;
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
        self.text[..content_end].trim_end_matches([' ', '\t', '\n', '\r'])
    }

    /// Resolves a `www.` or URL autolink marker left by the first pass. Like a
    /// `<...>` autolink, the link takes the place of the inline items its address
    /// spans, so emphasis or code delimiters inside the address are never parsed;
    /// items resolved before it, such as a code span, have already consumed the
    /// marker. As in cmark-gfm, nothing is autolinked inside the brackets of a
    /// potential link or image. Email markers are left for
    /// [`Self::handle_email_autolinks`].
    pub(super) fn handle_extended_autolink(
        &mut self,
        block_content: &'input str,
        cur_ix: TreeIndex,
    ) {
        let start = self.tree[cur_ix].item.start;
        let marker_end = self.tree[cur_ix].item.end;
        let autolink = if self.text.as_bytes()[marker_end - 1] == b'@' {
            return;
        } else if !self.link_stack.inner.is_empty() || marker_end > block_content.len() {
            // past the end of the block are only items of a link or image that
            // was formed around an earlier one's opener
            None
        } else {
            scan_extended_autolink(block_content, start, marker_end)
        };
        self.make_extended_autolink(cur_ix, autolink);
    }

    /// Resolves email autolink markers once links and emphasis are resolved. As
    /// in cmark-gfm, which finds email addresses in the text nodes left by inline
    /// parsing, an address lies in plain text outside a link's text: `_a@b.cd_` is
    /// an emphasised link, while an unmatched `_` invalidates `a@b.cd_` and
    /// starts `_a@b.cd`.
    pub(super) fn handle_email_autolinks(&mut self) {
        if !self.options.contains(Options::ENABLE_AUTOLINKS) {
            return;
        }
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
        self.allocs.source_links.set_dest(link_ix, start..end);
        self.tree[cur_ix].item.body = ItemBody::Link(link_ix);
        self.tree[cur_ix].item.end = end;
        self.tree[cur_ix].child = Some(text_node);
        self.tree[cur_ix].next = node_after;
    }

    /// Makes the text of an autolink over `start..end`, returned with its destination.
    /// Tables are parsed as-if `\|` were changed to `|` in a discrete pass, so the
    /// backslash of a cell's `\|` lies in the link's range but in neither of these.
    /// `gfm_tables.rs` calls it too, for a `<...>` autolink with an escaped pipe in a cell.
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

/// Returns the span of the marker that may begin a GFM extended autolink around
/// the byte at `ix` (`w`, `:` or `@`): `www.`, an `http`, `https` or `ftp` scheme
/// with its `://`, or an email local part with its `@`. Rewinding stops at
/// `text_start`. Whether the marker becomes a link depends on the inlines around
/// it and is decided during inline parsing.
fn scan_extended_autolink_marker(
    text: &str,
    line_start: usize,
    text_start: usize,
    ix: usize,
) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let (start, end) = match bytes[ix] {
        b'w' => {
            let boundary = ix == line_start
                || matches!(bytes[ix - 1], b'*' | b'_' | b'~' | b'(')
                || is_ascii_whitespace(bytes[ix - 1]);
            if !boundary || !bytes[ix..].starts_with(b"www.") {
                return None;
            }
            (ix, ix + 4)
        }
        b':' => {
            if !bytes[ix + 1..].starts_with(b"//") {
                return None;
            }
            let start = ix - scan_rev_while(&bytes[text_start..ix], is_ascii_alpha);
            let scheme = &bytes[start..ix];
            if !["http", "https", "ftp"]
                .iter()
                .any(|s| scheme.eq_ignore_ascii_case(s.as_bytes()))
            {
                return None;
            }
            (start, ix + 3)
        }
        _ => {
            let (start, _, _) = scan_email_local_part(bytes, text_start, ix);
            // The domain is bounded by the inlines after it, so this is only a
            // quick check that one is there.
            let domain = &bytes[ix + 1..];
            let len = scan_while(domain, |c| {
                is_ascii_alphanumeric(c) || matches!(c, b'.' | b'-' | b'_' | b'/')
            });
            let has_period = domain[..len]
                .windows(2)
                .any(|w| w[0] == b'.' && is_ascii_alphanumeric(w[1]));
            // The local part may also be in `_` delimiters before the text.
            let after_delimiters = ix == text_start && ix > 0 && bytes[ix - 1] == b'_';
            if (start == ix && !after_delimiters) || !has_period {
                return None;
            }
            return Some((start, ix + 1));
        }
    };
    may_be_autolink_domain(&text[end..], bytes[ix] == b':').then_some((start, end))
}

/// Scans the GFM extended autolink whose marker (see
/// [`scan_extended_autolink_marker`]) spans `start..marker_end`, up to the end of
/// `text`, the block's content without its trailing whitespace. Returns the end of
/// the link, its destination and type: `Email` for a bare email address (without
/// `mailto:`, as for `<john@example.org>`), otherwise `Autolink`.
fn scan_extended_autolink(
    text: &str,
    start: usize,
    marker_end: usize,
) -> Option<(usize, CowStr<'_>, LinkType)> {
    let bytes = text.as_bytes();
    if bytes[marker_end - 1] == b'@' {
        return scan_extended_email_autolink(text, start, marker_end - 1);
    }
    let www = bytes[marker_end - 1] == b'.';
    if !is_valid_autolink_domain(&text[marker_end..], !www) {
        return None;
    }
    // A form feed or vertical tab does not end an address, as in cmark-gfm.
    let end = marker_end
        + scan_while(&bytes[marker_end..], |c| {
            !matches!(c, b' ' | b'\t' | b'\n' | b'\r' | b'<')
        });
    let end = start + autolink_delim(&bytes[start..end]);
    let link = &text[start..end];
    let dest = if www {
        let mut dest = String::with_capacity(link.len() + 7);
        dest.push_str("http://");
        dest.push_str(link);
        CowStr::from_replace_nuls(dest)
    } else {
        CowStr::from_replace_nuls(link)
    };
    Some((end, dest, LinkType::Autolink))
}

fn scan_extended_email_autolink(
    text: &str,
    start: usize,
    at: usize,
) -> Option<(usize, CowStr<'_>, LinkType)> {
    let bytes = text.as_bytes();
    let (_, mailto, xmpp) = scan_email_local_part(bytes, start, at);
    if start == at {
        return None;
    }
    let mut end = at + 1;
    let mut periods = 0;
    while let Some(&c) = bytes.get(end) {
        match c {
            c if is_ascii_alphanumeric(c) => {}
            b'@' => return None,
            b'.' if bytes.get(end + 1).is_some_and(u8::is_ascii_alphanumeric) => {
                periods += 1;
            }
            b'/' if xmpp => {}
            b'-' | b'_' => {}
            _ => break,
        }
        end += 1;
    }
    if end - at < 2 || periods == 0 || !is_ascii_alpha(bytes[end - 1]) {
        return None;
    }
    let link_type = if mailto {
        LinkType::Email
    } else {
        LinkType::Autolink
    };
    Some((end, text[start..end].into(), link_type))
}

/// Scans back from the `@` at `at` over an email local part, including a
/// `mailto:` or `xmpp:` scheme that doesn't continue a word, as cmark-gfm does.
/// Returns the start, whether the address has no scheme and whether it is
/// `xmpp:`, which allows a `/resource` after the domain.
fn scan_email_local_part(bytes: &[u8], text_start: usize, at: usize) -> (usize, bool, bool) {
    let is_scheme = |end: usize, scheme: &[u8]| {
        end - text_start >= scheme.len()
            && bytes[..end].ends_with(scheme)
            && (end - scheme.len() == text_start
                || !is_ascii_alphanumeric(bytes[end - scheme.len() - 1]))
    };
    let (mut start, mut mailto, mut xmpp) = (at, true, false);
    while start > text_start {
        let c = bytes[start - 1];
        if c == b':' && is_scheme(start, b"mailto:") {
            mailto = false;
        } else if c == b':' && is_scheme(start, b"xmpp:") {
            mailto = false;
            xmpp = true;
        } else if !is_ascii_alphanumeric(c) && !matches!(c, b'.' | b'+' | b'-' | b'_') {
            break;
        }
        start -= 1;
    }
    (start, mailto, xmpp)
}

/// Whether the first pass can leave a marker before the domain that starts `text`,
/// which runs past the end of the block. What decides is
/// [`is_valid_autolink_domain`], later; the block's last byte, which it does not look
/// at, can be a `_` before a line ending, a space or a cell's `|`.
fn may_be_autolink_domain(text: &str, url: bool) -> bool {
    starts_with_autolink_host(text, url) && has_valid_autolink_domain(text, url, true)
}

/// Whether `text`, from after a marker to the end of the block's content, has a domain
/// an extended autolink accepts: for a URL a host character first, and no underscore in
/// its last two segments. As in cmark-gfm, the block's last byte is not looked at, which
/// also leaves `www.` at its end without a period.
fn is_valid_autolink_domain(text: &str, url: bool) -> bool {
    let Some(last) = text.chars().next_back() else {
        return false;
    };
    starts_with_autolink_host(text, url)
        && has_valid_autolink_domain(&text[..text.len() - last.len_utf8()], url, false)
}

fn starts_with_autolink_host(text: &str, url: bool) -> bool {
    !url || text.chars().next().is_some_and(is_autolink_host_char)
}

/// Reads a domain as cmark-gfm does, up to the first character that is neither ASCII
/// nor allowed in a host. Past ten periods, the one of `www.` included, it is accepted
/// regardless, which also bounds the rescans of one long domain by its many `www.`
/// markers. With `spare_last_underscore`, a `_` that may end the block is not counted.
fn has_valid_autolink_domain(text: &str, url: bool, spare_last_underscore: bool) -> bool {
    let (mut periods, mut underscores, mut last_underscores) = (usize::from(!url), 0, 0);
    let mut chars = text.chars();
    while let Some(mut c) = chars.next() {
        // A backslash passes over the next character, which is still read.
        if c == '\\' {
            match chars.next() {
                Some(next) => c = next,
                None => break,
            }
        }
        match c {
            '_' => {
                let may_end_block = spare_last_underscore
                    && chars
                        .as_str()
                        .as_bytes()
                        .first()
                        .map_or(true, |&next| is_ascii_whitespace(next) || next == b'|');
                if !may_end_block {
                    underscores += 1;
                }
            }
            '.' if periods == 10 => return true,
            '.' => {
                last_underscores = underscores;
                underscores = 0;
                periods += 1;
            }
            '-' => {}
            c if c.is_ascii() && is_autolink_host_char(c) => {}
            _ => break,
        }
    }
    underscores == 0 && last_underscores == 0
}

fn is_autolink_host_char(c: char) -> bool {
    !c.is_whitespace() && !is_punctuation(c)
}

/// Returns the length of an extended autolink without its trailing `?`, `!`,
/// `.`, `,`, `:`, `*`, `_`, `~`, `'` and `"`, unmatched closing parentheses, and
/// a final `;` or entity-like `&name;`.
fn autolink_delim(link: &[u8]) -> usize {
    let opening = link.iter().filter(|&&c| c == b'(').count();
    let mut closing = link.iter().filter(|&&c| c == b')').count();
    let mut end = link.len();
    while end > 0 {
        match link[end - 1] {
            b')' if closing > opening => closing -= 1,
            b'?' | b'!' | b'.' | b',' | b':' | b'*' | b'_' | b'~' | b'\'' | b'"' => {}
            b';' => {
                let name = end - 1 - scan_rev_while(&link[..end - 1], is_ascii_alpha);
                if name < end - 1 && name > 0 && link[name - 1] == b'&' {
                    end = name;
                }
            }
            _ => break,
        }
        end -= 1;
    }
    end
}

fn is_ascii_alpha(c: u8) -> bool {
    c.is_ascii_alphabetic()
}
