# Fork features

What this fork adds to Helix or changes in it, one entry per feature.
`AGENTS.md` has the rules for writing code here. `fork/<feature>.md` has a feature's plan.

Update a feature's entry in the same commit as the feature.

Fork point: upstream `ba40e547`, 2026-09-29.

## Branches

- `main` is the fork's line, the branch to build, and the default branch on GitHub.
- `origin/main` only fast-forwards, through `tools/fork/land.sh`. Nothing force-pushes it.
- `upstream/master` is upstream's line. `git merge-base main upstream/master` is the fork point, since cherry-picks don't change it.

## Setup

In a new clone:

```sh
git remote add upstream https://github.com/helix-editor/helix.git
git remote set-url --push upstream no_push
gh repo set-default stevl-dev/phelix
git config core.hooksPath tools/fork/hooks
```

`pre-commit` runs on commit. It formats the crates the staged Rust files belong to, and runs clippy on them.

## Build

`cargo install --path phx --locked` installs `phx` from the checkout.
`book/src/building-from-source.md` says how to point it at the `runtime` directory.

## Features

Each entry says what the feature adds, and where its code, tests, and book pages are.
"Relies on" names upstream code the feature copies or depends on. A cherry-pick that changes it has to check the feature (`agents/UPSTREAM.md`).

### picker-keys

- Plan: `fork/picker-tables.md`, done.
- Adds: `[keys.picker]` in `config.toml`.
  The built-in picker bindings stay, entries override them, and `no_op` returns a key to the query prompt.
  A picker with a name has a table of its own, `[keys.picker.<name>]`, which goes first in that picker. It takes the shared commands and that picker's actions, which bind by name as `PickerCommand::Action`, and only there. `no_op` in it hands the key to the prompt in that picker. The workspace config's tables go over the global config's key by key. The changed-file picker's is `changed-files`, and the review's commit picker's `review-log`.
- Code: `PickerKeys` in `helix-view/src/editor/picker_keys.rs`, the shared table and the pickers' by name, re-exported from `editor.rs` beside the `Config::picker_keys` field.
  `helix-term/src/config.rs` parses `[keys.picker]` and merges it over the defaults, `feature::picker_keys` lists every picker table's actions and their default keys, the features' own pickers' from `Feature::pickers`, `Picker::with_keys` names a picker's table, and the key handler in `helix-term/src/ui/picker.rs` looks commands up in its table, then the shared one.
- Book: `book/src/keymap.md`.
- Tests: in `config.rs`, `picker_keys_overlay_defaults_and_no_op_unbinds`, `a_pickers_table_goes_before_the_shared_one_in_that_picker_only`, `a_workspaces_picker_table_goes_over_the_global_one_key_by_key`, and `picker_keys_refuse_an_action_outside_its_table_and_an_unknown_picker`. `set_keeps_the_picker_keys_from_the_config` in `helix-term/tests/test/commands.rs`.
- Relies on: `Application` keeps the picker keys across `ConfigEvent::Update`, since `:set` and `:toggle` rebuild the editor config through serde, which skips them.

### changed-files-views

- Adds: the changed-files picker (`Space g`) lists unstaged, staged, or all changes.
  It opens on unstaged. `Ctrl-g` (`cycle_changes`) cycles the list, and the current list shows beside the match count. Its keys are `[keys.picker.changed-files]` (`picker-keys`).
- Code: the picker in `helix-term/src/commands/changed_file.rs`.
  The status walk in `helix-vcs/src/git.rs` also reports staged changes (`status`, `staged_file_change`, `absolute_path`), and `for_each_changed_file` in `helix-vcs/src/lib.rs` passes each change's `ChangeKind`.
  `helix-vcs/src/status.rs` has `ChangeKind`, `ChangeView`, and `visible_changes`. `helix-term/src/ui/picker.rs` has the status label and `replace_items`.
  The picker runs `cycle_changes` and a feature's `PickerAction` by their names, through the `on_action` hook (`feature-hooks`).
- Book: `book/src/keymap.md`.
- Tests: `changed_files_include_staged_and_unstaged` in `helix-vcs/src/git/test.rs`, `all_keeps_one_entry_and_prefers_unstaged` in `status.rs`.
- Relies on: upstream's status walk in `git.rs` and `lib.rs`. Upstream's #9951 and #16252, both open, rewrite it, so taking either means redoing the staged walk on top.

