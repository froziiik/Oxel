//! Folder rows on the repository page: submodules, symlinks, and folding long roots.

use std::collections::{BTreeMap, HashMap, HashSet};

use github::code::{ContentEntry, GitTree, parse_symlink_targets};
use gpui_kit::{prelude::*, *};
use sync::code as wants;
use ui::{ActiveLook, Octicon, color, octicon, time};

use super::{BrowseRow, CodePage, max_age_for, short_sha, with_commas};
use crate::{
    Route,
    bits::{folder_tint, hstack, row_height},
    hub,
};

/// Maximum entries shown at the top of a repository before folding.
pub const FOLD_AT: usize = 100;

/// One row in a folder listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRow {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub kind: String,
    pub sha: String,
}

/// Where a submodule points, once `.gitmodules` is parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubmoduleTarget {
    /// A GitHub repository (`"owner/name"`), opened inside Oxel at the submodule's commit.
    GitHub(String),
    /// Another host's address, opened in the browser.
    External(String),
}

/// Direct children of `dir` extracted from a recursive `GitTree`, folders first.
pub fn build_folder_entries(tree: &GitTree, dir: &str) -> Vec<FolderRow> {
    let prefix = if dir.is_empty() { String::new() } else { format!("{}/", dir.trim_matches('/')) };
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for entry in &tree.tree {
        let Some(rest) = entry.path.strip_prefix(&prefix) else { continue };
        if rest.is_empty() {
            continue;
        }
        let (name, is_dir, kind, sha) = match rest.split_once('/') {
            Some((folder, _)) => (folder.to_string(), true, "dir".to_string(), String::new()),
            None => {
                let is_dir = entry.kind == "tree";
                let kind = if is_dir {
                    "dir"
                } else if entry.kind == "commit" || entry.mode == "160000" {
                    "submodule"
                } else if entry.mode == "120000" {
                    "symlink"
                } else {
                    "file"
                };
                (rest.to_string(), is_dir, kind.to_string(), entry.sha.clone())
            }
        };
        if seen.insert(name.clone()) {
            let path = if prefix.is_empty() { name.clone() } else { format!("{prefix}{name}") };
            rows.push(FolderRow { name, path, is_dir, kind, sha });
        }
    }
    rows.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    rows
}

/// Direct children from a `/contents` listing, enriched with tree modes when available.
pub(super) fn entries_from_contents(contents: &[ContentEntry], tree: Option<&GitTree>) -> Vec<FolderRow> {
    let tree_modes: HashMap<&str, (&str, &str)> = tree
        .map(|t| t.tree.iter().map(|e| (e.path.as_str(), (e.kind.as_str(), e.mode.as_str()))).collect())
        .unwrap_or_default();
    let mut rows: Vec<FolderRow> = contents
        .iter()
        .map(|c| {
            let kind = match tree_modes.get(c.path.as_str()) {
                Some(&(tk, mode)) if tk == "commit" || mode == "160000" => "submodule".to_string(),
                Some(&(_, "120000")) => "symlink".to_string(),
                _ => c.kind.clone(),
            };
            FolderRow { name: c.name.clone(), path: c.path.clone(), is_dir: kind == "dir", kind, sha: c.sha.clone() }
        })
        .collect();
    rows.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    rows
}

/// Parses `.gitmodules` into a map from normalized submodule path to its raw `url`.
pub fn parse_gitmodules(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut in_submodule = false;
    let mut path: Option<String> = None;
    let mut url: Option<String> = None;

    let flush = |out: &mut BTreeMap<String, String>, path: &mut Option<String>, url: &mut Option<String>| {
        if let (Some(p), Some(u)) = (path.take(), url.take()) {
            let p = p.trim_start_matches("./").trim_matches('/');
            if !p.is_empty() && !u.is_empty() {
                out.insert(p.to_string(), u);
            }
        } else {
            *path = None;
            *url = None;
        }
    };

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            flush(&mut out, &mut path, &mut url);
            let header = line[1..line.len() - 1].trim();
            in_submodule = header.split_whitespace().next().is_some_and(|word| word.eq_ignore_ascii_case("submodule"));
            continue;
        }
        if !in_submodule {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let key = k.trim();
        let val = strip_quotes(v.trim());
        if key.eq_ignore_ascii_case("path") {
            path = Some(val.to_string());
        } else if key.eq_ignore_ascii_case("url") {
            url = Some(val.to_string());
        }
    }
    flush(&mut out, &mut path, &mut url);
    out
}

