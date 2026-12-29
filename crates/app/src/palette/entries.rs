use super::*;
use std::cmp::Reverse;

pub(super) struct Entry {
    pub name: String,
    detail: String,
    pub lower: String,
    icon: Octicon,
    tint: u32,
    key: String,
    pub pick: Rc<Pick>,
}

/// How many issues and pull requests are read on opening. Older ones are looked up while typing.
pub(super) const READ: usize = 5000;

impl Entry {
    pub fn item(i: Item, p: &ui::Palette) -> Self {
        let (glyph, tint) = icon(&i, p);
        let route = if i.is_pr {
            Route::pull(&i.repo, i.number)
        } else {
            Route::Issue { repo: i.repo.clone(), number: i.number }
        };
        let detail = format!("{} #{}", i.repo, i.number);
        Self::new(i.title, glyph, tint, Pick::Go(route)).also(&detail).also(&i.author).detail(detail)
    }

    pub fn leads_to(&self, repo: &str, wanted: u64) -> bool {
        let (Pick::Go(Route::Issue { repo: r, number }) | Pick::Go(Route::Pull { repo: r, number, .. })) = &*self.pick
        else {
            return false;
        };
        *number == wanted && r.eq_ignore_ascii_case(repo)
    }

    pub fn new(name: impl Into<String>, icon: Octicon, tint: u32, pick: Pick) -> Self {
        let name = name.into();
        let key = match &pick {
            Pick::Go(route) => serde_json::to_string(route).unwrap_or_default(),
            _ => name.clone(),
        };
        Self { lower: find::fold(&name), name, icon, tint, key, pick: Rc::new(pick), detail: String::new() }
    }

    pub fn go(name: impl Into<String>, route: Route, p: &ui::Palette) -> Self {
        Self::new(name, route.icon(), p.fg_muted, Pick::Go(route))
    }

    pub fn detail(mut self, detail: String) -> Self {
        self.detail = detail;
        self
    }

    pub(super) fn also(mut self, extra: &str) -> Self {
        self.lower.push(' ');
        self.lower.push_str(&find::fold(extra));
        self
    }

    pub fn row(&self, q: &Query) -> Row {
        self.marked(q.marks(&self.name, &find::fold(&self.name)), q.marks(&self.detail, &find::fold(&self.detail)))
    }

    pub fn marked(&self, marks: Vec<std::ops::Range<usize>>, extra: Vec<std::ops::Range<usize>>) -> Row {
        let text: SharedString = self.name.clone().into();
        let detail: SharedString = self.detail.clone().into();
        let (icon, tint) = (self.icon, self.tint);
        let item = CommandItem::new().label(text.clone()).child(move |_, cx| {
            let p = cx.palette();
            let style = HighlightStyle {
                color: Some(color(p.fg_accent)),
                font_weight: Some(FontWeight::SEMIBOLD),
                ..Default::default()
            };
            let styled = |text: SharedString, ranges: &[std::ops::Range<usize>]| {
                StyledText::new(text).with_highlights(ranges.iter().cloned().map(|r| (r, style)))
            };
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(octicon(icon, tint))
                .child(div().flex_1().min_w_0().truncate().child(styled(text.clone(), &marks)))
                .child(
                    div()
                        .flex_none()
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(styled(detail.clone(), &extra)),
                )
        });
        (item, self.pick.clone(), self.key.clone())
    }

    pub fn plain(self) -> Row {
        self.row(&Query::new(""))
    }
}

pub(super) fn ranked<'a>(entries: impl Iterator<Item = &'a Entry>, q: &Query, uses: &Uses, limit: usize) -> Vec<Row> {
    let now = store::now();
    let mut hits: Vec<_> = entries
        .enumerate()
        .filter_map(|(i, e)| {
            let score = q.score(&e.lower)?;
            let used = uses.score(&e.key, now);
            Some(((Reverse(score), Reverse(used), i), e))
        })
        .collect();
    if hits.len() > limit {
        hits.select_nth_unstable_by_key(limit, |h| h.0);
        hits.truncate(limit);
    }
    hits.sort_unstable_by_key(|h| h.0);
    hits.into_iter().map(|(_, e)| e.row(q)).collect()
}

pub(super) struct Entries {
    pub items: Vec<Entry>,
    pub repos: Vec<Entry>,
    pub clones: Vec<Entry>,
    pub people: Vec<Entry>,
    pub actions: Vec<Entry>,
    /// What can be done on the page below.
    pub page: Vec<Entry>,
}

impl Entries {
    pub fn read(account: u64, cx: &App) -> Self {
        let h = hub(cx).read(cx);
        let p = cx.palette();
        let items =
            h.store.find_items(account, "", READ).unwrap_or_default().into_iter().map(|i| Entry::item(i, p)).collect();
        let repos = h
            .store
            .known_repos(account)
            .unwrap_or_default()
            .into_iter()
            .map(|r| Entry::go(r.clone(), Route::Repo(r), p).detail("Repository".into()))
            .collect();
        let people = h
            .store
            .known_people(account)
            .unwrap_or_default()
            .into_iter()
            .map(|r| Entry::go(r.clone(), Route::profile(&r), p))
            .collect();
        let clones = h
            .clones
            .iter()
            .map(|c| {
                let detail = c.branch.clone().unwrap_or_else(|| c.path.display().to_string());
                Entry::new(c.name.clone(), Octicon::Repo, p.fg_muted, Pick::Go(Route::Local { path: c.path.clone() }))
                    .also(c.github.as_deref().unwrap_or_default())
                    .detail(detail)
            })
            .collect();
        let actions = actions()
            .into_iter()
            .map(|(name, icon, pick)| {
                let sign = if matches!(pick, Pick::FindSymbol) { "$" } else { "" };
                let mut e = Entry::new(name, icon, p.fg_muted, pick).detail(sign.into());
                e.key = name.into();
                e
            })
            .collect();
        Self { items, repos, people, clones, actions, page: vec![] }
    }

    pub fn offer(&mut self, actions: Vec<PageAction>, cx: &App) {
        let p = cx.palette();
        let entry = |action: PageAction| {
            let keys = views::keys::shortcut_for_page_action(action.name.as_ref(), action.keys, cx);
            let (name, icon, key) = (action.name.to_string(), action.icon, format!("page:{}", action.id));
            let entry = Entry::new(name, icon, p.fg_muted, Pick::Page(action)).detail(keys.unwrap_or_default());
            Entry { key, ..entry }
        };
        self.page = actions.into_iter().map(entry).collect();
    }
}

pub(super) fn pages(repo: &str, p: &ui::Palette) -> Vec<Entry> {
    [
        ("Code", Route::Repo(repo.into())),
        ("Issues", Route::list_of(repo, false)),
        ("Pull requests", Route::list_of(repo, true)),
        ("Actions", Route::Actions { repo: repo.into(), workflow: String::new(), query: String::new() }),
        ("Releases", Route::Releases(repo.into())),
        ("Discussions", Route::discussions(repo)),
        ("Wiki", Route::Wiki { repo: repo.into(), page: String::new(), rev: None }),
        ("Security", Route::security(repo, Default::default())),
        ("Insights", Route::insights(repo, Default::default())),
        ("Settings", Route::RepoSettings { repo: repo.into(), page: Default::default() }),
    ]
    .into_iter()
    .map(|(name, r)| Entry::go(name, r, p))
    .collect()
}
