//! What a pull request or issue page shows, put together from saved answers and from
//! edits that GitHub hasn't confirmed yet.

use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    ops::Deref,
    sync::{Arc, Mutex, OnceLock},
};

use github::{
    agents::AgentMerge,
    editing::{Branch, OrgIssueType, RepoTemplates, RepoTemplatesAnswer},
    graph::{IssueExtra, IssueExtraAnswer, LinkedIssue, PullExtraAnswer, PullExtraRepo, Reacted},
    issue_fields::{IssueFields, IssueFieldsAnswer},
    issue_suggestions::{Document, IssueSuggestionsAnswer, Suggestion as IssueSuggestion},
    lists::CheckState,
    models::{
        CheckRuns, CombinedStatus, Issue, Label, Milestone, MinimizedFor, PullRequest, Reactions, ReviewComment,
        TimelineEvent, User,
    },
};
use render::{
    diff::FileDiff,
    html::{Block, Image, Inline, Span, Style, parse},
    tasks,
};
use store::{ItemState, OutboxEntry, OutboxState, Store};
use sync::{
    Action, Edit, Remark, Suggestion, Verdict,
    actions::RunChange,
    agents,
    attachments::attachments,
    comment_tools::{self, Minimized},
    editing,
    reviews::PendingChange,
    wants,
};
use ui::Octicon;

use super::pending::{self, Pending};

/// Which conversation, and as whom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    pub account: u64,
    pub repo: String,
    pub number: u64,
    pub is_pull: bool,
}

#[derive(Default)]
pub struct Model {
    pub pull: Option<PullRequest>,
    pub issue: Option<Issue>,
    pub extra: PullExtraRepo,
    /// Where the commits were deployed, as GitHub answered.
    pub deployed: Option<serde_json::Value>,
    pub templates: Option<RepoTemplates>,
    pub issue_types: Vec<OrgIssueType>,
    pub parent_issue: Option<Issue>,
    pub sub_issues: Vec<Issue>,
    /// What only GraphQL says about an issue.
    pub links: Option<IssueExtra>,
    pub suggestions: Vec<IssueSuggestion>,
    pub documents: Vec<Document>,
    pub fields: Option<IssueFields>,
    pub branches: Option<Vec<Branch>>,
    /// Potential assignees cached in the store, loaded off the UI thread for composer completions.
    pub assignees: Vec<User>,
    pub entries: Vec<Entry>,
    /// The key of each entry.
    pub keys: Vec<u64>,
    /// Comments on lines, in the order GitHub lists them.
    pub threads: Vec<LineThread>,
    pub checks: Vec<Check>,
    pub blockers: super::blockers::Blockers,
    pub merge_track: Option<sync::stacks::MergeTrack>,
    /// At most 2 open pull requests whose head branch is this pull request's non-default base branch.
    pub parent_candidates: Vec<PullRequest>,
    pub parent_stacks: Option<Vec<github::stacks::RestStack>>,
    pub viewed: HashSet<String>,
    /// Edits that GitHub refused and that have no place of their own in the conversation.
    pub refused: Vec<OutboxEntry>,
    /// Comments of the review that the user is writing, and those of them that GitHub refused.
    pub pending: Vec<Pending>,
    /// How many comments the review has, also those that don't show.
    pub pending_count: u64,
    /// Whether the user has a review that isn't submitted.
    pub reviewing: bool,
    /// That review ended on github.com, and waiting comments started another.
    pub restarted: bool,
    pub merging: bool,
    pub reverting: bool,
    /// Head SHA of a rebase update currently waiting in the outbox.
    pub rebasing_head: Option<String>,
    /// It is being deleted or moved.
    pub leaving: Option<sync::issue_fate::IssueFate>,
    /// Task list items that are becoming sub-issues.
    pub converting: Vec<String>,
    /// Whether Copilot watches this. The outer one is `None` where it can't, or while nobody knows.
    pub watched: Option<Option<AgentMerge>>,
    /// Comments whose suggestion is on its way to GitHub.
    pub committing: HashSet<u64>,
    /// Who wrote each submitted review, by its id.
    pub reviewers: HashMap<u64, String>,
    /// The user's id.
    pub me: u64,
    /// The commit that the user reviewed last.
    pub reviewed: Option<String>,
    /// Everything with reactions, by GraphQL id, and how many it has. Without waiting edits.
    pub reacted: Vec<(String, Reactions)>,
    /// Comments that REST doesn't call hidden even if they are, by GraphQL id.
    pub maybe_hidden: Vec<String>,
    /// Comments and threads that a change is about which GitHub hasn't confirmed, or refused.
    pub busy: HashSet<Remark>,
    pub busy_threads: HashSet<String>,
    /// Every page of the timeline is here.
    pub whole: bool,
    parsed: HashMap<u64, (u64, Arc<Text>)>,
}

pub enum Entry {
    Post(Box<Post>),
    Note(Note),
    Commit {
        sha: String,
        title: String,
        /// The message after its first line.
        body: String,
        /// As in the commit. The person is only known if GitHub knows the address.
        author: String,
        user: Option<User>,
        checks: Option<CheckState>,
        when: String,
    },
    /// Index into `threads`.
    Thread(usize),
}

/// Something someone wrote.
#[derive(Clone)]
pub struct Post {
    /// Stays the same while the page changes around it.
    pub key: u64,
    /// `None` for what isn't on GitHub yet.
    pub on: Option<Remark>,
    pub user: User,
    /// Such as `MEMBER`. Empty for people without a role.
    pub role: String,
    pub when: String,
    pub edited: bool,
    pub blocks: Arc<Text>,
    /// The Markdown it was written in.
    pub source: String,
    pub reactions: Reactions,
    /// GraphQL's id for it.
    pub node: String,
    /// The user's own reactions, by REST's names.
    pub mine: Vec<&'static str>,
    /// What a suggestion in it would replace.
    pub lines: Option<Lines>,
    pub url: String,
    /// The edit that brings it to GitHub, if it isn't there yet.
    pub waiting: Option<OutboxEntry>,
    /// Why it is hidden, such as `off-topic`.
    pub hidden: Option<String>,
    /// Who pinned it to the issue.
    pub pinned: Option<String>,
}

/// A text that is taken apart when it is first looked at. Most of a long conversation never is.
pub struct Text {
    html: Mutex<Option<String>>,
    blocks: OnceLock<Vec<Block>>,
}

impl Text {
    fn later(html: &str) -> Self {
        Self { html: Mutex::new(Some(html.into())), blocks: OnceLock::new() }
    }

    fn read(&self) {
        let _ = &**self;
    }

    #[cfg(test)]
    pub(super) fn is_read(&self) -> bool {
        self.blocks.get().is_some()
    }
}

impl From<Vec<Block>> for Text {
    fn from(blocks: Vec<Block>) -> Self {
        Self { html: Mutex::default(), blocks: blocks.into() }
    }
}

impl Default for Text {
    fn default() -> Self {
        vec![].into()
    }
}

impl Deref for Text {
    type Target = Vec<Block>;

    fn deref(&self) -> &Vec<Block> {
        self.blocks.get_or_init(|| {
            let html = self.html.lock().ok().and_then(|mut html| html.take());
            parse(&html.unwrap_or_default())
        })
    }
}

/// Lines of the new version of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lines {
    /// The commit that the numbers are about.
    pub commit: String,
    pub from: u32,
    pub to: u32,
}

/// One line about something that happened.
pub struct Note {
    pub icon: Octicon,
    pub tone: Tone,
    pub user: Option<User>,
    pub text: Vec<Piece>,
    pub when: String,
    event: String,
    /// A review whose verdict still counts, by its id.
    pub verdict: Option<u64>,
    /// The review that this line tells about.
    pub review: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Good,
    Bad,
    Done,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Text(String),
    Strong(String),
    Label(Label),
    Struck(String),
    Link { text: String, url: String },
}

