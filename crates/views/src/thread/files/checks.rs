//! Window tests for the Files changed tab.

use core::prelude::v1::test;
use std::sync::Arc;

use gpui_kit::*;
use serde_json::json;
use sync::{code, wants};

use super::{FileRow, Row, Target, ThreadPage, Writing};
use crate::route::PullTab as Tab;

pub(super) const ACCOUNT: u64 = 1;
pub(super) const REPO: &str = "acme/rocket";
pub(super) const NUMBER: u64 = 43;
pub(super) const BASE: &str = "1900000000000000000000000000000000000000";
pub(super) const C1: &str = "1901000000000000000000000000000000000001";
pub(super) const HEAD: &str = "1902000000000000000000000000000000000002";

/// 30-line file with a change near the bottom so lines above can be revealed.
fn engine_head_text() -> String {
    let mut lines: Vec<String> = (1..=30).map(|n| format!("let line_{n} = {n};")).collect();
    lines[24] = "let line_25 = 250;".into();
    format!("{}\n", lines.join("\n"))
}

pub(super) const ENGINE_PATCH: &str = "\
@@ -22,7 +22,7 @@
 let line_22 = 22;
 let line_23 = 23;
 let line_24 = 24;
-let line_25 = 25;
+let line_25 = 250;
 let line_26 = 26;
 let line_27 = 27;
 let line_28 = 28;";

const C1_PATCH: &str = "\
@@ -1,4 +1,5 @@
 let line_1 = 1;
+let temp_purge = 120;
 let line_2 = 2;
 let line_3 = 3;
 let line_4 = 4;";

const LOCK_PATCH: &str = "\
@@ -1,3 +1,3 @@
 name = \"serde\"
-version = \"1.0.215\"
+version = \"1.0.219\"
 source = \"registry\"";