### yank-diagnostics

- Adds: `:yank-diagnostics` copies every diagnostic in the buffer as `path:line:col: severity: message`, to the clipboard by default.
  Upstream's `:yank-diagnostic` only copies the ones under the cursor.
- Code: `helix-term/src/commands/typed/yank_diagnostics.rs`, a child of `typed.rs`, so it can call the private `yank_register`.
- Book: `book/src/generated/typable-cmd.md`, generated.
- Tests: two unit tests in `yank_diagnostics.rs`.

### align-message

- Adds: the message below the statusline is drawn one column in, under the statusline's first text.
  Upstream draws it from column 0, while the statusline's elements pad themselves with a leading space.
- Code: the indent where `render` in `helix-term/src/ui/editor.rs` draws the status message.
- Tests: `status_message_starts_under_the_statusline_text` in `helix-term/tests/test/statusline.rs` reads the drawn bottom row.
  It reaches the screen through `Application::terminal_buffer`, a test-only accessor under the `integration` feature.
- Rulings: the indent is always on, with no config key, by the human's call.
- Gaps: the command line prompt (`:`) on the same row still starts at column 0.

### fork-infra

- Plan: `fork/fork-infra.md`, and `fork/hard-fork.md` for the move to a hard fork.
- Adds: the agent rules in `AGENTS.md` and `agents/`, this list, the `pre-commit` hook, and `tools/fork/land.sh`, the only CI.
- Files: `AGENTS.md`, `FORK.md`, `fork/*.md`, `agents/`, `tools/fork/`.
- Removes: upstream's `.github/workflows/`, `.github/actions/`, `.github/dependabot.yml`, and `.github/FUNDING.yml`.
  `docs/CONTRIBUTING.md` no longer lists `build.yml` among the places that name the MSRV.

### review-stream

- Plan: `fork/review-stream.md`, done through phase 9f. Staging lines is `fork/stage-lines.md`, done through phase 2. The file list is `fork/review-sidebar.md`, done. A commit's review is `fork/review-commit.md`, done.
  The completion spike's prototype is on the local branch `spike/review-completion`, which is never pushed.