/// A discussion about lines of a file.
pub struct LineThread {
    /// GitHub's id, once the request that knows it has answered.
    pub id: Option<String>,
    /// The first comment's id.
    pub root: u64,
    pub path: String,
    pub line: Option<u32>,
    pub old_side: bool,
    pub resolved: bool,
    pub outdated: bool,
    pub can_resolve: bool,
    pub hunk: FileDiff,
    pub posts: Vec<Post>,
    /// Where it was started: the commit, and the line in that commit's file.
    pub first_commit: String,
    pub first_line: Option<u32>,
    review: Option<u64>,
}

pub struct Check {
    /// Check run id when this check can be asked to run again (completed, not from GitHub Actions).
    pub rerequest_id: Option<u64>,
    pub name: String,
    pub outcome: Outcome,
    /// What the service says about it.
    pub detail: String,
    pub url: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

/// In the order they are listed: what needs attention first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    Failed,
    Running,
    Queued,
    Neutral,
    Skipped,
    Passed,
}

fn dismissal(who: Option<&String>, why: Option<&str>) -> Vec<Piece> {
    let mut pieces = match who {
        Some(who) => vec![text("dismissed the review by"), strong(who)],
        None => vec![text("dismissed a review")],
    };
    pieces.extend(why.filter(|why| !why.trim().is_empty()).map(|why| text(format!("because: {why}"))));
    pieces
}

fn text(s: impl Into<String>) -> Piece {
    Piece::Text(s.into())
}
fn strong(s: impl Into<String>) -> Piece {
    Piece::Strong(s.into())
}

/// Enough of a commit's id to recognize it.
pub fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// Text that GitHub hasn't rendered yet. Pictures show already.
fn plain(body: &str) -> Vec<Block> {
    let text =
        |text: &str| (!text.is_empty()).then(|| Inline::Text(Span { text: text.into(), style: Style::default() }));
    let para = |para: &str| {
        let mut parts = vec![];
        for line in para.lines() {
            if !parts.is_empty() {
                parts.push(Inline::Break);
            }
            let mut from = 0;
            for file in attachments(line) {
                parts.extend(text(&line[from..file.at.start]));
                parts.push(if file.is_video() {
                    Inline::Text(Span { text: file.name.clone(), style: Style { code: true, ..Default::default() } })
                } else {
                    Inline::Image(Image { src: file.url(), alt: file.alt.clone(), ..Default::default() })
                });
                from = file.at.end;
            }
            parts.extend(text(&line[from..]));
        }
        Block::Para { text: parts, align: Default::default() }
    };
    body.replace("\r\n", "\n").split("\n\n").filter(|p| !p.trim().is_empty()).map(para).collect()
}

impl Outcome {
    fn of_run(status: &str, conclusion: Option<&str>) -> Self {
        match (status, conclusion) {
            ("completed", Some("success")) => Self::Passed,
            ("completed", Some("skipped")) => Self::Skipped,
            ("completed", Some("neutral" | "stale")) => Self::Neutral,
            ("completed", _) => Self::Failed,
            ("in_progress", _) => Self::Running,
            _ => Self::Queued,
        }
    }

    fn of_status(state: &str) -> Self {
        match state {
            "success" => Self::Passed,
            "pending" => Self::Running,
            _ => Self::Failed,
        }
    }
}

impl Post {
    fn waiting(entry: &OutboxEntry, body: &str, me: &User) -> Self {
        Self {
            user: me.clone(),
            blocks: Arc::new(plain(body).into()),
            waiting: Some(entry.clone()),
            hidden: None,
            pinned: None,
            ..Self::own(1 << 60 | entry.id as u64, body.into())
        }
    }

    /// Whether its boxes are the ones in `source`, so that a click on one can change it there. A text
    /// whose files are still on their way goes to GitHub in another way, so it has to wait.
    pub fn tickable(&self) -> bool {
        if matches!(self.on, None | Some(Remark::Review(_))) || self.waiting.is_some() {
            return false;
        }
        let drawn = tasks::drawn(&self.blocks);
        !drawn.is_empty() && attachments(&self.source).is_empty() && drawn == tasks::ticked(&self.source)
    }

    /// Something of the user's that nobody else sees yet.
    pub(super) fn own(key: u64, source: String) -> Self {
        Self {
            key,
            on: None,
            user: User::default(),
            role: String::new(),
            when: String::new(),
            edited: false,
            blocks: Arc::default(),
            source,
            reactions: Reactions::default(),
            node: String::new(),
            mine: vec![],
            lines: None,
            url: String::new(),
            waiting: None,
            hidden: None,
            pinned: None,
        }
    }
}

/// A review that isn't on GitHub yet, as text.
fn review_text<'a>(verdict: Verdict, comments: usize, bodies: impl Iterator<Item = &'a String>) -> String {
    let what = match verdict {
        Verdict::Approve => "Approval",
        Verdict::RequestChanges => "Request for changes",
        Verdict::Comment => "Review",
    };
    let count = match comments {
        0 => String::new(),
        1 => " with 1 comment on the code".into(),
        n => format!(" with {n} comments on the code"),
    };
    let mut all = format!("{what}{count}");
    for part in bodies.filter(|part| !part.trim().is_empty()) {
        all.push_str("\n\n");
        all.push_str(part);
    }
    all
}

struct Loader<'a> {
    old: Option<&'a Model>,
    model: Model,
}