const FORMAT_PATCH: &str = "\
@@ -1,3 +1,3 @@
 pub fn fmt_bar(v: f64) -> String {
-  format!(\"{v}\")
+    format!(\"{v}\")
 }";

pub(super) fn open_page(dir: &std::path::Path, cx: &mut TestAppContext) -> WindowHandle<ThreadPage> {
    let store = Arc::new(store::Store::open(&dir.join("oxel.db")).unwrap());
    let me: github::models::User =
        serde_json::from_value(json!({"id": ACCOUNT, "login": "mona-dev", "avatar_url": ""})).unwrap();
    store.save_account(&me).unwrap();
    let save = |want: sync::Want, body: String| {
        store.save_page(ACCOUNT, &want.key(), &body, None, None).unwrap();
    };

    save(
        wants::pull(REPO, NUMBER),
        json!({
            "number": NUMBER,
            "title": "Second stage ignition",
            "state": "open",
            "user": {"login": "ada", "avatar_url": ""},
            "head": {"ref": "feat/ignition", "sha": HEAD},
            "base": {"ref": "main", "sha": BASE},
        })
        .to_string(),
    );
    save(
        wants::files(REPO, NUMBER),
        json!([
            {
                "filename": "src/engine.rs",
                "status": "modified",
                "additions": 1,
                "deletions": 1,
                "patch": ENGINE_PATCH,
                "blob_url": format!("https://github.com/{REPO}/blob/{HEAD}/src/engine.rs"),
            },
            {
                "filename": "Cargo.lock",
                "status": "modified",
                "additions": 1,
                "deletions": 1,
                "patch": LOCK_PATCH,
            },
            {
                "filename": "src/format.rs",
                "status": "modified",
                "additions": 1,
                "deletions": 1,
                "patch": FORMAT_PATCH,
            },
        ])
        .to_string(),
    );
    save(
        wants::commits(REPO, NUMBER),
        json!([
            {"sha": C1, "commit": {"message": "First pass"}, "parents": [{"sha": BASE}]},
            {"sha": HEAD, "commit": {"message": "Second pass"}, "parents": [{"sha": C1}]},
        ])
        .to_string(),
    );
    save(
        wants::review_comments(REPO, NUMBER),
        json!([
            {
                "id": 501,
                "user": {"login": "mona-dev", "avatar_url": ""},
                "body": "Drop this temporary purge later?",
                "path": "src/engine.rs",
                "line": null,
                "original_line": 2,
                "side": "RIGHT",
                "diff_hunk": C1_PATCH,
                "commit_id": HEAD,
                "original_commit_id": C1,
                "created_at": "2026-12-20T00:00:00Z",
                "updated_at": "2026-12-20T00:00:00Z",
                "subject_type": "line",
            }
        ])
        .to_string(),
    );
    save(
        sync::Want::rest(format!("{}?per_page=100", code::commit(REPO, C1).key())),
        json!({
            "sha": C1,
            "files": [{
                "filename": "src/engine.rs",
                "status": "modified",
                "additions": 1,
                "deletions": 0,
                "patch": C1_PATCH,
            }]
        })
        .to_string(),
    );
    save(wants::codeowners_errors(REPO, "main"), json!({ "errors": [] }).to_string());
    let package = |change: &str, version: &str| json!({ "change_type": change, "manifest": "Cargo.lock", "ecosystem": "cargo", "name": "serde", "version": version });
    let packages = json!([package("removed", "1.0.215"), package("added", "1.0.219")]);
    save(wants::dependency_changes(REPO, BASE, HEAD), packages.to_string());
    let runs = json!({ "total_count": 1, "check_runs": [{ "id": 7, "output": { "annotations_count": 1 } }] });
    save(wants::check_runs(REPO, HEAD), runs.to_string());
    let mark = json!([{ "path": "src/engine.rs", "start_line": 25, "end_line": 25, "annotation_level": "warning" }]);
    save(wants::annotations(REPO, 7), mark.to_string());
    save(code::blob_raw(REPO, HEAD, "src/engine.rs"), engine_head_text());

    crate::code::testing::start(store, dir, cx);
    let window =
        cx.add_window(|window, cx| ThreadPage::new(ACCOUNT, REPO.into(), NUMBER, Some(Tab::Files), window, cx));
    cx.run_until_parked();
    window
}

#[gpui_kit::test]
fn engine_may_wake_page_from_its_threads(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);
    let store = window.update(cx, |_, _, cx| crate::hub(cx).read(cx).store.clone()).unwrap();
    std::thread::spawn(move || store.announce(store::Change::Status(ACCOUNT))).join().unwrap();
    cx.run_until_parked();
}

#[gpui_kit::test]
fn unviewed_navigation_skips_filtered_files_and_wraps(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);
    window
        .update(cx, |page, _, cx| {
            Arc::get_mut(&mut page.model).unwrap().viewed.insert("src/engine.rs".into());
            page.change_filter(|f| f.hide_generated = true, cx);
            let current = |page: &ThreadPage| {
                let state = page.files.as_ref().unwrap();
                state.file_at(state.list.logical_scroll_top().item_ix)
            };
            page.next_unviewed(cx);
            assert_eq!(current(page), Some(2));
            Arc::get_mut(&mut page.model).unwrap().viewed.clear();
            page.next_unviewed(cx);
            assert_eq!(current(page), Some(0));
            page.change_filter(|f| f.name = "no-such-file".into(), cx);
            page.next_unviewed(cx);
            assert!(page.files.as_ref().unwrap().order.as_ref().unwrap().is_empty());
        })
        .unwrap();
}

#[gpui_kit::test]
fn revealing_a_thread_on_a_generated_file_rebuilds_the_visible_rows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);
    window
        .update(cx, |page, _, cx| {
            page.change_filter(|f| f.hide_generated = true, cx);
            assert!(!page.files.as_ref().unwrap().rows.contains(&FileRow::Head(1)));
            page.reveal_file_for_thread(1, cx);
            assert!(page.files.as_ref().unwrap().rows.contains(&FileRow::Head(1)));
        })
        .unwrap();
}

#[gpui_kit::test]
fn filter_by_name_leaves_one_file_or_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);

    window
        .update(cx, |page, _, cx| {
            page.change_filter(|f| f.name = "engine".into(), cx);
            let files = page.files.as_ref().unwrap();
            assert_eq!(files.order.as_deref(), Some(&[0][..]));
            let heads: Vec<usize> = files
                .rows
                .iter()
                .filter_map(|r| match r {
                    FileRow::Head(f) => Some(*f),
                    _ => None,
                })
                .collect();
            assert_eq!(heads, vec![0]);

            page.change_filter(|f| f.name = "no-such-file".into(), cx);
            let files = page.files.as_ref().unwrap();
            assert!(files.order.as_deref().unwrap().is_empty());
            assert!(files.rows.contains(&FileRow::Nothing));
        })
        .unwrap();
}