- Adds: `:review` shows every changed file's hunks against `HEAD` in one buffer, or with `unstaged` or `staged` against the index, with old and new line numbers and `+`/`-` signs in the gutter.
  An edit to added or unchanged lines, new and deleted lines too, goes to the file's buffer as you type, loaded in the background if need be and closed with the review once saved, and the rows follow it. A buffer the review loads in the background, for an edit or a language feature, stays out of the buffer lists until a view shows it, and joins them when the review closes and leaves it with unsaved changes. New lines and indents are the file's own. Any other edit is put back, and a staged review takes none.
  `u` and `U` in the review (`review_undo` and `review_redo`, swapped in for `undo`, `redo`, `earlier`, and `later`) undo and redo its edits and restores in every file they changed, and stop at a file that changed since in another way.
  `:w` in the review writes every file it shows with unsaved changes, through upstream's save chain, and `u` then undoes what the save changed first.
  `goto_definition`, `goto_declaration`, `goto_type_definition`, `goto_implementation`, `goto_reference`, `hover`, and `code_action` in the review ask the language server of the row's file, at the same place in it.
  `rename_symbol` in the review opens the review's own prompt, and the rename is a step of the review's undo log.
  Each file's diagnostics show on its rows, from its buffer, or from what its servers reported when it isn't open.
  Completion in the review offers the items of the row's file's language servers and opens on their trigger characters. Selecting an item there doesn't preview it in the text. An item's other edits, like an import, go to the file after the item, in the same undo step. Signature help in the review asks the row's file's language server, and opens on its trigger characters.
  The review has a tab of its own (`tabs`). `Enter` in it (`review_open`) switches to the code tab and opens the row's file at that line, and `:review` comes back. On a row of unchanged lines, `Enter` shows them. A goto, a picker, or `:e` in the review's view opens in the code tab too, and a split opened on a file stays in the review's tab. `:bc` in the review closes it and its tab, and refuses while a file it shows has unsaved changes. `:bc!` closes it anyway, and drops the changes of the files it loaded. It stays out of the buffer lists, and goes by `[review]` (`tabs`).
  An edit to a file's buffer shows in the review, with the cursor kept on its line. With a review open, `:review` switches to it, and `:reload` there, or `:reload-all` from either tab, lists and reads the changes again. When that read, or a stage, finds none, the review closes and names the files with unsaved changes. `:review` with a scope that has none leaves the open review.
  In the review, `goto_next_change` and the other change motions select the review's hunks across files, on whatever keys they're bound to, and `goto_next_buffer`, `goto_previous_buffer`, `:bn`, and `:bp` go between files.
  `:stage-hunk` and `:unstage-hunk` write the hunks the selection touches to the index through the `git` binary, in a trusted workspace. `:stage-line` and `:unstage-line` write only the removed and added rows the selection covers, in any of the three reviews.
  `:review-restore` puts the base's text back over them in the files' buffers. `:review-context` sets the lines of context.
  `:review-commit` shows a commit's changes against its first parent in the review, `HEAD`'s by default, in place of the changes it showed. It's refused while a file the review shows has unsaved changes. A commit's review is read-only, as a staged one: no edit, stage, restore, or language feature. `Enter` there opens the working tree's file, when it has one. A commit that changes no files leaves the open review. The commit's hash, author, date, and message are its first rows, which belong to no file: the gutter is empty beside them, and the file list marks none. The hash, author, and date there take the colors they take in `:review-log`'s picker.
  `:review-log` opens a picker of the commits `HEAD` reaches, newest first, with a hash, date, author, and subject column. The date is in local time, and a commit from the local today shows its time of day instead, right-aligned under the dates. It filters by subject, has no preview, and opens the commit picked as `:review-commit` does, whatever the action. In it, `yank_hash` and `yank_hash_to_clipboard` (`Ctrl-y`, `[keys.picker.review-log]`) yank the selected commit's full hash to the default yank register and the clipboard, and leave the picker open. The hash, date, and author take their colors from the fork's `ui.review.commit.hash`, `ui.review.commit.date`, and `ui.review.commit.author`, or else `constant.numeric`, `comment`, and `string`.
  In the changed-file picker, `review_jump` (`Alt-r`, `[keys.picker.changed-files]`) jumps to the selected file in the review of the list's changes.
  The review lists its files as a tree of directories in a side view at the left of its tab (`tabs`), while the tab is at least 120 columns wide. `[review]`'s `sidebar` shows the list always or never instead. `:review-sidebar` shows and hides it, and that, or closing its view, goes before the config until the review closes. The list is a buffer of a second kind, `review-files`, that goes by `[files]`, read-only and out of the buffer lists. An edit to it is put back. `gn`, `gp`, `:bn`, and `:bp` in it step between file rows, `:w` and `:reload` there act as in the review, and `:bc` there hides it, as closing its view does. A file opened in its view opens in the code tab. With no view of the review left in the tab, the list's views close, and the tab's last view shows the review instead.
  With the focus outside the list, its cursor follows the file the review's cursor is in, and that file's row has a tint, from the fork's `ui.review.current`, or else `ui.selection`.
  With the focus in the list, the review's view shows the file under the list's cursor as it moves, and a visit to the list is one jump there. `Enter` in the list (`review_goto_file`) focuses the review.
  A file's row ends with its status letter and the lines its hunks add and remove, drawn at the view's right edge each frame from the review's state, not typed into the buffer.
  Rows get syntax colors from parses of each file's whole base and source.
  Removed and added rows get tints, headers a rule, and changed words a mark, from theme scopes: `diff.{plus,minus}.view`, `diff.delta.view.text`, and the fork's `ui.review.header` and `ui.review.gap`.
  `[review]`'s `row-background` and `word-background`, a top-level table of `config.toml`, turn the tints and the marks off, and its `sidebar` and `sidebar-width` say when the file list shows and how wide. `:config-reload` reads it again, and `:set` and `:toggle` don't reach it.
