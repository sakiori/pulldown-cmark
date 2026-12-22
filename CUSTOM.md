# Downstream maintenance

`sakiori-oss/pulldown-cmark` is a downstream fork of
[pulldown-cmark](https://github.com/pulldown-cmark/pulldown-cmark) that follows
upstream `main`. It is the one parser of documents that are edited and written
back byte for byte, which needs every element's source range to be exact. The
fork carries its fixes and features in the parser's crate and sends
nothing upstream; a downstream change is dropped only when upstream fixes the
same thing itself. This file holds the rules for maintaining the fork that the
repository itself does not show. What a change does and why is in its commit.

## Consuming the fork

The fork publishes no releases: no crates.io package and no release tags. A
consumer depends on it by Git revision, a commit of `main`, which is never
rewritten, so every revision a consumer took stays fetchable. The crates keep
upstream's versions, which change only with upstream updates.

A consumer that moves past the update to upstream's `a9dc6d9` changes how it reads
link reference definitions as they are written. Upstream made `RefDefs` an enum of
its two label maps, so the definitions in source order, repeated labels included, and
the ranges of their destinations and titles are in the fork's `SourceRefDefs`, which
`Parser::source_reference_definitions` and `OffsetIter::source_reference_definitions`
return: `RefDefs::iter_all` became `SourceRefDefs::iter`, and `RefDefs::link_spans`
became `SourceRefDefs::link_spans`. `Options::ENABLE_AUTOLINKS` keeps its name and
moved to the highest bit, since upstream gave its own next option the bit it had, so
a value of `Options::bits()` stored before that update names another option after it.
That next option is upstream's `CASE_SENSITIVE_REFDEF`, which `Options::all()` now
turns on with the rest: a consumer that parses with `all()` sees `[foo]` stop
resolving to `[Foo]: /url`, and names its options one by one to keep labels folding
case.

A list and its items start where upstream starts them, at the indentation
before the marker: in `  * a` the list's range starts at 0, where the fork once
started it at the marker, at 2. A consumer that wants the marker skips the
spaces and tabs at the start of the range. One item still starts elsewhere than
upstream's: an item that holds nothing but a task list marker keeps the marker
inside its range, so in `- [x]` it starts at 0 where upstream's starts at 5.

The crate has no build script, and an update keeps it that way: a build script
is built for the host, and its hash reaches the symbols of every crate that
depends on it, so one source built for WebAssembly on two hosts would give two
binaries. A consumer that commits such a binary and compares it with a rebuild
needs them equal, and so also leaves off the `serde` feature, whose derive is a
proc-macro and does the same. Upstream's `build.rs` only generates the spec
tests, so it stays where it is and runs as an example.

## Where a downstream change lives

A downstream change lives in a file of the fork's own and touches upstream's
files only at a few narrow points, such as a call, a match arm or an option, so
that an upstream change to the code around them merges without a conflict. A
file of the fork's own says so in its first comment. One that works on the
parser's private state is a child module of `parse`, in
`pulldown-cmark/src/parse/`, declared after the imports of `parse.rs`.

- **GFM extended autolinks** (`Options::ENABLE_AUTOLINKS`) are in
  `pulldown-cmark/src/parse/gfm_autolinks.rs`: the scanners, the marker the
  first pass leaves and its resolution among the inline items. Upstream's files
  keep the option in `lib.rs` and, in `parse.rs`, the `ItemBody` variants
  `MaybeAutolink` and `MaybeEmailLocalPart` with their arms in `is_maybe_inline`
  and `is_inline`, and call the file in six places. In
  `firstpass.rs`, the `b'w' | b':' | b'@'` arm of `parse_line` calls
  `append_marker`, and `special_bytes` and the SIMD `compute_lookup` each take
  `marker_bytes`. In `parse.rs`, `handle_inline_pass1` calls `autolink_content`
  once and `handle_extended_autolink` in its `MaybeAutolink` arm, and
  `handle_inline` ends with `handle_email_autolinks`. The patterns that guard
  them against super-linear parsing are in `dos-fuzzer/src/downstream.rs`,
  which `regression_test` calls before upstream's own patterns.
- **The source ranges of link destinations and titles, and the reference
  definitions as written**, are in `pulldown-cmark/src/parse/link_spans.rs`:
  the types `LinkSpans` and `SourceRefDefs`, `OffsetIter::link_spans` and the
  two `source_reference_definitions`. Upstream's scanners return what they
  return upstream, and the file finds the ranges itself, from where a link or a
  definition starts, by the steps of upstream's `scan_inline_link` and
  `scan_refdef`. Upstream's files keep one field, `source_links` of
  `Allocations`, and a call where a link or a definition is made. In
  `parse.rs`, `handle_inline_pass1` calls `set_dest` for a `<...>` autolink,
  `inline_link_spans` and `set` for an inline link and
  `set_reference_link_spans` for a reference, and `handle_wikilink` calls
  `set_dest`. In `firstpass.rs`, `parse_block` calls `push_source_refdef`
  before upstream's `refdefs.insert_if_not_set`. `lib.rs` exports the two types
  in a `pub use` line of its own.
- **What the fork adds to wikilinks** is in
  `pulldown-cmark/src/parse/wikilinks.rs`: which brackets a wikilink closes, a
  display text that starts inside a code span, an autolink or inline HTML, and
  a target before an escaped pipe in a table cell. Upstream's `parse.rs` calls
  the file in five places: `handle_wikilink` calls `wikilink_target`,
  `wikilink_text_start` and `close_links_in`, and its parameter `prev` is
  `mut` for the second of them; `handle_inline_pass1` calls
  `close_wikilinks_in` in the two places where it has formed a link or an
  image, inline and by reference.
- **What the fork adds to tables** is in
  `pulldown-cmark/src/parse/gfm_tables.rs`: an escaped pipe in a cell inside an
  autolink or inline HTML, and a delimiter row that starts with a list-item
  marker, which is a list item. Upstream's files call the file in three
  places: in `parse.rs`, `handle_inline_pass1` calls `cell_autolink_text`
  after it has made the text of a `<...>` autolink and `cell_html` on inline
  HTML; in `scanners.rs`, `scan_table_head` calls `starts_list_item`. Two
  parts of the escaped pipe stay inside upstream's code: the `is_in_table`
  parameter of `scan_autolink` and `scan_email`, and the guard of the `b'<'`
  arm of `parse_line` in `firstpass.rs`. The file depends on
  `gfm_autolinks.rs`: `cell_autolink_text` calls its `make_autolink_text`.
- **Tilde runs as cmark-gfm reads them** are in
  `pulldown-cmark/src/parse/gfm_tildes.rs`: how a run of tildes flanks, and
  which earlier run it pairs with, but for the one input the file's first
  comment names, which GitHub reads otherwise. Upstream's files call the file
  in three places: in `firstpass.rs`, `delim_run_can_open` and `delim_run_can_close`
  each return what `can_open` and `can_close` decide, before upstream's own
  rules for tildes, which still read them when subscripts or CJK-friendly
  emphasis are on; in `parse.rs`, `handle_emphasis_and_hard_break` finds the
  opener of a closing run with `find_delim_match`, where upstream calls
  `find_match`, and `InlineStack` has one field of the file's, `tilde_bounds`.
  The patterns that guard the pairing against super-linear parsing are in
  `dos-fuzzer/src/downstream.rs` with the autolinks' and are parsed with
  subscripts off, since subscripts pair tilde runs by upstream's rule: the
  `time_needed` of upstream's `dos-fuzzer/src/main.rs` parses with every
  option but the file's `options_off`.
- **A footnote reference beside other brackets** is read in
  `pulldown-cmark/src/parse/gfm_footnotes.rs`: `[^a][b]` with a defined
  footnote and no definition of `b`, and `[b][^a]`, where a footnote label after
  a pair of brackets, defined or not, makes no shortcut link of them. Upstream's `parse.rs` calls the
  file in one place: `handle_inline_pass1` passes what `scan_reference` found
  through `footnote_beside_brackets`, in the statement after that call, and
  goes on to the next item when it returns nothing.

The other downstream changes still sit inside upstream's files: in functions of
`pulldown-cmark/src/firstpass.rs`, `parse.rs` and `scanners.rs`, in
`pulldown-cmark/Cargo.toml` (the crate without a build script) and in the
examples of upstream's specs that the fork reads otherwise, with their tests in
`tests/suite/`.

A file of the fork's own ends the conflicts of text, not the dependence on
upstream's code:

- A child module of `parse` uses the parser's private state, so it stops
  compiling when upstream renames or reshapes that state, and the update that
  brings the change fixes the fork's file.
- Some dependences fail without an error, and only the tests catch them. In
  `gfm_autolinks.rs`, `split_email_local_part` relies on the delimiter items
  before an address having consecutive tree indices, and `handle_email_autolinks`
  relies on the parser running inline parsing again when it enters a link or an
  image, which is how it finds itself inside one.
  `link_spans.rs` repeats how upstream's `scan_inline_link` and `scan_refdef`
  skip the space and the container prefixes between the parts of a link; when
  upstream changes those steps, the ranges follow them only once the file does.
  Where the repeated steps do not end where upstream's parse ended, a build
  with debug assertions panics, a consumer's debug build included; a release
  build gives the link no ranges and leaves the definition out of the list.
  In `wikilinks.rs`, `close_links_in` and `close_wikilinks_in` rely on the
  openers of the link stack and of the wikilink stack lying in the order of
  their tree indices, and `wikilink_target` and `wikilink_text_start` on
  upstream finding a wikilink's pipe in the raw text of the line, before
  code spans, autolinks and a cell's escapes are read. In `gfm_tables.rs`,
  `cell_autolink_text` relies on upstream making the text of a `<...>`
  autolink as one item over the address, and `starts_list_item` on being
  given the row past its indentation. In `gfm_tildes.rs`, `can_open` and
  `can_close` decide only what upstream's checks before their calls left
  open, the ends of the text, table cells and CJK-friendly emphasis, so a rule
  for tildes that upstream adds above the calls is read first, and one it
  adds below them applies only with subscripts or CJK-friendly emphasis on,
  never with strikethrough alone. `find_tilde_match` keeps lower bounds of
  its own in `tilde_bounds`, one for each length of a closing run modulo 3
  and for whether it can also open, since upstream's table has one bound for
  tildes of every length. It uses that bound of upstream's as a mark of how
  far the inline stack was cut since its last call, and so relies on
  upstream's `truncate` lowering it with every other bound, on `pop_all`
  resetting it, and on nothing outside the file raising it while subscripts
  are off: `push` lowers it to the length of the stack, and `find_match`,
  which raises it, is given a tilde run only with subscripts on. The file
  reads and writes it for one fixed run length, so it would still be one mark
  if upstream split it by length. In `gfm_footnotes.rs`,
  `footnote_beside_brackets` relies on upstream reading the
  `RefScan::UnexpectedFootnote` it returns as brackets with no label after
  them, which may be a shortcut or a footnote reference of their own.
- A call at the end of a list that upstream appends to conflicts when upstream
  appends there: `marker_bytes` comes after the last option in `special_bytes`
  and in `compute_lookup`.
- Because inline parsing runs again on entering each link and image, what a
  file does there reads no further than the items of that level, or nested
  links take quadratic time. `pulldown-cmark/tests/linear_time.rs` fails on
  such growth, at sizes the regressions of `dos-fuzzer` do not reach, and on
  tilde runs that pair with none of the open runs.
- Three calls cost time where the code they replaced cost none, and it shows
  only on documents of one kind of thing. With autolinks on,
  `handle_email_autolinks` walks the resolved items of every block: up to 7% of
  the parsing time of a document of nothing but inline links with titles.
  `inline_link_spans` scans each inline link's destination a second time: up
  to a tenth more on the same document. `push_source_refdef` scans each
  definition a second time: up to a tenth more on a document of nothing but
  definitions inside a block quote, and about half that outside one. An
  ordinary document parses within 2% of the time it took before any of them.

## Merging into `main`

`main` changes only through merge requests and is never force-pushed or
rewritten. The project merges by fast-forward, with _Squash commits_ ticked by
default.

- A downstream change is one merge request from a branch off `main`, carrying
  one logical change. It lands squashed, as the project ticks by default, as one
  commit on `main`, with the merge request's title as its subject and its
  description as its body, so the description says what changed and why. Do not
  squash or rewrite the branch by hand first. A merged branch is not reused.
- A downstream merge request lands through the merge queue: once it is ready, a
  Maintainer assigns it to the `sakiori-merge` service account
  (`glab mr update <id> --ready --assignee sakiori-merge`), keeping the
  project's squash default; only a Maintainer queues one, since the bot merges
  it as a Maintainer. The bot takes the queue one merge request at a time: it
  rebases each onto `main`, waits for its pipeline and merges it. Apart from the
  two kinds below, never merge a merge request yourself, set auto-merge on it,
  or rebase one that is queued: a merge outside the queue sends every queued
  merge request back to a new pipeline. When the bot cannot merge one, it
  assigns it back with a comment that says why; after a conflict, rebase it onto
  `main`, the only rewrite allowed, and assign it again.
- A merge request from a fork outside the group stays out of the queue, since
  GitLab runs its pipeline in this project only when a Maintainer starts it. The
  Maintainer holds the queue by unassigning the queued merge requests, runs the
  pipeline on the merge request rebased onto the current `main`, merges it
  squashed, and assigns the held ones again once the merge has landed.
- The upstream update's merge request, from `git-intake/update`, stays out of
  the queue too and lands **without squashing and without rebasing**: its merge
  commit carries upstream's history and the sync record git intake reads. git
  intake opens it with squashing off; leave it unticked. `git intake land`, with
  `GITLAB_TOKEN` holding a Maintainer's token with the `api` scope, brings it to
  `main`: it waits for its pipeline, and when `main` moved meanwhile it pauses
  the merge queue `.git-intake.toml` names, catches the update up and waits for
  the new pipeline; then it merges it and returns the paused merge requests in
  their order. `git intake land --resume` returns them after an interruption.

A downstream change carries the tests that state its behavior, in files of the
fork's own, so that upstream's changes to its tests and examples merge without a
conflict: integration tests under `pulldown-cmark/tests/`, in a file upstream does
not have, or examples in `pulldown-cmark/specs/downstream.txt`, each naming the
parser options it needs. Upstream's test modules in `src/` and its spec files stay
as upstream has them, except an example of upstream's that the fork reads
otherwise, whose expected output is changed where it stands. From the specs,
`cargo run --example gen-tests --features gen-tests`, run in `pulldown-cmark/`,
regenerates `pulldown-cmark/tests/suite/`; upstream's `cargo test --features
gen-tests`, which the spec files' headers still name, only runs the tests. Verify
a change against the current `main` before queuing it.

## Upstream updates

[git intake](https://gitlab.com/sakiori-oss/git-intake) takes upstream in,
configured in `.git-intake.toml`. The daily schedule's `git-intake-sync` job
opens the update's merge request, or catches an open one up with `main`. A
conflict fails the job; resolve it in a clone:

```bash
git intake sync       # meets the same conflict, in an update worktree
git intake continue   # after resolving and staging it
git intake verify     # optional: the install and checks of .git-intake.toml
git intake finish     # pushes the update to the merge request
```

Conflicts are expected where a downstream change still sits inside upstream's
functions, in `pulldown-cmark/src/firstpass.rs`, `parse.rs` and `scanners.rs`,
and at the points where upstream's code calls a file of the fork's own
([Where a downstream change lives](#where-a-downstream-change-lives)); a file of
the fork's own does not conflict, but follows what upstream changed under it,
such as a renamed helper. Resolve each
on its merits, keeping what upstream's change intends and what the downstream
change guarantees; the fork's tests and upstream's spec tests decide, and the
merge request's pipeline runs both. A conflict in `pulldown-cmark/tests/suite/`
is resolved by regenerating the files from the resolved specs, and so is a suite
upstream left behind its specs, which fails `test-simd-gen-tests`: regenerate
and commit it on the update branch. When upstream
fixes a defect a downstream change fixes, the update takes upstream's fix and
drops the downstream code and the tests upstream's now cover.

The checks mirror upstream's `.github/workflows/rust.yml`. When an update
changes that workflow, such as its feature variants, jobs or the MSRV in
`pulldown-cmark/Cargo.toml`, change `.git-intake.toml` and `.gitlab-ci.yml`,
with `MSRV_IMAGE`, in the same update. Upstream's `.github/` stays as upstream
has it; it does not run on GitLab.

The pipeline is built from the components of the shared CI flow,
[sakiori-oss/ci](https://gitlab.com/sakiori-oss/ci), pinned to one version in
every `include` line of `.gitlab-ci.yml`; its README says what each component
does and what it relies on. That version pins every tool and job image. The
group's Renovate bot raises it, all lines together, and moves nothing else, by
the rules of the project that runs it: upstream's dependencies arrive with
upstream updates.

Two things differ from upstream's checks on purpose. They run on the Rust that
`rust-toolchain.toml` pins, where upstream takes stable and nightly as they
come; `msrv` alone runs on the MSRV, in the official image `MSRV_IMAGE` with
`RUSTUP_TOOLCHAIN`, and installs the flow's tools there. The other jobs run in
the flow's Rust image, and its Rust must be the file's: rustup downloads no
other in CI, so on a differing release a job fails at its first `cargo` and
names the missing toolchain. A version of the flow that brings a new Rust
therefore moves `rust-toolchain.toml` to that release in the same merge
request. The file also chooses the Rust of a maintainer's clone, so `git intake
verify` checks an update on the same Rust. Should upstream add a
`rust-toolchain.toml` of its own, the update meets an add/add conflict there:
keep the fork's file.

And cargo-deny checks the dependencies, as `deny.toml` sets it. Its bans,
sources and licences, the `deny` job, stop a merge request. Its advisories and
yanked crates, the `deny-advisories` job, only mark it: they come from a
database that changes between two pipelines and fall on versions that
`Cargo.lock` fixes, and the lock is upstream's, so a new one would otherwise
stop every merge request, the merge queue and the update alike. When that job
fails, find what the crate reaches with `cargo tree -i <crate> -e all`. If it
reaches only upstream's development crates (bench, dos-fuzzer, fuzz,
guide/demo) or the parser's dev dependencies, add an ignore with that reason to
`deny.toml`; otherwise the fix waits for upstream, or is raised there, and the
job stays failing until an update takes it.

## Project settings

- Merge method _Fast-forward merge_; _Squash commits when merging_
  _Encourage_, never _Require_, which git intake refuses; squash commit template
  `%{title}`, a blank line, `%{description}`; _Pipelines must succeed_ on,
  _Skipped pipelines are considered successful_ off, automatic rebase and merge
  trains off.
- `main` protected: push No one, merge Maintainers, force push off. No rule
  matches `git-intake/update`, and merge request pipelines get no protected
  variables or runners.
- Pipeline variables allowed to no one, and no project or group CI/CD variable
  named `LINUX_RUNNER`, `GIT_STRATEGY` or `RUST_IMAGE`: the flow's `pipeline`
  component sets them to choose a pipeline's runner, its fresh clone and its
  image, and a variable of that name would override them.
- `GITLAB_TOKEN`: the group release bot's personal access token (`api`,
  `write_repository`), protected, masked and hidden, environment `git-intake`.
  Replace it before it expires.
- One daily pipeline schedule on `main`, owned by the release bot.
- `sakiori-oss-renovate-bot`, the group's Renovate bot, a Developer of the
  project.

## Runners

Jobs run on one of the group's unprivileged Linux runners, chosen by the
workflow rules of the flow's `pipeline` component from
`CI_COMMIT_REF_PROTECTED`, the predicate by which GitLab gives a pipeline
protected runners, so a protected pipeline never falls back to an unprotected
one. The schedule's pipeline on `main` runs
on `linux`, which takes jobs of protected refs only, and each of its jobs clones
a fresh working copy, since `git-intake-sync` holds the bot's token there. The
update's merge request pipelines, from `git-intake/update` with upstream's code,
run on `linux-intake`, ahead of every other unprotected pipeline. The merge
queue's pipelines, which `sakiori-merge` starts for a head it rebased, run on
`linux-queue`, on slots no other pipeline takes. Every other pipeline runs on
`linux-check`. The three are unprotected and hold no credentials. A merge
request pipeline gets the protected runner only between two protected branches,
and `main` is the only one. A merge request from a fork outside the group finds
no runner; a Maintainer runs its pipeline here.

The repository is MIT-licensed; keep upstream's `LICENSE` files unchanged.
