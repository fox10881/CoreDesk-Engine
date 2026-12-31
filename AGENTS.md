# CoreDesk Engine Agent Rules

## Arabic responses — formatting English terms

The user is a native Arabic speaker who understands English as a second
language. When writing Arabic, mixing inline English/Latin terms breaks the
right-to-left word order (bidi rendering scrambles the sentence). Rule:
always wrap English technical terms — identifiers, API names, file names,
config keys — inside parentheses or quotation marks (e.g. ملف
(`video-*.mp4`) أو إعداد `"wallpaperResCap"`) so the Arabic sentence stays
correctly ordered. Never leave bare English terms mid-sentence.

## External consultation — DISABLED

Do **not** call the `deepseek-v4-pro` MCP server (`deepseek_consult` or any
other tool on that server). The account has no credit — every call fails or
costs money the user does not want to spend. This is a permanent ban, not a
preference: never invoke it, even for architectural reviews. Do the analysis
and self-review locally instead.

## Granular commits — commit and push every change immediately

From 2026-11-16 onward: every change, however small, gets its own commit that
is committed AND pushed to `main` right away — no batching multiple edits into
one commit, no leaving work uncommitted at the end of a session. One logical
change = one commit. The user wants their contribution count on GitHub to grow
steadily with real work; granular commits also give a cleaner bisectable
history. Applies to every kind of edit: code fixes, docs, config, rules files.
Never create empty or meaningless commits — every commit must carry a real
change.

Commit messages carry NO Devin signature: no "Generated with Devin" line and
no "Co-Authored-By: Devin" trailer. Commits are authored solely under the
user's identity so the repository shows a single contributor.

## Release checklist — build tracking is mandatory

Every release MUST record which Windows build it was verified on — shell
styling targets unstable XAML surfaces and Windows updates are the main
breakage source, so "tested build" is release-critical information, not
trivia.

For every version tag:

- Release notes MUST end with a `Verified live on Windows build <build>.<UBR>`
  line naming the exact build used for verification.
- `COMPATIBILITY.md` MUST get a new row for the release (app version × build +
  UBR × result × date × source). If the release was not verified on a
  particular build class, say so explicitly — an honest "untested" row is more
  valuable than silence.
- If a Windows update provably breaks an older release, record the cause in a
  **Known issues** section of `COMPATIBILITY.md` — which app version, which
  build, and what broke — so the matrix answers "did my update break me?"
  without a support round-trip.

## Pre-push verification — CI gates are style-strict

CI runs `cargo fmt --check` and `cargo clippy --workspace --all-targets --
-D warnings` as hard gates. Before pushing Rust changes, run locally:

    cargo fmt
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo test --workspace

A push that only fails formatting still costs a full CI cycle and a red X on
the commit list — the local run takes seconds by comparison.