- Code: the `helix-review` crate. `src/view.rs` and `view/{layout,reconcile,forward,gutter,diagnostics,source,log,sync,syntax,words,complete}.rs` hold the stream and its sync, beside `helix-view`. `src/term.rs` and `term/{lsp,stage,restore,write,keymap,decorations}.rs` hold its commands, keys and drawing, beside `helix-term`. The file list is `view/files.rs`, with its rows, its buffer, and the rules for its views, and `term/files.rs`, with `:review-sidebar`, `review_goto_file`, and the UI part of its kind, which draws it. `helix-vcs/src/git/index.rs`, with the `helix-vcs/src/index.rs` facade, writes the index. `helix-vcs/src/git/commit.rs`, with the `helix-vcs/src/commit.rs` facade, reads a commit and both sides of each file it changed, and walks the commits `HEAD` reaches. `Scope` in `view.rs` is what a review shows, `read_commit` in `term.rs` shows a commit, and `term/commits.rs` has the commit picker.
  It hooks in at:
  - `phx/src/lib.rs`: `FEATURES` lists `helix_review::FEATURE`. So do the review's integration tests, in their `builder`. The `Feature` holds the review's commands, its tab, its `[review]` table, its `review_jump` picker action on `Alt-r`, its commit picker's table (`pickers`), and its `register`, which runs `review::sync` on `EditorWillUpdate` and registers the UI part of its buffer kind (`feature-hooks`).
- Book: `book/src/keymap.md` (Review), `book/src/themes.md` (the review's scopes), `book/src/configuration.md` (`[review]`), and `book/src/generated/static-cmd.md` and `typable-cmd.md`, generated.
- Tests: unit tests in `helix-review`'s `view.rs`, `view/files.rs`, `view/layout.rs`, `view/reconcile.rs`, `view/forward.rs`, `view/syntax.rs`, `view/words.rs`, `view/complete.rs`, `term.rs` (`[review]`, its commands, `review_jump`, and the commit picker's yanks by name), `term/stage.rs`, `term/decorations.rs` and `term/files.rs`, and `helix-vcs/src/git/index.rs`: `cargo test -p helix-review`. The commit reader's are in `helix-vcs/src/git/test.rs`: `cargo test -p helix-vcs --features git`. Integration tests in `helix-review/tests/test/review.rs` over a temporary git repository, on `helix_term::test_support`, with the file list's in `review/files.rs` and a commit's review's in `review/commit.rs`. Those resize the test terminal through `Application::resize_terminal`, a test-only accessor under the `integration` feature. `review/rust_analyzer.rs` runs completion and a goto against rust-analyzer. It's ignored, since it changes the working directory, and runs alone at a manual check: `cargo integration-test -- --ignored rust_analyzer --test-threads=1`.
- Relies on:
  - The review's rename in `helix-review/src/term/lsp.rs` follows `rename_symbol`'s request and edit, without `prepareRename`. A cherry-pick that changes them updates it.
  - `helix-review/src/term/write.rs` copies `write_all_impl`'s save chain. A cherry-pick that changes the chain updates the copy.
  - `imara-diff` in `helix-review/Cargo.toml` moves together with helix-core's and helix-vcs's.
  - `gix`'s `revision` feature in `helix-vcs/Cargo.toml`, which `:review-commit` names a commit through. Upstream builds without it.
  - Upstream's `helix_event::redraw_requester`, which the picker's matcher calls, and which lets an integration test open a picker with items. The commit picker's tests are the only ones that do.
  - The core items it uses that `helix-term` and `helix-view` made public for it: `commands::push_jump`, `commands::make_format_callback`, `trim_trailing_whitespace`, `trim_final_newlines` and `insert_final_newline` in `typed.rs`, `is_binary`, `ui::document`, `ui::text_decorations`, and `Document::language_server_starting`. A cherry-pick that changes one updates the review.
