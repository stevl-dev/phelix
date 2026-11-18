//! `:review-log`: a picker of the commits `HEAD` reaches, which opens the one
//! picked in the review.

use helix_core::command_line::Args;
use helix_term::compositor::{self, Compositor};
use helix_term::feature::PickerTable;
use helix_term::job::Callback;
use helix_term::ui::overlay::overlaid;
use helix_term::ui::picker::AfterAction;
use helix_term::ui::{Picker, PickerColumn, PromptEvent};
use helix_tui::text::Span;
use helix_vcs::commit::Commit;
use helix_view::graphics::Style;
use helix_view::input::KeyEvent;
use helix_view::keyboard::{KeyCode, KeyModifiers};
use helix_view::{Editor, Theme};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};

use super::{read_commit, repository};

const YANK_HASH: &str = "yank_hash";
const YANK_HASH_TO_CLIPBOARD: &str = "yank_hash_to_clipboard";

/// The picker's keys, `[keys.picker.review-log]`.
pub(super) const TABLE: PickerTable = PickerTable {
    name: "review-log",
    actions: &[
        (YANK_HASH, None),
        (
            YANK_HASH_TO_CLIPBOARD,
            Some(KeyEvent {
                code: KeyCode::Char('y'),
                modifiers: KeyModifiers::CONTROL,
            }),
        ),
    ],
};

/// The theme scope of a commit's hash, in this picker and in the message
/// atop a commit's review, and the scope it falls back to.
pub(super) const HASH: (&str, &str) = ("ui.review.commit.hash", "constant.numeric");
pub(super) const DATE: (&str, &str) = ("ui.review.commit.date", "comment");
pub(super) const AUTHOR: (&str, &str) = ("ui.review.commit.author", "string");

/// What the picker's columns draw with: the theme's styles, and the local
/// zone its dates show in, with that zone's date when the picker opened.
struct Columns {
    hash: Style,
    date: Style,
    author: Style,
    zone: TimeZone,
    today: Date,
}

impl Columns {
    fn new(theme: &Theme) -> Columns {
        let style = |(scope, fallback)| {
            theme
                .try_get_exact(scope)
                .unwrap_or_else(|| theme.get(fallback))
        };
        let now = Zoned::now();
        Columns {
            hash: style(HASH),
            date: style(DATE),
            author: style(AUTHOR),
            zone: now.time_zone().clone(),
            today: now.date(),
        }
    }
}

pub(super) fn review_log(
    cx: &mut compositor::Context,
    _args: Args,
    event: PromptEvent,
) -> anyhow::Result<()> {
    if event != PromptEvent::Validate {
        return Ok(());
    }
    let (root, trust_full) = repository(cx.editor);
    // WHY: the picker is made where the compositor is, and the walk's error
    // goes to this editor through its jobs, so the injector crosses over.
    let (tx, rx) = tokio::sync::oneshot::channel();
    cx.jobs.callback(async move {
        let open = move |editor: &mut Editor, compositor: &mut Compositor| {
            let columns = [
                PickerColumn::new("hash", |commit: &Commit, columns: &Columns| {
                    Span::styled(commit.short_id.as_str(), columns.hash).into()
                }),
                PickerColumn::new("date", |commit: &Commit, columns: &Columns| {
                    let date = commit
                        .time
                        .map(|time| date(time, &columns.zone, columns.today))
                        .unwrap_or_default();
                    Span::styled(date, columns.date).into()
                }),
                PickerColumn::new("author", |commit: &Commit, columns: &Columns| {
                    Span::styled(commit.author.as_str(), columns.author).into()
                }),
                PickerColumn::new("subject", |commit: &Commit, _: &Columns| {
                    commit.subject().into()
                }),
            ];
            // WHY: every way to open opens the commit the same way. The review
            // has one tab, so there is no split to open it in.
            let picker = Picker::new(
                columns,
                3,
                [],
                Columns::new(&editor.theme),
                |cx, commit: &Commit, _action| read_commit(cx, commit.id.clone()),
            )
            .with_keys(TABLE.name)
            .with_on_action(|picker, cx, name| {
                let register = match name {
                    YANK_HASH => cx.editor.config().default_yank_register,
                    YANK_HASH_TO_CLIPBOARD => '+',
                    _ => return AfterAction::Stay,
                };
                if let Some(commit) = picker.selection() {
                    yank(cx.editor, register, &commit.id);
                }
                AfterAction::Stay
            });
            let _ = tx.send(picker.injector());
            compositor.push(Box::new(overlaid(picker)));
        };
        Ok(Callback::EditorCompositor(Box::new(open)))
    });
    cx.jobs.callback(async move {
        let injector = rx.await?;
        let walked = tokio::task::spawn_blocking(move || {
            helix_vcs::commit::walk(&root, trust_full, |commit| injector.push(commit).is_ok())
        })
        .await?;
        let report = move |editor: &mut Editor| {
            if let Err(err) = walked {
                editor.set_error(format!("{err:#}"));
            }
        };
        Ok(Callback::Editor(Box::new(report)))
    });
    Ok(())
}

/// Writes a commit's full hash to `register`, and says so.
fn yank(editor: &mut Editor, register: char, hash: &str) {
    match editor.registers.write(register, vec![hash.to_owned()]) {
        Ok(()) => editor.set_status(format!("yanked {hash} to register {register}")),
        Err(err) => editor.set_error(err.to_string()),
    }
}

/// The date in `zone` of `time`, seconds since the Unix epoch, or its time of
/// day if that date is `today`, right-aligned under the dates.
fn date(time: i64, zone: &TimeZone, today: Date) -> String {
    let Ok(time) = Timestamp::from_second(time) else {
        return String::new();
    };
    let local = zone.to_datetime(time);
    if local.date() == today {
        format!("{:>10}", local.strftime("%H:%M").to_string())
    } else {
        local.date().to_string()
    }
}

#[cfg(test)]
mod tests {
    use jiff::civil::date as day;
    use jiff::tz::{offset, TimeZone};
    use jiff::Timestamp;

    use super::date;

    #[test]
    fn a_date_shows_as_a_time_on_the_local_today_only() {
        let zone = TimeZone::fixed(offset(3));
        let today = day(2026, 11, 18);
        for (time, shown) in [
            ("2026-11-18T14:32:00+03:00", "     14:32"),
            ("2026-11-17T21:30:00Z", "     00:30"),
            ("2026-11-18T23:59:00+03:00", "     23:59"),
            ("2026-11-17T23:59:00+03:00", "2026-11-17"),
            ("2026-11-18T22:30:00Z", "2026-11-19"),
            ("2025-11-18T12:00:00+03:00", "2025-11-18"),
        ] {
            let seconds = time.parse::<Timestamp>().unwrap().as_second();
            assert_eq!(date(seconds, &zone, today), shown, "{time}");
        }
    }
}