impl Loader<'_> {
    /// Parsing is skipped for text that is still the same as last time.
    fn blocks(&mut self, key: u64, html: Option<&str>, source: &str) -> Arc<Text> {
        let mut hasher = DefaultHasher::new();
        (html, source).hash(&mut hasher);
        let hash = hasher.finish();
        let known = self.old.and_then(|m| m.parsed.get(&key)).filter(|(h, _)| *h == hash);
        let blocks = known.map(|(_, blocks)| blocks.clone()).unwrap_or_else(|| {
            Arc::new(match html {
                Some(html) => Text::later(html),
                None => plain(source).into(),
            })
        });
        self.model.parsed.insert(key, (hash, blocks.clone()));
        blocks
    }

    fn pending(&mut self, store: &Store, subject: &Subject, me: &User) {
        let mut model = std::mem::take(&mut self.model);
        pending::load(store, subject, &mut model, me, |model, key, html, source| {
            std::mem::swap(&mut self.model, model);
            let blocks = self.blocks(key, html, source);
            std::mem::swap(&mut self.model, model);
            blocks
        });
        self.model = model;
    }

    fn description(&mut self) -> Option<Post> {
        type Text = (Option<User>, String, String, Option<String>, Option<String>, String);
        let (user, role, when, html, body, url): Text = match (&self.model.pull, &self.model.issue) {
            (Some(p), _) => (
                p.user.clone(),
                p.author_association.clone(),
                p.created_at.clone(),
                p.body_html.clone(),
                p.body.clone(),
                p.html_url.clone(),
            ),
            (_, Some(i)) => (
                i.user.clone(),
                i.author_association.clone(),
                i.created_at.clone(),
                i.body_html.clone(),
                i.body.clone(),
                i.html_url.clone(),
            ),
            _ => return None,
        };
        let source = body.unwrap_or_default();
        let blocks = self.blocks(0, html.as_deref(), &source);
        Some(Post {
            key: 0,
            on: Some(Remark::Description),
            user: user.unwrap_or_else(ghost),
            role,
            when,
            edited: false,
            blocks,
            source,
            reactions: self.model.issue.as_ref().map(|i| i.reactions.clone()).unwrap_or_default(),
            node: self.model.issue.as_ref().map(|i| i.node_id.clone()).unwrap_or_default(),
            mine: vec![],
            lines: None,
            url,
            waiting: None,
            hidden: None,
            pinned: None,
        })
    }

    fn event_post(&mut self, event: &TimelineEvent, key: u64, on: Option<Remark>) -> Post {
        let source = event.body.clone().unwrap_or_default();
        let blocks = self.blocks(key, event.body_html.as_deref(), &source);
        let edited = on.is_some() && event.updated_at.as_deref().is_some_and(|at| at > event.when());
        Post {
            key,
            on,
            user: event.user.clone().or(event.actor.clone()).unwrap_or_else(ghost),
            role: event.author_association.clone().unwrap_or_default(),
            when: event.when().into(),
            edited,
            blocks,
            source,
            reactions: event.reactions.clone().unwrap_or_default(),
            node: event.node_id.clone().unwrap_or_default(),
            mine: vec![],
            lines: None,
            url: event.html_url.clone().unwrap_or_default(),
            waiting: None,
            hidden: event.minimized.as_ref().map(why_hidden),
            pinned: event.pin.as_ref().map(|pin| pin.pinned_by.clone().unwrap_or_else(ghost).login),
        }
    }

    fn threads(&mut self, comments: Vec<ReviewComment>) {
        // Whether REST lists them isn't documented. They show as what they are.
        let pending: HashSet<u64> = self.model.pending.iter().filter_map(|p| p.number).collect();
        for c in comments.into_iter().filter(|c| !pending.contains(&c.id)) {
            let key = 2 << 60 | c.id;
            let blocks = self.blocks(key, c.body_html.as_deref(), &c.body);
            let new_side = c.side.as_deref() == Some("RIGHT") && c.start_side.as_deref().is_none_or(|s| s == "RIGHT");
            let lines = c.line.filter(|_| new_side && c.subject_type.as_deref() != Some("file")).map(|to| Lines {
                commit: c.commit_id.clone(),
                from: c.start_line.unwrap_or(to) as u32,
                to: to as u32,
            });
            let post = Post {
                key,
                on: Some(Remark::ReviewComment(c.id)),
                user: c.user.unwrap_or_else(ghost),
                role: c.author_association,
                edited: c.updated_at > c.created_at,
                when: c.created_at,
                blocks,
                source: c.body,
                reactions: c.reactions,
                node: c.node_id,
                mine: vec![],
                lines,
                url: c.html_url,
                waiting: None,
                hidden: None,
                pinned: None,
            };
            let threads = &mut self.model.threads;
            if let Some(thread) = c.in_reply_to_id.and_then(|to| threads.iter_mut().find(|t| t.root == to)) {
                thread.posts.push(post);
                continue;
            }
            threads.push(LineThread {
                id: None,
                root: c.id,
                path: c.path,
                line: c.line.or(c.original_line).map(|l| l as u32),
                old_side: c.side.as_deref() == Some("LEFT"),
                resolved: false,
                // GitHub drops the line once the code under it is gone.
                outdated: c.line.is_none() && c.subject_type.as_deref() != Some("file"),
                can_resolve: false,
                hunk: FileDiff::parse(c.diff_hunk.into()),
                posts: vec![post],
                first_commit: c.original_commit_id,
                first_line: c.original_line.map(|l| l as u32),
                review: c.pull_request_review_id,
            });
        }
        if let Some(extra) = &self.model.extra.pull_request {
            for known in extra.review_threads.iter() {
                let Some(first) = known.comments.iter().next().map(|c| c.database_id) else { continue };
                if let Some(thread) = self.model.threads.iter_mut().find(|t| t.root == first) {
                    thread.id = Some(known.id.clone());
                    thread.resolved = known.is_resolved;
                    thread.outdated = known.is_outdated;
                    thread.can_resolve = known.viewer_can_resolve || known.viewer_can_unresolve;
                }
            }
        }
    }

    fn timeline(&mut self, events: Vec<TimelineEvent>, subject: &Subject) {
        let reviews = events.iter().filter(|event| event.event == "reviewed");
        self.model.reviewers = reviews.filter_map(|e| Some((e.id?, e.user.as_ref()?.login.clone()))).collect();
        for event in &events {
            match event.event.as_str() {
                "commented" => {
                    let id = event.id.unwrap_or_default();
                    let post = self.event_post(event, 5 << 60 | id, Some(Remark::Comment(id)));
                    self.model.entries.push(Entry::Post(post.into()));
                }
                "committed" => {
                    let message = event.message.as_deref().unwrap_or_default();
                    let (title, body) = message.split_once('\n').unwrap_or((message, ""));
                    let sha = event.sha.clone().unwrap_or_default();
                    let known = self.model.extra.pull_request.as_ref();
                    let known = known.and_then(|e| e.commits.iter().map(|c| &c.commit).find(|c| c.oid == sha));
                    let user = known.and_then(|c| c.author.as_ref()?.user.as_ref()).map(|u| User {
                        id: u.database_id.unwrap_or_default(),
                        login: u.login.clone(),
                        avatar_url: u.avatar_url.clone(),
                        ..Default::default()
                    });
                    self.model.entries.push(Entry::Commit {
                        checks: known
                            .and_then(|c| c.status_check_rollup.as_ref())
                            .map(|checks| CheckState::of(&checks.state)),
                        sha,
                        title: title.trim_end().into(),
                        body: body.trim().into(),
                        author: event.author.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
                        user,
                        when: event.when().into(),
                    });
                }
                "reviewed" if event.state.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("pending")) => {}
                "reviewed" => {
                    if event.user.as_ref().is_some_and(|u| u.id == self.model.me) && event.commit_id.is_some() {
                        self.model.reviewed.clone_from(&event.commit_id);
                    }
                    self.review(event);
                }
                _ => {
                    let entries = &mut self.model.entries;
                    let Some(mut note) = note(event, subject) else { continue };
                    if let Some(gone) = &event.dismissed_review {
                        let who = self.model.reviewers.get(&gone.review_id);
                        note.text = dismissal(who, gone.dismissal_message.as_deref());
                    }
                    // Several labels in one go read better as one line.
                    if let Some(Entry::Note(last)) = entries.last_mut()
                        && matches!(note.event.as_str(), "labeled" | "unlabeled")
                        && last.event == note.event
                        && last.user.as_ref().map(|u| u.id) == note.user.as_ref().map(|u| u.id)
                    {
                        last.text.extend(note.text.into_iter().filter(|p| matches!(p, Piece::Label(_))));
                        continue;
                    }
                    // Merging closes. Saying it twice helps nobody.
                    let merged = matches!(entries.last(), Some(Entry::Note(n)) if n.event == "merged");
                    if note.event != "closed" || !merged {
                        entries.push(Entry::Note(note));
                    }
                }
            }
        }
    }

    fn review(&mut self, event: &TimelineEvent) {
        let id = event.id.unwrap_or_default();
        let threads: Vec<_> =
            (0..self.model.threads.len()).filter(|&i| self.model.threads[i].review == Some(id)).collect();
        let empty = event.body.as_deref().is_none_or(|b| b.trim().is_empty());
        let state = event.state.as_deref().unwrap_or_default().to_lowercase();
        // GitHub wraps every reply to a thread in a review of its own.
        if empty && threads.is_empty() && state == "commented" {
            return;
        }
        let (icon, tone, what) = match state.as_str() {
            "approved" => (Octicon::Check, Tone::Good, "approved these changes"),
            "changes_requested" => (Octicon::FileDiff, Tone::Bad, "requested changes"),
            "dismissed" => (Octicon::Eye, Tone::Plain, "left a review that was dismissed"),
            _ => (Octicon::Eye, Tone::Plain, "reviewed"),
        };
        self.model.entries.push(Entry::Note(Note {
            icon,
            tone,
            user: event.user.clone(),
            text: vec![text(what)],
            when: event.when().into(),
            event: "reviewed".into(),
            verdict: matches!(state.as_str(), "approved" | "changes_requested").then_some(id),
            review: Some(id),
        }));
        if !empty {
            let post = self.event_post(event, 3 << 60 | id, Some(Remark::Review(id)));
            self.model.entries.push(Entry::Post(post.into()));
        }
        self.model.entries.extend(threads.into_iter().map(Entry::Thread));
    }

    /// Shows an edit that hasn't reached GitHub, or was refused.
    fn waiting(&mut self, entry: OutboxEntry, edit: Edit, me: &User) {
        let failed = entry.state == OutboxState::Failed;
        let model = &mut self.model;
        match edit {
            Edit::Comment { body } => model.entries.push(Entry::Post(Post::waiting(&entry, &body, me).into())),
            Edit::Reply { to, body } => {
                let post = Post::waiting(&entry, &body, me);
                match model.threads.iter_mut().find(|t| t.root == to) {
                    Some(thread) => thread.posts.push(post),
                    None => model.entries.push(Entry::Post(post.into())),
                }
            }
            Edit::FileComment { path, body, .. } => {
                let all = format!("Comment on `{path}`\n\n{body}");
                model.entries.push(Entry::Post(Post::waiting(&entry, &all, me).into()));
            }
            Edit::Review { verdict, body, comments, .. } => {
                let bodies = std::iter::once(&body).chain(comments.iter().map(|c| &c.body));
                let all = review_text(verdict, comments.len(), bodies);
                model.entries.push(Entry::Post(Post::waiting(&entry, &all, me).into()));
            }
            // The text must not get lost with the change.
            Edit::Pending(PendingChange::Add { .. }) => {}
            Edit::Pending(PendingChange::Submit { verdict, body, count, .. }) => {
                let all = review_text(verdict, count as usize, std::iter::once(&body));
                model.entries.push(Entry::Post(Post::waiting(&entry, &all, me).into()));
            }
            Edit::Pending(PendingChange::Change { body, .. }) if failed && !body.is_empty() => {
                model.entries.push(Entry::Post(Post::waiting(&entry, &body, me).into()));
            }
            _ if failed => model.refused.push(entry),
            Edit::Fate(fate) => model.leaving = Some(fate),
            Edit::Task { title } => model.converting.push(title),
            Edit::ChangeComment { on, body, .. } => {
                for post in posts(model).filter(|p| p.on == Some(on)) {
                    post.blocks = Arc::new(plain(&body).into());
                    post.source.clone_from(&body);
                }
            }
            Edit::Tick(tick) => {
                for post in posts(model).filter(|p| p.on == Some(tick.on)) {
                    let mut blocks = post.blocks.to_vec();
                    match tick.to {
                        Some(to) => tasks::move_drawn(&mut blocks, tick.index, to),
                        None => tasks::toggle_drawn(&mut blocks, tick.index),
                    }
                    post.blocks = Arc::new(blocks.into());
                    post.source.clone_from(&tick.after);
                }
            }
            Edit::Hide { on, reason, .. } => {
                let hidden = reason.map(|reason| why_hidden(&MinimizedFor { reason: Some(reason) }));
                posts(model).filter(|p| p.on == Some(on)).for_each(|post| post.hidden.clone_from(&hidden));
            }
            Edit::PinComment { comment, pinned } => {
                for post in posts(model) {
                    let this = post.on == Some(Remark::Comment(comment));
                    if this || pinned {
                        post.pinned = (this && pinned).then(|| me.login.clone());
                    }
                }
            }
            Edit::DeleteComment { on } => {
                model.entries.retain(|e| !matches!(e, Entry::Post(p) if p.on == Some(on)));
                model.threads.iter_mut().for_each(|t| t.posts.retain(|p| p.on != Some(on)));
            }
            Edit::State { open, reason } => {
                let state = if open { "open" } else { "closed" };
                if let Some(pull) = &mut model.pull {
                    pull.state = state.into();
                }
                if let Some(issue) = &mut model.issue {
                    issue.state = state.into();
                    issue.state_reason = reason;
                }
            }
            Edit::Title { title } => {
                if let Some(pull) = &mut model.pull {
                    pull.title.clone_from(&title);
                }
                if let Some(issue) = &mut model.issue {
                    issue.title = title;
                }
            }
            Edit::Merge { .. } | Edit::MergeAsync { .. } => model.merging = true,
            Edit::Revert { .. } => model.reverting = true,
            Edit::Resolve { thread, resolved } => {
                for t in model.threads.iter_mut().filter(|t| t.id.as_deref() == Some(&thread)) {
                    t.resolved = resolved;
                }
            }
            Edit::Viewed { path, viewed: true, .. } => drop(model.viewed.insert(path)),
            Edit::Viewed { path, viewed: false, .. } => drop(model.viewed.remove(&path)),
            Edit::Draft { draft, .. } => {
                if let Some(pull) = &mut model.pull {
                    pull.draft = draft;
                }
            }
            Edit::MaintainerCanModify { allowed } => {
                if let Some(pull) = &mut model.pull {
                    pull.maintainer_can_modify = allowed;
                }
            }
            Edit::RebaseBranch { expected_head, .. } => model.rebasing_head = Some(expected_head),
            Edit::Archive { archived, .. } => {
                if let Some(extra) = &mut model.extra.pull_request {
                    extra.is_archived = archived;
                }
                if archived {
                    if let Some(pull) = &mut model.pull
                        && pull.is_open()
                    {
                        pull.state = "closed".into();
                    }
                    if let Some(issue) = &mut model.issue
                        && issue.is_open()
                    {
                        issue.state = "closed".into();
                    }
                }
            }
            Edit::AutoMerge { method, .. } => {
                if let Some(extra) = &mut model.extra.pull_request {
                    extra.auto_merge_request =
                        method.map(|merge_method| github::graph::AutoMergeRequest { merge_method });
                }
            }
            Edit::Queue { queued, .. } => {
                if let Some(extra) = &mut model.extra.pull_request {
                    extra.is_in_merge_queue = queued;
                    extra.merge_queue_entry = None;
                }
            }
            Edit::React { on, content, remove, .. } => {
                let Some((content, ..)) = REACTIONS.into_iter().find(|(name, ..)| *name == content) else { return };
                for post in posts(model).filter(|p| p.on == Some(on)) {
                    if let Some(count) = reaction_mut(&mut post.reactions, content) {
                        *count = if remove { count.saturating_sub(1) } else { *count + 1 };
                    }
                    post.mine.retain(|c| *c != content);
                    post.mine.extend((!remove).then_some(content));
                }
            }
            Edit::Suggest(suggestion) => drop(model.committing.insert(suggestion.comment)),
            Edit::SuggestAll { items, .. } => model.committing.extend(items.iter().map(|item| item.comment)),
            // The saved pages already have these.
            Edit::Labels { .. }
            | Edit::Relabel { .. }
            | Edit::Assignees { .. }
            | Edit::Milestone { .. }
            | Edit::Pending(_)
            | Edit::Reviewers { .. }
            | Edit::Dismiss { .. }
            | Edit::AskCopilot { .. }
            | Edit::AgentMerge { .. }
            | Edit::Type { .. }
            | Edit::Lock { .. }
            | Edit::Subscribe { .. }
            | Edit::AddSubIssue { .. }
            | Edit::RemoveSubIssue { .. }
            | Edit::ChangeBase { .. }
            | Edit::UpdateBranch { .. }
            | Edit::DeleteBranch { .. }
            | Edit::RestoreBranch { .. }
            | Edit::Link(_)
            | Edit::Block { .. }
            | Edit::Pin { .. } => {}
        }
    }
}

