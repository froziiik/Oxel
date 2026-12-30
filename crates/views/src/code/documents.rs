//! README, license and the like below the files, as tabs, with the contents of what is shown.

use gpui_kit::{prelude::*, *};
use render::{
    html::{Block, Inline},
    links::FilePlace,
};
use sync::{Want, code as wants};
use ui::{ActiveLook, Button, ButtonVariants, DropdownMenu, Octicon, PopupMenuItem, color, octicon};

use super::{BrowseRow, CodePage, is_markdown, max_age_for};
use crate::bits::{hstack, strong, vstack};

/// A file that says something about the folder it's found from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Document {
    pub label: String,
    pub path: String,
}

/// Whether `name` is `stem`, with an ending for text or with none.
fn is_called(name: &str, stem: &str) -> bool {
    let name = name.to_lowercase();
    let ending = name.strip_prefix(stem);
    ending.is_some_and(|rest| matches!(rest, "" | ".md" | ".markdown" | ".rst" | ".txt" | ".adoc" | ".org"))
}

/// The documents of a folder, in the order github.com has them. Only the top of a repository has more
/// than a README.
pub(super) fn documents(files: &[String], dir: &str) -> Vec<Document> {
    let find = |folder: &str, stem: &str| {
        files.iter().find(|path| {
            let (at, name) = path.rsplit_once('/').unwrap_or(("", path));
            at == folder && is_called(name, stem)
        })
    };
    let one = |label: &str, path: &String| Document { label: label.into(), path: path.clone() };
    if !dir.is_empty() {
        return find(dir, "readme").map(|path| one("README", path)).into_iter().collect();
    }
    let anywhere = |stem: &str| [".github", "", "docs"].iter().find_map(|folder| find(folder, stem));
    let named = |label: &str, stem: &str| anywhere(stem).map(|path| one(label, path));
    let mut found: Vec<Document> = named("README", "readme").into_iter().collect();
    found.extend(named("Code of conduct", "code_of_conduct"));
    found.extend(named("Contributing", "contributing"));
    // Some projects have two licenses: LICENSE-MIT and LICENSE-APACHE.
    let is_license = |path: &&String| {
        let name = path.to_lowercase();
        let stems = ["license", "licence", "copying"];
        !name.contains('/') && stems.iter().any(|s| is_called(&name, s) || name.starts_with(&format!("{s}-")))
    };
    let licenses: Vec<&String> = files.iter().filter(is_license).collect();
    let single = licenses.len() == 1;
    found.extend(licenses.into_iter().map(|path| one(if single { "License" } else { path }, path)));
    found.extend(named("Security", "security"));
    found
}

/// Plain text as HTML that keeps its lines.
pub(super) fn plain(text: &str) -> String {
    let safe = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!("<pre>{safe}</pre>")
}

fn words(text: &[Inline]) -> String {
    text.iter().map(|item| if let Inline::Text(span) = item { span.text.as_str() } else { "" }).collect()
}

fn prose_words(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .map(|b| match b {
            Block::Heading { text, .. } | Block::Para { text, .. } => words(text).split_whitespace().count(),
            Block::List { items, .. } => items.iter().map(|i| prose_words(&i.blocks)).sum(),
            Block::Quote(blocks) | Block::Alert { blocks, .. } | Block::Details { blocks, .. } => prose_words(blocks),
            Block::Table { rows } => rows.iter().flatten().map(|c| prose_words(&c.blocks)).sum(),
            _ => 0,
        })
        .sum()
}

/// The headings of a document: which block, how deep, and what it says.
pub(crate) fn outline(blocks: &[Block]) -> Vec<(usize, u8, String)> {
    let headings = blocks.iter().enumerate().filter_map(|(i, block)| match block {
        Block::Heading { level, text, .. } => Some((i, *level, words(text).trim().to_string())),
        _ => None,
    });
    headings.filter(|(_, _, text)| !text.is_empty()).collect()
}