- Rulings:
  - The dropped diff review feature's plan and code stay under the local tag `archive/diff-review`. The tag is never pushed.
  - Staging runs the `git` binary: `git hash-object --path` and `git update-index`, which convert text the way `git add` does. Upstream reads diffs with gix only and never needs it.
  - The stream keeps itself read-only from `render`, not from event hooks, so one check catches edits from keys, typable commands, and paste before they're drawn.
  - The stream sets `gutters.line_numbers.min_width` on the views that show it, because `GutterType::width` gets no `&Editor`.
  - The review's LSP keys run upstream's own commands, which ask the review's buffer kind for the row's file (`feature-hooks`). Only its rename is its own, swapped into its keymap and not in the command table, since it logs the rename as a step of the review's undo log.
  - `u` in the review walks the review's own log of the files' revisions, since the stream's history is cleared on every sync. When a file moved on since a step, the undo stops and names it, rather than undoing the file's own latest change.
  - A refusal over unsaved files leaves you in the review, by the human's call. Upstream switches the view to the first unsaved buffer, which in the review's view would move it to the code tab.
  - `:bc` in the review refuses while a file it shows has unsaved changes, the files `:w` there writes, by the human's call. It used to close and leave the files it loaded open and out of sight, with no message. `:bc!` drops the changes of the files it loaded, and a file you had open keeps its own.
  - `gn`, `gp`, `:bn`, and `:bp` in the review go between its files, and stop at the first and the last, by the human's call. They used to put a listed buffer in the review's view, which the sync then moved to the code tab.
    They replaced the review's own `]F` and `[F` (`review_next_file`, `review_prev_file`), which did the same.
  - A read that finds none of the review's changes closes it, by the human's call, so no changes means no review, as at `:review`. It used to leave the review open and empty, and `:review` then switched to it without reading the changes again. A file it showed with unsaved changes keeps its buffer and is named in the status line. A scope with no changes leaves the open review, which it used to empty.
  - `:reload` in the review, and `:reload-all`, read the review's changes again, by the human's call. `:reload` there did nothing, since the review's buffer has no file. They replaced `:review-refresh`, which did the same.
    Nothing reads them on its own, as when the terminal gets focus back, by the human's call for now.
  - The file list's text is only the names, by the human's call. The status letters and the counts are drawn over it, so a search and a yank see names.
  - A hide of the file list by hand lasts until the review closes, by the human's call. `Ctrl-w o` in the list counts as one, since the list would otherwise open again beside the review it just left alone.
  - What opens in the review's view moves to the code tab through a check in the sync, which reads what the review tab's views show, not which command ran. So it covers a goto whose answer comes after the key, the pickers, and typable commands, with no hook in each.

### tabs

- Plan: `fork/tabs.md`, done. Side views are phase 1 of `fork/review-sidebar.md`.
- Adds: tabs, each a layout of its own with its own splits and focus. Features open them, one of each kind: `code`, where Helix starts, and `review`.
  A side view is a view with a width of its own, which a feature opens at the left edge of a tab. Beside other views it takes that width, half the tab's at most, and they share the rest. A tab's last view is its last one that isn't a side view, so `:q` there quits Helix with side views still open.
  `:q`, `:q!`, and `Ctrl-w q` on a tab's last view quit Helix, from any tab. A buffer close that takes a tab's last view closes that tab and goes back to `code`. The code tab never closes, and gets a new view instead, as the editor did.
  `:review` opens the review tab (`review-stream`). `:tab <name>` switches to an open tab, and `:tab` names the active one.
  A feature's buffer can stay out of the buffer lists, as the review's does: the bufferline, `Space b`, `:buffer`'s completion, `:bn` and `:bp`, and `:bca` and `:bco`. When a buffer close empties the code tab, its new view takes a listed buffer.
  A buffer with no path can go by a name of its own in place of `[scratch]`, as the review's `[review]` does, in the statusline and `%{buffer_name}`.
- Code: `Tab` and the tabs in `helix-view/src/tree.rs`. A tab is a name, `Tab("review")`, with `Tab::CODE` the home tab. Every tab's root container is in the tree's one node map, and `root` and `focus` are the active tab's. `Tree::tabs` lists the open tabs in the order they opened, the code tab first. `Editor::open_tab`, `switch_tab`, `close_tab`, and `quit_view` in `helix-view/src/editor.rs`. `View::side` in `helix-view/src/view.rs` is a side view's width. `Tree::recalculate` gives it that width, `Tree::insert_side` and `Editor::open_side` open one, `Tree::set_side` sets and clears it, and `Tree::is_last_in_tab` leaves side views out. `Tree::swap_split_in_direction` recalculates, where it used to swap the two views' areas. A tab opened with `TabOptions { keeps: &[kind] }` keeps the buffers of the kinds it lists: `Editor::send_out_of_kept_tabs` gives the code tab what a view of it shows in place of one, and puts the buffer back. A view that goes from one of the kinds to another stays.
  It hooks in at:
  - `helix-view/src/editor.rs`: `focus` switches to a hidden view's tab, `close_document` gives the code tab a view, `should_close` checks every tab, and `switch` keeps a scratch buffer that a view in another tab shows.
  - `helix-term/src/commands/typed.rs`: `quit` and `force_quit` call `quit_view`. `helix-term/src/commands.rs`: so does `wclose`, and `wonly` closes the active tab's views only.
  - `helix-term/src/ui/editor.rs`: the draw loop and the mouse's hit tests walk the active tab.
  - `:tab` is `tab` in `typed.rs`, and its completer `completers::tab` in `helix-term/src/ui/mod.rs`. `:tab` tells a name no feature opens from a tab that isn't open by `feature::tabs`, the tabs features register (`feature-hooks`).
  - `Document::name_without_path` in `helix-view/src/document.rs`, read by `display_name`, the statusline's three file name elements in `helix-term/src/ui/statusline.rs`, and `%{buffer_name}` in `helix-view/src/expansion.rs`.
  - `Document::listed` in `helix-view/src/document.rs`, which the review clears. The lists filter on it: `render_bufferline` in `ui/editor.rs`, `buffer_picker` and `goto_buffer` in `commands.rs`, the two `buffer_gather_*_impl` in `typed.rs`, `completers::buffer` in `ui/mod.rs`, and `close_document`'s new view in `editor.rs`.