impl Model {
    /// What each entry is known by while others come and go around it.
    fn find_keys(&self) -> Vec<u64> {
        let mut seen: HashMap<u64, u32> = HashMap::new();
        let keys = self.entries.iter().map(|entry| {
            let mut hasher = DefaultHasher::new();
            match entry {
                Entry::Post(post) => return post.key,
                // A bit that no post has: its first comment has a key of its own.
                Entry::Thread(t) => return 1 << 62 | self.threads[*t].root,
                Entry::Commit { sha, .. } => sha.hash(&mut hasher),
                Entry::Note(note) => {
                    (&note.event, &note.when, note.review, note.user.as_ref().map(|u| u.id)).hash(&mut hasher);
                }
            }
            // Someone who assigns three people does so three times in the same second.
            let twins = seen.entry(hasher.finish()).or_default();
            twins.hash(&mut hasher);
            *twins += 1;
            hasher.finish() | 1 << 63
        });
        keys.collect()
    }

    /// Reads the texts that will show, so that the page doesn't have to while it is drawn.
    pub(super) fn read_ahead(&self, mut hidden: super::gap::Hidden) {
        hidden.follow(&self.keys, self.whole);
        for (entry, _) in self.entries.iter().zip(&self.keys).filter(|(_, key)| !hidden.has(**key)) {
            match entry {
                Entry::Post(post) => post.blocks.read(),
                Entry::Thread(t) => self.threads[*t].posts.iter().for_each(|post| post.blocks.read()),
                _ => {}
            }
        }
    }

