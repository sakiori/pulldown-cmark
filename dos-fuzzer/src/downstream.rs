//! Patterns of super-linear parsing in what the downstream fork adds to the parser. This
//! file is the fork's own; upstream's patterns are in `regression_test`.

use crate::Pattern;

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
    patterns.into_iter().for_each(check_pattern);
}