#[gpui_kit::test]
fn lock_file_starts_closed_and_opens(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);

    window
        .update(cx, |page, _, cx| {
            let files = page.files.as_ref().unwrap();
            let lock = files.files.iter().position(|f| f.info.filename == "Cargo.lock").unwrap();
            assert!(files.rows.contains(&FileRow::Closed(lock)));
            assert!(!files.rows.iter().any(|r| matches!(r, FileRow::Line(f, _) if *f == lock)));

            page.open_closed(lock, cx);
            let files = page.files.as_ref().unwrap();
            assert!(!files.rows.contains(&FileRow::Closed(lock)));
            assert!(files.rows.iter().any(|r| matches!(r, FileRow::Line(f, _) if *f == lock)));
        })
        .unwrap();
}

#[gpui_kit::test]
fn disabling_collapse_generated_shows_lock_file_lines_immediately(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);

    cx.update(|cx| crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["diff", "collapse_generated"], false, cx)));
    cx.run_until_parked();

    window
        .update(cx, |page, _, _| {
            let files = page.files.as_ref().unwrap();
            let lock = files.files.iter().position(|f| f.info.filename == "Cargo.lock").unwrap();
            assert!(!files.rows.contains(&FileRow::Closed(lock)));
            assert!(files.rows.iter().any(|r| matches!(r, FileRow::Line(f, _) if *f == lock)));
        })
        .unwrap();
}

#[gpui_kit::test]
fn show_whole_file_widens_diff_and_keeps_comment_limits(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);

    let before = window
        .update(cx, |page, _, cx| {
            let before = page.files.as_ref().unwrap().files[0].diff.rows.len();
            page.show_whole_file(0, cx);
            before
        })
        .unwrap();
    cx.run_until_parked();

    window
        .update(cx, |page, _, _| {
            let diff = &page.files.as_ref().unwrap().files[0].diff;
            assert!(diff.rows.len() > before);
            let added_ctx = diff.rows.iter().position(|r| r.new == Some(5)).unwrap();
            let in_patch = diff.rows.iter().position(|r| r.new == Some(25)).unwrap();
            assert!(!page.takes_comments(0, added_ctx, false));
            assert!(page.takes_comments(0, in_patch, false));
        })
        .unwrap();
}

#[gpui_kit::test]
fn showing_lines_above_keeps_comment_on_same_line(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);

    let line_before = window
        .update(cx, |page, window, cx| {
            let row = page.files.as_ref().unwrap().files[0].diff.rows.iter().position(|r| r.new == Some(25)).unwrap();
            page.pick_lines(0, row, false, cx);
            page.finish_pick(window, cx);
            let Some(Writing { on: Target::Lines(lines), .. }) = &page.writing else {
                panic!("expected writing on lines");
            };
            let before = page.line_comment(*lines, "x".into()).unwrap().line;
            page.show_lines(0, 1..22, cx);
            before
        })
        .unwrap();
    cx.run_until_parked();

    window
        .update(cx, |page, _, _| {
            let Some(Writing { on: Target::Lines(lines), .. }) = &page.writing else {
                panic!("expected writing on lines after widening");
            };
            let after = page.line_comment(*lines, "x".into()).unwrap().line;
            assert_eq!(after, line_before);
        })
        .unwrap();
}

#[gpui_kit::test]
fn picking_first_commit_shows_its_files_and_places_outdated_comment(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);

    window
        .update(cx, |page, _, cx| {
            assert!(page.is_at_head());
            let files = page.files.as_ref().unwrap();
            // In the whole PR the comment from C1 is outdated, so it renders with a hunk at the end.
            assert!(files.rows.contains(&FileRow::Thread(Row::Hunk(0))));
            let commits = files.commits.clone();
            let picked = files.span.pick(&commits, 0, false);
            page.show_span(picked, cx);
        })
        .unwrap();
    cx.run_until_parked();

    window
        .update(cx, |page, _, _| {
            assert!(!page.is_at_head());
            let files = page.files.as_ref().unwrap();
            assert_eq!(files.files.len(), 1);
            assert_eq!(files.files[0].info.filename, "src/engine.rs");
            assert_eq!(files.comments, vec![1]);
            // Placed right under line 2 (not outdated with Row::Hunk).
            assert!(!files.rows.contains(&FileRow::Thread(Row::Hunk(0))));
            let line2_row = files.files[0].diff.rows.iter().position(|r| r.new == Some(2)).unwrap();
            let pos = files.rows.iter().position(|r| *r == FileRow::Line(0, line2_row)).unwrap();
            assert_eq!(files.rows[pos + 1], FileRow::Thread(Row::ThreadHead(0)));
        })
        .unwrap();
}

