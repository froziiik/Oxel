//! Notification threads, and the issues and pull requests they point at.

use github::models::Notification;
use rusqlite::{OptionalExtension, Row, params};

use crate::{Change, Result, Store, now};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ItemState {
    #[default]
    Unknown,
    Open,
    Draft,
    Merged,
    Closed,
    /// An issue closed as not planned or as a duplicate.
    NotPlanned,
}

impl ItemState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "",
            Self::Open => "open",
            Self::Draft => "draft",
            Self::Merged => "merged",
            Self::Closed => "closed",
            Self::NotPlanned => "not_planned",
        }
    }

    fn parse(text: &str) -> Self {
        [Self::Open, Self::Draft, Self::Merged, Self::Closed, Self::NotPlanned]
            .into_iter()
            .find(|s| s.as_str() == text)
            .unwrap_or_default()
    }
}

/// An issue or pull request, as far as lists need it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Item {
    pub repo: String,
    pub number: u64,
    pub is_pr: bool,
    pub title: String,
    pub state: ItemState,
    pub author: String,
    pub updated_at: String,
    pub labels: Vec<String>,
    /// "passing", "failing", "pending" or empty.
    pub checks: String,
}

/// An item to look up because of news at `at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub repo: String,
    pub number: u64,
    pub is_pr: bool,
    pub at: String,
}

/// One row of the inbox.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Thread {
    pub account: u64,
    pub id: String,
    pub repo: String,
    /// GitHub's subject type: PullRequest, Issue, CheckSuite, Release, ...
    pub kind: String,
    pub number: Option<u64>,
    pub title: String,
    pub reason: String,
    pub unread: bool,
    pub updated_at: String,
    pub private: bool,
    pub avatar_url: String,
    pub state: ItemState,
    pub author: String,
    pub saved: bool,
    pub snoozed_until: Option<u64>,
    pub labels: Vec<String>,
    pub checks: String,
    /// Where the API has the newest comment.
    pub comment_url: String,
    /// What the thread is about, as an address of the API.
    pub subject_url: String,
    /// Muted by the user, until they say otherwise.
    pub muted: bool,
}

/// One page of GitHub's list, newest first, and where it sits in the whole.
pub struct InboxPage<'a> {
    pub threads: &'a [Notification],
    /// `updated_at` of the last thread on the page before. `None` for the first page.
    pub after: Option<&'a str>,
    pub is_last: bool,
}

const THREAD: &str = "SELECT t.account, t.id, t.repo, t.kind, t.number, t.title, t.reason, t.unread, t.updated_at,
        t.private, t.avatar_url, coalesce(i.state, ''), coalesce(i.author, ''), coalesce(m.saved, 0), m.snoozed_until,
        coalesce(i.labels, '[]'), coalesce(i.checks, ''), coalesce(t.comment_url, ''),
        coalesce(t.subject_url, ''), coalesce(m.muted, 0)
     FROM thread t
     LEFT JOIN item i ON i.account = t.account AND i.repo = t.repo AND i.number = t.number
     LEFT JOIN thread_mark m ON m.account = t.account AND m.id = t.id";

fn thread(r: &Row) -> rusqlite::Result<Thread> {
    Ok(Thread {
        account: r.get::<_, i64>(0)? as u64,
        id: r.get(1)?,
        repo: r.get(2)?,
        kind: r.get(3)?,
        number: r.get::<_, Option<i64>>(4)?.map(|n| n as u64),
        title: r.get(5)?,
        reason: r.get(6)?,
        unread: r.get(7)?,
        updated_at: r.get(8)?,
        private: r.get(9)?,
        avatar_url: r.get(10)?,
        state: ItemState::parse(&r.get::<_, String>(11)?),
        author: r.get(12)?,
        saved: r.get(13)?,
        snoozed_until: r.get::<_, Option<i64>>(14)?.map(|n| n as u64),
        labels: serde_json::from_str(&r.get::<_, String>(15)?).unwrap_or_default(),
        checks: r.get(16)?,
        comment_url: r.get(17)?,
        subject_url: r.get(18)?,
        muted: r.get(19)?,
    })
}