fn strip_quotes(s: &str) -> &str {
    s.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')).unwrap_or(s)
}

fn github_owner_repo(path: &str) -> Option<String> {
    let clean = path.trim_matches('/');
    let (owner, rest) = clean.split_once('/')?;
    if owner.is_empty() || rest.contains('/') {
        return None;
    }
    let name = rest.strip_suffix(".git").unwrap_or(rest);
    if name.is_empty() { None } else { Some(format!("{owner}/{name}")) }
}

/// Resolves a submodule URL from `.gitmodules` relative to `repo` (`"owner/name"`).
pub fn resolve_submodule_url(repo: &str, url: &str) -> Option<SubmoduleTarget> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    // Relative URL (e.g. "../other.git" or "../../org/other.git") against github.com/{repo}.
    if url.starts_with("../") || url.starts_with("./") {
        let (owner, name) = repo.split_once('/')?;
        let mut parts = vec![owner, name];
        for seg in url.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    parts.pop()?;
                }
                other => parts.push(other),
            }
        }
        if parts.len() != 2 {
            return None;
        }
        let target_name = parts[1].strip_suffix(".git").unwrap_or(parts[1]);
        if parts[0].is_empty() || target_name.is_empty() {
            return None;
        }
        return Some(SubmoduleTarget::GitHub(format!("{}/{target_name}", parts[0])));
    }

    // Scheme-based URL: https://, http://, ssh://, git://
    for scheme in ["https://", "http://", "ssh://", "git://"] {
        if let Some(rest) = url.strip_prefix(scheme) {
            let (authority, path) = rest.split_once('/')?;
            let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
            let host = host_port.split_once(':').map_or(host_port, |(h, _)| h);
            if host.is_empty() {
                return None;
            }
            if host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com") {
                return github_owner_repo(path).map(SubmoduleTarget::GitHub);
            }
            let external = if scheme == "https://" || scheme == "http://" {
                url.to_string()
            } else {
                let clean = path.trim_matches('/').strip_suffix(".git").unwrap_or(path.trim_matches('/'));
                if clean.is_empty() { return None } else { format!("https://{host}/{clean}") }
            };
            return Some(SubmoduleTarget::External(external));
        }
    }

    // SCP-like SSH form: git@host:owner/name.git
    if !url.contains("://")
        && let Some((left, path)) = url.split_once(':')
        && let Some((_, host)) = left.rsplit_once('@')
        && !host.is_empty()
    {
        if host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com") {
            return github_owner_repo(path).map(SubmoduleTarget::GitHub);
        }
        let clean = path.trim_matches('/').strip_suffix(".git").unwrap_or(path.trim_matches('/'));
        if clean.is_empty() {
            return None;
        }
        return Some(SubmoduleTarget::External(format!("https://{host}/{clean}")));
    }

    None
}

/// Resolves a symlink target relative to `link_path`'s folder, returning `Some(path)` only if
/// it stays inside the repository and exists in `tree`.
pub fn resolve_symlink(link_path: &str, target: &str, tree: &GitTree) -> Option<String> {
    let target = target.trim_end_matches(['\r', '\n']);
    if target.is_empty() || target.starts_with('/') {
        return None;
    }
    let dir = link_path.rsplit_once('/').map_or("", |(d, _)| d);
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return None;
    }
    let resolved = parts.join("/");
    let dir_prefix = format!("{resolved}/");
    let exists = tree.tree.iter().any(|e| e.path == resolved || e.path.starts_with(&dir_prefix));
    exists.then_some(resolved)
}

/// How many entries are shown, and whether a "Show all" row follows them.
pub fn visible_entries(total: usize, at_root: bool, unfolded: bool) -> (usize, bool) {
    if at_root && !unfolded && total > FOLD_AT { (FOLD_AT, true) } else { (total, false) }
}

