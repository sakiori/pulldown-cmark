// Guards what the fork adds to inline parsing against parsing time that grows faster than
// the input, on nested structures at sizes above the 32 KiB of the dos-fuzzer's
// regressions, where such growth does not show yet.

use std::time::{Duration, Instant};

use pulldown_cmark::{Options, Parser};

const SMALL: usize = 25_000;
const LARGE: usize = 64 * SMALL;
const LIMIT: f64 = 6.0;

/// The shortest time of parsing each input. They are parsed in turns, so that a busy
/// spell of the machine falls on all of them and a quiet one serves all.
fn parse_times(inputs: [&str; 4], options: Options) -> [f64; 4] {
    let mut times = [Duration::MAX; 4];
    let longest = inputs.map(str::len).into_iter().max().unwrap();
    for _ in 0..3 {
        for (input, time) in inputs.iter().zip(&mut times) {
            // a short input is parsed more often, since it is disturbed more easily
            for _ in 0..(longest / input.len()).clamp(1, 4) {
                let start = Instant::now();
                Parser::new_ext(input, options).for_each(drop);
                *time = start.elapsed().min(*time);
            }
        }
    }
    times.map(|time| time.as_secs_f64())
}

#[test]
fn nested_links_and_images_parse_in_linear_time() {
    // Inline parsing runs again each time the parser enters a link or an image, so
    // anything that reads one to its end there makes the whole quadratic: each image
    // holds all the deeper ones. Each case is parsed nested and, as the measure of linear
    // growth on the same machine at the same moment, flat: the same pieces one after
    // another. From 25 KB to 64 times that, the time of linear parsing grows as much as
    // the flat input's, or up to twice as much while the machine is busy. With a scan of
    // that kind, of which the first case is the one that was found, it grew 13 to 23
    // times as much. The limit is six times, and a measurement over it is taken again,
    // since a busy machine can disturb one but hardly three.
    let all = Options::all();
    for (open, close, options) in [
        ("![*", "](x)", Options::empty()),
        ("![*", "](x)", all),
        ("![a@b.cd ", "](x)", all),
        ("![[a|", "]]", all),
    ] {
        let nested = |bytes: usize| {
            let depth = bytes / (open.len() + close.len());
            open.repeat(depth) + &close.repeat(depth)
        };
        let flat = |bytes: usize| {
            [open, close]
                .concat()
                .repeat(bytes / (open.len() + close.len()))
        };
        let inputs = [nested(SMALL), flat(SMALL), nested(LARGE), flat(LARGE)];
        let measure = || {
            let [nested_small, flat_small, nested_large, flat_large] =
                parse_times([&inputs[0], &inputs[1], &inputs[2], &inputs[3]], options);
            (nested_large / nested_small) / (flat_large / flat_small)
        };
        let mut excess = measure();
        for _ in 0..2 {
            if excess >= LIMIT {
                excess = measure();
            }
        }
        println!("{open:?} nested with {close:?}: {excess:.2}");
        assert!(
            excess < LIMIT,
            "{open:?} nested with {close:?} under {options:?}: from 25 KB to 1.6 MB its time grew \
             {excess:.1} times as much as that of the same pieces one after another",
        );
    }
}

#[test]
fn tilde_runs_that_pair_with_none_parse_in_linear_time() {
    // A closing tilde run looks back over the open runs for one the rule of three lets it
    // pair with. When the open runs are all of a length it may not pair with, it finds
    // none, and unless that is remembered every such run looks over all of them again.
    // Each case is many opening runs followed by many runs that can open and close, and,
    // as the measure of linear growth, the same runs the other way round, where no open
    // run is there to look over. Subscripts are off: with them on, upstream pairs tilde
    // runs. Without the memory the time grows with the square of the length from a few
    // kilobytes on, so the sizes are small enough for a failing run to be short: from
    // 3 KB to 200 KB the time grew about 30 times as much as the reference's, and the
    // larger input, which parses in 2 ms, or 30 ms in a debug build, took 0.2 s, or over
    // 2 s in a debug build. One parse of it over the ceiling fails the test at once.
    const SMALL: usize = 3_125;
    const LARGE: usize = 64 * SMALL;
    const CEILING: Duration = Duration::from_secs(1);
    let gfm = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_AUTOLINKS;
    for (open, close) in [(" ~~a", " a~a"), (" ~a", " a~~a")] {
        for options in [Options::ENABLE_STRIKETHROUGH, gfm] {
            let apart = |bytes: usize| {
                let count = bytes / (open.len() + close.len());
                open.repeat(count) + &close.repeat(count)
            };
            let reversed = |bytes: usize| {
                let count = bytes / (open.len() + close.len());
                close.repeat(count) + &open.repeat(count)
            };
            let inputs = [apart(SMALL), reversed(SMALL), apart(LARGE), reversed(LARGE)];
            let start = Instant::now();
            Parser::new_ext(&inputs[2], options).for_each(drop);
            let once = start.elapsed();
            assert!(
                once < CEILING,
                "{open:?} runs before {close:?} runs under {options:?}: 200 KB of them took \
                 {once:.1?} to parse",
            );
            let measure = || {
                let [apart_small, reversed_small, apart_large, reversed_large] =
                    parse_times([&inputs[0], &inputs[1], &inputs[2], &inputs[3]], options);
                (apart_large / apart_small) / (reversed_large / reversed_small)
            };
            let mut excess = measure();
            for _ in 0..2 {
                if excess >= LIMIT {
                    excess = measure();
                }
            }
            println!("{open:?} runs before {close:?} runs: {excess:.2}");
            assert!(
                excess < LIMIT,
                "{open:?} runs before {close:?} runs under {options:?}: from 3 KB to 200 KB \
                 their time grew {excess:.1} times as much as that of the same runs the other way round",
            );
        }
    }
}
