//! Remote thread search (`#`, `owner/repo#`) and organization team mentions (`@`) for [`MarkdownEditor`].

use std::time::Duration;

use gpui_kit::*;
use sync::{
    Priority,
    completions::{self, FoundKind, Team},
};

use super::{Candidate, Completion, MarkdownEditor, Then, Trigger, TriggerKind, detect_trigger};
use crate::hub;

/// Maximum rows shown in `#` and `@` completion menus.
const MAX_ITEMS: usize = 8;

/// Wait after typing before searching GitHub for `#` completions.
const DEBOUNCE: Duration = Duration::from_millis(300);

/// State for debounced `#` searches and lazy `@` team loading.
#[derive(Default)]
pub(super) struct Find {
    debounce: Option<Task<()>>,
    /// Store key of the current `#` search, if any.
    thread_key: Option<String>,
    /// Store key of the repository owner's teams list, once asked.
    teams_key: Option<String>,
    /// True after the first `@` trigger asked for teams.
    teams_asked: bool,
    /// Active Issue or Mention trigger, kept even while waiting with zero local hits.
    trigger: Option<Trigger>,
}

impl Find {
    /// Cancels any pending `#` search and forgets the active trigger, keeping team cache state.
    pub(super) fn clear(&mut self) {
        self.debounce = None;
        self.thread_key = None;
        self.trigger = None;
    }
}

/// If `before[..hash]` ends with a bare `owner/repo` token, returns its start byte and slice.
pub(super) fn repo_before_hash(before: &str, hash: usize) -> Option<(usize, &str)> {
    let head = &before[..hash];
    let start = head
        .char_indices()
        .rev()
        .find(|&(_, c)| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '>'))
        .map_or(0, |(i, c)| i + c.len_utf8());
    let prefix = &head[start..];
    let (owner, name) = prefix.split_once('/')?;
    let owner_ok = !owner.is_empty() && owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let name_ok = !name.is_empty()
        && !name.contains('/')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    (owner_ok && name_ok).then_some((start, prefix))
}

/// Only searches GitHub when the query has at least 2 characters or is a number.
fn should_search(query: &str) -> bool {
    !query.is_empty() && (query.chars().count() >= 2 || query.bytes().all(|b| b.is_ascii_digit()))
}

impl MarkdownEditor {
    /// Builds `@` completion candidates: matching people first, then owner teams.
    pub(super) fn mention_items(&mut self, trigger: &Trigger, cx: &mut Context<Self>) -> Vec<Candidate> {
        self.find.debounce = None;
        self.find.thread_key = None;
        self.find.trigger = Some(trigger.clone());

        let owner = self.repo.split_once('/').map_or(self.repo.as_str(), |(o, _)| o);
        if !self.find.teams_asked && !owner.is_empty() {
            self.find.teams_asked = true;
            let want = completions::teams(owner);
            self.find.teams_key = Some(want.key());
            hub(cx).read(cx).engine.want(self.account, want, Priority::Now, 3600);
        }

        let q = trigger.query.to_lowercase();
        let mut items: Vec<Candidate> = self
            .people
            .iter()
            .filter(|u| {
                q.is_empty()
                    || u.login.to_lowercase().contains(&q)
                    || u.name.as_deref().is_some_and(|n| n.to_lowercase().contains(&q))
            })
            .take(MAX_ITEMS)
            .map(|u| Candidate {
                label: u.login.clone(),
                detail: u.name.clone(),
                insert: format!("@{} ", u.login),
                avatar_url: Some(u.avatar_url.clone()),
                prefix: None,
                then: Then::Done,
            })
            .collect();

        if items.len() < MAX_ITEMS && !owner.is_empty() {
            let key = completions::teams(owner).key();
            let teams: Vec<Team> = hub(cx).read(cx).store.list(self.account, &key).ok().flatten().unwrap_or_default();
            for team in teams {
                if items.len() >= MAX_ITEMS {
                    break;
                }
                if team.slug.is_empty() {
                    continue;
                }
                let full = format!("{owner}/{}", team.slug);
                if q.is_empty() || full.to_lowercase().contains(&q) || team.name.to_lowercase().contains(&q) {
                    items.push(Candidate {
                        label: full.clone(),
                        detail: (!team.name.is_empty()).then_some(team.name),
                        insert: format!("@{full} "),
                        avatar_url: None,
                        prefix: None,
                        then: Then::Done,
                    });
                }
            }
        }
        items
    }

