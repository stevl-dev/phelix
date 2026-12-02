//! `:review` over a real repository.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::bail;
use helix_lsp::util::generate_transaction_from_edits;
use helix_lsp::{lsp, OffsetEncoding};
use helix_review::view::REVIEW_TAB;
use helix_review::view::{ReviewState, Scope, Stream};
use helix_term::application::Application;
use helix_view::document::Mode;
use helix_view::graphics::Color;
use helix_view::input::parse_macro;
use helix_view::tree::Tab;
use helix_view::{current_ref, doc, view};
use tempfile::TempDir;
use tokio_stream::wrappers::UnboundedReceiverStream;

#[cfg(windows)]
use crossterm::event::{Event, KeyEvent};
#[cfg(not(windows))]
use termina::event::{Event, KeyEvent};

use super::*;

mod commit;
mod files;
mod rust_analyzer;

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env("GIT_TERMINAL_PROMPT", "false")
        .env("GIT_AUTHOR_EMAIL", "author@example.com")
        .env("GIT_AUTHOR_NAME", "author")
        .env("GIT_COMMITTER_EMAIL", "committer@example.com")
        .env("GIT_COMMITTER_NAME", "committer")
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "commit.gpgsign")
        .env("GIT_CONFIG_VALUE_0", "false")
        .output()
        .unwrap_or_else(|err| panic!("`git {args:?}` failed to run: {err}"));
    assert!(
        output.status.success(),
        "`git {args:?}` failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A repository with one commit of `committed`, then `changes` written over it.
/// A `None` change deletes the file.
fn repo(committed: &[(&str, &str)], changes: &[(&str, Option<&str>)]) -> TempDir {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "--quiet"]);
    for (name, text) in committed {
        let path = repo.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git(repo.path(), &["add", "--all"]);
    git(repo.path(), &["commit", "--quiet", "--message", "base"]);
    for (name, text) in changes {
        let path = repo.path().join(name);
        match text {
            Some(text) => std::fs::write(path, text).unwrap(),
            None => std::fs::remove_file(path).unwrap(),
        }
    }
    repo
}

/// An app builder, with the review among the features.
fn builder() -> AppBuilder {
    helix_term::feature::init(&[helix_review::FEATURE]);
    AppBuilder::new()
}

fn app_on(file: PathBuf) -> anyhow::Result<Application> {
    builder().with_file(file, None).build()
}

/// An app on `file` with `table` as its `[review]`.
fn app_with_review(file: PathBuf, table: &str) -> anyhow::Result<Application> {
    let mut config = test_config();
    let table = toml::Value::Table(toml::from_str(table)?);
    config.features.insert("review", table);
    builder().with_config(config).with_file(file, None).build()
}

async fn run_until(
    app: &mut Application,
    keys: &str,
    done: impl Fn(&Application) -> bool,
) -> anyhow::Result<()> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let mut rx = UnboundedReceiverStream::new(rx);
    for key in parse_macro(keys)? {
        tx.send(Ok(Event::Key(KeyEvent::from(key))))?;
    }
    for _ in 0..20 {
        // WHY: `:review` reads the files in the background, past the first idle.
        // Going idle clears the timer, and a cleared timer never ends the loop.
        app.editor.reset_idle_timer();
        app.event_loop_until_idle(&mut rx).await;
        if done(app) {
            // WHY: the next run of the loop may get no events.
            app.editor.reset_idle_timer();
            return Ok(());
        }
    }
    bail!(
        "`{keys}` never finished. The status says: {:?}",
        status(app)
    )
}