- Book: `book/src/keymap.md` (Review), `book/src/command-line.md` (`buffer_name`), and `book/src/generated/typable-cmd.md`, generated.
- Tests: unit tests in `tree.rs`, integration tests in `helix-term/tests/test/tabs.rs`, on a tab of their own that a test feature opens.
- Relies on: `Tree::views` walks every tab's views, and `Tree::traverse` the active tab's. Upstream code that walks `views()` for what's on screen, as a cherry-pick may add, has to use `traverse()`.
  A cherry-pick that adds a list of buffers, or a sweep over them, filters on `Document::listed`.
- Rulings:
  - `:q` on a tab's last view quits Helix from any tab, by the human's call, where Vim's closes the tab.
  - The name is `tab`, by the human's call. "Space" reads as Space mode.

### feature-hooks

- Plan: `fork/feature-hooks.md`, done.
- Adds: the rule that the core names no feature (`AGENTS.md`, Fork). The `phx` crate, which holds the binary and the list of features, so `helix-term` is a library, and the review as a crate of its own, `helix-review`. General hooks the core calls where it used to check for a feature. A feature's config is a top-level table of `config.toml` of its own, and an unknown top-level table is still refused.
- Hooks:
  - `EditorWillUpdate { editor, completing }`, an event before each key and each frame. Defined in `helix-term/src/events.rs`, and dispatched at the top of `EditorView::handle_event`, before the keymap swap, and in `EditorView::render`, after the frame takes the terminal's size, in `helix-term/src/ui/editor.rs`. So a hook that lays views out by the tab's width, as the review does for its file list, works at the size the frame is drawn at. `completing` is whether a completion menu is open.
  - `BufferKind` in `helix-view/src/kind.rs`, the answers a feature's buffer gives where the core would act on an ordinary one, and `Document::kind`, which points at one. A feature declares its kind as a `static`.
  - `BufferKind::source`, the buffer a language feature asks from. `Editor::source` returns the view's own buffer, or asks its kind. `source` in `helix-term/src/commands/lsp.rs` calls it for `goto_definition`, `goto_declaration`, `goto_type_definition`, `goto_implementation` (all through `goto_single_impl`), `goto_reference`, `hover`, and `code_action`. Their requests read the source, and their answers the focused view: the jump records where you were, and the popups open at its cursor.
    `request_completions` and `request_incomplete_completion_list` in `helix-term/src/handlers/completion/request.rs` ask the source's servers, with the focused buffer's savepoint, since the item goes there. `request_signature_help` in `handlers/signature_help.rs` asks the source, and on a refusal closes a signature still shown. The popup keeps the focused buffer's language.
  - `BufferKind::source_open`, the open source under the cursor, without loading it. `Editor::source_open` returns the view's own buffer, or asks its kind. Trigger characters come from its servers: `trigger_auto_completion` in `handlers/completion.rs` and `signature_help_post_insert_char_hook` in `handlers/signature_help.rs`. They read the focused buffer's text before the cursor, so a kind's buffer has to match its source there.
  - `BufferKind::previews_completion`, read by `Completion::new` in `helix-term/src/ui/completion.rs`, and `BufferKind::accept_completion`, which the menu's accept arm calls on a resolved item before turning it into a transaction.
  - `request_incomplete_completion_list` dispatches `EditorWillUpdate { completing: true }` before it asks again, since it runs inside the key that typed the char, before the frame's.
  - `BufferKind::close`, which `buffer_close_by_ids_impl` in `helix-term/src/commands/typed.rs` calls for a kind's buffer, behind `:bc`, `:bca` and `:bco`. Refused with the buffers that hold it open. The default closes the buffer as the core does.
  - `BufferKind::goto_buffer`, which `goto_buffer` in `helix-term/src/commands.rs` asks first, behind `gn`, `gp`, `:bn` and `:bp`. `false` cycles the buffers as usual.
  - `BufferKindUi` in `helix-term/src/kind.rs`, a kind's answers that need the UI. A feature registers one for its kind's name, `BufferKind::name`, with `kind::register` at startup, and `kind::ui` finds a buffer's.
  - `BufferKindUi::reload`, which `reload` in `helix-term/src/commands/typed.rs` calls in place of reading the file, and `reload_all` calls for each open buffer that has one, after the files.
  - `BufferKindUi::write`, which `write_impl` in `typed.rs` calls in place of writing the buffer, behind `:w` and the commands that write through it.
  - `BufferKindUi::keymap`, the keymap while a kind's buffer has focus, built from the user's. `KindKeys` in `helix-term/src/kind.rs` swaps it into `EditorView::keymaps` at the top of `handle_event`, after `EditorWillUpdate`, and the user's back when focus leaves. A whole `Keymaps` swaps, so pending keys and sticky modes stay with the keymap they started in.
  - `BufferKind::gutter`, which `line_numbers`, `diff` and `diagnostic` in `helix-view/src/gutter.rs` ask first, through `kind_gutter`. `None` draws the core's column.
  - `Editor::features` in `helix-view/src/features.rs`, a feature's state by its type, with `get` and `get_or_default`. A field, not a method, so a borrow of a feature's state and one of `editor.documents` can sit side by side.
  - `FeatureTable` in `helix-term/src/config.rs`, a feature's `Feature::config`: its top-level table, and its `apply`, which reads it into the feature's state. `helix-term`'s `Config::features` keeps the registered tables as TOML, merged from both files as `[editor]` is. `Config::load` refuses a top-level name that's neither the core's nor a registered table's, and runs each `apply` against a scratch state, so a bad table refuses the file. `Config::apply_features` reads them into `Editor::features` in `Application::new` and in `refresh_config`, behind `:config-reload`.
  - `Feature` in `helix-term/src/feature.rs`: a feature's static and typable commands. `feature::static_commands` and `typable_commands` list the core's, then each feature's, and every lookup by name goes through them: `MappableCommand::from_str` for the keymap, `feature::typable_command` and the command line's completion in `typed.rs`, the command palette, and `xtask/src/docgen.rs`. `feature::init` sets the features Helix is built with, once, from `phx::FEATURES` at the top of `phx`'s `main`, from `xtask`, and from each test binary that needs features, before they read a command by name. The integration harness is `helix_term::test_support`, behind the `integration` feature. Before `init` the registry is empty. `handlers::setup` calls each one's `register` once per `Application`, after the core's own hooks. `CommandCompleter`'s constructors are public so a feature can build its typable rows.
  - `PickerAction` in `helix-term/src/feature.rs`, a feature's `Feature::changed_file_actions`: a name, its default key, and what it runs on the changed-file picker's selected file and list. `PickerCommand::Action(name)` in `helix-view/src/editor/picker_keys.rs` is one in a picker's key table. `[keys.picker.changed-files]` in `config.rs` parses a registered action's name, through `feature::picker_keys`, `apply_picker_keys` puts each action's key under the user's, and `Config::default` does too, so a run with no config file has them. `PickerTable`, a feature's `Feature::pickers`, is a picker the feature opens with a table of its own: the table's name, which `Picker::with_keys` takes, and its actions' names and default keys, which its `on_action` runs. `Picker::with_on_action` in `helix-term/src/ui/picker.rs` runs the action a key names, with the picker, and its `AfterAction` says whether the picker closes after. `changed_file.rs` looks a feature's action up in the registry.
  - Tab names: `Tab` in `helix-view/src/tree.rs` is a name a feature declares, as the review's `REVIEW_TAB`. `Feature::tabs` lists the ones a feature opens, and `feature::tabs` the code tab and every feature's, for `:tab`'s messages.
  - `TabOptions::keeps` in `helix-view/src/editor.rs`, a property `Editor::open_tab` gives a tab: the names of the buffer kinds whose buffers the tab keeps. `Editor::send_out_of_kept_tabs` runs on `EditorWillUpdate`, from a hook `handlers::setup` registers before any feature's.
  - `Editor::close_tab`, which closes every view of a tab, and with them the tab.
  - `BufferKindUi::decorate`, which `render_view` in `helix-term/src/ui/editor.rs` calls after the syntax highlights' overlay and before the rainbow brackets'. `ui::text_decorations` is crate-visible so a kind can name `DecorationManager`.