    pub fn post(&self, on: Remark) -> Option<&Post> {
        let entries = self.entries.iter().filter_map(|e| match e {
            Entry::Post(post) => Some(&**post),
            _ => None,
        });
        entries.chain(self.threads.iter().flat_map(|t| &t.posts)).find(|p| p.on == Some(on))
    }
}

fn posts(model: &mut Model) -> impl Iterator<Item = &mut Post> {
    let entries = model.entries.iter_mut().filter_map(|e| match e {
        Entry::Post(post) => Some(&mut **post),
        _ => None,
    });
    entries.chain(model.threads.iter_mut().flat_map(|t| t.posts.iter_mut()))
}

impl Loader<'_> {
    fn note_busy(&mut self, edit: &Edit) {
        let model = &mut self.model;
        match edit {
            Edit::ChangeComment { on, .. }
            | Edit::Hide { on, .. }
            | Edit::DeleteComment { on }
            | Edit::React { on, .. } => drop(model.busy.insert(*on)),
            Edit::Tick(tick) => drop(model.busy.insert(tick.on)),
            Edit::PinComment { comment, .. } => drop(model.busy.insert(Remark::Comment(*comment))),
            Edit::Suggest(suggestion) => drop(model.busy.insert(Remark::ReviewComment(suggestion.comment))),
            Edit::SuggestAll { items, .. } => {
                model.busy.extend(items.iter().map(|item| Remark::ReviewComment(item.comment)));
            }
            Edit::Resolve { thread, .. } => drop(model.busy_threads.insert(thread.clone())),
            _ => {}
        }
    }

    fn hidden_code_comments(&mut self, store: &Store, subject: &Subject) {
        let Subject { account, repo, number, .. } = subject;
        let saved: Option<HashMap<String, Vec<Option<Minimized>>>> =
            store.page_as(*account, &comment_tools::hidden(repo, *number, &[]).key()).ok().flatten();
        let known: HashMap<String, Minimized> =
            saved.into_iter().flatten().flat_map(|(_, list)| list).flatten().map(|m| (m.id.clone(), m)).collect();
        let mut asked = vec![];
        for post in posts(&mut self.model) {
            if !matches!(post.on, Some(Remark::ReviewComment(_) | Remark::Review(_))) || post.node.is_empty() {
                continue;
            }
            asked.push(post.node.clone());
            if let Some(known) = known.get(&post.node).filter(|known| known.is_minimized) {
                post.hidden = Some(why_hidden(&MinimizedFor { reason: known.minimized_reason.clone() }));
            }
        }
        self.model.maybe_hidden = asked;
    }

    /// The timeline says that this is a duplicate, but not of what.
    fn name_original(&mut self, subject: &Subject) {
        let Some(original) = self.model.links.as_ref().and_then(|links| links.duplicate_of.as_ref()) else { return };
        let repo = &original.repository.name_with_owner;
        let place = if *repo == subject.repo { "" } else { repo.as_str() };
        let link = Piece::Link {
            text: format!("{} {place}#{}", original.title, original.number),
            url: format!("https://github.com/{repo}/issues/{}", original.number),
        };
        let marked = self.model.entries.iter_mut().rev().find_map(|entry| match entry {
            Entry::Note(note) if note.event == "marked_as_duplicate" => Some(note),
            _ => None,
        });
        if let Some(note) = marked {
            note.text = vec![text("marked this issue as a duplicate of"), link];
        }
    }
}

/// An issue of GraphQL's as the REST API writes it, as far as the page needs it.
fn as_issue(linked: &LinkedIssue) -> Issue {
    Issue {
        node_id: linked.id.clone(),
        number: linked.number,
        title: linked.title.clone(),
        state: linked.state.to_lowercase(),
        state_reason: linked.state_reason.as_ref().map(|reason| reason.to_lowercase()),
        repository_url: format!("https://api.github.com/repos/{}", linked.repository.name_with_owner),
        ..Default::default()
    }
}

type Count = fn(&Reactions) -> u64;

/// GitHub's name for each reaction, what it looks like, and how to count it.
pub const REACTIONS: [(&str, &str, Count); 8] = [
    ("+1", "👍", |r| r.plus_one),
    ("-1", "👎", |r| r.minus_one),
    ("laugh", "😄", |r| r.laugh),
    ("hooray", "🎉", |r| r.hooray),
    ("confused", "😕", |r| r.confused),
    ("heart", "❤️", |r| r.heart),
    ("rocket", "🚀", |r| r.rocket),
    ("eyes", "👀", |r| r.eyes),
];

fn reaction_mut<'a>(r: &'a mut Reactions, content: &str) -> Option<&'a mut u64> {
    Some(match content {
        "+1" => &mut r.plus_one,
        "-1" => &mut r.minus_one,
        "laugh" => &mut r.laugh,
        "hooray" => &mut r.hooray,
        "confused" => &mut r.confused,
        "heart" => &mut r.heart,
        "rocket" => &mut r.rocket,
        "eyes" => &mut r.eyes,
        _ => return None,
    })
}

/// Stands in for deleted accounts, as on github.com.
fn why_hidden(hidden: &MinimizedFor) -> String {
    match hidden.reason.as_deref().unwrap_or("hidden").to_lowercase().replace(['-', '_'], " ") {
        reason if reason == "off topic" => "off-topic".into(),
        reason => reason,
    }
}

fn ghost() -> User {
    User { login: "ghost".into(), ..Default::default() }
}

