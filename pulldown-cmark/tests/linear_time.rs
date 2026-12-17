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
    for _ in 0..3 {
        for (input, time) in inputs.iter().zip(&mut times) {
            // a short input is parsed more often, since it is disturbed more easily
            for _ in 0..(LARGE / input.len()).clamp(1, 4) {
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
