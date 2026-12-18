//! Patterns of super-linear parsing in what the downstream fork adds to the parser. This
//! file is the fork's own; upstream's patterns are in `regression_test`, and upstream's
//! `time_needed` parses with every option but [`options_off`].

use std::sync::atomic::{AtomicU32, Ordering};

use pulldown_cmark::Options;

use crate::Pattern;

/// The bits of the options that the pattern being checked is parsed without.
static OPTIONS_OFF: AtomicU32 = AtomicU32::new(0);

/// The options a pattern is parsed without: none, except while `check_patterns` checks a
/// pattern of something that another option replaces.
pub(crate) fn options_off() -> Options {
    Options::from_bits_truncate(OPTIONS_OFF.load(Ordering::Relaxed))
}

/// GFM extended autolinks: many `www.` markers along one domain, addresses that take the
/// rest of a line, and email markers.
pub(crate) fn check_patterns(check_pattern: &mut impl FnMut(Pattern)) {
    let patterns = vec![
        "_www.".into(),
        "www.a_".into(),
        "http://a.".into(),
        "[http://a.b ".into(),
        "a.a@".into(),
        "_a@b.c_".into(),
        "a._x@y.z".into(),
        "._@a.b".into(),
        Pattern {
            prefix: "".into(),
            repeating_pattern: "a._".into(),
            suffix: "b@c.de".into(),
            repeating_pattern_after_suffix: String::new(),
        },
        Pattern {
            prefix: "http://a.b/".into(),
            repeating_pattern: "&a;".into(),
            suffix: String::new(),
            repeating_pattern_after_suffix: String::new(),
        },
    ];
    patterns.into_iter().for_each(&mut *check_pattern);

    // Tilde runs as cmark-gfm pairs them: opening runs of one length, then runs of another
    // that can open and close and that the rule of three lets pair with none of them.
    // Subscripts pair tilde runs by upstream's rule and CJK-friendly emphasis flanks them
    // by its own, so these are parsed without both. Eight runs make one repetition: the
    // score is the spread of the time per repetition, and with one run in each it stays
    // under the threshold at these sizes even where the time grows with the square.
    let without = Options::ENABLE_SUBSCRIPT | Options::ENABLE_CJK_FRIENDLY_EMPHASIS;
    OPTIONS_OFF.store(without.bits(), Ordering::Relaxed);
    for (open, close) in [(" ~~a", " a~a"), (" ~a", " a~~a")] {
        check_pattern(Pattern {
            prefix: String::new(),
            repeating_pattern: open.repeat(8),
            suffix: String::new(),
            repeating_pattern_after_suffix: close.repeat(8),
        });
    }
    OPTIONS_OFF.store(0, Ordering::Relaxed);
}