#[gpui_kit::test]
fn hiding_whitespace_leaves_message_for_whitespace_only_file(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);

    window
        .update(cx, |page, _, cx| {
            page.set_quiet(true, cx);
        })
        .unwrap();
    cx.run_until_parked();

    window
        .update(cx, |page, _, _| {
            let files = page.files.as_ref().unwrap();
            let fmt = files.files.iter().position(|f| f.info.filename == "src/format.rs").unwrap();
            assert!(files.rows.contains(&FileRow::Message(fmt)));
        })
        .unwrap();
}

#[gpui_kit::test]
fn marks_of_checks_and_packages_have_their_rows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);
    let has_mark = |page: &ThreadPage| {
        let files = page.files.as_ref().unwrap();
        let engine = files.files.iter().position(|f| f.info.filename == "src/engine.rs").unwrap();
        files.rows.contains(&FileRow::Note(engine, 0))
    };
    window
        .update(cx, |page, _, cx| {
            assert!(has_mark(page));
            let files = page.files.as_ref().unwrap();
            let lock = files.files.iter().position(|f| f.info.filename == "Cargo.lock").unwrap();
            assert_eq!(files.files[lock].packages.len(), 1);
            assert!(files.rows.contains(&FileRow::Packages(lock)));
            page.set_show_notes(false, cx);
            assert!(!has_mark(page));
        })
        .unwrap();
}

#[gpui_kit::test]
fn single_commit_reads_second_page_of_files_and_handles_missing_page(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);

    let (picked, key) = window
        .update(cx, |page, _, cx| {
            let files = page.files.as_ref().unwrap();
            let picked = files.span.pick(&files.commits, 0, false);
            let key = picked.want(&page.subject).key();
            let page1 = json!({
                "sha": C1,
                "files": [{
                    "filename": "src/engine.rs",
                    "status": "modified",
                    "additions": 1,
                    "deletions": 0,
                    "patch": C1_PATCH,
                }]
            })
            .to_string();
            crate::hub(cx).read(cx).store.save_page(ACCOUNT, &key, &page1, None, Some("next-page")).unwrap();
            page.show_span(picked.clone(), cx);
            (picked, key)
        })
        .unwrap();
    cx.run_until_parked();

    let filenames = |page: &ThreadPage| -> Vec<String> {
        page.files.as_ref().unwrap().files.iter().map(|f| f.info.filename.clone()).collect()
    };

    window
        .update(cx, |page, _, cx| {
            assert_eq!(filenames(page), vec!["src/engine.rs"]);
            let page2 = json!({
                "sha": C1,
                "files": [{
                    "filename": "src/second_page.rs",
                    "status": "added",
                    "additions": 1,
                    "deletions": 0,
                    "patch": "@@ -0,0 +1 @@\n+pub const TWO: u32 = 2;",
                }]
            })
            .to_string();
            crate::hub(cx).read(cx).store.save_page(ACCOUNT, &format!("{key}#2"), &page2, None, None).unwrap();
            page.show_span(super::span::Span::All, cx);
        })
        .unwrap();
    cx.run_until_parked();

    window
        .update(cx, |page, _, cx| {
            page.show_span(picked, cx);
        })
        .unwrap();
    cx.run_until_parked();

    window
        .update(cx, |page, _, _| {
            assert_eq!(filenames(page), vec!["src/engine.rs", "src/second_page.rs"]);
        })
        .unwrap();
}