/// The entry rows (plus the fold row if needed) for a folder with `total` entries.
pub(super) fn entry_rows(total: usize, at_root: bool, unfolded: bool) -> Vec<BrowseRow> {
    let (shown, folded) = visible_entries(total, at_root, unfolded);
    let mut rows: Vec<BrowseRow> = (0..shown).map(BrowseRow::Entry).collect();
    if folded {
        rows.push(BrowseRow::ShowAllEntries);
    }
    rows
}

impl CodePage {
    pub(super) fn visible_entry_count(&self) -> usize {
        visible_entries(self.entries.len(), self.path.is_empty(), self.entries_unfolded).0
    }

    /// Loads `.gitmodules` and symlink targets only when this folder actually has submodules or symlinks.
    pub(super) fn reload_folder_extras(&mut self, rev: &str, cx: &App) {
        if self.is_file || self.entries.is_empty() {
            self.submodules.clear();
            self.symlink_targets.clear();
            return;
        }
        let store = hub(cx).read(cx).store.clone();

        let has_submodules = self.entries.iter().any(|e| e.kind == "submodule");
        if has_submodules {
            let want = wants::blob_raw(&self.repo, rev, ".gitmodules");
            let key = want.key();
            if let Ok(Some(raw)) = store.page(self.account, &key) {
                self.submodules = parse_gitmodules(&raw.body);
            } else if !self.keys.contains(&key) {
                self.want(want, max_age_for(rev), cx);
            }
        } else {
            self.submodules.clear();
        }

        let links: Vec<String> = self
            .entries
            .iter()
            .filter(|e| e.kind == "symlink")
            .take(wants::MAX_SYMLINK_TARGETS)
            .map(|e| e.path.clone())
            .collect();
        if !links.is_empty() {
            let want = wants::symlink_targets(&self.repo, rev, &links);
            let key = want.key();
            if let Ok(Some(val)) = store.page_as::<serde_json::Value>(self.account, &key) {
                self.symlink_targets.clear();
                let found = parse_symlink_targets(&val, links.len());
                for (path, target) in links.into_iter().zip(found) {
                    if let Some(target) = target {
                        self.symlink_targets.insert(path, target);
                    }
                }
            } else if !self.keys.contains(&key) {
                self.want(want, max_age_for(rev), cx);
            }
        } else {
            self.symlink_targets.clear();
        }
    }

    fn submodule_target(&self, path: &str) -> Option<SubmoduleTarget> {
        let url = self.submodules.get(path)?;
        resolve_submodule_url(&self.repo, url)
    }

    /// Opens the folder entry at `index` (click or Enter).
    pub(super) fn open_entry(&mut self, index: usize, background: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(index).cloned() else { return };
        if entry.kind == "submodule" {
            match self.submodule_target(&entry.path) {
                Some(SubmoduleTarget::GitHub(target_repo)) => {
                    let route = Route::Code { repo: target_repo, rev: entry.sha, path: String::new() };
                    let account = self.account;
                    hub(cx).clone().update(cx, |h, cx| h.open(account, route, background, cx));
                }
                Some(SubmoduleTarget::External(url)) => {
                    crate::leave(&url, crate::Gap::SamePage, cx);
                }
                None => {}
            }
            return;
        }

        let dest = if entry.kind == "symlink" {
            self.symlink_targets
                .get(&entry.path)
                .zip(self.tree.as_deref())
                .and_then(|(target, tree)| resolve_symlink(&entry.path, target, tree))
                .unwrap_or(entry.path)
        } else {
            entry.path
        };

        if background {
            let route = Route::Code { repo: self.repo.clone(), rev: self.rev.clone(), path: dest };
            let account = self.account;
            hub(cx).clone().update(cx, |h, cx| h.open(account, route, true, cx));
        } else {
            self.navigate(self.rev.clone(), dest, window, cx);
        }
    }