fn note(event: &TimelineEvent, subject: &Subject) -> Option<Note> {
    use Octicon as O;
    use Tone::{Bad, Done, Good, Plain};
    let actor = event.actor.clone().or(event.user.clone());
    let who = |user: &Option<User>| strong(user.as_ref().map_or("someone", |u| &u.login));
    let commit = || -> Vec<Piece> {
        let Some(sha) = &event.commit_id else { return vec![] };
        let url = format!("https://github.com/{}/commit/{sha}", subject.repo);
        vec![Piece::Link { text: short(sha).into(), url }]
    };
    let this = if subject.is_pull { "this pull request" } else { "this issue" };
    let (icon, tone, pieces) = match event.event.as_str() {
        // These say nothing about the conversation itself.
        "subscribed" | "unsubscribed" | "mentioned" | "comment_deleted" | "user_blocked" => return None,
        "labeled" => (O::Tag, Plain, vec![text("added"), Piece::Label(event.label.clone()?)]),
        "unlabeled" => (O::Tag, Plain, vec![text("removed"), Piece::Label(event.label.clone()?)]),
        "assigned" if event.assignee.as_ref().map(|u| u.id) == actor.as_ref().map(|u| u.id) => {
            (O::Person, Plain, vec![text("self-assigned this")])
        }
        "assigned" => (O::Person, Plain, vec![text("assigned"), who(&event.assignee)]),
        "unassigned" => (O::Person, Plain, vec![text("unassigned"), who(&event.assignee)]),
        "milestoned" => (O::Milestone, Plain, vec![text("added this to"), strong(&event.milestone.as_ref()?.title)]),
        "demilestoned" => {
            (O::Milestone, Plain, vec![text("removed this from"), strong(&event.milestone.as_ref()?.title)])
        }
        "renamed" => {
            let rename = event.rename.as_ref()?;
            let title = vec![text("changed the title"), Piece::Struck(rename.from.clone()), strong(&rename.to)];
            (O::Pencil, Plain, title)
        }
        "review_requested" | "review_request_removed" => {
            let reviewer = event.requested_reviewer.as_ref().map(|u| &u.login);
            let reviewer = reviewer.or(event.requested_team.as_ref().map(|t| &t.name));
            let what = if event.event == "review_requested" { "requested a review from" } else { "no longer asks" };
            // GitHub leaves out teams you may not see.
            let who = reviewer.map_or(text("a team"), strong);
            let tail = (event.event != "review_requested").then(|| text("for a review"));
            (O::Eye, Plain, [text(what), who].into_iter().chain(tail).collect())
        }
        "review_dismissed" => (O::X, Plain, vec![text("dismissed a review")]),
        "merged" => {
            let mut pieces = vec![text("merged commit")];
            pieces.extend(commit());
            (O::GitMerge, Done, pieces)
        }
        "closed" => {
            let (icon, tone) = match (subject.is_pull, event.state_reason.as_deref()) {
                (true, _) => (O::GitPullRequestClosed, Bad),
                (_, Some("not_planned" | "duplicate")) => (O::Skip, Plain),
                _ => (O::IssueClosed, Done),
            };
            let mut pieces = vec![text(match event.state_reason.as_deref() {
                Some("not_planned") => "closed this as not planned",
                Some("duplicate") => "closed this as a duplicate",
                Some("completed") => "closed this as completed",
                _ => "closed this",
            })];
            if event.commit_id.is_some() {
                pieces.push(text("in"));
                pieces.extend(commit());
            }
            (icon, tone, pieces)
        }
        "reopened" => {
            (if subject.is_pull { O::GitPullRequest } else { O::IssueReopened }, Good, vec![text("reopened this")])
        }
        "head_ref_deleted" => (O::GitBranch, Plain, vec![text("deleted the branch")]),
        "head_ref_restored" => (O::GitBranch, Plain, vec![text("restored the branch")]),
        "head_ref_force_pushed" => {
            let mut pieces = vec![text("force-pushed the branch to")];
            pieces.extend(commit());
            (O::RepoPush, Plain, pieces)
        }
        "base_ref_changed" => (O::GitBranch, Plain, vec![text("changed the base branch")]),
        "base_ref_force_pushed" => (O::RepoPush, Plain, vec![text("force-pushed the base branch")]),
        "cross-referenced" => {
            let issue = event.source.as_ref()?.issue.as_ref()?;
            let name = issue.repo_full_name().filter(|r| *r != subject.repo).unwrap_or_default();
            let link =
                Piece::Link { text: format!("{} {name}#{}", issue.title, issue.number), url: issue.html_url.clone() };
            (O::CrossReference, Plain, vec![text("mentioned this in"), link])
        }
        "referenced" => {
            event.commit_id.as_ref()?;
            let mut pieces = vec![text("mentioned this in commit")];
            pieces.extend(commit());
            (O::GitCommit, Plain, pieces)
        }
        "ready_for_review" => (O::Eye, Plain, vec![text("marked this as ready for review")]),
        "convert_to_draft" | "converted_to_draft" => {
            (O::GitPullRequestDraft, Plain, vec![text("turned this into a draft")])
        }
        "locked" => (O::Lock, Plain, vec![text("locked the conversation")]),
        "unlocked" => (O::Unlock, Plain, vec![text("unlocked the conversation")]),
        "pinned" => (O::Pin, Plain, vec![text("pinned this")]),
        "unpinned" => (O::Pin, Plain, vec![text("unpinned this")]),
        "auto_merge_enabled" | "auto_squash_enabled" | "auto_rebase_enabled" => {
            (O::GitMerge, Plain, vec![text("turned on auto-merge")])
        }
        "auto_merge_disabled" => (O::GitMerge, Plain, vec![text("turned off auto-merge")]),
        "added_to_merge_queue" => (O::GitMergeQueue, Plain, vec![text("added this to the merge queue")]),
        "removed_from_merge_queue" => (O::GitMergeQueue, Plain, vec![text("removed this from the merge queue")]),
        "deployed" => (O::Rocket, Plain, vec![text("deployed this")]),
        "marked_as_duplicate" => (O::Duplicate, Plain, vec![text(format!("marked {this} as a duplicate"))]),
        "transferred" => (O::ArrowRight, Plain, vec![text("moved this here from another repository")]),
        "connected" => (O::Link, Plain, vec![text("linked something that closes this")]),
        "disconnected" => (O::Link, Plain, vec![text("removed a link from this")]),
        other => (O::DotFill, Plain, vec![text(other.replace('_', " "))]),
    };
    Some(Note {
        icon,
        tone,
        user: actor,
        text: pieces,
        when: event.when().into(),
        event: event.event.clone(),
        verdict: None,
        review: None,
    })
}