impl CodePage {
    /// Finds the documents of this folder, and shows the chosen one. Returns true when parsed blocks changed.
    pub(super) fn reload_documents(&mut self, rev: &str, cx: &App) -> bool {
        if self.readme_mode == settings::ReadmeDisplay::Hide {
            let had = !self.readme_blocks.is_empty();
            self.documents.clear();
            self.readme_blocks.clear();
            self.readme_source = None;
            self.read_minutes = 0;
            return had;
        }
        self.documents = documents(&self.finder_files, &self.path);
        self.document = self.document.min(self.documents.len().saturating_sub(1));
        let chosen = self.documents.get(self.document).cloned();
        self.reload_license(chosen.as_ref().is_some_and(|doc| doc.label == "License"), cx);
        let readme = chosen.as_ref().is_none_or(|doc| doc.label == "README") && self.path.is_empty();
        let estimate = chosen.as_ref().is_none_or(|doc| doc.label == "README");
        let path = chosen.map(|doc| doc.path).unwrap_or_default();
        if path.is_empty() && !readme {
            let had = !self.readme_blocks.is_empty();
            self.readme_blocks.clear();
            self.readme_source = None;
            self.read_minutes = 0;
            return had;
        }
        let drawn = readme || is_markdown(&path);
        let want: Want = match drawn {
            _ if readme => wants::readme(&self.repo, rev),
            true => wants::blob_html(&self.repo, rev, &path),
            false => wants::blob_raw(&self.repo, rev, &path),
        };
        let key = want.key();
        if !self.keys.contains(&key) {
            self.want(want, max_age_for(rev), cx);
        }
        let saved = crate::hub(cx).read(cx).store.page(self.account, &key).ok().flatten();
        let next_source = saved.as_ref().map(|page| {
            use std::hash::{DefaultHasher, Hash, Hasher};
            let mut h = DefaultHasher::new();
            page.body.hash(&mut h);
            (key.clone(), path.clone(), h.finish())
        });
        if next_source == self.readme_source {
            return false;
        }
        self.readme_source = next_source;
        self.read_minutes = 0;
        self.readme_blocks = match saved {
            Some(saved) if drawn => {
                // Until the files are known, the README's folder isn't either. It's nearly always the top.
                let place = FilePlace::new(&self.repo, rev, &path);
                render::html::parse_at(&saved.body, Some(&place))
            }
            Some(saved) => render::html::parse(&plain(&saved.body)),
            None => vec![],
        };
        if estimate {
            self.read_minutes = prose_words(&self.readme_blocks).div_ceil(220);
        }
        true
    }

    pub(super) fn toggle_readme(&mut self, cx: &mut Context<Self>) {
        self.readme_expanded = !self.readme_expanded;
        self.arrange_rows();
        crate::find::refresh(self, cx);
        cx.notify();
    }

    fn show_document(&mut self, index: usize, cx: &mut Context<Self>) {
        if index != self.document {
            self.document = index;
            if self.readme_mode == settings::ReadmeDisplay::Collapsed {
                self.readme_expanded = true;
            }
            self.folds.clear();
            let rev = self.effective_rev();
            self.reload_documents(&rev, cx);
            self.arrange_rows();
            crate::find::refresh(self, cx);
            cx.notify();
        } else if self.readme_mode == settings::ReadmeDisplay::Collapsed {
            self.toggle_readme(cx);
        }
    }

    fn scroll_to_block(&mut self, block: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.iter().position(|row| *row == BrowseRow::ReadmeBlock(block)) {
            self.list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
            cx.notify();
        }
    }