    /// Builds `#` completion candidates from the local store and any cached remote answer,
    /// and schedules a debounced search when needed.
    pub(super) fn issue_items(&mut self, trigger: &Trigger, cx: &mut Context<Self>) -> Vec<Candidate> {
        let same_trigger = self.find.trigger.as_ref() == Some(trigger);
        self.find.trigger = Some(trigger.clone());

        let target_repo = trigger.repo.as_deref().unwrap_or(&self.repo);
        let store = hub(cx).read(cx).store.clone();
        // Asked for by itself, or newer ones of other repositories would leave no room for it.
        let found = store.find_items_in(self.account, Some(target_repo), &trigger.query, MAX_ITEMS);
        let mut local = found.unwrap_or_default();
        if trigger.repo.is_none() {
            let others = store.find_items(self.account, &trigger.query, 2 * MAX_ITEMS).unwrap_or_default();
            local.extend(others.into_iter().filter(|i| !i.repo.eq_ignore_ascii_case(target_repo)));
        }
        let own = local.iter().take_while(|i| i.repo.eq_ignore_ascii_case(target_repo)).count();

        let mut items: Vec<Candidate> = local
            .into_iter()
            .take(MAX_ITEMS)
            .map(|i| {
                let same_repo = i.repo.eq_ignore_ascii_case(&self.repo);
                let insert = if same_repo { format!("#{} ", i.number) } else { format!("{}#{} ", i.repo, i.number) };
                Candidate {
                    label: format!("#{} {}", i.number, i.title),
                    detail: (!same_repo).then_some(i.repo),
                    insert,
                    avatar_url: None,
                    prefix: None,
                    then: Then::Done,
                }
            })
            .collect();

        if should_search(&trigger.query) {
            let want = completions::threads(target_repo, &trigger.query);
            let key = want.key();
            if let Ok(Some(answer)) = store.page_as::<serde_json::Value>(self.account, &key) {
                let same_repo = target_repo.eq_ignore_ascii_case(&self.repo);
                // Where those of other repositories start, which are in the middle.
                let first = own;
                let (mut own, mut others) = (own, items.len().saturating_sub(own));
                for hit in completions::found(&answer) {
                    if own >= MAX_ITEMS {
                        break;
                    }
                    let insert =
                        if same_repo { format!("#{} ", hit.number) } else { format!("{target_repo}#{} ", hit.number) };
                    if items.iter().any(|c| c.insert.eq_ignore_ascii_case(&insert)) {
                        continue;
                    }
                    let detail = match hit.kind {
                        FoundKind::Discussion => Some("Discussion".into()),
                        FoundKind::Issue | FoundKind::Pull => (!same_repo).then(|| target_repo.to_string()),
                    };
                    // What is from here counts for more than what is from elsewhere.
                    if items.len() >= MAX_ITEMS && others > 0 {
                        others -= 1;
                        items.remove(first + others);
                    }
                    own += 1;
                    items.push(Candidate {
                        label: format!("#{} {}", hit.number, hit.title),
                        detail,
                        insert,
                        avatar_url: None,
                        prefix: None,
                        then: Then::Done,
                    });
                }
            }
            if !same_trigger {
                self.find.thread_key = Some(key);
                self.find.debounce = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(DEBOUNCE).await;
                    let _ = this.update(cx, |this, cx| {
                        hub(cx).read(cx).engine.want(this.account, want, Priority::Now, 300);
                    });
                }));
            }
        } else {
            self.find.debounce = None;
            self.find.thread_key = None;
        }

        items
    }

    /// Merges arriving thread search or team results when the active trigger still matches.
    pub(super) fn on_find_page(&mut self, account: u64, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if account != self.account {
            return;
        }
        let is_threads = self.find.thread_key.as_deref() == Some(key);
        let is_teams = self.find.teams_key.as_deref() == Some(key);
        if !is_threads && !is_teams {
            return;
        }
        let Some(expected) = self.find.trigger.clone() else { return };
        if (is_threads && expected.kind != TriggerKind::Issue) || (is_teams && expected.kind != TriggerKind::Mention) {
            return;
        }
        let (text, range) = self.current_selection(window, cx);
        if !range.is_empty() || detect_trigger(&text, range.end).as_ref() != Some(&expected) {
            return;
        }
        let chosen = self.completion.as_ref().and_then(|c| c.items.get(c.cursor)).map(|i| i.insert.clone());
        let old_cursor = self.completion.as_ref().map_or(0, |c| c.cursor);
        let items = match expected.kind {
            TriggerKind::Issue => self.issue_items(&expected, cx),
            TriggerKind::Mention => self.mention_items(&expected, cx),
            _ => return,
        };
        if items.is_empty() {
            self.completion = None;
        } else {
            let cursor = chosen
                .as_deref()
                .and_then(|ins| items.iter().position(|i| i.insert == ins))
                .unwrap_or_else(|| old_cursor.min(items.len() - 1));
            self.completion = Some(Completion { trigger: expected, items, cursor });
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use github::models::User;
    use serde_json::json;
    use store::{Item, ItemState};

    use super::*;
    use crate::editor::files;

    fn item(repo: &str, number: u64, title: &str) -> Item {
        Item {
            repo: repo.into(),
            number,
            is_pr: false,
            title: title.into(),
            state: ItemState::Open,
            author: String::new(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            labels: vec![],
            checks: String::new(),
        }
    }

    #[gpui_kit::test]
    fn remote_threads_merge_without_doubles_and_keep_the_chosen_row(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = files::tests::editor(dir.path(), cx);
        cx.executor().allow_parking();

        window
            .update(cx, |editor, window, cx| {
                let store = hub(cx).read(cx).store.clone();
                store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
                store
                    .save_items(
                        1,
                        &[
                            item("acme/rocket", 38, "Telemetry stalls"),
                            item("acme/rocket", 39, "Telemetry buffer"),
                            item("acme/website", 7, "Telemetry docs"),
                        ],
                    )
                    .unwrap();
                editor.set_value("#tele", window, cx);
                editor.textarea.update(cx, |t, cx| t.set_selected_text_range(5..5, window, cx));
                editor.update_completion(window, cx);
                let comp = editor.completion.as_mut().unwrap();
                assert_eq!(comp.items.len(), 3);
                // Choose the second row (#39).
                comp.cursor = 1;
                let chosen = comp.items[1].insert.clone();

                let want = completions::threads("acme/rocket", "tele");
                let answer = json!({
                    "issues": { "nodes": [
                        { "__typename": "Issue", "number": 38, "title": "Telemetry stalls", "state": "OPEN" },
                        { "__typename": "PullRequest", "number": 42, "title": "Stream telemetry", "state": "OPEN" }
                    ]},
                    "discussions": { "nodes": [
                        { "number": 90, "title": "Telemetry themes" }
                    ]}
                });
                store.save_page(1, &want.key(), &answer.to_string(), None, None).unwrap();
                editor.on_find_page(1, &want.key(), window, cx);

                let comp = editor.completion.as_ref().unwrap();
                let inserts: Vec<&str> = comp.items.iter().map(|i| i.insert.as_str()).collect();
                assert_eq!(inserts, ["#38 ", "#39 ", "acme/website#7 ", "#42 ", "#90 "]);
                assert_eq!(comp.items[4].detail.as_deref(), Some("Discussion"));
                assert_eq!(comp.items[comp.cursor].insert, chosen);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn other_repositories_leave_room_for_this_one(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = files::tests::editor(dir.path(), cx);
        cx.executor().allow_parking();

        window
            .update(cx, |editor, window, cx| {
                let store = hub(cx).read(cx).store.clone();
                store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
                let newer =
                    |n| Item { updated_at: "2026-06-01T00:00:00Z".into(), ..item("acme/website", n, "Telemetry docs") };
                let mut all: Vec<Item> = (100..150).map(newer).collect();
                all.push(item("acme/rocket", 38, "Telemetry stalls"));
                store.save_items(1, &all).unwrap();
                let want = completions::threads("acme/rocket", "tele");
                editor.set_value("#tele", window, cx);
                editor.textarea.update(cx, |t, cx| t.set_selected_text_range(5..5, window, cx));
                editor.update_completion(window, cx);
                let inserts = |editor: &MarkdownEditor| -> Vec<String> {
                    editor.completion.as_ref().unwrap().items.iter().map(|i| i.insert.clone()).collect()
                };
                assert_eq!(inserts(editor)[0], "#38 ");
                assert_eq!(inserts(editor).len(), MAX_ITEMS);

                let hit = |n: u64| json!({ "__typename": "Issue", "number": n, "title": "Telemetry", "state": "OPEN" });
                let answer =
                    json!({ "issues": { "nodes": [hit(38), hit(41), hit(42)] }, "discussions": { "nodes": [] } });
                store.save_page(1, &want.key(), &answer.to_string(), None, None).unwrap();
                editor.on_find_page(1, &want.key(), window, cx);
                let now = inserts(editor);
                assert_eq!((now.len(), &*now[0]), (MAX_ITEMS, "#38 "));
                assert_eq!(now[MAX_ITEMS - 2..], ["#41 ", "#42 "]);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn repo_prefixed_trigger_filters_local_hits_and_inserts_repo_prefix(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = files::tests::editor(dir.path(), cx);
        cx.executor().allow_parking();

        window
            .update(cx, |editor, window, cx| {
                let store = hub(cx).read(cx).store.clone();
                store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
                store
                    .save_items(
                        1,
                        &[item("acme/rocket", 38, "Telemetry stalls"), item("acme/website", 7, "Telemetry docs")],
                    )
                    .unwrap();
                let want = completions::threads("acme/website", "tele");
                let answer = json!({
                    "issues": { "nodes": [
                        { "__typename": "Issue", "number": 12, "title": "Telemetry FAQ", "state": "OPEN" }
                    ]},
                    "discussions": { "nodes": [] }
                });
                store.save_page(1, &want.key(), &answer.to_string(), None, None).unwrap();

                editor.set_value("acme/website#tele", window, cx);
                editor.textarea.update(cx, |t, cx| t.set_selected_text_range(17..17, window, cx));
                editor.update_completion(window, cx);

                let comp = editor.completion.as_ref().unwrap();
                let inserts: Vec<&str> = comp.items.iter().map(|i| i.insert.as_str()).collect();
                assert_eq!(inserts, ["acme/website#7 ", "acme/website#12 "]);
            })
            .unwrap();
    }

    #[gpui_kit::test]
    fn mentions_list_people_before_teams_and_match_with_slash(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let window = files::tests::editor(dir.path(), cx);
        cx.executor().allow_parking();

        window
            .update(cx, |editor, window, cx| {
                let store = hub(cx).read(cx).store.clone();
                store.save_account(&User { id: 1, login: "mona-dev".into(), ..Default::default() }).unwrap();
                let teams_key = completions::teams("acme").key();
                let body = json!([
                    { "name": "Propulsion", "slug": "propulsion", "description": "Engines" },
                    { "name": "Design", "slug": "design", "description": null }
                ]);
                store.save_page(1, &teams_key, &body.to_string(), None, None).unwrap();
                editor.set_people(vec![User {
                    id: 3,
                    login: "ada".into(),
                    name: Some("Ada Lin".into()),
                    ..Default::default()
                }]);

                editor.set_value("@", window, cx);
                editor.textarea.update(cx, |t, cx| t.set_selected_text_range(1..1, window, cx));
                editor.update_completion(window, cx);
                let comp = editor.completion.as_ref().unwrap();
                let inserts: Vec<&str> = comp.items.iter().map(|i| i.insert.as_str()).collect();
                assert_eq!(inserts, ["@ada ", "@acme/propulsion ", "@acme/design "]);
                assert_eq!(comp.items[1].label, "acme/propulsion");
                assert_eq!(comp.items[1].detail.as_deref(), Some("Propulsion"));

                editor.set_value("@acme/pr", window, cx);
                editor.textarea.update(cx, |t, cx| t.set_selected_text_range(8..8, window, cx));
                editor.update_completion(window, cx);
                let comp = editor.completion.as_ref().unwrap();
                assert_eq!(comp.items.len(), 1);
                assert_eq!(comp.items[0].insert, "@acme/propulsion ");
            })
            .unwrap();
    }
}