impl Model {
    /// Reads everything saved about a conversation. `old` lends its parsed text.
    pub fn load(store: &Store, subject: &Subject, me: &User, old: Option<&Self>) -> Self {
        let Subject { account, repo, number, is_pull } = subject;
        let (account, number) = (*account, *number);
        let pull = is_pull.then(|| store.page_as(account, &wants::pull(repo, number).key()).ok().flatten()).flatten();
        let mut loader = Loader {
            old,
            model: Self {
                me: me.id,
                pull,
                issue: store.page_as(account, &wants::issue(repo, number).key()).ok().flatten(),
                templates: store
                    .page_as::<RepoTemplatesAnswer>(account, &editing::templates(repo).key())
                    .ok()
                    .flatten()
                    .and_then(|a| a.repository),
                ..Default::default()
            },
        };
        if *is_pull {
            let deployed = sync::activity::pull_deployments(repo, number).key();
            loader.model.deployed = store.page_as(account, &deployed).ok().flatten();
            let extra: Option<PullExtraAnswer> =
                store.page_as(account, &wants::pull_extra(repo, number).key()).ok().flatten();
            loader.model.extra = extra.and_then(|e| e.repository).unwrap_or_default();
            if let Some(extra) = &loader.model.extra.pull_request {
                let viewed = extra.files.iter().filter(|f| f.viewer_viewed_state == "VIEWED");
                loader.model.viewed = viewed.map(|f| f.path.clone()).collect();
            }
            loader.pending(store, subject, me);
            let lines = store.list(account, &wants::review_comments(repo, number).key()).ok().flatten();
            loader.threads(lines.unwrap_or_default());
            loader.model.checks = checks(store, account, repo, loader.model.sha());
            loader.model.branches = store.list(account, &editing::branches(repo).key()).ok().flatten();
            loader.model.watched = store.page_as(account, &agents::agent_merge(repo, number).key()).ok().flatten();
            loader.model.merge_track = sync::stacks::MergeTrack::load(store, account, repo, number);
            let default_branch =
                loader.model.templates.as_ref().and_then(|t| t.default_branch_ref.as_ref()).map(|b| b.name.as_str());
            if let Some(pull) = &loader.model.pull
                && pull.is_open()
                && loader.model.extra.pull_request.as_ref().and_then(|e| e.stack.as_ref()).is_none()
                && let Some(def) = default_branch
                && !pull.base.name.is_empty()
                && pull.base.name != def
            {
                loader.model.parent_candidates = store
                    .page_as(account, &sync::stacks::parent_pull(repo, &pull.base.name).key())
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                if let Some(parent) = super::stack::unique_parent_pull(repo, pull, &loader.model.parent_candidates) {
                    loader.model.parent_stacks =
                        store.page_as(account, &sync::stacks::stacks_for(repo, parent).key()).ok().flatten();
                }
            }
            if let Some(pull) = &loader.model.pull
                && pull.is_open()
            {
                let base = &pull.base.name;
                let branch_rules = (!base.is_empty())
                    .then(|| {
                        store
                            .list::<serde_json::Value>(account, &sync::rulesets::branch_rules(repo, base).key())
                            .ok()
                            .flatten()
                    })
                    .flatten();
                let update_rule = (!base.is_empty())
                    .then(|| {
                        store
                            .page_as::<serde_json::Value>(account, &sync::rulesets::update_rule(repo, base).key())
                            .ok()
                            .flatten()
                    })
                    .flatten();
                let rulesets =
                    store.list::<serde_json::Value>(account, &sync::rulesets::rulesets(repo).key()).ok().flatten();
                let commits = store
                    .list::<github::models::CommitItem>(account, &wants::commits(repo, number).key())
                    .ok()
                    .flatten();
                let sha = loader.model.sha();
                let checks_loaded = !sha.is_empty()
                    && (store.page(account, &wants::check_runs(repo, sha).key()).ok().flatten().is_some()
                        && store.page(account, &wants::statuses(repo, sha).key()).ok().flatten().is_some());
                loader.model.blockers = super::blockers::compute(super::blockers::Inputs {
                    pull,
                    extra: loader.model.extra.pull_request.as_ref(),
                    checks: &loader.model.checks,
                    checks_loaded,
                    threads: &loader.model.threads,
                    branch_rules: branch_rules.as_deref(),
                    update_rule: update_rule.as_ref(),
                    rulesets: rulesets.as_deref(),
                    commits: commits.as_deref(),
                });
            }
        } else {
            let org = repo.split_once('/').map_or(repo.as_str(), |(o, _)| o);
            loader.model.issue_types =
                store.page_as(account, &editing::issue_types(org).key()).ok().flatten().unwrap_or_default();
            loader.model.parent_issue =
                store.page_as(account, &editing::parent_issue(repo, number).key()).ok().flatten();
            let links: Option<IssueExtraAnswer> =
                store.page_as(account, &wants::issue_extra(repo, number).key()).ok().flatten();
            let repository = links.and_then(|a| a.repository).unwrap_or_default();
            loader.model.extra.viewer_permission = repository.viewer_permission;
            loader.model.links = repository.issue;
            let suggestions: Option<IssueSuggestionsAnswer> =
                store.page_as(account, &wants::issue_suggestions(repo, number).key()).ok().flatten();
            loader.model.suggestions = suggestions.unwrap_or_default().read();
            loader.model.documents =
                store.list(account, &wants::issue_documents(repo, number).key()).ok().flatten().unwrap_or_default();
            let fields: Option<IssueFieldsAnswer> =
                store.page_as(account, &wants::issue_fields(repo, number).key()).ok().flatten();
            loader.model.fields = fields.and_then(|answer| answer.read(super::projects::THIS_ISSUE));
            // The newer of the two answers, with what the user just chose.
            if let Some(links) = &loader.model.links {
                loader.model.parent_issue = links.parent.as_ref().map(as_issue);
            }
            loader.model.sub_issues =
                store.list(account, &editing::sub_issues(repo, number).key()).ok().flatten().unwrap_or_default();
        }
        if let Some(post) = loader.description() {
            loader.model.entries.push(Entry::Post(post.into()));
        }
        let (events, whole) =
            store.list_so_far(account, &wants::timeline(repo, number).key()).ok().flatten().unwrap_or_default();
        loader.model.assignees =
            store.list(account, &editing::assignees(repo).key()).ok().flatten().unwrap_or_default();
        loader.model.whole = whole;
        loader.timeline(events, subject);
        loader.name_original(subject);
        loader.model.reacted = posts(&mut loader.model)
            .filter(|p| !p.node.is_empty() && p.reactions.total_count > 0)
            .map(|p| (p.node.clone(), p.reactions.clone()))
            .collect();
        let mine: Option<HashMap<String, Vec<Option<Reacted>>>> =
            store.page_as(account, &wants::my_reactions(repo, number, &[]).key()).ok().flatten();
        let mine: HashMap<String, Reacted> =
            mine.into_iter().flatten().flat_map(|(_, list)| list).flatten().map(|r| (r.id.clone(), r)).collect();
        for post in posts(&mut loader.model) {
            let Some(known) = mine.get(&post.node) else { continue };
            let own = |name: &str| known.reaction_groups.iter().any(|g| g.viewer_has_reacted && g.content == name);
            let names = REACTIONS
                .iter()
                .filter(|(name, _, count)| count(&post.reactions) > 0 && wants::reaction_enum(name).is_some_and(own));
            post.mine = names.map(|(name, ..)| *name).collect();
        }
        loader.hidden_code_comments(store, subject);
        for entry in store.outbox(Some(account)).unwrap_or_default() {
            match serde_json::from_str(&entry.action) {
                Ok(Action::Edit { repo: r, number: n, edit }) if (&r, n) == (repo, number) => {
                    loader.note_busy(&edit);
                    loader.waiting(entry, edit, me);
                }
                Ok(Action::Run { repo: r, change: RunChange::RerequestCheck { sha, .. } })
                    if r == *repo && sha == loader.model.sha() && entry.state == OutboxState::Failed =>
                {
                    loader.model.refused.push(entry);
                }
                _ => {}
            }
        }
        loader.model.keys = loader.model.find_keys();
        loader.model
    }

    /// The commit this shows.
    pub fn sha(&self) -> &str {
        self.pull.as_ref().map_or("", |p| &p.head.sha)
    }

    /// The change that the `block`th part of a comment suggests, if the user can commit it.
    pub fn suggestion(&self, post: &Post, block: usize) -> Option<Suggestion> {
        let (pull, extra) = (self.pull.as_ref()?, self.extra.pull_request.as_ref()?);
        let (Some(Remark::ReviewComment(comment)), Some(lines)) = (post.on, &post.lines) else { return None };
        let head = &pull.head;
        let repo = head.repo.as_ref()?.full_name.clone();
        if !pull.is_open() || !extra.viewer_can_apply_suggestion || repo.is_empty() {
            return None;
        }
        let thread = self.threads.iter().find(|t| t.posts.iter().any(|p| p.on == post.on))?;
        if thread.outdated || thread.resolved {
            return None;
        }
        // What gets committed is what was typed. It has to be what the page shows.
        let shown = |b: &&Block| matches!(b, Block::Suggestion { .. });
        let typed = sync::suggest::suggestions(&post.source);
        let Block::Suggestion { added, .. } = post.blocks.get(block)? else { return None };
        if typed.len() != post.blocks.iter().filter(shown).count() {
            return None;
        }
        let text = typed.into_iter().nth(post.blocks[..block].iter().filter(shown).count())?;
        let plain = |line: &Vec<Span>| line.iter().map(|s| s.text.as_str()).collect::<String>().trim().to_string();
        let added: Vec<String> = added.iter().map(plain).collect();
        let same = match &text {
            Some(text) => text.split('\n').map(str::trim).eq(added.iter().map(String::as_str)),
            None => added.is_empty(),
        };
        if !same {
            return None;
        }
        let User { login, id, .. } = &post.user;
        let mut message = format!("Apply suggestion from @{login}");
        if self.me != *id && *id != 0 {
            message.push_str(&format!("\n\nCo-authored-by: {login} <{id}+{login}@users.noreply.github.com>"));
        }
        Some(Suggestion {
            comment,
            thread: thread.id.clone().filter(|_| thread.can_resolve),
            repo,
            branch: head.name.clone(),
            path: thread.path.clone(),
            commit: lines.commit.clone(),
            from: lines.from,
            to: lines.to,
            text,
            message,
        })
    }

    pub fn title(&self) -> &str {
        match (&self.pull, &self.issue) {
            (Some(p), _) => &p.title,
            (_, Some(i)) => &i.title,
            _ => "",
        }
    }

    pub fn author(&self) -> Option<&User> {
        self.pull.as_ref().and_then(|p| p.user.as_ref()).or(self.issue.as_ref().and_then(|i| i.user.as_ref()))
    }

    pub fn labels(&self) -> &[Label] {
        match (&self.pull, &self.issue) {
            (Some(p), _) => &p.labels,
            (_, Some(i)) => &i.labels,
            _ => &[],
        }
    }

    pub fn assignees(&self) -> &[User] {
        match (&self.pull, &self.issue) {
            (Some(p), _) => &p.assignees,
            (_, Some(i)) => &i.assignees,
            _ => &[],
        }
    }

    pub fn milestone(&self) -> Option<&Milestone> {
        self.pull.as_ref().and_then(|p| p.milestone.as_ref()).or(self.issue.as_ref().and_then(|i| i.milestone.as_ref()))
    }

    pub fn locked(&self) -> bool {
        self.pull.as_ref().map(|p| p.locked).or(self.issue.as_ref().map(|i| i.locked)).unwrap_or(false)
    }