    /// Renders one file, folder, symlink, or submodule row.
    pub(super) fn entry_row(&self, i: usize, first: bool, last: bool, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let entry = &self.entries[i];
        let selected = self.selected == Some(i);
        let (icon, tint) = match entry.kind.as_str() {
            "dir" => (Octicon::FileDirectoryFill, folder_tint(p)),
            "symlink" => (Octicon::FileSymlinkFile, p.fg_muted),
            "submodule" => (Octicon::FileSubmodule, p.fg_muted),
            _ => (Octicon::File, p.fg_muted),
        };
        let commit = self.entry_commits.get(i).and_then(|c| c.as_ref());
        let msg = commit.map(|c| c.message_headline.clone()).unwrap_or_default();
        let ago = commit.map(|c| time::timestamp(&c.committed_date, now));

        let is_submodule = entry.kind == "submodule";
        let clickable = !is_submodule || self.submodule_target(&entry.path).is_some();
        let kind_label = match entry.kind.as_str() {
            "dir" => "Folder",
            "symlink" => "Symlink",
            "submodule" => "Submodule",
            _ => "File",
        };

        let name_col: AnyElement = if is_submodule && !entry.sha.is_empty() {
            hstack(0.)
                .w(relative(0.38))
                .flex_none()
                .pr(px(8.))
                .overflow_hidden()
                .child(div().min_w_0().truncate().child(entry.name.clone()))
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .text_color(color(p.fg_muted))
                        .font_family(cx.look().code_font.clone())
                        .text_size(px(12.))
                        .child(format!(" @ {}", short_sha(&entry.sha))),
                )
                .into_any_element()
        } else if entry.kind == "symlink"
            && let Some(target) = self.symlink_targets.get(&entry.path)
        {
            hstack(0.)
                .w(relative(0.38))
                .flex_none()
                .pr(px(8.))
                .overflow_hidden()
                .child(div().flex_none().whitespace_nowrap().child(entry.name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_color(color(p.fg_muted)).child(format!(" → {target}")))
                .into_any_element()
        } else {
            div().w(relative(0.38)).flex_none().pr(px(8.)).truncate().child(entry.name.clone()).into_any_element()
        };

        let entry_route = if !clickable {
            None
        } else if entry.kind == "submodule" {
            match self.submodule_target(&entry.path) {
                Some(SubmoduleTarget::GitHub(target_repo)) => {
                    Some(Route::Code { repo: target_repo, rev: entry.sha.clone(), path: String::new() })
                }
                _ => None,
            }
        } else {
            let dest = if entry.kind == "symlink" {
                self.symlink_targets
                    .get(&entry.path)
                    .zip(self.tree.as_deref())
                    .and_then(|(target, tree)| resolve_symlink(&entry.path, target, tree))
                    .unwrap_or_else(|| entry.path.clone())
            } else {
                entry.path.clone()
            };
            Some(Route::Code { repo: self.repo.clone(), rev: self.rev.clone(), path: dest })
        };
        hstack(8.)
            .id(("entry", i))
            .role(Role::ListItem)
            .aria_label(format!("{kind_label} {}", entry.name))
            .tooltip({
                let name = entry.name.clone();
                move |window, cx| ui::Tooltip::new(name.clone()).build(window, cx)
            })
            .aria_selected(selected)
            .w_full()
            .h(row_height(41., 32., cx))
            .px(px(16.))
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .border_color(color(p.border_default))
            .when(first && i == 0, |d| d.border_t_1().rounded_t(px(6.)))
            .when(last, |d| d.rounded_b(px(6.)))
            .when(selected, |d| d.bg(color(p.control_transparent_bg_selected)))
            .when_some(entry_route, |d, route| crate::bits::link_menu(d, self.account, route))
            .when(clickable, |d| {
                d.cursor_pointer().hover(|s| s.bg(color(p.control_transparent_bg_hover))).on_click(cx.listener(
                    move |this, e: &ClickEvent, window, cx| {
                        this.open_entry(i, e.modifiers().secondary(cx), window, cx);
                    },
                ))
            })
            .child(octicon(icon, tint))
            .child(name_col)
            .child(div().flex_1().min_w_0().truncate().text_color(color(p.fg_muted)).child(msg))
            .child(
                div()
                    .w(px(120.))
                    .flex_none()
                    .whitespace_nowrap()
                    .text_right()
                    .text_color(color(p.fg_muted))
                    .children(ago),
            )
            .into_any_element()
    }