async fn start_review(app: &mut Application) -> anyhow::Result<()> {
    run_until(app, ":review<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await
}

fn stream(app: &Application) -> &Stream {
    app.editor.features.review().stream().unwrap()
}

fn stream_text(app: &Application) -> String {
    app.editor
        .document(stream(app).doc)
        .unwrap()
        .text()
        .to_string()
}

fn in_stream(app: &Application) -> bool {
    doc!(app.editor).id() == stream(app).doc
}

fn shown(path: PathBuf) -> String {
    helix_stdx::path::get_relative_path(path)
        .display()
        .to_string()
}

fn status(app: &Application) -> String {
    app.editor
        .get_status()
        .map(|(message, _)| message.to_string())
        .unwrap_or_default()
}

fn selected(app: &Application) -> String {
    let (view, doc) = current_ref!(app.editor);
    doc.selection(view.id)
        .primary()
        .fragment(doc.text().slice(..))
        .into_owned()
}

fn cursor(app: &Application) -> (usize, usize) {
    let (view, doc) = current_ref!(app.editor);
    let text = doc.text().slice(..);
    let cursor = doc.selection(view.id).primary().cursor(text);
    let line = text.char_to_line(cursor);
    (line, cursor - text.line_to_char(line))
}

const TEN: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";

#[tokio::test(flavor = "multi_thread")]
async fn review_shows_every_changed_file_in_one_buffer() -> anyhow::Result<()> {
    let repo = repo(
        &[("a.txt", TEN), ("gone.txt", "old\n")],
        &[
            ("a.txt", Some("1\n2\n3\n4\n5\n6\nseven\n8\n9\n10\n")),
            ("gone.txt", None),
            ("new.txt", Some("fresh\n")),
        ],
    );
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;

    test_key_sequence(
        &mut app,
        None,
        Some(&|app| {
            assert!(in_stream(app));
            let path = |name| shown(repo.path().join(name));
            assert_eq!(
                stream_text(app),
                format!(
                    "{}  modified\n\
                     ⋯ 3 unchanged lines\n\
                     4\n5\n6\n7\nseven\n8\n9\n10\n\
                     {}  deleted\n\
                     old\n\
                     {}  new file\n\
                     fresh\n",
                    path("a.txt"),
                    path("gone.txt"),
                    path("new.txt"),
                )
            );
            let doc = doc!(app.editor);
            assert!(!doc.readonly, "only a staged review shows as read-only");
            assert!(!doc.is_modified());
            assert_eq!(
                view!(app.editor).gutters.line_numbers.min_width,
                stream(app).gutter_width()
            );
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn review_shows_unsaved_edits_of_an_open_buffer() -> anyhow::Result<()> {
    let repo = repo(
        &[("a.txt", TEN)],
        &[("a.txt", Some("1\n2\n3\n4\n5\n6\n7\n8\n9\nTEN\n"))],
    );
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    run_until(&mut app, "ggOzero<esc>", |app| {
        doc!(app.editor).is_modified()
    })
    .await?;
    start_review(&mut app).await?;

    test_key_sequence(
        &mut app,
        None,
        Some(&|app| {
            assert_eq!(
                stream_text(app),
                format!(
                    "{}  modified\n\
                     zero\n1\n2\n3\n\
                     ⋯ 3 unchanged lines\n\
                     7\n8\n9\n10\nTEN\n",
                    shown(file.clone())
                )
            );
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn review_says_when_nothing_changed() -> anyhow::Result<()> {
    let repo = repo(&[("a.txt", TEN)], &[]);
    let mut app = app_on(repo.path().join("a.txt"))?;
    run_until(&mut app, ":review<ret>", |app| {
        status(app) == "There are no changes to review"
    })
    .await?;
    assert!(app.editor.features.review().stream().is_none());
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reload_with_no_changes_closes_the_review_and_names_unsaved_files() -> anyhow::Result<()>
{
    let repo = repo(
        &[("a.txt", TEN), ("b.txt", TEN)],
        &[
            ("a.txt", Some("1\n2\n3\n4\n5\n6\nseven\n8\n9\n10\n")),
            ("b.txt", Some("1\n2\nthree\n4\n5\n6\n7\n8\n9\n10\n")),
        ],
    );
    let a = repo.path().join("a.txt");
    let mut app = app_on(repo.path().join("b.txt"))?;
    start_review(&mut app).await?;
    run_until(&mut app, "/^seven<ret>ix<esc>", |app| {
        buffer_text(app, &a).is_some_and(|text| text.contains("xseven"))
    })
    .await?;
    git(
        repo.path(),
        &["commit", "--quiet", "--all", "--message", "work"],
    );
    run_until(&mut app, ":reload<ret>", |app| {
        app.editor.features.review().stream().is_none()
    })
    .await?;

    assert_eq!(
        status(&app),
        format!(
            "There are no changes to review. {} has unsaved changes",
            shown(a.clone())
        )
    );
    assert_eq!(app.editor.tree.tabs().collect::<Vec<_>>(), [Tab::CODE]);
    let file = app.editor.document_by_path(&a).expect("kept open");
    assert!(file.is_modified());
    assert_eq!(file.text(), "1\n2\n3\n4\n5\n6\nxseven\n8\n9\n10\n");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scope_with_no_changes_leaves_the_open_review() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;
    let before = stream_text(&app);
    run_until(&mut app, ":review staged<ret>", |app| {
        status(app) == "There are no staged changes to review"
    })
    .await?;

    assert!(in_stream(&app));
    assert_eq!(
        stream(&app).scope,
        Scope::Changes(helix_vcs::ChangeView::All)
    );
    assert_eq!(stream_text(&app), before);
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn edits_outside_a_files_lines_are_put_back() -> anyhow::Result<()> {
    let repo = repo(&[("a.txt", TEN)], &[("a.txt", Some("1\n2\nthree\n4\n"))]);
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    let before = stream_text(&app);
    let unchanged = |app: &Application| {
        assert!(in_stream(app));
        assert_eq!(stream_text(app), before);
        assert!(!doc!(app.editor).is_modified());
        assert_eq!(app.editor.mode, Mode::Normal);
        assert_eq!(buffer_text(app, &file).as_deref(), Some("1\n2\nthree\n4\n"));
    };

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("jjjxd"),
                Some(&|app| {
                    unchanged(app);
                    assert_eq!(selected(app), "3\n", "the selection comes back");
                    assert_eq!(
                        status(app),
                        "Removed lines, headers, and gaps can't be edited"
                    );
                }),
            ),
            (
                Some("u"),
                Some(&|app| {
                    unchanged(app);
                    assert_eq!(status(app), "Already at oldest change");
                }),
            ),
            (Some("ih"), Some(&unchanged)),
            (Some(":line-ending crlf<ret>"), Some(&unchanged)),
            (Some("ra"), Some(&unchanged)),
            (Some("ggih"), Some(&unchanged)),
            (
                Some("/^2<ret>J"),
                Some(&|app| {
                    unchanged(app);
                    assert_eq!(
                        status(app),
                        "That would join a line to a removed line, a header, or a gap"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn lines_added_and_removed_in_the_review_reach_the_file() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    let original = "1\n2\n3\n4\n5\n6\nseven\n8\n9\n10\n";
    let opened = |app: &Application| {
        assert_eq!(
            buffer_text(app, &file).as_deref(),
            Some("1\n2\n3\n4\n5\nnew\n6\nseven\n8\n9\n10\n")
        );
        assert_eq!(
            stream_text(app),
            review_of(
                &file,
                "⋯ 2 unchanged lines\n3\n4\n5\nnew\n6\n7\nseven\n8\n9\n10\n"
            )
        );
        assert_eq!(cursor(app).0, 5, "the cursor stays on the new line");
    };

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/^5<ret>onew"),
                Some(&|app| {
                    opened(app);
                    assert_eq!(app.editor.mode, Mode::Insert);
                }),
            ),
            (Some("<esc>"), Some(&opened)),
            (
                Some("xd"),
                Some(&|app| {
                    assert_eq!(buffer_text(app, &file).as_deref(), Some(original));
                    assert_eq!(
                        stream_text(app),
                        review_of(&file, "⋯ 3 unchanged lines\n4\n5\n6\n7\nseven\n8\n9\n10\n")
                    );
                }),
            ),
            (
                Some("/seven<ret>Oabove<esc>"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &file).as_deref(),
                        Some("1\n2\n3\n4\n5\n6\nabove\nseven\n8\n9\n10\n"),
                        "O below a removed row adds the line above the cursor's"
                    );
                    assert_eq!(
                        stream_text(app),
                        review_of(
                            &file,
                            "⋯ 3 unchanged lines\n4\n5\n6\n7\nabove\nseven\n8\n9\n10\n"
                        )
                    );
                    assert_eq!(cursor(app).0, 6);
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn new_lines_take_the_files_line_ending() -> anyhow::Result<()> {
    let repo = repo(
        &[("a.txt", "1\r\n2\r\n3\r\n")],
        &[("a.txt", Some("1\r\ntwo\r\n3\r\n"))],
    );
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/two<ret>onew<esc>"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &file).as_deref(),
                        Some("1\r\ntwo\r\nnew\r\n3\r\n")
                    );
                }),
            ),
            (
                Some("ggjOtop<esc>"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &file).as_deref(),
                        Some("top\r\n1\r\ntwo\r\nnew\r\n3\r\n"),
                        "O below the file's header"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn indenting_a_row_uses_the_files_indent() -> anyhow::Result<()> {
    let indented = |line: &str| {
        format!("fn b() {{\n  if x {{\n    {line}\n  }}\n  if y {{\n    two();\n  }}\n}}\n")
    };
    let repo = repo(
        &[("a.txt", "a\n"), ("b.rs", &indented("one();"))],
        &[("b.rs", Some(&indented("uno();")))],
    );
    let b = repo.path().join("b.rs");
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;

    test_key_sequence(
        &mut app,
        Some("/uno<ret><gt>"),
        Some(&|app| {
            assert_eq!(
                buffer_text(app, &b),
                Some(indented("  uno();")),
                "two spaces, as the file indents, though it wasn't open"
            );
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_line_after_a_last_line_with_no_line_ending_ends_it() -> anyhow::Result<()> {
    let repo = repo(&[("a.txt", "a\nb")], &[("a.txt", Some("a\nB"))]);
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;

    test_key_sequence(
        &mut app,
        Some("/^B<ret>onew<esc>"),
        Some(&|app| {
            assert_eq!(buffer_text(app, &file).as_deref(), Some("a\nB\nnew\n"));
            assert_eq!(stream_text(app), review_of(&file, "a\nb\nB\nnew\n"));
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn typing_in_a_row_edits_the_files_buffer_and_the_rows_follow() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    let original = "1\n2\n3\n4\n5\n6\nseven\n8\n9\n10\n";
    let edited = |app: &Application| {
        assert_eq!(
            buffer_text(app, &file).as_deref(),
            Some("1\n2\n3\n4\n5xy\n6\nseven\n8\n9\n10\n")
        );
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            original,
            "and doesn't save it"
        );
        assert!(in_stream(app));
        assert_eq!(
            stream_text(app),
            review_of(
                &file,
                "⋯ 1 unchanged line\n2\n3\n4\n5\n5xy\n6\n7\nseven\n8\n9\n10\n"
            ),
            "the edited line gets its old version above it"
        );
        assert_eq!(cursor(app).0, 6, "the cursor stays on the edited line");
        assert!(!doc!(app.editor).is_modified());
    };

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/^5<ret>Axy"),
                Some(&|app| {
                    edited(app);
                    assert_eq!(app.editor.mode, Mode::Insert, "while you type");
                }),
            ),
            (Some("<esc>"), Some(&edited)),
            (
                Some("<ret>u"),
                Some(&|app| {
                    assert_eq!(buffer_text(app, &file).as_deref(), Some(original));
                    assert_eq!(
                        cursor(app),
                        (4, 1),
                        "one insert is one undo step, and it puts the cursor where the edit was"
                    );
                }),
            ),
            (
                Some(":review<ret>"),
                Some(&|app| {
                    assert_eq!(
                        stream_text(app),
                        review_of(&file, "⋯ 3 unchanged lines\n4\n5\n6\n7\nseven\n8\n9\n10\n")
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_loads_a_file_that_isnt_open() -> anyhow::Result<()> {
    let repo = three_hunks();
    let b = repo.path().join("b.txt");
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;

    test_key_sequence(
        &mut app,
        Some("/^B<ret>iX<esc>"),
        Some(&|app| {
            assert_eq!(buffer_text(app, &b).as_deref(), Some("XB\n"));
            let doc = app.editor.document_by_path(&b).unwrap();
            assert!(doc.is_modified());
            assert!(
                app.editor
                    .tree
                    .views()
                    .all(|(view, _)| view.doc != doc.id()),
                "in the background"
            );
            assert_eq!(std::fs::read_to_string(&b).unwrap(), "B\n");
            assert!(stream_text(app).ends_with("b.txt  modified\nb\nXB\n"));
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_the_review_loads_stays_out_of_the_buffer_lists_until_you_open_it(
) -> anyhow::Result<()> {
    let repo = three_hunks();
    let (a, b) = (repo.path().join("a.txt"), repo.path().join("b.txt"));
    let mut app = app_on(a.clone())?;
    start_review(&mut app).await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/^B<ret>iX<esc>:tab code<ret>:bn<ret>"),
                Some(&|app| {
                    assert!(app.editor.document_by_path(&b).is_some(), "loaded");
                    assert!(doc!(app.editor).path() == Some(&a), "past b.txt");
                }),
            ),
            (
                Some(&format!(":e {}<ret>:bn<ret>:bn<ret>", b.display())),
                Some(&|app| assert!(doc!(app.editor).path() == Some(&b), "back to b.txt")),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_the_review_leaves_open_with_unsaved_changes_joins_the_buffer_lists(
) -> anyhow::Result<()> {
    let repo = three_hunks();
    let (a, b) = (repo.path().join("a.txt"), repo.path().join("b.txt"));
    let mut app = app_on(a.clone())?;
    start_review(&mut app).await?;
    run_until(&mut app, "/^B<ret>iX<esc>", |app| {
        buffer_text(app, &b).as_deref() == Some("XB\n")
    })
    .await?;
    git(
        repo.path(),
        &["commit", "--quiet", "--all", "--message", "work"],
    );
    run_until(&mut app, ":reload<ret>", |app| {
        app.editor.features.review().stream().is_none()
    })
    .await?;

    test_key_sequence(
        &mut app,
        Some(":bn<ret>"),
        Some(&|app| assert!(doc!(app.editor).path() == Some(&b))),
        false,
    )
    .await
}

fn three_changed() -> TempDir {
    repo(
        &[("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")],
        &[
            ("a.txt", Some("A\n")),
            ("b.txt", Some("B\n")),
            ("c.txt", Some("C\n")),
        ],
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_the_review_waits_for_its_files_and_closes_those_it_opened() -> anyhow::Result<()> {
    let repo = three_changed();
    let path = |name| repo.path().join(name);
    let mut app = app_on(path("a.txt"))?;
    start_review(&mut app).await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/^A<ret>ix<esc>/^C<ret>ix<esc>:buffer-close<ret>"),
                Some(&|app| {
                    assert_eq!(
                        status(app),
                        format!(
                            "'buffer-close': 2 unsaved buffers remaining: [{:?}, {:?}]",
                            shown(path("a.txt")),
                            shown(path("c.txt"))
                        )
                    );
                    assert_eq!(app.editor.tree.tab(), REVIEW_TAB);
                    assert!(in_stream(app));
                }),
            ),
            (
                Some(":w<ret>:buffer-close<ret>"),
                Some(&|app| {
                    assert!(app.editor.features.review().stream().is_none());
                    assert_eq!(app.editor.tree.tab(), Tab::CODE, "its tab closes with it");
                    assert_eq!(app.editor.tree.tab_focus(REVIEW_TAB), None);
                    assert!(
                        app.editor.document_by_path(path("c.txt")).is_none(),
                        "it opened it, so it closes"
                    );
                    assert!(
                        app.editor.document_by_path(path("a.txt")).is_some(),
                        "the review didn't open it"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn force_closing_the_review_drops_the_changes_of_the_files_it_opened() -> anyhow::Result<()> {
    let repo = three_changed();
    let path = |name| repo.path().join(name);
    let mut app = app_on(path("a.txt"))?;
    start_review(&mut app).await?;

    test_key_sequence(
        &mut app,
        Some("/^A<ret>ix<esc>/^C<ret>ix<esc>:buffer-close!<ret>"),
        Some(&|app| {
            assert!(app.editor.features.review().stream().is_none());
            assert_eq!(app.editor.tree.tab(), Tab::CODE);
            assert!(app.editor.document_by_path(path("c.txt")).is_none());
            assert_eq!(read(&path("c.txt")), "C\n");
            assert_eq!(
                buffer_text(app, &path("a.txt")).as_deref(),
                Some("xA\n"),
                "the review didn't open it, so it keeps its changes"
            );
        }),
        false,
    )
    .await
}

// WHY: a staged review shows the index, not the buffers, so an unsaved buffer
// isn't the review's to wait for.
#[tokio::test(flavor = "multi_thread")]
async fn a_staged_review_closes_over_unsaved_files() -> anyhow::Result<()> {
    let repo = staged_and_unstaged();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    run_until(&mut app, ":review staged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;

    test_key_sequence(
        &mut app,
        Some("/two<ret><ret>Ix<esc>:tab review<ret>:buffer-close<ret>"),
        Some(&|app| {
            assert!(app.editor.features.review().stream().is_none());
            assert!(app.editor.document_by_path(&file).unwrap().is_modified());
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_opened_from_the_review_stays_open_after_it() -> anyhow::Result<()> {
    let repo = three_hunks();
    let b = repo.path().join("b.txt");
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;

    test_key_sequences(
        &mut app,
        vec![
            (Some("/^B<ret>ix<esc>:wa<ret>"), None),
            (
                Some("<ret>:review<ret>:buffer-close<ret>"),
                Some(&|app| {
                    assert!(app.editor.features.review().stream().is_none());
                    assert!(app.editor.document_by_path(&b).is_some());
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_completion_in_a_row_reaches_the_file_once() -> anyhow::Result<()> {
    let repo = tempfile::tempdir()?;
    git(repo.path(), &["init", "--quiet"]);
    let dir = repo.path().join("files");
    std::fs::create_dir(&dir)?;
    std::fs::write(dir.join("only.txt"), "")?;
    let file = repo.path().join("a.txt");
    let line = format!("{}/", dir.display());
    std::fs::write(&file, format!("{line}\nold\n"))?;
    git(repo.path(), &["add", "--all"]);
    git(repo.path(), &["commit", "--quiet", "--message", "base"]);
    std::fs::write(&file, format!("{line}\nnew\n"))?;

    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    let completed = format!("{line}only.txt\nnew\n");
    let review = review_of(&file, &format!("{line}\nold\nnew\n"));

    test_key_sequences(
        &mut app,
        vec![
            (Some("jA<C-x>"), None),
            (
                Some("<C-n>"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &file),
                        Some(format!("{line}\nnew\n")),
                        "a selected item isn't previewed, so it doesn't reach the file"
                    );
                    assert_eq!(stream_text(app), review);
                }),
            ),
            (
                Some("<ret>"),
                Some(&|app| {
                    assert_eq!(
                        app.editor.mode,
                        Mode::Insert,
                        "the completion isn't put back: {}",
                        status(app)
                    );
                    assert_eq!(buffer_text(app, &file), Some(completed.clone()));
                }),
            ),
            (
                Some("<esc>"),
                Some(&|app| {
                    assert_eq!(buffer_text(app, &file), Some(completed.clone()));
                    assert_eq!(
                        stream_text(app),
                        review_of(&file, &format!("{line}\nold\n{line}only.txt\nnew\n")),
                        "the rows follow once the menu closes"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

/// `a.txt` with its ninth line changed, as the review shows it. Row 1 is the
/// gap, row 5 the removed `9`, row 6 `nine`, and the cursor at its end.
async fn on_ninth_changed() -> anyhow::Result<(TempDir, Application)> {
    let repo = repo(
        &[("a.txt", TEN)],
        &[("a.txt", Some("1\n2\n3\n4\n5\n6\n7\n8\nnine\n10\n"))],
    );
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;
    run_until(&mut app, "/nine<ret>A", |app| {
        app.editor.mode == Mode::Insert
    })
    .await?;
    Ok((repo, app))
}

/// Accepts an item as the completion menu does: it moves the item onto the
/// rows, then applies its edit to the review, with `more` edits of the review
/// as other cursors would add.
fn accept(app: &mut Application, more: Vec<lsp::TextEdit>) {
    let place = |line, start, end| {
        lsp::Range::new(
            lsp::Position::new(line, start),
            lsp::Position::new(line, end),
        )
    };
    let mut item = lsp::CompletionItem {
        text_edit: Some(lsp::CompletionTextEdit::Edit(lsp::TextEdit::new(
            place(8, 0, 4),
            "ninety".into(),
        ))),
        // WHY: the second lands after the item, on its line, in the text
        // before it.
        additional_text_edits: Some(vec![
            lsp::TextEdit::new(place(0, 0, 0), "0\n".into()),
            lsp::TextEdit::new(place(8, 4, 4), "!".into()),
        ]),
        ..Default::default()
    };
    let (view, doc) = (view!(app.editor).id, stream(app).doc);
    let kind = app.editor.documents[&doc]
        .kind
        .expect("the review's buffer has a kind");
    kind.accept_completion(&mut app.editor, view, &mut item, OffsetEncoding::Utf8);
    assert_eq!(item.additional_text_edits, None, "the file gets them");
    let Some(lsp::CompletionTextEdit::Edit(edit)) = item.text_edit else {
        panic!("the item keeps its edit");
    };
    assert_eq!(edit.range, place(6, 0, 4), "on `nine`'s row");
    let doc = app.editor.documents.get_mut(&doc).unwrap();
    let edits = more.into_iter().chain([edit]).collect();
    let transaction = generate_transaction_from_edits(doc.text(), edits, OffsetEncoding::Utf8);
    doc.apply(&transaction, view);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_completions_other_edits_reach_its_file_after_it_as_one_step() -> anyhow::Result<()> {
    let (repo, mut app) = on_ninth_changed().await?;
    let file = repo.path().join("a.txt");
    accept(&mut app, Vec::new());

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("<esc>"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &file).as_deref(),
                        Some("0\n1\n2\n3\n4\n5\n6\n7\n8\nninety!\n10\n"),
                        "{}",
                        status(app)
                    );
                    assert!(
                        stream_text(app).starts_with(&review_of(&file, "0\n1\n")),
                        "the import shows as a row"
                    );
                }),
            ),
            (
                Some("u"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &file).as_deref(),
                        Some("1\n2\n3\n4\n5\n6\n7\n8\nnine\n10\n")
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_completion_put_back_takes_its_other_edits_with_it() -> anyhow::Result<()> {
    let (repo, mut app) = on_ninth_changed().await?;
    let file = repo.path().join("a.txt");
    let review = stream_text(&app);
    let on_removed_row = lsp::Range::new(lsp::Position::new(5, 0), lsp::Position::new(5, 0));
    accept(
        &mut app,
        vec![lsp::TextEdit::new(on_removed_row, "ninety".into())],
    );

    test_key_sequence(
        &mut app,
        Some("<esc>"),
        Some(&|app| {
            assert_eq!(stream_text(app), review, "the edit is put back");
            assert_eq!(
                buffer_text(app, &file).as_deref(),
                Some("1\n2\n3\n4\n5\n6\n7\n8\nnine\n10\n")
            );
        }),
        false,
    )
    .await
}

fn selections(app: &Application) -> usize {
    let (view, doc) = current_ref!(app.editor);
    doc.selection(view.id).len()
}

#[tokio::test(flavor = "multi_thread")]
async fn u_and_shift_u_in_the_review_walk_its_edits_across_files() -> anyhow::Result<()> {
    let repo = three_hunks();
    let (a, b) = (repo.path().join("a.txt"), repo.path().join("b.txt"));
    let mut app = app_on(a.clone())?;
    start_review(&mut app).await?;
    let review = stream_text(&app);
    let source = "1\ntwo\n3\n4\n5\n6\n7\n8\nnine\n10\n";

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("%s^(two|B)$<ret>cX<esc>/^nine<ret>iY<esc>2u"),
                Some(&|app| {
                    assert_eq!(buffer_text(app, &a).as_deref(), Some(source));
                    assert_eq!(
                        buffer_text(app, &b).as_deref(),
                        Some("B\n"),
                        "one command's edits to two files are one step"
                    );
                    assert_eq!(stream_text(app), review);
                    assert_eq!(
                        (cursor(app), selections(app)),
                        ((3, 0), 2),
                        "a cursor where each file's edit began"
                    );
                }),
            ),
            (
                Some("U"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &a).as_deref(),
                        Some("1\nX\n3\n4\n5\n6\n7\n8\nnine\n10\n"),
                        "the oldest undone step first"
                    );
                    assert_eq!(buffer_text(app, &b).as_deref(), Some("X\n"));
                }),
            ),
            (
                Some("UU"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &a).as_deref(),
                        Some("1\nX\n3\n4\n5\n6\n7\n8\nYnine\n10\n")
                    );
                    assert_eq!(status(app), "Already at newest change");
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn u_in_the_review_stops_at_a_file_that_moved_on() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    let source = "1\n2\n3\n4\n5\n6\nseven\n8\n9\n10\n";
    let name = shown(file.clone());

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/^seven<ret>ix<esc><ret>Ay<esc>:review<ret>u"),
                Some(&|app| {
                    assert!(in_stream(app));
                    assert_eq!(
                        status(app),
                        format!("{name} changed after this edit, so nothing was undone")
                    );
                    assert_eq!(
                        buffer_text(app, &file).as_deref(),
                        Some("1\n2\n3\n4\n5\n6\nxseveny\n8\n9\n10\n")
                    );
                }),
            ),
            (
                Some("<ret>u:review<ret>u"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &file).as_deref(),
                        Some(source),
                        "the file is back where the review left it"
                    );
                }),
            ),
            (
                Some("<ret>Az<esc>u:review<ret>U"),
                Some(&|app| {
                    assert_eq!(
                        status(app),
                        format!("{name} changed after the undo, so nothing was redone")
                    );
                    assert_eq!(
                        buffer_text(app, &file).as_deref(),
                        Some(source),
                        "a redo would take the file's newer branch"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn u_in_the_review_undoes_a_restore_in_every_file() -> anyhow::Result<()> {
    let repo = three_hunks();
    let (a, b) = (repo.path().join("a.txt"), repo.path().join("b.txt"));
    let mut app = app_on(a.clone())?;
    start_review(&mut app).await?;
    let review = stream_text(&app);

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("%:review-restore<ret>"),
                Some(&|app| {
                    assert_eq!(status(app), "Restored 3 changes");
                    assert_eq!(buffer_text(app, &a).as_deref(), Some(TEN));
                }),
            ),
            (
                Some("u"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &a).as_deref(),
                        Some("1\ntwo\n3\n4\n5\n6\n7\n8\nnine\n10\n")
                    );
                    assert_eq!(buffer_text(app, &b).as_deref(), Some("B\n"));
                    assert_eq!(stream_text(app), review);
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_staged_review_refuses_undo_and_lsp_keys() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    git(repo.path(), &["add", "a.txt"]);
    run_until(&mut app, "/^seven<ret>ix<esc>:review staged<ret>", |app| {
        status(app) == "Reviewing staged changes"
    })
    .await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("u"),
                Some(&|app| {
                    assert_eq!(
                        status(app),
                        "A staged review is read-only. ret opens the file."
                    );
                    assert_eq!(
                        buffer_text(app, &file).as_deref(),
                        Some("1\n2\n3\n4\n5\n6\nxseven\n8\n9\n10\n")
                    );
                }),
            ),
            (
                Some("gd"),
                Some(&|app| {
                    assert_eq!(
                        status(app),
                        "A staged review shows the index, not the files. ret opens the file."
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

/// A diagnostic as a server reports it: its first line and column, its last
/// line and column, and its message.
type Reported<'a> = ((u32, u32), (u32, u32), &'a str);

/// Sets `path`'s report as a server would publish it: in the editor's map, and
/// on the file's buffer when it's open.
fn publish(app: &mut Application, path: &Path, report: &[Reported]) {
    use helix_core::diagnostic::{DiagnosticProvider, LanguageServerId};
    use helix_lsp::{lsp, OffsetEncoding};

    let provider = DiagnosticProvider::Lsp {
        server_id: LanguageServerId::default(),
        identifier: None,
    };
    let report: Vec<_> = report
        .iter()
        .map(
            |&((line, column), (end_line, end_column), message)| lsp::Diagnostic {
                range: lsp::Range::new(
                    lsp::Position::new(line, column),
                    lsp::Position::new(end_line, end_column),
                ),
                severity: Some(lsp::DiagnosticSeverity::ERROR),
                message: message.to_string(),
                ..Default::default()
            },
        )
        .collect();
    if let Some(doc) = app.editor.document_by_path_mut(path) {
        let diagnostics: Vec<_> = report
            .iter()
            .filter_map(|diagnostic| {
                helix_view::Document::lsp_diagnostic_to_diagnostic(
                    doc.text(),
                    None,
                    diagnostic,
                    provider.clone(),
                    OffsetEncoding::Utf16,
                )
            })
            .collect();
        doc.replace_diagnostics(diagnostics, &[], Some(&provider));
    }
    let uri = helix_core::Uri::from(path);
    match report.is_empty() {
        true => app.editor.diagnostics.remove(&uri),
        false => app.editor.diagnostics.insert(
            uri,
            report
                .into_iter()
                .map(|diagnostic| (diagnostic, provider.clone()))
                .collect(),
        ),
    };
}

/// Each of the review's diagnostics, and the text it covers.
fn placed(app: &Application) -> Vec<(String, String)> {
    let doc = app.editor.document(stream(app).doc).unwrap();
    doc.diagnostics()
        .iter()
        .map(|diagnostic| {
            let range = diagnostic.range.start..diagnostic.range.end;
            (
                diagnostic.message.clone(),
                doc.text().slice(range).to_string(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn files_diagnostics_land_on_their_rows_open_or_not() -> anyhow::Result<()> {
    let repo = repo(
        &[("a.txt", TEN), ("b.txt", "b\n")],
        &[
            ("a.txt", Some("1\n2\n3\n4\n5\n6\nseven\n8\n9\n10\n")),
            ("b.txt", Some("B\n")),
        ],
    );
    let (a, b) = (repo.path().join("a.txt"), repo.path().join("b.txt"));
    let mut app = app_on(a.clone())?;
    start_review(&mut app).await?;
    let both = vec![
        ("seven".to_string(), "even\n8".to_string()),
        ("bee".to_string(), "B".to_string()),
    ];

    publish(
        &mut app,
        &a,
        &[((1, 0), (1, 1), "hidden"), ((6, 1), (7, 1), "seven")],
    );
    publish(&mut app, &b, &[((0, 0), (0, 1), "bee")]);
    run_until(&mut app, "<esc>", |app| !placed(app).is_empty()).await?;
    assert!(app.editor.document_by_path(&b).is_none());
    assert_eq!(
        placed(&app),
        both,
        "none on the hidden line, and one across two rows"
    );

    run_until(&mut app, "/^seven<ret><ret>IX<esc>:review<ret>", |app| {
        in_stream(app) && stream_text(app).contains("Xseven")
    })
    .await?;
    assert_eq!(placed(&app), both, "they follow an edit made in the file");

    publish(&mut app, &b, &[]);
    run_until(&mut app, "<esc>", |app| placed(app).len() == 1).await?;
    assert_eq!(placed(&app), both[..1], "a report taken back");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn lsp_keys_in_the_review_ask_from_the_rows_file() -> anyhow::Result<()> {
    let repo = three_hunks();
    let (a, b) = (repo.path().join("a.txt"), repo.path().join("b.txt"));
    let mut app = app_on(a.clone())?;
    start_review(&mut app).await?;
    let review = stream_text(&app);

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/ine$<ret><space>a"),
                Some(&|app| {
                    assert!(in_stream(app), "the view shows the review again");
                    assert_eq!(selected(app), "ine");
                    let view = view!(app.editor).id;
                    let file = app.editor.document_by_path(&a).unwrap();
                    assert_eq!(
                        file.selection(view).primary(),
                        helix_core::Range::new(19, 22),
                        "the selection, at its place in the file"
                    );
                    assert_eq!(
                        status(app),
                        "No configured language server supports code actions"
                    );
                }),
            ),
            (
                Some("/^B$<ret>gd"),
                Some(&|app| {
                    assert!(in_stream(app));
                    let file = app.editor.document_by_path(&b).expect("loaded to ask from");
                    assert!(
                        app.editor
                            .tree
                            .views()
                            .all(|(view, _)| view.doc != file.id()),
                        "in the background"
                    );
                    assert!(!file.listed, "lent, not opened");
                    assert_eq!(status(app), "No definition found.");
                    assert_eq!(stream_text(app), review);
                }),
            ),
        ],
        false,
    )
    .await
}

/// A review of `a.fake`, changed from `one` to `one one`, with a fake
/// language server that renames both words to `two`. `rename` is added to
/// how it answers `textDocument/rename`.
async fn renaming(rename: serde_json::Value) -> anyhow::Result<(TempDir, PathBuf, Application)> {
    let repo = repo(&[("a.fake", "one\n")], &[("a.fake", Some("one one\n"))]);
    let file = repo.path().join("a.fake");
    let uri = lsp::Url::from_file_path(helix_stdx::path::canonicalize(&file)).unwrap();
    let word = |start: u32| {
        serde_json::json!({
            "range": {
                "start": { "line": 0, "character": start },
                "end": { "line": 0, "character": start + 3 },
            },
            "newText": "two",
        })
    };
    let mut rename = rename;
    rename["result"] = serde_json::json!({ "changes": { uri.as_str(): [word(0), word(4)] } });
    let mut app = builder()
        .with_file(file.clone(), None)
        .with_fake_lsp(serde_json::json!({
            "capabilities": { "renameProvider": true, "textDocumentSync": 2 },
            "answers": { "textDocument/rename": rename },
        }))
        .build()?;
    wait_for_language_servers(&mut app).await;
    start_review(&mut app).await?;
    Ok((repo, file, app))
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_in_the_review_applies_when_the_server_asks_the_editor_first() -> anyhow::Result<()>
{
    let (_repo, file, mut app) = renaming(serde_json::json!({ "ask": {
        "method": "workspace/configuration",
        "params": { "items": [{ "section": "fake" }] },
    }}))
    .await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/^one one<ret><space>r<ret>"),
                Some(&|app| {
                    assert_eq!(status(app), "");
                    assert_eq!(buffer_text(app, &file).as_deref(), Some("two two\n"));
                }),
            ),
            (
                Some("u"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &file).as_deref(),
                        Some("one one\n"),
                        "the rename is one step of the review's undo"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_in_the_review_is_dropped_when_the_file_changes_first() -> anyhow::Result<()> {
    let (_repo, file, mut app) =
        renaming(serde_json::json!({ "after": "textDocument/didChange" })).await?;

    test_key_sequences(
        &mut app,
        vec![
            (Some("/^one one<ret><space>r<ret>"), None),
            (
                Some("ix<esc>"),
                Some(&|app| {
                    assert_eq!(buffer_text(app, &file).as_deref(), Some("xone one\n"));
                    let name = app.editor.document_by_path(&file).unwrap().display_name();
                    assert_eq!(
                        status(app),
                        format!("{name} changed, so nothing was renamed")
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn signature_help_in_the_review_asks_from_the_rows_file() -> anyhow::Result<()> {
    use helix_core::hashmap;
    use helix_term::keymap;

    let repo = three_hunks();
    let b = repo.path().join("b.txt");
    let mut config = test_config();
    config.keys = hashmap! {
        Mode::Insert => keymap!({ "Insert mode"
            "F2" => signature_help,
        }),
    };
    let mut app = builder()
        .with_config(config)
        .with_file(repo.path().join("a.txt"), None)
        .build()?;
    start_review(&mut app).await?;

    // WHY: a source that moves the file's selection asks signature help again,
    // and the loop would never go idle.
    let keys = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        test_key_sequences(
            &mut app,
            vec![
                (
                    Some("/^b$<ret>i<F2>"),
                    Some(&|app| {
                        assert_eq!(
                            status(app),
                            "The cursor isn't on an added or unchanged line"
                        );
                        assert!(app.editor.document_by_path(&b).is_none());
                    }),
                ),
                (
                    Some("<esc>ji<F2>"),
                    Some(&|app| {
                        assert!(in_stream(app), "the view shows the review again");
                        let file = app.editor.document_by_path(&b).expect("loaded to ask from");
                        assert!(
                            app.editor
                                .tree
                                .views()
                                .all(|(view, _)| view.doc != file.id()),
                            "in the background"
                        );
                        assert_eq!(
                            status(app),
                            "No configured language server supports signature-help"
                        );
                    }),
                ),
            ],
            false,
        ),
    )
    .await;
    keys.map_err(|_| anyhow::anyhow!("signature help kept asking"))?
}

#[tokio::test(flavor = "multi_thread")]
async fn lsp_keys_in_the_review_need_a_line_the_file_has() -> anyhow::Result<()> {
    let repo = three_hunks();
    let b = repo.path().join("b.txt");
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;
    std::fs::write(&b, "Bee\n")?;
    let changed = format!(
        "{} changed on disk, so the review reads it again",
        shown(b.clone())
    );

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("ggjgd"),
                Some(&|app| {
                    assert_eq!(cursor(app), (1, 0), "on a line in both sides");
                    assert_eq!(
                        status(app),
                        "No definition found.",
                        "a context row is a line of its file"
                    );
                }),
            ),
            (
                Some("gggd"),
                Some(&|app| {
                    assert_eq!(
                        status(app),
                        "The cursor isn't on an added or unchanged line"
                    );
                }),
            ),
            (
                Some("/^b$<ret>gd"),
                Some(&|app| {
                    assert_eq!(selected(app), "b", "a removed row");
                    assert_eq!(
                        status(app),
                        "The cursor isn't on an added or unchanged line"
                    );
                    assert!(app.editor.document_by_path(&b).is_none());
                }),
            ),
            (
                Some("<space>r"),
                Some(&|app| {
                    assert_eq!(
                        status(app),
                        "The cursor isn't on an added or unchanged line",
                        "rename too"
                    );
                }),
            ),
            (
                Some("j<space>k"),
                Some(&|app| {
                    assert_eq!(status(app), changed);
                    assert!(
                        stream_text(app).ends_with("b\nBee\n"),
                        "the review follows the file's buffer"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn w_in_the_review_writes_the_files_it_shows_with_unsaved_changes() -> anyhow::Result<()> {
    let repo = repo(
        &[("a.txt", TEN), ("b.txt", "b\n"), ("c.txt", "c\n")],
        &[
            ("a.txt", Some("1\ntwo\n3\n4\n5\n6\n7\n8\nnine\n10\n")),
            ("b.txt", Some("B\n")),
        ],
    );
    let path = |name| repo.path().join(name);
    let (a, b, c, elsewhere) = (path("a.txt"), path("b.txt"), path("c.txt"), path("x.txt"));
    let mut app = app_on(c.clone())?;
    run_until(&mut app, "ic<esc>:review<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;

    let keys = format!(
        "/^two<ret>Ax<esc>/^B<ret><ret>Ay<esc>:review<ret>:w {}<ret>",
        elsewhere.display()
    );
    let refused = "'write': The review writes each file to its own path";
    run_until(&mut app, &keys, |app| status(app) == refused).await?;
    assert!(!elsewhere.exists());
    assert_eq!(read(&a), "1\ntwo\n3\n4\n5\n6\n7\n8\nnine\n10\n");

    run_until(&mut app, ":w<ret>", |app| {
        !app.editor.document_by_path(&a).unwrap().is_modified()
            && !app.editor.document_by_path(&b).unwrap().is_modified()
    })
    .await?;
    assert_eq!(read(&a), "1\ntwox\n3\n4\n5\n6\n7\n8\nnine\n10\n");
    assert_eq!(read(&b), "By\n", "edited in its own view, and shown");
    assert!(
        app.editor.document_by_path(&c).unwrap().is_modified(),
        "the review doesn't show c.txt, whose only change isn't saved"
    );
    assert_eq!(read(&c), "c\n");
    assert!(in_stream(&app));
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn u_after_w_in_the_review_takes_out_the_line_ending_it_added() -> anyhow::Result<()> {
    let repo = repo(&[("f.txt", "a\nb\nc")], &[("f.txt", Some("A\nb\nc"))]);
    let file = repo.path().join("f.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    run_until(&mut app, "/^A<ret>Az<esc>:w<ret>", |app| {
        !app.editor.document_by_path(&file).unwrap().is_modified()
    })
    .await?;
    assert_eq!(read(&file), "Az\nb\nc\n");

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("u"),
                Some(&|app| {
                    assert_eq!(buffer_text(app, &file).as_deref(), Some("Az\nb\nc"));
                }),
            ),
            (
                Some("u"),
                Some(&|app| {
                    assert_eq!(buffer_text(app, &file).as_deref(), Some("A\nb\nc"));
                }),
            ),
        ],
        false,
    )
    .await
}

// WHY: the formatter is `tr`.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn u_after_w_in_the_review_undoes_the_format_first() -> anyhow::Result<()> {
    let repo = repo(&[("f.upper", "a\nb\n")], &[("f.upper", Some("a\nB\n"))]);
    let file = repo.path().join("f.upper");
    let loader = test_syntax_loader(Some(
        r#"
        [[language]]
        name = "upper"
        scope = "text.upper"
        file-types = ["upper"]
        auto-format = true
        formatter = { command = "tr", args = ["a-z", "A-Z"] }
        "#
        .to_string(),
    ));
    let mut app = builder()
        .with_file(file.clone(), None)
        .with_lang_loader(loader)
        .build()?;
    start_review(&mut app).await?;
    run_until(&mut app, "/^B<ret>Ax<esc>:w<ret>", |_| {
        read(&file) == "A\nBX\n"
    })
    .await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("u"),
                Some(&|app| {
                    assert_eq!(buffer_text(app, &file).as_deref(), Some("a\nBx\n"));
                }),
            ),
            (
                Some("u"),
                Some(&|app| {
                    assert_eq!(buffer_text(app, &file).as_deref(), Some("a\nB\n"));
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn ret_opens_the_file_in_the_code_tab_and_review_comes_back() -> anyhow::Result<()> {
    let repo = repo(
        &[("a.txt", TEN)],
        &[("a.txt", Some("1\n2\n3\n4\n5\n6\n7\nnew\n8\n9\nTEN\n"))],
    );
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    let in_file = |app: &Application| doc!(app.editor).path() == Some(&file);
    let code_tab_doc = |app: &Application| {
        let view = app.editor.tree.tab_focus(Tab::CODE).unwrap();
        app.editor.tree.get(view).doc
    };

    test_key_sequences(
        &mut app,
        vec![
            (
                None,
                Some(&|app| {
                    assert_eq!(app.editor.tree.tab(), REVIEW_TAB);
                    assert!(in_stream(app));
                    assert_eq!(
                        app.editor.document(code_tab_doc(app)).unwrap().path(),
                        Some(file.as_path()),
                        "the code tab keeps its view on the file"
                    );
                }),
            ),
            (
                Some("/new<ret><ret>"),
                Some(&|app| {
                    assert_eq!(app.editor.tree.tab(), Tab::CODE);
                    assert!(in_file(app));
                    assert_eq!(
                        cursor(app),
                        (7, 2),
                        "an added row opens its line, at the column"
                    );
                    assert_eq!(view!(app.editor).gutters.line_numbers.min_width, 3);
                }),
            ),
            (
                Some(":review<ret>"),
                Some(&|app| {
                    assert_eq!(app.editor.tree.tab(), REVIEW_TAB);
                    assert!(in_stream(app));
                    assert_eq!(
                        Some(cursor(app).0),
                        stream_text(app).lines().position(|row| row == "new"),
                        "the cursor is on the row it left"
                    );
                    assert_eq!(
                        view!(app.editor).gutters.line_numbers.min_width,
                        stream(app).gutter_width()
                    );
                }),
            ),
            (
                Some("/^10<ret><ret>"),
                Some(&|app| {
                    assert!(in_file(app));
                    assert_eq!(
                        cursor(app),
                        (10, 0),
                        "a removed row opens the line below it"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

/// `a.txt` with its seventh line changed, as the review shows it. Row 1 is the
/// gap, row 6 `seven`.
fn seventh_changed() -> TempDir {
    repo(
        &[("a.txt", TEN)],
        &[("a.txt", Some("1\n2\n3\n4\n5\n6\nseven\n8\n9\n10\n"))],
    )
}

fn review_of(file: &Path, rows: &str) -> String {
    format!("{}  modified\n{rows}", shown(file.to_path_buf()))
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_in_the_file_shows_when_you_come_back() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/seven<ret><ret>Ix<esc>:review<ret>"),
                Some(&|app| {
                    assert!(in_stream(app));
                    assert_eq!(
                        stream_text(app),
                        review_of(&file, "⋯ 3 unchanged lines\n4\n5\n6\n7\nxseven\n8\n9\n10\n")
                    );
                    assert_eq!(cursor(app).0, 6, "the cursor stays on the edited line");
                }),
            ),
            (
                Some("/^5$<ret><ret>Ix<esc>:review<ret>"),
                Some(&|app| {
                    assert_eq!(
                        stream_text(app),
                        review_of(
                            &file,
                            "⋯ 1 unchanged line\n2\n3\n4\n5\nx5\n6\n7\nxseven\n8\n9\n10\n"
                        ),
                        "an edited context line gets its old version above it"
                    );
                    assert_eq!(cursor(app).0, 6, "the cursor stays on the edited line");
                }),
            ),
            (
                Some("/xseven<ret><ret>xc7<esc>/^x5<ret>xc5<esc>:review<ret>"),
                Some(&|app| {
                    assert_eq!(
                        stream_text(app),
                        review_of(&file, "").replace("modified\n", "modified, no text changes\n"),
                        "lines put back as they were in HEAD lose their rows"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn ret_on_a_gap_shows_its_lines_and_they_stay_shown() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    let opened = |seventh: &str| {
        review_of(
            &file,
            &format!("1\n2\n3\n4\n5\n6\n7\n{seventh}\n8\n9\n10\n"),
        )
    };

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/unchanged<ret><ret>"),
                Some(&|app| {
                    assert!(in_stream(app));
                    assert_eq!(stream_text(app), opened("seven"));
                    assert_eq!(
                        cursor(app),
                        (1, 0),
                        "the cursor lands on the first line shown"
                    );
                    let (view, doc) = current_ref!(app.editor);
                    assert_eq!(
                        doc.selection(view.id)
                            .primary()
                            .line_range(doc.text().slice(..)),
                        (1, 1),
                        "the search's selection doesn't stretch over the lines shown"
                    );
                }),
            ),
            (
                Some("/seven<ret><ret>Ix<esc>:review<ret>"),
                Some(&|app| assert_eq!(stream_text(app), opened("xseven"))),
            ),
        ],
        false,
    )
    .await
}

/// The doc the review tab's focused view shows.
fn review_tab_doc(app: &Application) -> helix_view::DocumentId {
    let view = app.editor.tree.tab_focus(REVIEW_TAB).unwrap();
    app.editor.tree.get(view).doc
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_opened_in_the_reviews_view_lands_in_the_code_tab() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let (file, other) = (repo.path().join("a.txt"), repo.path().join("other.txt"));
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    std::fs::write(&other, "other\n")?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some(&format!(":edit {}<ret>", other.display())),
                Some(&|app| {
                    assert_eq!(app.editor.tree.tab(), Tab::CODE);
                    assert!(doc!(app.editor).path() == Some(&other));
                    assert_eq!(review_tab_doc(app), stream(app).doc);
                }),
            ),
            (
                Some("<C-o>"),
                Some(&|app| {
                    assert!(
                        doc!(app.editor).path() == Some(&file),
                        "a jump back to where the code tab was"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_split_opened_on_a_file_in_the_review_tab_stays_there_until_the_review_closes(
) -> anyhow::Result<()> {
    let repo = seventh_changed();
    let (file, other) = (repo.path().join("a.txt"), repo.path().join("other.txt"));
    // WHY: without the file list, a view of its own that the test's count of
    // views and its `C-w w` would have to step around.
    let mut app = app_with_review(file.clone(), "sidebar = false")?;
    start_review(&mut app).await?;
    std::fs::write(&other, "other\n")?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some(&format!(":vsplit {}<ret>", other.display())),
                Some(&|app| {
                    assert_eq!(app.editor.tree.tab(), REVIEW_TAB);
                    assert!(doc!(app.editor).path() == Some(&other));
                    assert_eq!(app.editor.tree.traverse().count(), 2);
                }),
            ),
            (
                Some("<C-w>w:buffer-close<ret>"),
                Some(&|app| {
                    assert!(app.editor.features.review().stream().is_none());
                    assert_eq!(app.editor.tree.tabs().collect::<Vec<_>>(), [Tab::CODE]);
                    assert!(doc!(app.editor).path() == Some(&file));
                    assert!(
                        app.editor.document_by_path(&other).is_some(),
                        "only the split's view closes"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn review_switches_to_the_open_review() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let mut app = app_on(repo.path().join("a.txt"))?;
    run_until(&mut app, ":review unstaged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;

    test_key_sequence(
        &mut app,
        Some("jjj<ret>:review<ret>"),
        Some(&|app| {
            assert!(in_stream(app));
            assert_eq!(cursor(app), (3, 0));
            assert_eq!(status(app), "Reviewing unstaged changes");
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn reload_in_the_review_reads_the_changes_again_and_keeps_the_place() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let mut app = app_on(repo.path().join("b.txt"))?;
    start_review(&mut app).await?;
    run_until(&mut app, "j<ret>", |app| !stream_text(app).contains('⋯')).await?;
    std::fs::write(
        repo.path().join("a.txt"),
        "1\n2\n3\n4\n5\n6\nseven\n8\n9\nten\n",
    )?;
    std::fs::write(repo.path().join("new.txt"), "fresh\n")?;
    run_until(&mut app, ":reload<ret>", |app| {
        stream_text(app).contains("fresh")
    })
    .await?;

    test_key_sequence(
        &mut app,
        None,
        Some(&|app| {
            assert!(in_stream(app));
            assert_eq!(
                stream_text(app),
                format!(
                    "{}  modified\n1\n2\n3\n4\n5\n6\n7\nseven\n8\n9\n10\nten\n\
                     {}  new file\nfresh\n",
                    shown(repo.path().join("a.txt")),
                    shown(repo.path().join("new.txt")),
                ),
                "the opened gap stays open"
            );
            assert_eq!(cursor(app), (1, 0));
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn reload_all_reads_the_review_again_from_the_code_tab() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let a = repo.path().join("a.txt");
    let mut app = app_on(a.clone())?;
    start_review(&mut app).await?;
    run_until(&mut app, ":tab code<ret>", |app| {
        app.editor.tree.tab() == Tab::CODE
    })
    .await?;
    std::fs::write(&a, "1\n2\n3\n4\n5\n6\nSEVEN\n8\n9\n10\n")?;
    std::fs::write(repo.path().join("new.txt"), "fresh\n")?;
    run_until(&mut app, ":reload-all<ret>", |app| {
        stream_text(app).contains("fresh")
    })
    .await?;

    assert_eq!(app.editor.tree.tab(), Tab::CODE);
    assert_eq!(doc!(app.editor).path(), Some(a.as_path()));
    assert!(
        stream_text(&app).contains("\nSEVEN\n"),
        "the review shows the reloaded buffer"
    );
    Ok(())
}

/// Two hunks in `a.txt`, one in `b.txt`. Hunks are rows 2–3, 10–11, and 14–15,
/// headers rows 0 and 13.
fn three_hunks() -> TempDir {
    repo(
        &[("a.txt", TEN), ("b.txt", "b\n")],
        &[
            ("a.txt", Some("1\ntwo\n3\n4\n5\n6\n7\n8\nnine\n10\n")),
            ("b.txt", Some("B\n")),
        ],
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_over_unsaved_files_leaves_you_in_the_review() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    let refusal = |command| {
        format!(
            "'{command}': 1 unsaved buffer remaining: [{:?}]",
            shown(file.clone())
        )
    };
    let in_review = |app: &Application| {
        assert_eq!(app.editor.tree.tab(), REVIEW_TAB);
        assert!(in_stream(app));
    };

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("/^seven<ret>ix<esc>:q<ret>"),
                Some(&|app| {
                    assert_eq!(status(app), refusal("quit"));
                    in_review(app);
                }),
            ),
            (
                Some(":bca<ret>"),
                Some(&|app| {
                    assert_eq!(status(app), refusal("buffer-close-all"));
                    in_review(app);
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_review_goes_by_its_name() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;

    test_key_sequence(
        &mut app,
        Some(":echo %{buffer_name}<ret>"),
        Some(&|app| {
            assert_eq!(status(app), "[review]");
            let buffer = app.terminal_buffer();
            let y = buffer.area.bottom() - 2;
            let statusline: String = (0..buffer.area.width)
                .map(|x| buffer.get(x, y).unwrap().symbol.to_string())
                .collect();
            assert!(statusline.contains(" [review] "), "{statusline}");
        }),
        false,
    )
    .await
}

/// Which of the diff theme's backgrounds the screen shows.
fn diff_backgrounds(app: &Application) -> Vec<Color> {
    let cells = app.terminal_buffer().content();
    [Color::Green, Color::Red, Color::Blue]
        .into_iter()
        .filter(|color| cells.iter().any(|cell| cell.bg == *color))
        .collect()
}

/// The diff backgrounds the review draws with `review` as its `[review]`.
async fn backgrounds_with(review: &str) -> anyhow::Result<Vec<Color>> {
    let repo = repo(&[("a.txt", "one two\n")], &[("a.txt", Some("one three\n"))]);
    let mut app = app_with_review(repo.path().join("a.txt"), review)?;
    app.editor.set_theme(toml::from_str(
        r#"
        "ui.selection" = { bg = "yellow" }
        "diff.plus.view" = { bg = "green" }
        "diff.minus.view" = { bg = "red" }
        "diff.delta.view.text" = { bg = "blue" }
        "#,
    )?)?;
    start_review(&mut app).await?;
    test_key_sequences(&mut app, vec![(None, None)], false).await?;
    Ok(diff_backgrounds(&app))
}

#[test]
fn review_backgrounds_follow_their_keys() -> anyhow::Result<()> {
    let (added, removed, words) = (Color::Green, Color::Red, Color::Blue);
    let cases: [(&str, &[Color]); 4] = [
        ("", &[added, removed, words]),
        ("row-background = false", &[words]),
        ("row-background = false\nword-background = false", &[]),
        ("word-background = false", &[added, removed]),
    ];
    for (review, expected) in cases {
        // WHY: an `Application` registers its event hooks for the tokio
        // runtime it runs in, so each case needs a runtime of its own.
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let backgrounds = runtime.block_on(backgrounds_with(review))?;
        assert_eq!(backgrounds, expected, "[review] {review}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn buffer_commands_pass_over_the_review() -> anyhow::Result<()> {
    let repo = three_hunks();
    let (a, b) = (repo.path().join("a.txt"), repo.path().join("b.txt"));
    let mut app = app_on(a.clone())?;
    start_review(&mut app).await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some(&format!(":tab code<ret>:open {}<ret>:bn<ret>", b.display())),
                Some(&|app| assert!(doc!(app.editor).path() == Some(&a))),
            ),
            (
                Some(":bn<ret>"),
                Some(&|app| {
                    assert!(
                        doc!(app.editor).path() == Some(&b),
                        "from a.txt, past the review"
                    );
                }),
            ),
            (
                Some(":buffer-close-all<ret>"),
                Some(&|app| {
                    assert!(app.editor.document_by_path(&a).is_none());
                    assert!(app.editor.document_by_path(&b).is_none());
                    assert!(app.editor.document(stream(app).doc).is_some());
                    assert!(app.editor.tree.tab_focus(REVIEW_TAB).is_some());
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn buffer_motions_in_the_review_step_through_its_files() -> anyhow::Result<()> {
    let repo = three_hunks();
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;
    let at = |app: &Application, row| {
        assert!(in_stream(app), "still in the review");
        assert_eq!(cursor(app), (row, 0));
    };

    test_key_sequences(
        &mut app,
        vec![
            (Some("gggn"), Some(&|app| at(app, 13))),
            (Some(":bn<ret>"), Some(&|app| at(app, 13))),
            (Some("jgp"), Some(&|app| at(app, 13))),
            (Some(":bp<ret>"), Some(&|app| at(app, 0))),
            (Some("gp"), Some(&|app| at(app, 0))),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn hunk_motions_cross_files() -> anyhow::Result<()> {
    let repo = three_hunks();
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("]g"),
                Some(&|app| assert_eq!(selected(app), "2\ntwo\n")),
            ),
            (
                Some("]g"),
                Some(&|app| assert_eq!(selected(app), "9\nnine\n")),
            ),
            (
                Some("[g"),
                Some(&|app| assert_eq!(selected(app), "2\ntwo\n", "the hunk above the cursor")),
            ),
            (
                Some("2]g"),
                Some(&|app| assert_eq!(selected(app), "b\nB\n", "into the next file")),
            ),
            (
                Some("[G"),
                Some(&|app| assert_eq!(selected(app), "2\ntwo\n")),
            ),
            (Some("]G"), Some(&|app| assert_eq!(selected(app), "b\nB\n"))),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_key_for_goto_next_change_moves_by_review_hunk() -> anyhow::Result<()> {
    use helix_core::hashmap;
    use helix_term::keymap;

    let repo = three_hunks();
    let mut config = test_config();
    config.keys = hashmap! {
        Mode::Normal => keymap!({ "Normal mode"
            "C-n" => goto_next_change,
        }),
    };
    let mut app = builder()
        .with_config(config)
        .with_file(repo.path().join("a.txt"), None)
        .build()?;
    start_review(&mut app).await?;

    test_key_sequence(
        &mut app,
        Some("<C-n><C-n>"),
        Some(&|app| assert_eq!(selected(app), "9\nnine\n")),
        false,
    )
    .await
}

/// `a.txt` with line 2 changed and staged, then line 9 changed and not.
fn staged_and_unstaged() -> TempDir {
    let repo = repo(
        &[("a.txt", TEN)],
        &[("a.txt", Some("1\ntwo\n3\n4\n5\n6\n7\n8\n9\n10\n"))],
    );
    git(repo.path(), &["add", "a.txt"]);
    std::fs::write(
        repo.path().join("a.txt"),
        "1\ntwo\n3\n4\n5\n6\n7\n8\nnine\n10\n",
    )
    .unwrap();
    repo
}

#[tokio::test(flavor = "multi_thread")]
async fn review_scopes_diff_head_the_index_and_the_files() -> anyhow::Result<()> {
    let repo = staged_and_unstaged();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    let status_is = |message: &'static str| move |app: &Application| status(app) == message;

    run_until(
        &mut app,
        ":review unstaged<ret>",
        status_is("Reviewing unstaged changes"),
    )
    .await?;
    assert_eq!(
        stream_text(&app),
        review_of(&file, "⋯ 5 unchanged lines\n6\n7\n8\n9\nnine\n10\n"),
        "the index against the file"
    );
    run_until(
        &mut app,
        ":review staged<ret>",
        status_is("Reviewing staged changes"),
    )
    .await?;
    assert_eq!(
        stream_text(&app),
        review_of(&file, "1\n2\ntwo\n3\n4\n5\n⋯ 5 unchanged lines\n"),
        "HEAD against the index"
    );
    run_until(
        &mut app,
        ":review all<ret>",
        status_is("Reviewing all changes"),
    )
    .await?;
    assert_eq!(
        stream_text(&app),
        review_of(&file, "1\n2\ntwo\n3\n4\n5\n6\n7\n8\n9\nnine\n10\n"),
        "HEAD against the file"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_staged_review_takes_no_edits() -> anyhow::Result<()> {
    let repo = staged_and_unstaged();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    run_until(&mut app, ":review staged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;
    let before = stream_text(&app);

    test_key_sequence(
        &mut app,
        Some("/two<ret>ix"),
        Some(&|app| {
            assert_eq!(stream_text(app), before);
            assert_eq!(app.editor.mode, Mode::Normal);
            assert!(doc!(app.editor).readonly);
            assert_eq!(
                status(app),
                "A staged review is read-only. ret opens the file."
            );
            assert_eq!(
                buffer_text(app, &file).as_deref(),
                Some("1\ntwo\n3\n4\n5\n6\n7\n8\nnine\n10\n")
            );
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_staged_review_ignores_edits_to_the_file() -> anyhow::Result<()> {
    let repo = staged_and_unstaged();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    run_until(&mut app, ":review staged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;
    let before = stream_text(&app);

    test_key_sequence(
        &mut app,
        Some("/two<ret><ret>Ix<esc>:review<ret>"),
        Some(&|app| {
            assert!(in_stream(app));
            assert_eq!(stream_text(app), before);
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn review_names_the_scopes_it_knows() -> anyhow::Result<()> {
    let repo = staged_and_unstaged();
    test_key_sequence(
        &mut app_on(repo.path().join("a.txt"))?,
        Some(":review head<ret>"),
        Some(&|app| {
            assert_eq!(
                status(app),
                "'review': 'head' is not one of all, unstaged, or staged"
            );
        }),
        false,
    )
    .await
}

/// The index version of `name`, or `None` when the index doesn't have it.
fn index_text(repo: &TempDir, name: &str) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo.path())
        .args(["show", &format!(":{name}")])
        .env_remove("GIT_DIR")
        .env_remove("GIT_INDEX_FILE")
        .output()
        .unwrap();
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).unwrap())
}

/// `a.txt` with its first and last lines changed: two hunks.
fn ends_changed() -> TempDir {
    repo(
        &[("a.txt", "a1\na2\na3\n")],
        &[("a.txt", Some("A1\na2\nA3\n"))],
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn staging_takes_the_selected_hunk_out_of_an_unstaged_review() -> anyhow::Result<()> {
    let repo = ends_changed();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    run_until(&mut app, ":review unstaged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;
    run_until(&mut app, "]g:stage-hunk<ret>", |app| {
        status(app) == "Staged 1 change" && !stream_text(app).contains("a1")
    })
    .await?;
    assert_eq!(index_text(&repo, "a.txt").unwrap(), "A1\na2\na3\n");
    assert_eq!(stream_text(&app), review_of(&file, "A1\na2\na3\nA3\n"));

    test_key_sequence(
        &mut app,
        Some("gg:stage-hunk<ret>"),
        Some(&|app| {
            assert_eq!(
                status(app),
                "'stage-hunk': There are no unstaged changes under any selection"
            );
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn staging_lines_takes_only_the_changed_rows_under_the_selection() -> anyhow::Result<()> {
    let repo = repo(
        &[("a.txt", "a1\na2\na3\n")],
        &[("a.txt", Some("a1\nx\ny\na2\na3\n"))],
    );
    let mut app = app_on(repo.path().join("a.txt"))?;
    run_until(&mut app, ":review unstaged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;
    // WHY: the selection covers the header, `a1`, and `x`, of which only `x`
    // is a changed row.
    run_until(&mut app, "ggxxx:stage-line<ret>", |app| {
        status(app) == "Staged 1 line"
    })
    .await?;
    assert_eq!(index_text(&repo, "a.txt").unwrap(), "a1\nx\na2\na3\n");

    test_key_sequence(
        &mut app,
        Some("/^a2<ret>:stage-line<ret>"),
        Some(&|app| {
            assert_eq!(
                status(app),
                "'stage-line': There are no unstaged changes under any selection"
            );
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn staging_lines_in_an_all_review_reaches_the_index_past_a_staged_change(
) -> anyhow::Result<()> {
    let repo = staged_and_unstaged();
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;
    let index_is = |text: &'static str| {
        let repo = &repo;
        move |_: &Application| index_text(repo, "a.txt").unwrap() == text
    };

    run_until(
        &mut app,
        "/^nine<ret>:stage-line<ret>",
        index_is("1\ntwo\n3\n4\n5\n6\n7\n8\n9\nnine\n10\n"),
    )
    .await?;
    // WHY: the removed row is `HEAD`'s line 9, which is the index's line 9
    // only past the staged line 2.
    run_until(
        &mut app,
        "/^9<ret>:stage-line<ret>",
        index_is("1\ntwo\n3\n4\n5\n6\n7\n8\nnine\n10\n"),
    )
    .await?;

    test_key_sequence(
        &mut app,
        Some("/^two<ret>:stage-line<ret>"),
        Some(&|app| {
            assert_eq!(
                status(app),
                "'stage-line': There are no unstaged changes under any selection",
                "a row of a staged change has nothing to stage"
            );
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn unstaging_puts_back_the_head_text() -> anyhow::Result<()> {
    let repo = ends_changed();
    git(repo.path(), &["add", "a.txt"]);
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    run_until(&mut app, ":review staged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;
    let staged_first_line = review_of(&file, "a1\nA1\na2\na3\n");
    run_until(&mut app, "]G:unstage-hunk<ret>", |app| {
        stream_text(app) == staged_first_line
    })
    .await?;
    assert_eq!(status(&app), "Unstaged 1 change");
    assert_eq!(index_text(&repo, "a.txt").unwrap(), "A1\na2\na3\n");

    // WHY: wait for the read, or `[G` runs in the staged review.
    run_until(&mut app, ":review all<ret>", |app| {
        status(app) == "Reviewing all changes"
    })
    .await?;
    run_until(&mut app, "[G:unstage-hunk<ret>", |app| {
        status(app) == "Unstaged 1 change"
    })
    .await?;
    assert_eq!(
        index_text(&repo, "a.txt").unwrap(),
        "a1\na2\na3\n",
        "an `all` review unstages too"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn unstaging_lines_takes_only_the_selected_row_out_of_the_index() -> anyhow::Result<()> {
    let repo = repo(
        &[("a.txt", "a1\na2\na3\n")],
        &[("a.txt", Some("a1\nx\ny\na2\na3\n"))],
    );
    git(repo.path(), &["add", "a.txt"]);
    let mut app = app_on(repo.path().join("a.txt"))?;
    run_until(&mut app, ":review staged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;
    run_until(&mut app, "/^y<ret>:unstage-line<ret>", |app| {
        status(app) == "Unstaged 1 line"
    })
    .await?;
    assert_eq!(index_text(&repo, "a.txt").unwrap(), "a1\nx\na2\na3\n");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn unstaging_lines_in_an_all_review_leaves_the_unstaged_changes() -> anyhow::Result<()> {
    let repo = staged_and_unstaged();
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;
    let index_is = |text: &'static str| {
        let repo = &repo;
        move |_: &Application| index_text(repo, "a.txt").unwrap() == text
    };

    run_until(
        &mut app,
        "/^two<ret>:unstage-line<ret>",
        index_is("1\n3\n4\n5\n6\n7\n8\n9\n10\n"),
    )
    .await?;
    run_until(&mut app, "/^2<ret>:unstage-line<ret>", index_is(TEN)).await?;

    test_key_sequence(
        &mut app,
        Some("/^nine<ret>:unstage-line<ret>"),
        Some(&|app| {
            assert_eq!(
                status(app),
                "'unstage-line': There are no staged changes under any selection",
                "a row of an unstaged change has nothing to unstage"
            );
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn unstaging_lines_in_an_unstaged_review_finds_none() -> anyhow::Result<()> {
    let repo = staged_and_unstaged();
    let mut app = app_on(repo.path().join("a.txt"))?;
    run_until(&mut app, ":review unstaged<ret>", |app| {
        status(app) == "Reviewing unstaged changes"
    })
    .await?;
    test_key_sequence(
        &mut app,
        Some("%:unstage-line<ret>"),
        Some(&|app| {
            assert_eq!(
                status(app),
                "'unstage-line': There are no staged changes under any selection"
            );
        }),
        false,
    )
    .await?;
    assert_eq!(
        index_text(&repo, "a.txt").unwrap(),
        "1\ntwo\n3\n4\n5\n6\n7\n8\n9\n10\n"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn unstaging_every_line_of_a_new_file_takes_it_out_of_the_index() -> anyhow::Result<()> {
    let repo = repo(&[("a.txt", "a\n")], &[("new.txt", Some("n1\nn2\n"))]);
    git(repo.path(), &["add", "new.txt"]);
    let mut app = app_on(repo.path().join("a.txt"))?;
    run_until(&mut app, ":review staged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;
    run_until(&mut app, "%:unstage-line<ret>", |_| {
        index_text(&repo, "new.txt").is_none()
    })
    .await
}

// WHY: `HEAD` has a renamed file at its old path. Read at the new one, it
// would have no text, and unstaging a line would take the file out of the index.
#[tokio::test(flavor = "multi_thread")]
async fn unstaging_a_line_of_a_renamed_file_diffs_it_against_its_old_path() -> anyhow::Result<()> {
    let repo = repo(&[("a.txt", TEN)], &[]);
    git(repo.path(), &["mv", "a.txt", "b.txt"]);
    std::fs::write(
        repo.path().join("b.txt"),
        "1\ntwo\n3\n4\n5\n6\n7\n8\n9\n10\n",
    )?;
    git(repo.path(), &["add", "b.txt"]);
    let mut app = app_on(repo.path().join("b.txt"))?;
    run_until(&mut app, ":review staged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;
    run_until(&mut app, "/^two<ret>:unstage-line<ret>", |app| {
        status(app) == "Unstaged 1 line"
    })
    .await?;
    assert_eq!(
        index_text(&repo, "b.txt").as_deref(),
        Some("1\n3\n4\n5\n6\n7\n8\n9\n10\n")
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn staging_a_conflicted_file_says_why_it_is_refused() -> anyhow::Result<()> {
    let repo = repo(&[("a.txt", "base\n")], &[]);
    let file = repo.path().join("a.txt");
    git(repo.path(), &["switch", "--quiet", "--create", "other"]);
    std::fs::write(&file, "other\n")?;
    git(
        repo.path(),
        &["commit", "--quiet", "--all", "--message", "other"],
    );
    git(repo.path(), &["switch", "--quiet", "-"]);
    std::fs::write(&file, "main\n")?;
    git(
        repo.path(),
        &["commit", "--quiet", "--all", "--message", "main"],
    );
    // WHY: the merge stops on the conflict, so it fails.
    Command::new("git")
        .arg("-C")
        .arg(repo.path())
        .args(["merge", "--quiet", "other"])
        .env_remove("GIT_DIR")
        .output()?;
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;
    run_until(&mut app, "]g:stage-hunk<ret>", |app| {
        status(app).starts_with("'stage-hunk'")
    })
    .await?;
    assert_eq!(
        status(&app),
        format!("'stage-hunk': {}: it has unresolved conflicts", shown(file))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_file_can_be_staged_and_unstaged() -> anyhow::Result<()> {
    let repo = repo(&[("a.txt", "a1\n")], &[("c.txt", Some("c1\nc2\n"))]);
    let mut app = app_on(repo.path().join("a.txt"))?;
    run_until(&mut app, ":review unstaged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;
    run_until(&mut app, "]g:stage-hunk<ret>", |app| {
        status(app) == "There are no unstaged changes to review"
    })
    .await?;
    assert_eq!(index_text(&repo, "c.txt").unwrap(), "c1\nc2\n");
    assert!(app.editor.features.review().stream().is_none());

    run_until(&mut app, ":review staged<ret>", |app| {
        stream_text(app).contains("c1")
    })
    .await?;
    run_until(&mut app, "]g:unstage-hunk<ret>", |app| {
        status(app) == "There are no staged changes to review"
    })
    .await?;
    assert_eq!(index_text(&repo, "c.txt"), None);
    Ok(())
}

fn buffer_text(app: &Application, path: &Path) -> Option<String> {
    app.editor
        .document_by_path(path)
        .map(|doc| doc.text().to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn review_restore_puts_the_base_back_in_each_buffer() -> anyhow::Result<()> {
    let repo = three_hunks();
    let (a, b) = (repo.path().join("a.txt"), repo.path().join("b.txt"));
    let mut app = app_on(a.clone())?;
    start_review(&mut app).await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some("]G:review-restore<ret>"),
                Some(&|app| {
                    assert_eq!(status(app), "Restored 1 change");
                    assert_eq!(
                        buffer_text(app, &b).as_deref(),
                        Some("b\n"),
                        "a file that isn't open gets a buffer"
                    );
                    assert_eq!(
                        std::fs::read_to_string(&b).unwrap(),
                        "B\n",
                        "and isn't saved"
                    );
                    assert!(!stream_text(app).contains("B\n"), "the review follows it");
                }),
            ),
            (
                Some("gg]g]g:review-restore<ret>"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &a).as_deref(),
                        Some("1\ntwo\n3\n4\n5\n6\n7\n8\n9\n10\n"),
                        "only the selected hunk"
                    );
                    assert!(app.editor.document_by_path(&a).unwrap().is_modified());
                }),
            ),
            (
                Some("/^4<ret><ret>u"),
                Some(&|app| {
                    assert_eq!(
                        buffer_text(app, &a).as_deref(),
                        Some("1\ntwo\n3\n4\n5\n6\n7\n8\nnine\n10\n")
                    );
                    assert_eq!(
                        cursor(app),
                        (8, 0),
                        "u in the file goes to the restored hunk"
                    );
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn review_restore_leaves_the_index_to_unstage_hunk() -> anyhow::Result<()> {
    let repo = staged_and_unstaged();
    let mut app = app_on(repo.path().join("a.txt"))?;
    run_until(&mut app, ":review staged<ret>", |app| {
        app.editor.features.review().stream().is_some()
    })
    .await?;

    test_key_sequence(
        &mut app,
        Some("]g:review-restore<ret>"),
        Some(&|app| {
            assert_eq!(
                status(app),
                "'review-restore': A staged review shows the index, not a file. :unstage-hunk takes a hunk back out"
            );
        }),
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn review_context_sets_the_lines_around_each_hunk() -> anyhow::Result<()> {
    let repo = seventh_changed();
    let file = repo.path().join("a.txt");
    let mut app = app_on(file.clone())?;
    start_review(&mut app).await?;

    test_key_sequences(
        &mut app,
        vec![
            (
                Some(":review-context 1<ret>"),
                Some(&|app| {
                    assert_eq!(
                        stream_text(app),
                        review_of(
                            &file,
                            "⋯ 5 unchanged lines\n6\n7\nseven\n8\n⋯ 2 unchanged lines\n"
                        )
                    );
                }),
            ),
            (
                Some(":review-context<ret>"),
                Some(&|app| assert_eq!(status(app), "The review shows 1 line of context")),
            ),
            (
                Some(":review-context many<ret>"),
                Some(&|app| {
                    assert_eq!(
                        status(app),
                        "'review-context': 'many' is not a number of lines"
                    )
                }),
            ),
        ],
        false,
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn focus_file_puts_the_cursor_on_a_files_header() -> anyhow::Result<()> {
    let repo = three_hunks();
    let mut app = app_on(repo.path().join("a.txt"))?;
    start_review(&mut app).await?;

    assert!(helix_review::view::focus_file(
        &mut app.editor,
        &repo.path().join("b.txt")
    ));
    assert_eq!(cursor(&app), (13, 0));
    assert!(!helix_review::view::focus_file(
        &mut app.editor,
        &repo.path().join("c.txt")
    ));
    assert_eq!(
        cursor(&app),
        (13, 0),
        "a file the review lacks moves nothing"
    );
    Ok(())
}
