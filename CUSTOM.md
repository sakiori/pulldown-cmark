# Downstream maintenance

`sakiori-oss/pulldown-cmark` is a downstream fork of
[pulldown-cmark](https://github.com/pulldown-cmark/pulldown-cmark) that follows
upstream `main`. It is the one parser of documents that are edited and written
back byte for byte, which needs every element's source range to be exact. The
fork carries its fixes and features in pulldown-cmark's own code and sends
nothing upstream; a downstream change is dropped only when upstream fixes the
same thing itself. This file holds the rules for maintaining the fork that the
repository itself does not show. What a change does and why is in its commit.

## Consuming the fork

The fork publishes no releases: no crates.io package and no release tags. A
consumer depends on it by Git revision, a commit of `main`, which is never
rewritten, so every revision a consumer took stays fetchable. The crates keep
upstream's versions, which change only with upstream updates.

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
- Two kinds stay out of the queue, and a Maintainer merges them with the queue
  held: unassign the queued merge requests first, and assign them again once the
  merge has landed.
  - A merge request from a fork outside the group, since GitLab runs its
    pipeline in this project only when a Maintainer starts it: the Maintainer
    runs it on the merge request rebased onto the current `main` and merges it
    squashed.
  - The upstream update's merge request, from `git-intake/update`, merged
    **without squashing and without rebasing**: its merge commit carries
    upstream's history and the sync record git intake reads. git intake opens it
    with squashing off; leave it unticked. Hold the queue from the moment it is
    ready. If `main` has moved since its last pipeline, catch it up with
    `git intake sync` and `git intake finish` in a clone, as
    [Upstream updates](#upstream-updates) shows, instead of a rebase, and let
    that pipeline pass.

A downstream change carries the tests that state its behavior: unit tests in
the module it changes, integration tests under `pulldown-cmark/tests/`, or
examples in `pulldown-cmark/specs/`, from which `cargo test --features
gen-tests` regenerates `pulldown-cmark/tests/suite/`. Verify a change against
the current `main` before queuing it, and update
[Downstream changes](#downstream-changes) when it adds or removes one.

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

The downstream changes sit in the parser's core, so conflicts are expected in
`pulldown-cmark/src/firstpass.rs`, `parse.rs` and `scanners.rs`. Resolve each
on its merits, keeping what upstream's change intends and what the downstream
change guarantees; the fork's tests and upstream's spec tests decide, and the
merge request's pipeline runs both. A conflict in `pulldown-cmark/tests/suite/`
is resolved by regenerating the files from the resolved specs. When upstream
fixes a defect a downstream change fixes, the update takes upstream's fix and
drops the downstream code, the tests upstream's now cover, and its line below.

The checks mirror upstream's `.github/workflows/rust.yml`. When an update
changes that workflow, such as its feature variants, jobs or the MSRV in
`pulldown-cmark/Cargo.toml`, change `.git-intake.toml` and `.gitlab-ci.yml`,
with `MSRV_IMAGE`, in the same update. Upstream's `.github/` stays as upstream
has it; it does not run on GitLab.

## Project settings

- Merge method _Fast-forward merge_; _Squash commits when merging_
  _Encourage_, never _Require_, which git intake refuses; squash commit template
  `%{title}`, a blank line, `%{description}`; _Pipelines must succeed_ on,
  _Skipped pipelines are considered successful_ off, automatic rebase and merge
  trains off.
- `main` protected: push No one, merge Maintainers, force push off. No rule
  matches `git-intake/update`, and merge request pipelines get no protected
  variables or runners.
- Pipeline variables allowed to no one.
- `GITLAB_TOKEN`: the group release bot's personal access token (`api`,
  `write_repository`), protected, masked and hidden, environment `git-intake`.
  Replace it before it expires.
- One daily pipeline schedule on `main`, owned by the release bot.

## Runners

Jobs run on the group's Linux runner (`sakiori-oss-linux`), which also runs the
update's merge request pipelines with upstream's code, so it is unprivileged
and holds no credentials. A merge request from a fork outside the group finds
no runner; a Maintainer runs its pipeline here.

## Downstream changes

- A list's range ends before the link reference definitions that follow it.
- A list's and a list item's range starts at the marker, not at the indentation
  before it.
- `~~` flanks as `*`, as GitHub reads it, unless `Options::ENABLE_SUBSCRIPT` or
  `Options::ENABLE_CJK_FRIENDLY_EMPHASIS` is on. This departs from upstream, and
  changes its example in `pulldown-cmark/specs/strikethrough.txt`.
- A task list marker lies inside the range of its loose item's paragraph.
- A repeated link reference definition keeps its range; `RefDefs::iter_all`
  lists every definition in source order, repeated ones included.
- Source ranges of link destinations and titles: `OffsetIter::link_spans` for
  links and images, `RefDefs::link_spans` for definitions.
- A footnote reference stays one before brackets whose label no definition
  answers, as GitHub reads `[^1][l](u)`.
- A footnote label after brackets makes no shortcut reference of them, as GitHub
  reads `[r][^1]`. This changes upstream's examples of it in
  `pulldown-cmark/specs/footnotes.txt` and `regression.txt`.
- A delimiter row that starts with a list item marker, a `-` and a space or
  tab, is a list item, as GitHub reads it. This departs on purpose from
  upstream's table reading, which follows Pandoc there, and changes upstream's
  example of it in `pulldown-cmark/specs/table.txt`.
- In a table cell, the text of inline HTML leaves out the backslash of `\|`, as
  GitHub reads it, while its range covers what is written.
- A wikilink closes its own brackets, so a later `]` cannot pair with its
  opener.
- Forming a link or an image drops the wikilink openers inside its text, so no
  wikilink reaches past its end.
- A wikilink's pipe that falls inside an inline already parsed splits that
  inline, and the display text keeps exact ranges.
- In a table cell, `\|` separates a wikilink's target from its display text,
  and its backslash lies in neither.
- GFM extended autolinks, behind `Options::ENABLE_AUTOLINKS`, with
  `OffsetIter::link_spans` giving the address as written.
- In a table cell, an autolink's destination and text leave out the backslash of
  `\|`, as GitHub reads them, while its range and `OffsetIter::link_spans` cover
  what is written.

The repository is MIT-licensed; keep upstream's `LICENSE` files unchanged.