impl Store {
    /// The inbox, newest first. `None` means every account.
    pub fn inbox(&self, account: Option<u64>) -> Result<Vec<Thread>> {
        let conn = self.reader();
        // A thread archived here comes back when something new happens in it.
        let mut q = conn.prepare_cached(&format!(
            "{THREAD} WHERE (?1 IS NULL OR t.account = ?1) AND (m.archived_at IS NULL OR m.archived_at < t.updated_at)
             ORDER BY t.updated_at DESC, t.id"
        ))?;
        let rows = q.query_map([account.map(|a| a as i64)], thread)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every thread with news after `since`, newest first, also those that are done.
    pub fn threads_since(&self, since: &str) -> Result<Vec<Thread>> {
        let conn = self.reader();
        let mut q =
            conn.prepare_cached(&format!("{THREAD} WHERE t.updated_at >= ?1 ORDER BY t.updated_at DESC, t.id"))?;
        let rows = q.query_map([since], thread)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Takes over one page of GitHub's list. Threads that should be in its time range but
    /// aren't were dealt with somewhere else, so they leave the inbox.
    pub fn save_inbox_page(&self, account: u64, page: &InboxPage) -> Result<()> {
        let mut changed = 0;
        {
            let mut conn = self.writer();
            let tx = conn.transaction()?;
            {
                let mut put = tx.prepare_cached(
                    "INSERT INTO thread (account, id, repo, kind, number, title, reason, unread, updated_at,
                                         subject_url, comment_url, private, avatar_url)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                     ON CONFLICT (account, id) DO UPDATE SET repo = ?3, kind = ?4, number = ?5, title = ?6,
                         reason = ?7, unread = ?8, updated_at = ?9, subject_url = ?10, comment_url = ?11,
                         private = ?12, avatar_url = ?13
                     WHERE (repo, title, reason, unread, updated_at) IS NOT (?3, ?6, ?7, ?8, ?9)",
                )?;
                for t in page.threads {
                    changed += put.execute(params![
                        account as i64,
                        t.id,
                        t.repository.full_name,
                        t.subject.kind,
                        t.number().map(|n| n as i64),
                        t.subject.title,
                        t.reason,
                        t.unread,
                        t.updated_at,
                        t.subject.url,
                        t.subject.latest_comment_url,
                        t.repository.private,
                        t.repository.owner.avatar_url,
                    ])?;
                }
                let ids = serde_json::to_string(&page.threads.iter().map(|t| &t.id).collect::<Vec<_>>())?;
                let oldest = page.threads.last().map(|t| t.updated_at.as_str());
                // Threads that share the oldest second may be on the next page, so leave them.
                changed += tx
                    .prepare_cached(
                        "DELETE FROM thread WHERE account = ?1
                         AND (?2 IS NULL OR updated_at < ?2) AND (?4 OR updated_at > ?3)
                         AND id NOT IN (SELECT value FROM json_each(?5))",
                    )?
                    .execute(params![account as i64, page.after, oldest, page.is_last, ids])?;
            }
            tx.commit()?;
        }
        if changed > 0 {
            self.announce(Change::Inbox(account));
        }
        Ok(())
    }

    pub fn set_unread(&self, account: u64, thread: &str, unread: bool) -> Result<()> {
        self.edit_thread(account, "UPDATE thread SET unread = ?3 WHERE account = ?1 AND id = ?2", thread, unread)
    }

    /// Marks threads as read that had no news after `up_to`.
    pub fn set_read_up_to(&self, account: u64, threads: &[String], up_to: &str) -> Result<()> {
        self.edit_threads(
            "UPDATE thread SET unread = 0 WHERE account = ?1 AND unread AND updated_at <= ?3
             AND id IN (SELECT value FROM json_each(?2))",
            account,
            params![account as i64, serde_json::to_string(threads)?, up_to],
        )
    }

    pub fn set_all_unread(&self, account: u64, threads: &[String]) -> Result<()> {
        self.edit_threads(
            "UPDATE thread SET unread = 1 WHERE account = ?1 AND NOT unread
             AND id IN (SELECT value FROM json_each(?2))",
            account,
            params![account as i64, serde_json::to_string(threads)?],
        )
    }

    fn edit_threads(&self, sql: &str, account: u64, values: impl rusqlite::Params) -> Result<()> {
        if self.writer().prepare_cached(sql)?.execute(values)? > 0 {
            self.announce(Change::Inbox(account));
        }
        Ok(())
    }

    pub fn set_saved(&self, account: u64, thread: &str, saved: bool) -> Result<()> {
        self.edit_thread(
            account,
            "INSERT INTO thread_mark (account, id, saved) VALUES (?1, ?2, ?3)
             ON CONFLICT (account, id) DO UPDATE SET saved = ?3",
            thread,
            saved,
        )
    }

    /// Keeps a thread out of the inbox, whatever happens in it, until this is taken back.
    pub fn set_muted(&self, account: u64, thread: &str, muted: bool) -> Result<()> {
        self.edit_thread(
            account,
            "INSERT INTO thread_mark (account, id, muted) VALUES (?1, ?2, ?3)
             ON CONFLICT (account, id) DO UPDATE SET muted = ?3",
            thread,
            muted,
        )
    }

    /// Hides a thread until something new happens in it. `false` brings it back.
    pub fn set_archived(&self, account: u64, thread: &str, archived: bool) -> Result<()> {
        self.edit_thread(
            account,
            "INSERT INTO thread_mark (account, id, archived_at)
             SELECT ?1, ?2, CASE WHEN ?3 THEN (SELECT updated_at FROM thread WHERE account = ?1 AND id = ?2) END
             ON CONFLICT (account, id) DO UPDATE SET archived_at = excluded.archived_at",
            thread,
            archived,
        )
    }

    pub fn snooze(&self, account: u64, thread: &str, until: Option<u64>) -> Result<()> {
        self.edit_thread(
            account,
            "INSERT INTO thread_mark (account, id, snoozed_until) VALUES (?1, ?2, ?3)
             ON CONFLICT (account, id) DO UPDATE SET snoozed_until = ?3",
            thread,
            until.map(|t| t as i64),
        )
    }

    /// The reason a thread last sent an alert for.
    pub fn alerted(&self, account: u64, thread: &str) -> Result<Option<String>> {
        let conn = self.reader();
        let mut q = conn.prepare_cached("SELECT alerted FROM thread_mark WHERE account = ?1 AND id = ?2")?;
        Ok(q.query_row(params![account as i64, thread], |r| r.get(0)).optional()?.flatten())
    }

    pub fn set_alerted(&self, account: u64, thread: &str, reason: Option<&str>) -> Result<()> {
        self.writer()
            .prepare_cached(
                "INSERT INTO thread_mark (account, id, alerted) VALUES (?1, ?2, ?3)
                 ON CONFLICT (account, id) DO UPDATE SET alerted = ?3",
            )?
            .execute(params![account as i64, thread, reason])?;
        Ok(())
    }

    /// Unread issues and pull requests with news that isn't on this Mac yet, newest first.
    pub fn threads_to_load(&self, account: u64, limit: usize) -> Result<Vec<Check>> {
        let conn = self.reader();
        let mut q = conn.prepare_cached(
            "SELECT t.repo, t.number, t.kind = 'PullRequest', t.updated_at FROM thread t
             LEFT JOIN page p ON p.account = t.account
                 AND p.key = '/repos/' || t.repo || '/issues/' || t.number || '/timeline?per_page=100'
             LEFT JOIN thread_mark m ON m.account = t.account AND m.id = t.id
             WHERE t.account = ?1 AND t.unread AND t.number IS NOT NULL AND t.kind IN ('PullRequest', 'Issue')
               AND (m.archived_at IS NULL OR m.archived_at < t.updated_at)
               AND (p.fetched_at IS NULL OR p.fetched_at < unixepoch(t.updated_at))
             ORDER BY t.updated_at DESC LIMIT ?2",
        )?;
        let rows = q.query_map(params![account as i64, limit as i64], |r| {
            Ok(Check { repo: r.get(0)?, number: r.get::<_, i64>(1)? as u64, is_pr: r.get(2)?, at: r.get(3)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn edit_thread(&self, account: u64, sql: &str, thread: &str, value: impl rusqlite::ToSql) -> Result<()> {
        self.writer().prepare_cached(sql)?.execute(params![account as i64, thread, value])?;
        self.announce(Change::Inbox(account));
        Ok(())
    }

    // Issues and pull requests

    pub fn save_items(&self, account: u64, items: &[Item]) -> Result<()> {
        let mut changed = 0;
        {
            let mut conn = self.writer();
            let tx = conn.transaction()?;
            {
                let mut put = tx.prepare_cached(
                    "INSERT INTO item (account, repo, number, is_pr, title, state, author, updated_at, labels, checks)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                     ON CONFLICT (account, repo, number) DO UPDATE SET is_pr = ?4, title = ?5, state = ?6,
                         author = ?7, updated_at = ?8, labels = ?9, checks = ?10
                     WHERE updated_at <= ?8
                         AND (title, state, author, updated_at, labels, checks) IS NOT (?5, ?6, ?7, ?8, ?9, ?10)",
                )?;
                for i in items {
                    changed += put.execute(params![
                        account as i64,
                        i.repo,
                        i.number as i64,
                        i.is_pr,
                        i.title,
                        i.state.as_str(),
                        i.author,
                        i.updated_at,
                        serde_json::to_string(&i.labels)?,
                        i.checks,
                    ])?;
                }
            }
            tx.commit()?;
        }
        if changed > 0 {
            self.announce(Change::Items(account));
        }
        Ok(())
    }

    /// Issues and pull requests in the inbox that had news since they were last checked.
    pub fn items_to_check(&self, account: u64, limit: usize) -> Result<Vec<Check>> {
        let conn = self.reader();
        let mut q = conn.prepare_cached(
            "SELECT t.repo, t.number, t.kind = 'PullRequest', max(t.updated_at) FROM thread t
             LEFT JOIN item i ON i.account = t.account AND i.repo = t.repo AND i.number = t.number
             WHERE t.account = ?1 AND t.number IS NOT NULL AND t.kind IN ('PullRequest', 'Issue')
               AND (i.checked_for IS NULL OR i.checked_for < t.updated_at)
             GROUP BY t.repo, t.number ORDER BY max(t.updated_at) DESC LIMIT ?2",
        )?;
        let rows = q.query_map(params![account as i64, limit as i64], |r| {
            Ok(Check { repo: r.get(0)?, number: r.get::<_, i64>(1)? as u64, is_pr: r.get(2)?, at: r.get(3)? })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn items_checked(&self, account: u64, checks: &[Check]) -> Result<()> {
        let mut conn = self.writer();
        let tx = conn.transaction()?;
        for c in checks {
            tx.prepare_cached(
                "INSERT INTO item (account, repo, number, is_pr, title, state, updated_at, checked_for)
                 VALUES (?1, ?2, ?3, ?4, '', '', '', ?5)
                 ON CONFLICT (account, repo, number) DO UPDATE SET checked_for = ?5",
            )?
            .execute(params![account as i64, c.repo, c.number as i64, c.is_pr, c.at])?;
        }
        Ok(tx.commit()?)
    }

    /// Remembers that an item was opened, so search can put it first.
    pub fn opened_item(&self, account: u64, repo: &str, number: u64) -> Result<()> {
        self.writer()
            .prepare_cached("UPDATE item SET opened_at = ?4 WHERE account = ?1 AND repo = ?2 AND number = ?3")?
            .execute(params![account as i64, repo, number as i64, now() as i64])?;
        Ok(())
    }

    /// Items for the command palette: recently opened first, then recently updated.
    pub fn find_items(&self, account: u64, text: &str, limit: usize) -> Result<Vec<Item>> {
        self.find_items_in(account, None, text, limit)
    }

    /// The same for one repository, or for all.
    pub fn find_items_in(&self, account: u64, repo: Option<&str>, text: &str, limit: usize) -> Result<Vec<Item>> {
        let conn = self.reader();
        let mut q = conn.prepare_cached(
            "SELECT repo, number, is_pr, title, state, author, updated_at FROM item
             WHERE account = ?1 AND title != '' AND (?2 IS NULL OR repo = ?2 COLLATE NOCASE)
             ORDER BY opened_at IS NULL, opened_at DESC, updated_at DESC",
        )?;
        let text = text.to_lowercase();
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut rows = q.query(params![account as i64, repo])?;
        let mut found = Vec::new();
        while found.len() < limit
            && let Some(r) = rows.next()?
        {
            let item = Item {
                repo: r.get(0)?,
                number: r.get::<_, i64>(1)? as u64,
                is_pr: r.get(2)?,
                title: r.get(3)?,
                state: ItemState::parse(&r.get::<_, String>(4)?),
                author: r.get(5)?,
                updated_at: r.get(6)?,
                ..Default::default()
            };
            // Not in SQL, because SQLite's `lower` knows only the letters from A to Z.
            let about = format!("{} #{} {} {}", item.repo, item.number, item.title, item.author).to_lowercase();
            if words.iter().all(|word| about.contains(word)) {
                found.push(item);
            }
        }
        Ok(found)
    }

    pub fn known_people(&self, account: u64) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut q = conn.prepare_cached(
            "SELECT author FROM item WHERE account = ?1 AND trim(author) <> ''
             GROUP BY author COLLATE NOCASE ORDER BY max(updated_at) DESC, author",
        )?;
        let rows = q.query_map([account as i64], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Repositories seen in the inbox or in items, most recent first.
    pub fn known_repos(&self, account: u64) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut q = conn.prepare_cached(
            "SELECT repo FROM (SELECT repo, updated_at FROM thread WHERE account = ?1
             UNION ALL SELECT repo, updated_at FROM item WHERE account = ?1)
             GROUP BY repo COLLATE NOCASE ORDER BY max(updated_at) DESC",
        )?;
        let rows = q.query_map([account as i64], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}

#[cfg(test)]
mod tests {
    use github::models::{Repository, Subject};

    use super::*;
    use crate::tests::open;

    fn note(id: &str, at: &str) -> Notification {
        Notification {
            id: id.into(),
            unread: true,
            updated_at: at.into(),
            subject: Subject {
                title: format!("PR {id}"),
                url: Some(format!("https://api.github.com/repos/o/r/pulls/{id}")),
                kind: "PullRequest".into(),
                ..Default::default()
            },
            repository: Repository { full_name: "o/r".into(), ..Default::default() },
            ..Default::default()
        }
    }

    fn ids(store: &Store) -> Vec<String> {
        store.inbox(Some(1)).unwrap().into_iter().map(|t| t.id).collect()
    }

    fn save(store: &Store, threads: &[Notification], after: Option<&str>, is_last: bool) {
        store.save_inbox_page(1, &InboxPage { threads, after, is_last }).unwrap();
    }

    #[test]
    fn threads_leave_only_when_their_page_says_so() {
        let (_dir, store) = open();
        save(&store, &[note("4", "2026-04"), note("3", "2026-03")], None, false);
        save(&store, &[note("2", "2026-02"), note("1", "2026-01")], Some("2026-03"), true);
        assert_eq!(ids(&store), ["4", "3", "2", "1"]);

        // A new thread pushes 3 onto the next page. It must stay.
        save(&store, &[note("5", "2026-05"), note("4", "2026-04")], None, false);
        assert_eq!(ids(&store), ["5", "4", "3", "2", "1"]);

        // 4 was marked as done on the website: it's missing from its own range.
        save(&store, &[note("5", "2026-05"), note("3", "2026-03")], None, false);
        assert_eq!(ids(&store), ["5", "3", "2", "1"]);

        // The last page also clears what is older than everything on it.
        save(&store, &[note("2", "2026-02")], Some("2026-03"), true);
        assert_eq!(ids(&store), ["5", "3", "2"]);

        save(&store, &[], None, true);
        assert!(ids(&store).is_empty());
    }

    #[test]
    fn an_unchanged_page_is_silent() {
        let (_dir, store) = open();
        save(&store, &[note("1", "2026-01")], None, true);
        let rx = store.changes();
        save(&store, &[note("1", "2026-01")], None, true);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn archived_threads_return_with_news() {
        let (_dir, store) = open();
        save(&store, &[note("1", "2026-01")], None, true);
        store.set_archived(1, "1", true).unwrap();
        assert!(ids(&store).is_empty());
        save(&store, &[note("1", "2026-02")], None, true);
        assert_eq!(ids(&store), ["1"]);
    }

    #[test]
    fn a_muted_thread_stays_muted_until_it_is_taken_back() {
        let (_dir, store) = open();
        save(&store, &[note("1", "2026-01")], None, true);
        store.set_muted(1, "1", true).unwrap();
        let muted = || store.inbox(None).unwrap().iter().map(|t| t.muted).collect::<Vec<_>>();
        // News doesn't bring it back, and neither does leaving GitHub's list for a while.
        save(&store, &[note("1", "2026-02")], None, true);
        assert_eq!(muted(), [true]);
        save(&store, &[], None, true);
        save(&store, &[note("1", "2026-03")], None, true);
        store.snooze(1, "1", Some(5)).unwrap();
        assert_eq!(muted(), [true]);
        store.set_muted(1, "1", false).unwrap();
        assert_eq!(muted(), [false]);
        store.set_archived(1, "1", true).unwrap();
        assert!(ids(&store).is_empty());
        assert_eq!(store.threads_since("2026-03").unwrap().len(), 1, "also what is done");
        assert!(store.threads_since("2026-04").unwrap().is_empty());
    }

    #[test]
    fn people_follow_their_latest_item() {
        let (_dir, store) = open();
        let item = |number, author: &str| Item {
            repo: "o/r".into(),
            number,
            author: author.into(),
            updated_at: format!("2026-0{number}"),
            ..Default::default()
        };
        store.save_items(1, &[item(1, "ana"), item(2, "bob"), item(3, "ana"), item(4, "")]).unwrap();
        assert_eq!(store.known_people(1).unwrap(), ["ana", "bob"]);
        assert!(store.known_people(2).unwrap().is_empty());
    }

    #[test]
    fn items_give_threads_their_state_and_never_go_back_in_time() {
        let (_dir, store) = open();
        save(&store, &[note("7", "2026-02")], None, true);
        let checks = store.items_to_check(1, 9).unwrap();
        assert_eq!(checks, [Check { repo: "o/r".into(), number: 7, is_pr: true, at: "2026-02".into() }]);
        let item = |state, at: &str| Item {
            repo: "O/R".into(),
            number: 7,
            is_pr: true,
            title: "Fix the thing".into(),
            state,
            author: "ana".into(),
            updated_at: at.into(),
            ..Default::default()
        };
        store.save_items(1, &[item(ItemState::Merged, "2026-03")]).unwrap();
        store.save_items(1, &[item(ItemState::Open, "2026-01")]).unwrap();
        store.items_checked(1, &checks).unwrap();
        assert!(store.items_to_check(1, 9).unwrap().is_empty());
        assert_eq!(store.inbox(None).unwrap()[0].state, ItemState::Merged);
        assert_eq!(store.find_items(1, "FIX #7", 5).unwrap().len(), 1);
        assert_eq!(store.find_items(1, "nothing", 5).unwrap().len(), 0);
        let other = Item { number: 8, title: "Ошибка: ÄPFEL".into(), ..item(ItemState::Open, "2026-04") };
        store.save_items(1, &[other]).unwrap();
        for typed in ["Ошибка", "ошибка", "äpfel #8"] {
            assert_eq!(store.find_items(1, typed, 5).unwrap().len(), 1, "{typed}");
        }
        assert_eq!(store.find_items(1, "", 1).unwrap()[0].number, 8);
        assert_eq!(store.known_repos(1).unwrap().len(), 1);
    }
}