    /// Renders the "Show all N entries" fold footer at the bottom of a long root listing.
    pub(super) fn show_all_entries_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.palette();
        let label = format!("Show all {} entries", with_commas(self.entries.len() as u64));
        div()
            .id("show-all-entries")
            .role(Role::Button)
            .aria_label(label.clone())
            .w_full()
            .h(row_height(41., 32., cx))
            .px(px(16.))
            .border_l_1()
            .border_r_1()
            .border_b_1()
            .rounded_b(px(6.))
            .border_color(color(p.border_default))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(color(p.fg_link))
            .font_weight(FontWeight::MEDIUM)
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.entries_unfolded = true;
                this.arrange_rows();
                cx.notify();
            }))
            .child(label)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use github::code::TreeEntry;

    use super::*;

    #[test]
    fn parses_gitmodules_sections_and_comments() {
        let text = r#"
# Top comment
[submodule "vendor/telemetry"]
	path = vendor/telemetry
	url = https://github.com/acme/website.git

; Semicolon comment
[core]
	path = ignored
	url = https://example.com/ignored

[submodule "vendor/quoted"]
    PATH = "./vendor/quoted/"
    URL = "git@codeberg.org:orbit/math.git"

[submodule "incomplete"]
    path = vendor/missing-url
"#;
        let parsed = parse_gitmodules(text);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed.get("vendor/telemetry").map(String::as_str), Some("https://github.com/acme/website.git"));
        assert_eq!(parsed.get("vendor/quoted").map(String::as_str), Some("git@codeberg.org:orbit/math.git"));
    }

    #[test]
    fn resolves_submodule_urls_for_github_relative_and_other_hosts() {
        let repo = "acme/rocket";
        assert_eq!(
            resolve_submodule_url(repo, "https://github.com/acme/website.git"),
            Some(SubmoduleTarget::GitHub("acme/website".into()))
        );
        assert_eq!(
            resolve_submodule_url(repo, "https://github.com/acme/website"),
            Some(SubmoduleTarget::GitHub("acme/website".into()))
        );
        assert_eq!(
            resolve_submodule_url(repo, "ssh://git@github.com/acme/website.git"),
            Some(SubmoduleTarget::GitHub("acme/website".into()))
        );
        assert_eq!(
            resolve_submodule_url(repo, "ssh://git@github.com:22/acme/website.git"),
            Some(SubmoduleTarget::GitHub("acme/website".into()))
        );
        assert_eq!(
            resolve_submodule_url(repo, "git@github.com:acme/website.git"),
            Some(SubmoduleTarget::GitHub("acme/website".into()))
        );
        assert_eq!(resolve_submodule_url(repo, "../website.git"), Some(SubmoduleTarget::GitHub("acme/website".into())));
        assert_eq!(
            resolve_submodule_url(repo, "../../other/lib.git"),
            Some(SubmoduleTarget::GitHub("other/lib".into()))
        );
        assert_eq!(resolve_submodule_url(repo, "../../../escape.git"), None);
        assert_eq!(
            resolve_submodule_url(repo, "https://codeberg.org/orbit/math.git"),
            Some(SubmoduleTarget::External("https://codeberg.org/orbit/math.git".into()))
        );
        assert_eq!(
            resolve_submodule_url(repo, "git@gitlab.com:group/proj.git"),
            Some(SubmoduleTarget::External("https://gitlab.com/group/proj".into()))
        );
        assert_eq!(
            resolve_submodule_url(repo, "ssh://git@gitlab.com/group/proj.git"),
            Some(SubmoduleTarget::External("https://gitlab.com/group/proj".into()))
        );
        assert_eq!(resolve_submodule_url(repo, ""), None);
        assert_eq!(resolve_submodule_url(repo, "not-a-url"), None);
    }

    #[test]
    fn resolves_symlinks_within_tree_and_rejects_outside_or_missing() {
        let tree = GitTree {
            sha: "abc".into(),
            truncated: false,
            tree: vec![
                TreeEntry {
                    path: "README.md".into(),
                    mode: "100644".into(),
                    kind: "blob".into(),
                    ..Default::default()
                },
                TreeEntry { path: "docs".into(), mode: "040000".into(), kind: "tree".into(), ..Default::default() },
                TreeEntry {
                    path: "docs/architecture.md".into(),
                    mode: "100644".into(),
                    kind: "blob".into(),
                    ..Default::default()
                },
                TreeEntry {
                    path: "docs/latest.md".into(),
                    mode: "120000".into(),
                    kind: "blob".into(),
                    ..Default::default()
                },
                TreeEntry {
                    path: "src/lib.rs".into(),
                    mode: "100644".into(),
                    kind: "blob".into(),
                    ..Default::default()
                },
            ],
        };

        assert_eq!(resolve_symlink("docs/latest.md", "architecture.md", &tree), Some("docs/architecture.md".into()));
        assert_eq!(
            resolve_symlink("docs/latest.md", "./architecture.md\n", &tree),
            Some("docs/architecture.md".into())
        );
        assert_eq!(resolve_symlink("docs/latest.md", "../README.md", &tree), Some("README.md".into()));
        assert_eq!(resolve_symlink("docs/latest.md", "../src", &tree), Some("src".into()));
        assert_eq!(resolve_symlink("docs/latest.md", "/etc/passwd", &tree), None);
        assert_eq!(resolve_symlink("docs/latest.md", "../../outside.md", &tree), None);
        assert_eq!(resolve_symlink("docs/latest.md", "missing.md", &tree), None);
        assert_eq!(resolve_symlink("docs/latest.md", "", &tree), None);
    }

    #[test]
    fn builds_folder_entries_with_submodules_and_symlinks() {
        let tree = GitTree {
            sha: "abc".into(),
            truncated: false,
            tree: vec![
                TreeEntry {
                    path: "vendor/telemetry".into(),
                    mode: "160000".into(),
                    kind: "commit".into(),
                    sha: "b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3".into(),
                    size: None,
                },
                TreeEntry {
                    path: "docs/latest.md".into(),
                    mode: "120000".into(),
                    kind: "blob".into(),
                    sha: "111".into(),
                    size: None,
                },
            ],
        };
        let vendor = build_folder_entries(&tree, "vendor");
        assert_eq!(vendor.len(), 1);
        assert_eq!(vendor[0].kind, "submodule");
        assert_eq!(vendor[0].sha, "b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3");

        let docs = build_folder_entries(&tree, "docs");
        assert_eq!(docs.len(), 1);
        assert_eq!(docs[0].kind, "symlink");
    }

    #[test]
    fn folds_only_root_over_100_entries() {
        let r99 = entry_rows(99, true, false);
        assert_eq!(r99.len(), 99);
        assert!(!r99.contains(&BrowseRow::ShowAllEntries));

        let r100 = entry_rows(100, true, false);
        assert_eq!(r100.len(), 100);
        assert!(!r100.contains(&BrowseRow::ShowAllEntries));

        let r101 = entry_rows(101, true, false);
        assert_eq!(r101.len(), 101);
        assert_eq!(r101[99], BrowseRow::Entry(99));
        assert_eq!(r101[100], BrowseRow::ShowAllEntries);

        let r250 = entry_rows(250, true, false);
        assert_eq!(r250.len(), 101);
        assert_eq!(r250[99], BrowseRow::Entry(99));
        assert_eq!(r250[100], BrowseRow::ShowAllEntries);

        // Unfolded root shows all 250 entries without a fold row.
        let unfolded = entry_rows(250, true, true);
        assert_eq!(unfolded.len(), 250);
        assert!(!unfolded.contains(&BrowseRow::ShowAllEntries));

        // Subfolders never fold.
        let sub = entry_rows(250, false, false);
        assert_eq!(sub.len(), 250);
        assert!(!sub.contains(&BrowseRow::ShowAllEntries));
    }
}