- Book: `book/src/configuration.md` (`[review]`), the first feature table.
- Tests: `config_refuses_a_top_level_table_no_one_reads` in `helix-term/src/config.rs`, `a_tab_keeps_a_view_that_goes_between_its_kinds_and_sends_a_file_out` in `helix-term/tests/test/tabs.rs`, and the review's `keys_bind_the_reviews_commands_by_name` and `picker_keys_bind_review_jump_by_default_by_name_and_unbind_it` in `helix-review/src/term.rs`, which read its commands' and its picker action's names through the registry.
- Core rules for a kind's buffer:
  - A refused close or quit doesn't swap it out of its view to show the first unsaved buffer: `buffer_close_by_ids_impl` and `buffers_remaining_impl` in `typed.rs`.
  - `Editor::switch` in `helix-view/src/editor.rs` never discards it as an empty scratch buffer.
- Relies on:
  - A language feature that asks a server reads its buffer through `Editor::source`. A cherry-pick that adds one, or that adds a read of the focused buffer to a request in one, asks from the source instead.

### rename

- Plan: `fork/rename.md`.
- Adds: the name Phelix. Config, cache, and data live in `phelix` dirs. Config and data fall back to Helix's `helix` dirs while only those exist, each on its own. The log is `phelix.log`.
- Code: `own_or_helix_dir`, `config_dir`, `cache_dir`, `data_dir`, and `default_log_file` in `helix-loader/src/lib.rs`, with the unit test in its `dir_tests`. The `.config/phelix/ignore` glob in `languages.toml`.
- Book: `configuration.md` says how the fallback works and how to move. The pages that name the dirs: `building-from-source.md`, `editor.md`, `install.md`, `languages.md`, `remapping.md`, `themes.md`, `workspace-trust.md`, `guides/tags.md`, `guides/textobject.md`.
- Relies on: every user dir going through `config_dir`, `cache_dir`, or `data_dir`. A cherry-pick that builds a dir from `etcetera` itself, or names `helix` in a user path, uses them instead.

