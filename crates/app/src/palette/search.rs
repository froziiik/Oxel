use super::*;

const SIGNS: &[(char, &str)] = &[
    ('>', "Actions"),
    ('@', "People"),
    ('#', "Pull requests and issues"),
    ('/', "Files"),
    (':', "Lines"),
    ('!', "Branches"),
    ('$', "Symbols"),
    ('?', "Help"),
    ('~', "Open tabs"),
];

fn split(text: &str) -> (char, &str) {
    let text = text.trim();
    if let Some(c) = text.chars().next()
        && SIGNS.iter().any(|s| s.0 == c)
    {
        (c, text[1..].trim())
    } else {
        (' ', text)
    }
}

fn address(text: &str) -> Option<Route> {
    Route::from_url(text).or_else(|| {
        let (repo, n) = text.split_once('#')?;
        let number = n.parse().ok()?;
        (repo.split('/').count() == 2).then(|| Route::Issue { repo: repo.into(), number })
    })
}

impl Palette {
    pub(super) fn search(&mut self, raw: &str, cx: &mut Context<Self>) {
        self.local = None;
        let (sign, text) = split(raw);
        self.symbols.only = self.creating.is_none() && (sign == '$' || self.symbols.asked);
        if self.symbols.only {
            return self.search_symbols(if sign == '$' { text } else { raw }, cx);
        }
        self.symbols.searching = None;
        self.empty = "Nothing in the cache matches that.";
        self.groups.clear();
        if let Some(kind) = self.creating {
            self.choose(kind, raw.trim(), cx);
        } else if sign == ' ' && (self.level.is_none() || address(text).is_some()) {
            self.all(text, cx);
            if text.chars().count() >= 2 && address(text).is_none() {
                let query = text.to_owned();
                self.local = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                    let Ok(task) = this.update(cx, |this, cx| views::local_search::lookup(this.account, query, cx))
                    else {
                        return;
                    };
                    let found = task.await;
                    let _ = this.update(cx, |this, cx| {
                        let rows: Vec<_> = found
                            .into_iter()
                            .map(|hit| {
                                Entry::go(hit.excerpt, hit.route, cx.palette())
                                    .detail(hit.detail)
                                    .marked(hit.marks, vec![])
                            })
                            .filter(|row| !this.groups.iter().flat_map(|g| &g.1).any(|r| r.2 == row.2))
                            .take(8)
                            .collect();
                        if !rows.is_empty() {
                            let at =
                                this.groups.iter().position(|g| g.0 == "Search GitHub").unwrap_or(this.groups.len());
                            this.groups.insert(at, (ui::mac!("On this Mac").into(), rows));
                            cx.notify();
                        }
                    });
                }));
            }
        } else {
            self.signed(sign, text, cx);
        }
        self.groups.retain(|g| !g.1.is_empty());
        cx.notify();
    }

    fn choose(&mut self, kind: CreateKind, text: &str, cx: &App) {
        let words: Vec<_> = text.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let icon = match kind {
            CreateKind::Issue => Octicon::IssueOpened,
            CreateKind::Pull => Octicon::GitPullRequest,
        };
        let q = Query::new(text);
        let row = |name: &str| Entry::new(name, icon, cx.palette().fg_open, Pick::Go(kind.route(name.into()))).row(&q);
        let mut rows: Vec<_> = self
            .entries
            .repos
            .iter()
            .filter(|e| words.iter().all(|w| e.lower.contains(w)))
            .take(20)
            .map(|e| row(&e.name))
            .collect();
        if text.split('/').count() == 2
            && !text.starts_with('/')
            && !text.ends_with('/')
            && !rows.iter().any(|r| matches!(&*r.1, Pick::Go(to) if to == &kind.route(text.into())))
        {
            rows.insert(0, row(text));
        }
        self.groups.push(("Choose repository".into(), rows));
    }

    fn signed(&mut self, sign: char, text: &str, cx: &App) {
        let p = cx.palette();
        let q = Query::new(text);
        let repo = self.repository();
        let rank = |rows: &[Entry]| ranked(rows.iter(), &q, &self.uses, 100);
        match sign {
            '~' => self.groups.push(("Open tabs".into(), rank(&self.tabs))),
            '?' => {
                let help: Vec<_> = SIGNS
                    .iter()
                    .map(|&(c, name)| Entry::new(name, Octicon::Hash, p.fg_muted, Pick::Sign(c)).detail(c.to_string()))
                    .collect();
                self.groups.push(("Help".into(), rank(&help)));
            }
            '>' => {
                if self.level.is_none() {
                    self.groups.push(("This page".into(), rank(&self.entries.page)));
                }
                self.groups.push(("Actions".into(), rank(&self.entries.actions)));
            }
            '@' => {
                let mut rows = rank(&self.entries.people);
                if valid_login(text) {
                    rows.push(Entry::go(format!("Profile of “{text}”"), Route::profile(text), p).row(&q));
                }
                self.groups.push(("People".into(), rows));
            }
            ':' => {
                let rows = self.line(text, cx);
                self.groups.push(("Lines".into(), rows));
            }
            '#' => {
                let mut rows = self.items(text, 30, cx);
                if let (Some(repo), Ok(number)) = (repo, text.parse()) {
                    // This very number first, not one that only contains it.
                    let row = match self.entries.items.iter().find(|e| e.leads_to(&repo, number)) {
                        Some(known) => known.row(&q),
                        None => {
                            let route = Route::Issue { repo: repo.clone(), number };
                            Entry::go(format!("{repo} #{number}"), route, p).row(&q)
                        }
                    };
                    rows.retain(|r| r.2 != row.2);
                    rows.insert(0, row);
                    rows.truncate(30);
                }
                self.groups.push(("Pull requests and issues".into(), rows));
            }
            _ => {
                let Some(repo) = repo else {
                    self.empty = "Open a repository to search here.";
                    return;
                };
                if sign == ' ' {
                    self.groups.push(("Pages".into(), rank(&entries::pages(&repo, p))));
                }
                for (files, name, c) in [(true, "Files", '/'), (false, "Branches", '!')] {
                    if sign == ' ' || sign == c {
                        self.load(&repo, files, cx);
                        let list = if files { &self.files } else { &self.branches };
                        self.groups.push((name.into(), ranked(list.rows.iter(), &q, &self.uses, 100)));
                    }
                }
            }
        }
    }

    fn items(&self, text: &str, limit: usize, cx: &App) -> Vec<Row> {
        let q = Query::new(text);
        let here = |e: &&Entry| {
            self.level.as_ref().is_none_or(|repo| {
                matches!(&*e.pick, Pick::Go(Route::Issue{repo:r,..}|Route::Pull{repo:r,..}) if repo.eq_ignore_ascii_case(r))
            })
        };
        let mut rows = ranked(self.entries.items.iter().filter(here), &q, &self.uses, limit);
        if rows.len() < limit && !text.is_empty() && self.entries.items.len() >= entries::READ {
            let found = hub(cx).read(cx).store.find_items(self.account, text, limit).unwrap_or_default();
            let older: Vec<_> = found.into_iter().map(|i| Entry::item(i, cx.palette())).collect();
            for row in ranked(older.iter().filter(here), &q, &self.uses, limit) {
                if rows.len() < limit && !rows.iter().any(|r| r.2 == row.2) {
                    rows.push(row);
                }
            }
        }
        rows
    }

    fn all(&mut self, text: &str, cx: &App) {
        let p = cx.palette();
        let q = Query::new(text);
        let empty = text.is_empty();
        let typed = find::fold(text);
        let named = !empty && self.entries.actions.iter().any(|a| a.lower.starts_with(&typed));
        let mut groups = vec![];
        if !empty {
            groups.push(("Open tabs".into(), ranked(self.tabs.iter(), &q, &self.uses, 5)));
        }
        if let Some(route) = address(text) {
            let label = format!("Open {}", route.title());
            groups.push(("Go to".into(), vec![Entry::go(label, route, p).plain()]));
        }
        let items = (
            if empty { "Recent" } else { "Pull requests and issues" }.into(),
            self.items(text, if empty { 6 } else { 30 }, cx),
        );
        let acts = ("Actions".into(), ranked(self.entries.actions.iter(), &q, &self.uses, 100));
        // Never first without being asked for: Return right after Cmd-K must not close an issue.
        let here = &self.entries.page;
        let here_named = !empty && here.iter().any(|a| a.lower.starts_with(&typed));
        let page = ("This page".into(), ranked(here.iter(), &q, &self.uses, if empty { 6 } else { 30 }));
        let nothing_recent = empty && items.1.is_empty();
        groups.extend(match (here_named, named) {
            _ if nothing_recent => [items, acts, page],
            (true, true) => [page, acts, items],
            (true, false) => [page, items, acts],
            (false, true) => [acts, items, page],
            (false, false) => [items, page, acts],
        });
        let rank = |entries: &[Entry]| ranked(entries.iter(), &q, &self.uses, if empty { 4 } else { 10 });
        groups.push(("Local repositories".into(), rank(&self.entries.clones)));
        let repos = ("Repositories".into(), rank(&self.entries.repos));
        // A whole name means the repository, not everything in it.
        let whole = self.entries.repos.iter().any(|e| e.lower == typed);
        groups.insert(if whole { 0 } else { groups.len() }, repos);

        if !text.is_empty() && !groups.iter().any(|(name, _)| name == "Go to") {
            groups.push(("Search GitHub".into(), github(text, p)));
        }
        self.groups = groups;
    }
}