    /// The tabs above the text, and its contents at the right.
    pub(super) fn document_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let labels: Vec<String> = match self.documents.len() {
            0 => vec!["README".into()],
            _ => self.documents.iter().map(|doc| doc.label.clone()).collect(),
        };
        let tabs = labels.into_iter().enumerate().map(|(i, label)| {
            let (active, line) = (i == self.document, div().absolute().left_0().right_0().bottom(px(-1.)));
            let icon = match label.as_str() {
                "README" => Octicon::Book,
                "Code of conduct" => Octicon::CodeOfConduct,
                "Contributing" => Octicon::People,
                "Security" => Octicon::Shield,
                _ => Octicon::Law,
            };
            hstack(8.)
                .id(("document", i))
                .role(Role::Tab)
                .aria_label(label.clone())
                .aria_selected(active)
                .relative()
                .flex_none()
                .h_full()
                .px(px(8.))
                .cursor_pointer()
                .child(octicon(icon, p.fg_muted))
                .map(|d| if active { d.child(strong(label)) } else { d.child(label) })
                .when(active, |d| d.child(line.h(px(2.)).rounded_full().bg(color(p.underline_nav_border_active))))
                .on_click(cx.listener(move |this, _, _, cx| this.show_document(i, cx)))
        });
        let tabs: Vec<_> = tabs.collect();
        let headings = outline(&self.readme_blocks);
        let view = cx.weak_entity();
        let contents = (headings.len() > 1).then(|| {
            let button = Button::new("contents").small().ghost().icon(Octicon::ListUnordered);
            button.accessibility_label("Contents").tooltip("Contents").dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(420.));
                headings.iter().fold(menu, |menu, (block, level, text)| {
                    let (view, block) = (view.clone(), *block);
                    let text = format!("{}{text}", "    ".repeat(usize::from(level.saturating_sub(1))));
                    menu.item(PopupMenuItem::new(text).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |this, cx| this.scroll_to_block(block, cx));
                    }))
                })
            })
        });
        let collapsible = self.readme_mode == settings::ReadmeDisplay::Collapsed && self.document == 0;
        let collapsed = collapsible && !self.readme_expanded;
        let toggle = collapsible.then(|| {
            let icon = if collapsed { Octicon::ChevronRight } else { Octicon::ChevronDown };
            let tip = if collapsed { "Show README" } else { "Collapse README" };
            Button::new("toggle-repo-readme")
                .small()
                .ghost()
                .icon(icon)
                .accessibility_label(tip)
                .tooltip(tip)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_readme(cx)))
        });
        let bar = hstack(0.)
            .w_full()
            .h(px(48.))
            .px(px(8.))
            .mt(px(16.))
            .border_1()
            .border_color(color(p.border_default))
            .when(collapsed, |d| d.rounded(px(6.)))
            .when(!collapsed, |d| d.rounded_t(px(6.)))
            .child(hstack(4.).h_full().flex_1().min_w_0().overflow_hidden().children(tabs))
            .when(self.read_minutes >= 3, |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(format!("{} min read", self.read_minutes)),
                )
            })
            .children((!collapsed).then_some(contents).flatten())
            .children(toggle);
        match (!collapsed).then(|| self.license_box(cx)).flatten() {
            Some(summary) => vstack(0.).w_full().child(bar).child(summary).into_any_element(),
            None => bar.into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn labels(files: &[&str], dir: &str) -> Vec<(String, String)> {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        documents(&files, dir).into_iter().map(|doc| (doc.label, doc.path)).collect()
    }

    #[test]
    fn reading_time_counts_nested_prose_but_skips_code() {
        assert_eq!(
            prose_words(&render::html::parse("<p>One <b>two</b></p><ul><li>three</li></ul><pre>skip me</pre>")),
            3
        );
    }
    #[test]
    fn documents_are_found_where_github_looks_for_them() {
        let files = [
            ".github/SECURITY.md",
            "CONTRIBUTING.md",
            "LICENSE",
            "README.md",
            "SECURITY.md",
            "docs/CODE_OF_CONDUCT.md",
            "docs/README.md",
            "readme.png",
            "src/license.rs",
        ];
        let found = labels(&files, "");
        let found: Vec<(&str, &str)> = found.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        assert_eq!(
            found,
            [
                ("README", "README.md"),
                ("Code of conduct", "docs/CODE_OF_CONDUCT.md"),
                ("Contributing", "CONTRIBUTING.md"),
                ("License", "LICENSE"),
                ("Security", ".github/SECURITY.md"),
            ]
        );
        assert_eq!(labels(&files, "docs"), [("README".to_string(), "docs/README.md".to_string())]);
        assert!(labels(&files, "src").is_empty());
        let two = labels(&["LICENSE-APACHE", "LICENSE-MIT"], "");
        assert_eq!(two.iter().map(|(label, _)| label.as_str()).collect::<Vec<_>>(), ["LICENSE-APACHE", "LICENSE-MIT"]);
    }

    #[test]
    fn a_license_keeps_its_lines_and_signs() {
        assert_eq!(plain("MIT\n\n<a> & b"), "<pre>MIT\n\n&lt;a&gt; &amp; b</pre>");
    }

    #[test]
    fn the_contents_are_the_headings() {
        let blocks = render::html::parse("<h1>One</h1><p>a</p><h2>Two <code>x</code></h2><h3></h3>");
        let found = outline(&blocks);
        let last = blocks.len() - 1;
        assert_eq!(found[0], (0, 1, "One".into()));
        assert_eq!((found.len(), found[1].1, found[1].2.as_str()), (2, 2, "Two x"));
        assert!(found[1].0 <= last);
    }
}