### crash-recovery

- Plan: `fork/crash-recovery.md`.
- Adds: when the editor goes down with unsaved buffers, by a panic on the event loop, by SIGTERM, SIGINT, or SIGHUP, or by losing its terminal, it writes their text to plain files, one dir per crash under `<data_dir>/recovery/`, and says where on stderr while there is one. SIGHUP is caught, where it used to kill the editor, and a lost terminal ends it with exit code 129, without touching the terminal or stderr. The next start names each crash's dir once, as a warning on the status line. A buffer is written if it's modified, or if its text differs from its file on disk, since a panic can leave `is_modified` wrong.
- Code: `helix-view/src/recovery.rs` picks the buffers and writes them. `Application::event_loop_until_idle` in `helix-term/src/application.rs` runs the loop under `catch_unwind`, writes on a panic, and resumes it. `handle_signals` writes on SIGTERM, SIGINT, and SIGHUP. `Application::hang_up` handles SIGHUP and an error from the input stream, and `run` skips the terminal after one. `recovery::take_unnamed` finds the crashes no start has named and marks them with a `.seen` file, and `Application::new` names them. `Application::new` takes the recovery dir: `phx/src/main.rs` passes the data dir's, and `test_support.rs` a temp one, or the one `AppBuilder::with_recovery_dir` names.
- Book: `book/src/usage.md`, "Recovering unsaved work".
- Tests: the unit tests in `recovery.rs`, and the integration tests in `helix-term/tests/test/recovery.rs`.
- Relies on: termina's panic hook restoring the terminal before the unwind, and `TerminaBackend`'s `Drop` leaving it alone while panicking. A document's text staying readable after a panic in an edit, which ropey keeps.