fn github(text: &str, p: &ui::Palette) -> Vec<Row> {
    let typed = text.to_lowercase();
    let words: Vec<_> = typed.split_whitespace().collect();
    let pulls = format!("Pull requests that match “{text}”");
    let issues = format!("Issues that match “{text}”");
    let code = format!("Code that contains “{text}”");
    // These pages say it themselves.
    let kinds = ["is:pr", "is:issue"];
    let rest: Vec<_> = text.split_whitespace().filter(|w| !kinds.contains(w)).collect();
    let rest = rest.join(" ");
    let mut rows = vec![
        (Octicon::GitPullRequest, pulls, Route::Pulls(rest.clone())),
        (Octicon::IssueOpened, issues, Route::Issues(rest)),
        (Octicon::Code, code, Route::CodeSearch { repo: None, query: text.into() }),
        (
            Octicon::Repo,
            format!("Search repositories for “{text}”"),
            Route::Search { kind: sync::find::Kind::Repositories, query: text.into() },
        ),
        (
            Octicon::People,
            format!("Search people for “{text}”"),
            Route::Search { kind: sync::find::Kind::People, query: text.into() },
        ),
    ];
    // One word can be someone's name.
    let login = text.trim_start_matches('@');
    if valid_login(login) {
        rows.push((Octicon::Person, format!("Profile of “{login}”"), Route::profile(login)));
    }
    let has = |word: &str| words.contains(&word);
    rows.retain(|(.., route)| match route {
        Route::Pulls(_) => !has("is:issue"),
        Route::Issues(_) => !has("is:pr"),
        _ => !has("is:issue") && !has("is:pr"),
    });
    let rows = rows.into_iter();
    let rows = rows.map(|(icon, text, to)| Entry::new(text, icon, p.fg_muted, Pick::Go(to)).plain());
    rows.collect()
}

fn valid_login(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

#[core::prelude::v1::test]
fn signs() {
    for &(c, _) in SIGNS {
        assert_eq!(split(&format!(" {c} name")), (c, "name"));
    }
    for text in ["https://github.com/a/b/issues/1", "a/b#2"] {
        assert_eq!(split(text), (' ', text));
        assert!(address(text).is_some());
    }
}