#[gpui_kit::test]
fn a_table_shows_as_what_it_is_and_as_its_source(cx: &mut TestAppContext) {
    const PATH: &str = "data/readings.csv";
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);
    window
        .update(cx, |page, _, cx| {
            let store = crate::hub(cx).read(cx).store.clone();
            let files = json!([{
                "filename": PATH, "status": "modified", "additions": 1, "deletions": 1,
                "patch": "@@ -1,2 +1,2 @@\n a,b\n-1,2\n+1,3",
            }]);
            store.save_page(ACCOUNT, &wants::files(REPO, NUMBER).key(), &files.to_string(), None, None).unwrap();
            // The commits follow each other, so the first one's parent is where the changes start.
            for (rev, text) in [(BASE, "a,b\n1,2\n"), (HEAD, "a,b\n1,3\n")] {
                store.save_page(ACCOUNT, &code::blob_raw(REPO, rev, PATH).key(), text, None, None).unwrap();
            }
            page.load_files(cx);
        })
        .unwrap();
    cx.run_until_parked();
    window.update(cx, |page, _, cx| page.switch_rich(0, cx)).unwrap();
    cx.run_until_parked();

    let rich = |page: &ThreadPage| {
        page.files.as_ref().unwrap().rows.iter().filter(|r| matches!(r, FileRow::Rich(0, _))).count()
    };
    window
        .update(cx, |page, _, cx| {
            assert_eq!(page.files.as_ref().unwrap().from.as_deref(), Some(BASE));
            page.want_rich(0, cx);
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |page, _, cx| {
            // The head, the old row and the new one.
            assert_eq!(rich(page), 3);
            page.switch_rich(0, cx);
            assert_eq!(rich(page), 0);
        })
        .unwrap();
}

#[gpui_kit::test]
fn changing_diff_settings_updates_an_open_diff(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);

    // Starts unified, showing whitespace, with 4-space tabs.
    window
        .update(cx, |page, _, _| {
            let state = page.files.as_ref().unwrap();
            assert!(!state.split);
            assert!(!state.quiet);
            assert_eq!(state.tab_width, 4);
            assert!(state.rows.iter().any(|r| matches!(r, FileRow::Line(0, _))));
            assert!(!state.rows.iter().any(|r| matches!(r, FileRow::Pair(0, _))));
        })
        .unwrap();

    // Changing diff.view to split switches the open diff at once.
    window
        .update(cx, |_, _, cx| {
            crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["diff", "view"], "split", cx));
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |page, _, _| {
            let state = page.files.as_ref().unwrap();
            assert!(state.split);
            assert!(state.rows.iter().any(|r| matches!(r, FileRow::Pair(0, _))));
        })
        .unwrap();

    // Changing diff.hide_whitespace hides the whitespace-only file and counts hidden lines.
    window
        .update(cx, |_, _, cx| {
            crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["diff", "hide_whitespace"], true, cx));
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |page, _, _| {
            let state = page.files.as_ref().unwrap();
            assert!(state.quiet);
            assert!(state.rows.contains(&FileRow::Message(2)));
            assert_eq!(crate::diff_look::hidden_whitespace_lines(&state.files[2].sent, &state.files[2].diff), 2);
        })
        .unwrap();

    // Changing diff.tab_width updates the open diff.
    window
        .update(cx, |_, _, cx| {
            crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["diff", "tab_width"], 8i64, cx));
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |page, _, _| {
            assert_eq!(page.files.as_ref().unwrap().tab_width, 8);
        })
        .unwrap();

    // A per-page menu override sticks when the global setting changes.
    window
        .update(cx, |page, _, cx| {
            page.set_split(false, cx);
            crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["diff", "view"], "unified", cx));
            crate::hub(cx).clone().update(cx, |hub, cx| hub.set(&["diff", "view"], "split", cx));
        })
        .unwrap();
    cx.run_until_parked();
    window
        .update(cx, |page, _, _| {
            assert!(!page.files.as_ref().unwrap().split);
        })
        .unwrap();
}