    /// Unique people who took part in this conversation.
    pub fn participants(&self) -> Vec<User> {
        let mut seen = HashSet::new();
        let mut people = Vec::new();
        let mut push = |user: &User| {
            if !user.login.is_empty() && seen.insert(user.login.to_lowercase()) {
                people.push(user.clone());
            }
        };
        if let Some(author) = self.author() {
            push(author);
        }
        for u in self.assignees() {
            push(u);
        }
        if let Some(pull) = &self.pull {
            for u in &pull.requested_reviewers {
                push(u);
            }
        }
        for entry in &self.entries {
            match entry {
                Entry::Post(p) => push(&p.user),
                Entry::Note(n) => {
                    if let Some(u) = &n.user {
                        push(u);
                    }
                }
                _ => {}
            }
        }
        for thread in &self.threads {
            for post in &thread.posts {
                push(&post.user);
            }
        }
        people
    }

    pub fn state(&self) -> ItemState {
        if let Some(p) = &self.pull {
            return match p {
                _ if p.is_merged() => ItemState::Merged,
                _ if !p.is_open() => ItemState::Closed,
                _ if p.draft => ItemState::Draft,
                _ => ItemState::Open,
            };
        }
        match &self.issue {
            Some(i) if i.is_open() => ItemState::Open,
            Some(i) if matches!(i.state_reason.as_deref(), Some("not_planned" | "duplicate")) => ItemState::NotPlanned,
            Some(_) => ItemState::Closed,
            None => ItemState::Unknown,
        }
    }
}

fn checks(store: &Store, account: u64, repo: &str, sha: &str) -> Vec<Check> {
    if sha.is_empty() {
        return vec![];
    }
    let runs: CheckRuns =
        store.page_as(account, &wants::check_runs(repo, sha).key()).ok().flatten().unwrap_or_default();
    let status: CombinedStatus =
        store.page_as(account, &wants::statuses(repo, sha).key()).ok().flatten().unwrap_or_default();
    let mut checks: Vec<_> = runs
        .check_runs
        .into_iter()
        .map(|run| Check {
            rerequest_id: super::checks::rerequest_id(&run),
            outcome: Outcome::of_run(&run.status, run.conclusion.as_deref()),
            detail: run.output.title.unwrap_or_default(),
            url: run.html_url.or(run.details_url),
            started_at: run.started_at,
            completed_at: run.completed_at,
            name: run.name,
        })
        .collect();
    checks.extend(status.statuses.into_iter().map(|s| Check {
        rerequest_id: None,
        outcome: Outcome::of_status(&s.state),
        detail: s.description.unwrap_or_default(),
        url: s.target_url,
        started_at: None,
        completed_at: None,
        name: s.context,
    }));
    checks.sort_by(|a, b| (a.outcome, &a.name).cmp(&(b.outcome, &b.name)));
    checks
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use sync::tasks::Tick;

    use super::*;

    fn entry(state: OutboxState) -> OutboxEntry {
        OutboxEntry { id: 1, account: 1, action: String::new(), state, error: None, created_at: 0 }
    }

    fn model(html: &str, source: &str) -> Model {
        let mut post = Post::waiting(&entry(OutboxState::Waiting), source, &User::default());
        (post.on, post.waiting, post.blocks) = (Some(Remark::Comment(5)), None, Arc::new(parse(html).into()));
        Model { entries: vec![Entry::Post(post.into())], ..Default::default() }
    }

    const HTML: &str = "<ul><li><input type=checkbox class=task-list-item-checkbox> a</li>\
                        <li><input type=checkbox class=task-list-item-checkbox checked> b</li></ul>";
    const SOURCE: &str = "- [ ] a\n- [x] b";

    #[test]
    fn boxes_can_be_clicked_only_where_the_source_has_the_same() {
        for (source, expected) in [
            (SOURCE, true),
            ("- [x] a\n- [x] b", false),
            ("- [ ] a", false),
            ("- [ ] a\n- [x] ![cat](oxel://0123456789abcdef/cat.png)", true),
        ] {
            let mut model = model(HTML, source);
            let tickable = posts(&mut model).next().unwrap().tickable();
            assert_eq!(tickable, expected && attachments(source).is_empty(), "{source}");
        }
        let mut none = model("<p>Text</p>", "Text");
        assert!(!posts(&mut none).next().unwrap().tickable());
    }

    #[test]
    fn every_entry_has_a_key_of_its_own_that_a_reload_keeps() {
        let events = || -> Vec<TimelineEvent> {
            let assigned = |who: &str| {
                serde_json::json!({
                    "event": "assigned", "created_at": "2026-12-20T00:00:00Z",
                    "actor": {"id": 1, "login": "mona", "avatar_url": ""},
                    "assignee": {"id": 2, "login": who, "avatar_url": ""},
                })
            };
            let comment = serde_json::json!({"event": "commented", "id": 7, "body": "Hi"});
            let review = serde_json::json!({"event": "reviewed", "id": 9, "state": "commented"});
            let events = [assigned("a"), assigned("b"), assigned("c"), comment, review];
            serde_json::from_value(events.into()).unwrap()
        };
        let keys = || {
            let mut loader = Loader { old: None, model: Model::default() };
            // Its first comment has the number of the comment in the conversation.
            let on_code =
                serde_json::json!([{"id": 7, "pull_request_review_id": 9, "body": "On code", "path": "a.rs"}]);
            loader.threads(serde_json::from_value(on_code).unwrap());
            loader.timeline(events(), &Subject { account: 1, repo: "o/r".into(), number: 7, is_pull: true });
            let mut posts: Vec<u64> = posts(&mut loader.model).map(|post| post.key).collect();
            posts.dedup();
            assert_eq!(posts.len(), 2);
            loader.model.find_keys()
        };
        let first = keys();
        assert_eq!(first.len(), 6);
        assert_eq!(first.iter().collect::<HashSet<_>>().len(), 6);
        assert_eq!(first, keys());
    }

    #[test]
    fn the_timeline_names_what_this_is_a_duplicate_of() {
        let note = |event: &str| {
            Entry::Note(Note {
                icon: Octicon::Duplicate,
                tone: Tone::Plain,
                user: None,
                text: vec![],
                when: String::new(),
                event: event.into(),
                verdict: None,
                review: None,
            })
        };
        let original = LinkedIssue { number: 9, title: "Launch plan".into(), ..Default::default() };
        let links = IssueExtra { duplicate_of: Some(original), ..Default::default() };
        let entries = vec![note("marked_as_duplicate"), note("marked_as_duplicate"), note("closed")];
        let mut loader = Loader { old: None, model: Model { links: Some(links), entries, ..Default::default() } };
        loader.name_original(&Subject { account: 1, repo: "o/r".into(), number: 7, is_pull: false });
        let named = loader.model.entries.iter().map(|entry| match entry {
            Entry::Note(note) => note.text.iter().any(|p| matches!(p, Piece::Link { text, .. } if text.contains("#9"))),
            _ => false,
        });
        // Only the last mark is about the original that counts now.
        assert_eq!(named.collect::<Vec<_>>(), [false, true, false]);
    }

    #[test]
    fn a_tick_shows_before_it_is_sent_and_goes_when_refused() {
        let after = tasks::toggle_task(SOURCE, 0).unwrap();
        let tick = Tick { on: Remark::Comment(5), index: 0, to: None, before: SOURCE.into(), after };
        for (state, expected) in [(OutboxState::Waiting, [true, true]), (OutboxState::Failed, [false, true])] {
            let mut loader = Loader { old: None, model: model(HTML, SOURCE) };
            loader.waiting(entry(state), Edit::Tick(tick.clone()), &User::default());
            assert_eq!(loader.model.refused.len(), usize::from(state == OutboxState::Failed));
            let post = posts(&mut loader.model).next().unwrap();
            assert_eq!(tasks::drawn(&post.blocks), expected);
            assert_eq!(tasks::ticked(&post.source), expected);
            assert!(post.tickable());
        }
    }
}
