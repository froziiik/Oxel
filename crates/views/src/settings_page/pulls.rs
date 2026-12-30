//! How pull requests and diffs are shown and reviewed.

use gpui_kit::{prelude::*, *};

use super::rows::{group, int_stepper, page, segmented, setting_row, toggle_row};
use crate::hub;
use settings::{DiffView, MergeMethod, PullDefaultTab};

pub struct PullRequests;

pub(super) fn render_setting(file_key: &str, cx: &App) -> Option<Div> {
    let s = hub(cx).read(cx).settings.clone();
    Some(match file_key {
        "pulls.default_tab" => setting_row(
            &["pulls", "default_tab"],
            "Default pull request tab",
            "Which tab opens first when navigating to a pull request.",
            false,
            segmented(
                &["pulls", "default_tab"],
                s.pulls.default_tab,
                &[
                    ("Conversation", "conversation", PullDefaultTab::Conversation),
                    ("Files changed", "files", PullDefaultTab::Files),
                ],
                cx,
            ),
            cx,
        ),
        "diff.view" => setting_row(
            &["diff", "view"],
            "View",
            "How changes are laid out. By width splits when there is room.",
            false,
            segmented(
                &["diff", "view"],
                s.diff.view,
                &[
                    ("Unified", "unified", DiffView::Unified),
                    ("Split", "split", DiffView::Split),
                    ("By width", "width", DiffView::Width),
                ],
                cx,
            ),
            cx,
        ),
        "diff.tab_width" => setting_row(
            &["diff", "tab_width"],
            "Tab width",
            "Spaces per tab in diffs and files. Copying still gives tabs.",
            false,
            segmented(
                &["diff", "tab_width"],
                s.diff.tab_width,
                &[("2", 2i64, 2u8), ("4", 4i64, 4u8), ("8", 8i64, 8u8)],
                cx,
            ),
            cx,
        ),
        "diff.hide_whitespace" => toggle_row(
            "Hide whitespace changes",
            "Start diffs without changes that are only in spaces or tabs.",
            &["diff", "hide_whitespace"],
            s.diff.hide_whitespace,
            false,
            cx,
        ),
        "diff.context" => setting_row(
            &["diff", "context"],
            "Context lines",
            "Unchanged lines around each change in local diffs, at least 1 where you stage. GitHub always sends 3.",
            false,
            int_stepper("context lines", &["diff", "context"], i32::from(s.diff.context), 0, 20),
            cx,
        ),
        "diff.file_tree" => toggle_row(
            "Show file tree sidebar",
            "Open the changed files sidebar by default in pull request diffs.",
            &["diff", "file_tree"],
            s.diff.file_tree,
            false,
            cx,
        ),
        "diff.check_marks" => toggle_row(
            "Show check annotations",
            "Display CI check annotations inline in pull request diffs.",
            &["diff", "check_marks"],
            s.diff.check_marks,
            false,
            cx,
        ),
        "diff.collapse_generated" => toggle_row(
            "Collapse generated and lock files",
            "Start generated, vendored and lock files collapsed in pull request diffs.",
            &["diff", "collapse_generated"],
            s.diff.collapse_generated,
            false,
            cx,
        ),
        "reviews.keep_drafts_local" => toggle_row(
            "Keep line comments in Oxel until I send the review",
            "Otherwise they are saved as a pending review on GitHub, which only you can see.",
            &["reviews", "keep_drafts_local"],
            s.reviews.keep_drafts_local,
            false,
            cx,
        ),
        "merge.method" => setting_row(
            &["merge", "method"],
            "Merge method",
            "Last used remembers your choice for each repository.",
            false,
            segmented(
                &["merge", "method"],
                s.merge.method,
                &[
                    ("Last used", "last", MergeMethod::Last),
                    ("Merge", "merge", MergeMethod::Merge),
                    ("Squash", "squash", MergeMethod::Squash),
                    ("Rebase", "rebase", MergeMethod::Rebase),
                ],
                cx,
            ),
            cx,
        ),
        _ => return None,
    })
}

impl Render for PullRequests {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let opening = group("Pull requests", cx).children(render_setting("pulls.default_tab", cx));
        let diff_keys = [
            "diff.view",
            "diff.tab_width",
            "diff.hide_whitespace",
            "diff.context",
            "diff.file_tree",
            "diff.check_marks",
            "diff.collapse_generated",
        ];
        let diffs = group("Diffs", cx).children(diff_keys.into_iter().filter_map(|k| render_setting(k, cx)));
        let reviews = group("Reviews", cx).children(render_setting("reviews.keep_drafts_local", cx));
        let merging = group("Merging", cx).children(render_setting("merge.method", cx));
        page("pull-request-settings", [opening, diffs, reviews, merging], cx)
    }
}