#[gpui_kit::test]
fn hide_renamed_counts_intersects_reveals_and_guards_line_editor(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let window = open_page(dir.path(), cx);
    let make = |name: &str, status: &str, changes: u64, mine: bool| {
        let mut f = super::tests::file(name);
        f.info.status = status.into();
        f.info.changes = changes;
        f.mine = mine;
        f
    };

    window
        .update(cx, |page, window, cx| {
            let state = page.files.as_mut().unwrap();
            state.files = vec![
                make("src/pure_move.rs", "renamed", 0, true),
                make("src/edited_move.rs", "renamed", 4, false),
                make("src/viewed_move.rs", "renamed", 2, true),
                make("src/deleted.rs", "removed", 5, true),
                make("src/edit.rs", "modified", 3, true),
            ];
            state.drafts.push(super::review::Draft {
                at: sync::LineComment {
                    path: "src/edited_move.rs".into(),
                    line: 1,
                    side: "LEFT".into(),
                    start_line: None,
                    start_side: None,
                    body: "keep draft".into(),
                },
                commit: HEAD.into(),
            });
            std::sync::Arc::get_mut(&mut page.model).unwrap().viewed.insert("src/viewed_move.rs".into());
            page.arrange_files(cx);

            // Hiding renamed hides pure, edited, and viewed renames (3 total).
            page.change_filter(|f| f.hide_renamed = true, cx);
            let s = page.files.as_ref().unwrap();
            assert_eq!(s.hidden_renamed, 3);
            assert_eq!(s.order.as_deref(), Some(&[3, 4][..]));
            assert_eq!(s.viewed, 1, "whole-PR viewed total stays unchanged");
            assert_eq!(s.drafts[0].at.body, "keep draft");

            // Adding Hide viewed lowers the incremental hidden-renamed count from 3 to 2.
            page.change_filter(|f| f.hide_viewed = true, cx);
            let s = page.files.as_ref().unwrap();
            assert_eq!(s.hidden_renamed, 2);
            assert_eq!(s.order.as_deref(), Some(&[3, 4][..]));

            // Show renamed restores only the two unviewed renames (viewed stays hidden).
            page.change_filter(|f| f.hide_renamed = false, cx);
            let s = page.files.as_ref().unwrap();
            assert_eq!(s.hidden_renamed, 0);
            assert_eq!(s.order.as_deref(), Some(&[0, 1, 3, 4][..]));

            // Intersects with path and ownership filters.
            page.change_filter(
                |f| {
                    f.hide_viewed = false;
                    f.hide_renamed = true;
                    f.mine = true;
                    f.name = "move".into();
                },
                cx,
            );
            assert_eq!(page.files.as_ref().unwrap().hidden_renamed, 2);

            // Status change recomputes hidden count immediately.
            page.files.as_mut().unwrap().files[0].info.status = "modified".into();
            page.arrange_files(cx);
            assert_eq!(page.files.as_ref().unwrap().hidden_renamed, 1);

            // Explicit navigation reveals a hidden renamed file (old-side thread included).
            let t = &mut std::sync::Arc::get_mut(&mut page.model).unwrap().threads[0];
            t.path = "src/edited_move.rs".into();
            t.old_side = true;
            t.first_line = Some(1);
            t.first_commit = HEAD.into();
            page.go_to_line(0, window, cx);
            let s = page.files.as_ref().unwrap();
            assert!(!s.filter.hide_renamed);
            assert!(s.order.as_ref().unwrap().contains(&1));

            // Active line editor blocks filter changes that would hide its file.
            let target = Target::Lines(super::Lines { file: 1, old_side: true, from: 0, to: 0, whole: false });
            page.write(target, "", window, cx);
            page.change_filter(|f| f.hide_renamed = true, cx);
            assert!(!page.files.as_ref().unwrap().filter.hide_renamed);
            page.writing = None;

            // All-renamed PR shows FileRow::Nothing and Clear filters restores everything.
            let s = page.files.as_mut().unwrap();
            s.files = vec![make("a.rs", "renamed", 0, false), make("b.rs", "renamed", 2, false)];
            s.filter.hide_renamed = true;
            s.filter.name = "a".into();
            s.name.update(cx, |input, cx| input.set_value("a", window, cx));
            page.arrange_files(cx);
            assert!(page.files.as_ref().unwrap().rows.contains(&FileRow::Nothing));
            assert_eq!(page.files.as_ref().unwrap().hidden_renamed, 1);

            page.clear_filters(window, cx);
            let s = page.files.as_ref().unwrap();
            assert!(!s.filter.hide_renamed);
            assert!(s.filter.name.is_empty());
            assert_eq!(s.order.as_deref(), Some(&[0, 1][..]));
            assert_eq!(s.drafts[0].at.body, "keep draft");
        })
        .unwrap();

    // No network mutations were queued by any filter or reveal action.
    let pending = window.update(cx, |_, _, cx| crate::hub(cx).read(cx).store.outbox(Some(ACCOUNT)).unwrap()).unwrap();
    assert!(pending.is_empty());
}
