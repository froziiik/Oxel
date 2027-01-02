//! How the hover cards look.

use github::{
    cards::{Card, CommitCard, LabelCard, MilestoneCard, PersonCard, RepoCard, TeamCard, ThreadCard, ThreadState},
    models::Label,
};
use gpui_kit::{prelude::*, *};
use store::ItemState;
use sync::Action;
use ui::{ActiveLook, Button, Octicon, Palette, Selectable, color, octicon, time};

use crate::{
    Route, avatar,
    bits::{
        code_title_with, has_profile, hstack, label_chip, language_dot, leads_to, line_counts, one_line, strong, tag,
        vstack,
    },
    code::format_count,
    hub, picture,
    sign_in::SignInAgain,
    thread::state_icon,
};

/// Draws a hover card with any refused-action `banners` at the bottom.
pub(super) fn card(account: u64, card: &Card, banners: Option<Div>, cx: &App) -> AnyElement {
    let p = cx.palette();
    let body = match card {
        Card::Person(person) => person_card(account, person, cx),
        Card::Repo(repo) => repo_card(account, repo, cx),
        Card::Thread(thread) => thread_card(account, thread, cx),
        Card::Commit(commit) => commit_card(account, commit, cx),
        Card::Team(team) => team_card(account, team, cx),
        Card::Label(label) => label_card(label, cx),
        Card::Milestone(milestone) => milestone_card(account, milestone, cx),
    };
    vstack(10.)
        .w_full()
        .p(px(16.))
        .rounded(px(12.))
        .border_1()
        .border_color(color(p.border_default))
        .bg(color(p.overlay_bg))
        .shadow_lg()
        .overflow_hidden()
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(color(p.fg_default))
        .child(body)
        .children(banners)
        .into_any_element()
}

fn clamped(text: String, lines: usize, tint: u32) -> Div {
    div().min_w_0().w_full().overflow_hidden().line_clamp(lines).text_ellipsis().text_color(color(tint)).child(text)
}

fn icon_line(icon: Octicon, text: String, tint: u32) -> Div {
    hstack(6.)
        .min_w_0()
        .text_color(color(tint))
        .child(octicon(icon, tint).size(px(14.)).flex_none())
        .child(div().min_w_0().flex_1().truncate().child(text))
}

fn follow_button(account: u64, login: &str, following: bool, can_follow: bool) -> Button {
    let button = Button::new("card-follow").small();
    if can_follow {
        let login = login.to_string();
        button.label(if following { "Unfollow" } else { "Follow" }).on_click(move |_, _, cx| {
            let _ = hub(cx).read(cx).engine.act(account, Action::Follow { login: login.clone(), on: !following });
        })
    } else {
        button.label("Follow").tooltip("Sign in again to give Oxel permission to follow").on_click(
            move |_, window, cx| {
                let account = Some(account);
                window.dispatch_action(Box::new(SignInAgain { account, ..Default::default() }), cx);
            },
        )
    }
}

fn star_button(account: u64, repo: &str, starred: bool) -> Button {
    let (icon, label) = if starred { (Octicon::StarFill, "Starred") } else { (Octicon::Star, "Star") };
    let repo = repo.to_string();
    Button::new("card-star").small().icon(icon).label(label).selected(starred).on_click(move |_, _, cx| {
        let _ = hub(cx).read(cx).engine.act(account, Action::Star { repo: repo.clone(), starred: !starred });
    })
}

fn person_card(account: u64, person: &PersonCard, cx: &App) -> Div {
    let p = cx.palette();
    let face = if person.organization {
        picture(account, &person.avatar_url, 48., 6., cx)
    } else {
        avatar(account, &person.avatar_url, 48., cx)
    };
    let show_follow =
        !person.is_viewer && !person.login.is_empty() && (person.viewer_can_follow || person.organization);
    let follow = show_follow.then(|| {
        let can_follow = hub(cx).read(cx).engine.has_scope(account, "user:follow") == Some(true);
        follow_button(account, &person.login, person.viewer_is_following, can_follow)
    });

    let login = (!person.login.is_empty()).then(|| {
        let label = div()
            .min_w_0()
            .truncate()
            .text_size(px(14.))
            .line_height(px(20.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(person.login.clone());
        if has_profile(&person.login) {
            leads_to(
                label.id("card-person-login").aria_label(person.login.clone()),
                account,
                Route::profile(&person.login),
            )
            .hover(|s| s.underline())
            .into_any_element()
        } else {
            label.into_any_element()
        }
    });
    let name = (!person.name.trim().is_empty()).then(|| {
        div()
            .min_w_0()
            .truncate()
            .text_size(px(13.))
            .line_height(px(20.))
            .text_color(color(p.fg_muted))
            .child(person.name.clone())
    });
    let heading =
        (login.is_some() || name.is_some()).then(|| hstack(6.).min_w_0().flex_wrap().children(login).children(name));

    let bio = (!person.bio.trim().is_empty()).then(|| clamped(one_line(&person.bio), 3, p.fg_default));

    let status_text = one_line(&person.status);
    let status = person.status_active(ui::time::now()).then(|| {
        let mark = if !person.status_emoji.is_empty() {
            div().flex_none().text_size(px(14.)).child(person.status_emoji.clone()).into_any_element()
        } else {
            octicon(Octicon::Smiley, p.fg_muted).size(px(14.)).flex_none().into_any_element()
        };
        let row = hstack(6.)
            .min_w_0()
            .text_color(color(p.fg_muted))
            .child(mark)
            .when(!status_text.is_empty(), |d| d.child(div().min_w_0().flex_1().truncate().child(status_text)))
            .when(person.busy, |d| d.child(tag("Busy", p.fg_attention, p.border_attention_muted)));
        vstack(2.).min_w_0().pb(px(8.)).border_b_1().border_color(color(p.border_muted)).child(row).when_some(
            person.status_expires_at.as_deref().and_then(time::parse),
            |d, until| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(color(p.fg_muted))
                        .child(format!("Until {}", time::full_unix(until))),
                )
            },
        )
    });

    let mut details = Vec::new();
    if !person.location.trim().is_empty() {
        details.push(icon_line(Octicon::Location, one_line(&person.location), p.fg_muted));
    }
    if !person.company.trim().is_empty() {
        details.push(icon_line(Octicon::Organization, one_line(&person.company), p.fg_muted));
    }
    if person.followers > 0 {
        details.push(icon_line(Octicon::People, followers_text(person.followers), p.fg_muted));
    }
    let details = (!details.is_empty()).then(|| vstack(4.).min_w_0().children(details));

    let reasons: Vec<_> = person
        .why
        .iter()
        .map(|w| one_line(w))
        .filter(|w| !w.is_empty())
        .map(|w| icon_line(why_icon(&w), w, p.fg_muted))
        .collect();
    let why = (!reasons.is_empty())
        .then(|| vstack(4.).min_w_0().pt(px(8.)).border_t_1().border_color(color(p.border_muted)).children(reasons));

    vstack(8.)
        .min_w_0()
        .children(status)
        .child(hstack(12.).w_full().items_start().justify_between().child(face).children(follow))
        .children(heading)
        .children(bio)
        .children(details)
        .children(why)
}

fn repo_card(account: u64, repo: &RepoCard, cx: &App) -> Div {
    let p = cx.palette();
    let icon = if repo.is_private {
        Octicon::Lock
    } else if repo.is_fork {
        Octicon::RepoForked
    } else {
        Octicon::Repo
    };
    let name_el = (!repo.name_with_owner.is_empty()).then(|| {
        let label = match repo.name_with_owner.split_once('/') {
            Some((owner, name)) => hstack(0.)
                .min_w_0()
                .text_size(px(14.))
                .line_height(px(20.))
                .child(div().min_w_0().truncate().text_color(color(p.fg_muted)).child(format!("{owner}/")))
                .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name.to_string())),
            None => div()
                .min_w_0()
                .truncate()
                .text_size(px(14.))
                .line_height(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(repo.name_with_owner.clone()),
        };
        leads_to(
            label.id("card-repo-name").aria_label(repo.name_with_owner.clone()),
            account,
            Route::Repo(repo.name_with_owner.clone()),
        )
        .hover(|s| s.underline())
    });
    let star = (!repo.name_with_owner.is_empty())
        .then(|| star_button(account, &repo.name_with_owner, repo.viewer_has_starred));
    let header = hstack(8.)
        .min_w_0()
        .items_start()
        .child(hstack(6.).min_w_0().flex_1().child(octicon(icon, p.fg_muted).flex_none()).children(name_el))
        .children(star);
    let archived =
        repo.is_archived.then(|| div().flex().child(tag("Archived", p.fg_attention, p.border_attention_muted)));
    let description =
        (!repo.description.trim().is_empty()).then(|| clamped(one_line(&repo.description), 3, p.fg_muted));

    let lang = (!repo.language.is_empty()).then(|| {
        let tint = parse_hex(&repo.language_color).unwrap_or(p.fg_muted);
        language_dot(&repo.language, tint)
    });
    let stats = hstack(12.)
        .flex_wrap()
        .text_color(color(p.fg_muted))
        .children(lang)
        .child(
            hstack(4.)
                .flex_none()
                .child(octicon(Octicon::Star, p.fg_muted).size(px(14.)))
                .child(format_count(repo.stars)),
        )
        .child(
            hstack(4.)
                .flex_none()
                .child(octicon(Octicon::RepoForked, p.fg_muted).size(px(14.)))
                .child(format_count(repo.forks)),
        );

    vstack(8.).min_w_0().child(header).children(archived).children(description).child(stats)
}

fn item_state(state: ThreadState) -> ItemState {
    match state {
        ThreadState::Open => ItemState::Open,
        ThreadState::Draft => ItemState::Draft,
        ThreadState::Merged => ItemState::Merged,
        ThreadState::Closed => ItemState::Closed,
        ThreadState::NotPlanned => ItemState::NotPlanned,
    }
}

fn thread_card(account: u64, thread: &ThreadCard, cx: &App) -> Div {
    let p = cx.palette();
    let meta = thread_meta(&thread.repo, &thread.created_at);
    let meta_row = (!meta.is_empty()).then(|| div().min_w_0().truncate().text_color(color(p.fg_muted)).child(meta));

    let (icon, tint) = state_icon(thread.is_pull, item_state(thread.state), p);
    let title_box = div()
        .min_w_0()
        .flex_1()
        .overflow_hidden()
        .line_clamp(2)
        .text_ellipsis()
        .text_size(px(14.))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(code_title_with(&thread.title, (thread.number > 0).then_some(thread.number), cx));
    let title = if !thread.repo.is_empty() && thread.number > 0 {
        let route = if thread.is_pull {
            Route::Pull { repo: thread.repo.clone(), number: thread.number, tab: Default::default() }
        } else {
            Route::Issue { repo: thread.repo.clone(), number: thread.number }
        };
        let label = format!("{} #{}", thread.title, thread.number);
        leads_to(title_box.id("card-thread-title").aria_label(label), account, route)
            .hover(|s| s.underline())
            .into_any_element()
    } else {
        title_box.into_any_element()
    };
    let head_row =
        hstack(8.).min_w_0().items_start().child(div().pt(px(2.)).flex_none().child(octicon(icon, tint))).child(title);

    let excerpt = (!thread.excerpt.trim().is_empty()).then(|| clamped(one_line(&thread.excerpt), 3, p.fg_muted));

    let branches = (thread.is_pull && (!thread.base.is_empty() || !thread.head.is_empty())).then(|| {
        let ref_tag = |name: &str| {
            div()
                .min_w_0()
                .max_w(px(136.))
                .truncate()
                .px(px(6.))
                .py(px(1.))
                .rounded(px(4.))
                .bg(color(p.bg_accent_muted))
                .text_color(color(p.fg_accent))
                .font_family(cx.look().code_font.clone())
                .text_size(px(11.))
                .line_height(px(16.))
                .child(name.to_string())
        };
        hstack(4.)
            .min_w_0()
            .when(!thread.base.is_empty(), |d| d.child(ref_tag(&thread.base)))
            .when(!thread.base.is_empty() && !thread.head.is_empty(), |d| {
                d.child(div().flex_none().text_color(color(p.fg_muted)).child("←"))
            })
            .when(!thread.head.is_empty(), |d| d.child(ref_tag(&thread.head)))
    });

    let labels = (!thread.labels.is_empty())
        .then(|| hstack(4.).min_w_0().flex_wrap().children(thread.labels.iter().take(6).map(|l| label_chip(l, p))));

    let author = (!thread.author.is_empty()).then(|| {
        hstack(6.)
            .min_w_0()
            .flex_1()
            .child(avatar(account, &thread.author_avatar_url, 16., cx))
            .child(div().min_w_0().truncate().child(format!("{} opened", thread.author)))
    });
    let comments = (thread.comments > 0).then(|| {
        hstack(4.).flex_none().child(octicon(Octicon::Comment, p.fg_muted).size(px(14.))).child(plural(
            thread.comments,
            "comment",
            "comments",
        ))
    });
    let footer = (author.is_some() || comments.is_some())
        .then(|| hstack(8.).min_w_0().text_color(color(p.fg_muted)).children(author).children(comments));

    vstack(8.)
        .min_w_0()
        .children(meta_row)
        .child(head_row)
        .children(excerpt)
        .children(branches)
        .children(labels)
        .children(footer)
}

fn commit_card(account: u64, commit: &CommitCard, cx: &App) -> Div {
    let p = cx.palette();
    let headline = (!commit.headline.trim().is_empty()).then(|| {
        let box_el = clamped(one_line(&commit.headline), 2, p.fg_default)
            .text_size(px(14.))
            .line_height(px(20.))
            .font_weight(FontWeight::SEMIBOLD);
        if !commit.repo.is_empty() && !commit.oid.is_empty() {
            leads_to(
                box_el.id("card-commit-headline").aria_label(commit.headline.clone()),
                account,
                Route::Commit { repo: commit.repo.clone(), sha: commit.oid.clone() },
            )
            .hover(|s| s.underline())
            .into_any_element()
        } else {
            box_el.into_any_element()
        }
    });
    let body = (!commit.body.trim().is_empty()).then(|| clamped(one_line(&commit.body), 3, p.fg_muted));

    let who =
        if !commit.author_name.trim().is_empty() { commit.author_name.trim() } else { commit.author_login.trim() };
    let committed = committed_text(who, &commit.committed_at, time::now());
    let author_row = (!committed.is_empty()).then(|| {
        hstack(6.)
            .min_w_0()
            .text_color(color(p.fg_muted))
            .when(!commit.avatar_url.is_empty() || !who.is_empty(), |d| {
                d.child(avatar(account, &commit.avatar_url, 16., cx))
            })
            .child(div().min_w_0().flex_1().truncate().child(committed))
    });

    let sha = short_sha(&commit.oid);
    let sha_el = (!sha.is_empty())
        .then(|| div().flex_none().font_family(cx.look().code_font.clone()).text_color(color(p.fg_muted)).child(sha));
    let lines =
        (commit.additions > 0 || commit.deletions > 0).then(|| line_counts(commit.additions, commit.deletions, p));
    let files = (commit.changed_files > 0)
        .then(|| div().flex_none().text_color(color(p.fg_muted)).child(plural(commit.changed_files, "file", "files")));
    let check = commit.checks.as_deref().and_then(|s| check_icon(s, p)).map(|(icon, tint, label)| {
        div()
            .id("card-commit-check")
            .role(Role::Image)
            .aria_label(label)
            .flex_none()
            .child(octicon(icon, tint).size(px(14.)))
    });
    let verified = commit.verified.then(|| tag("Verified", p.fg_success, p.border_success_muted));
    let has_footer = sha_el.is_some() || lines.is_some() || files.is_some() || check.is_some() || verified.is_some();
    let footer = has_footer.then(|| {
        hstack(8.)
            .min_w_0()
            .flex_wrap()
            .children(sha_el)
            .children(lines)
            .children(files)
            .children(check)
            .children(verified)
    });

    vstack(8.).min_w_0().children(headline).children(body).children(author_row).children(footer)
}

fn team_card(account: u64, team: &TeamCard, cx: &App) -> Div {
    let p = cx.palette();
    let title = if !team.name.trim().is_empty() { team.name.trim() } else { team.slug.trim() };
    let handle = team_handle(&team.org, &team.slug);
    let head = hstack(12.).min_w_0().items_start().child(picture(account, &team.avatar_url, 48., 6., cx)).child(
        vstack(2.)
            .min_w_0()
            .flex_1()
            .when(!title.is_empty(), |d| {
                d.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.to_string()),
                )
            })
            .when(!handle.is_empty(), |d| {
                d.child(div().min_w_0().truncate().text_color(color(p.fg_muted)).child(handle))
            }),
    );
    let description =
        (!team.description.trim().is_empty()).then(|| clamped(one_line(&team.description), 3, p.fg_muted));
    let counts = hstack(12.)
        .flex_wrap()
        .text_color(color(p.fg_muted))
        .child(hstack(4.).flex_none().child(octicon(Octicon::People, p.fg_muted).size(px(14.))).child(plural(
            team.members,
            "member",
            "members",
        )))
        .child(hstack(4.).flex_none().child(octicon(Octicon::Repo, p.fg_muted).size(px(14.))).child(plural(
            team.repositories,
            "repository",
            "repositories",
        )));
    let parent = (!team.parent.trim().is_empty())
        .then(|| icon_line(Octicon::Organization, format!("Parent: {}", team.parent.trim()), p.fg_muted));

    vstack(8.).min_w_0().child(head).children(description).child(counts).children(parent)
}

fn label_card(label: &LabelCard, cx: &App) -> Div {
    let p = cx.palette();
    let chip = (!label.name.is_empty()).then(|| {
        let model = Label { name: label.name.clone(), color: label.color.clone(), description: None };
        div().flex().min_w_0().child(label_chip(&model, p))
    });
    let description =
        (!label.description.trim().is_empty()).then(|| clamped(one_line(&label.description), 3, p.fg_muted));
    let counts = div().min_w_0().text_color(color(p.fg_muted)).child(label_counts(label.open_issues, label.open_pulls));

    vstack(8.).min_w_0().children(chip).children(description).child(counts)
}

fn milestone_card(account: u64, milestone: &MilestoneCard, cx: &App) -> Div {
    let p = cx.palette();
    let icon_tint = if milestone.open { p.fg_open } else { p.fg_done };
    let title_box = div()
        .min_w_0()
        .flex_1()
        .overflow_hidden()
        .line_clamp(2)
        .text_ellipsis()
        .text_size(px(14.))
        .line_height(px(20.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(milestone.title.clone());
    let title = if !milestone.repo.is_empty() && milestone.number > 0 {
        leads_to(
            title_box.id("card-milestone-title").aria_label(milestone.title.clone()),
            account,
            Route::Milestone { repo: milestone.repo.clone(), number: milestone.number },
        )
        .hover(|s| s.underline())
        .into_any_element()
    } else {
        title_box.into_any_element()
    };
    let head = hstack(8.)
        .min_w_0()
        .items_start()
        .child(div().pt(px(2.)).flex_none().child(octicon(Octicon::Milestone, icon_tint)))
        .child(title);
    let description =
        (!milestone.description.trim().is_empty()).then(|| clamped(one_line(&milestone.description), 3, p.fg_muted));

    let (due, past_due) = due_text(milestone.due_on.as_deref(), milestone.open, time::now(), time::local_offset());
    let due_row = if past_due {
        icon_line(Octicon::Alert, due, p.fg_danger)
    } else {
        icon_line(Octicon::Calendar, due, p.fg_muted)
    };

    let pct = clamp_progress(milestone.progress);
    let bar = div()
        .w_full()
        .h(px(8.))
        .rounded(px(6.))
        .overflow_hidden()
        .bg(color(p.bg_neutral_muted))
        .child(div().h_full().w(relative((pct / 100.) as f32)).bg(color(p.bg_success_emphasis)));
    let stats = hstack(12.)
        .flex_wrap()
        .text_color(color(p.fg_muted))
        .child(strong(format!("{pct:.0}% complete")).text_color(color(p.fg_default)))
        .child(format!("{} open", milestone.open_issues))
        .child(format!("{} closed", milestone.closed_issues));

    vstack(8.).min_w_0().child(head).children(description).child(due_row).child(bar).child(stats)
}

/// Parses `#rrggbb` into `0xRRGGBBFF` for `language_dot`.
fn parse_hex(raw: &str) -> Option<u32> {
    let digits = raw.strip_prefix('#').unwrap_or(raw);
    u32::from_str_radix(digits, 16).ok().filter(|_| digits.len() == 6).map(|rgb| rgb << 8 | 0xff)
}

fn plural(n: u64, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{n} {many}") }
}

fn followers_text(n: u64) -> String {
    if n == 1 { "1 follower".into() } else { format!("{} followers", format_count(n)) }
}

/// Picks a small icon matching a GitHub hovercard context message.
fn why_icon(text: &str) -> Octicon {
    let lower = text.to_ascii_lowercase();
    if lower.contains("organization") || lower.contains("member of") || lower.contains("works at") {
        Octicon::Organization
    } else if lower.contains("commit") {
        Octicon::GitCommit
    } else if lower.contains("pull request") || lower.contains("reviewed") {
        Octicon::GitPullRequest
    } else if lower.contains("issue") {
        Octicon::IssueOpened
    } else if lower.contains("repository") || lower.contains("maintainer") || lower.contains("collaborator") {
        Octicon::Repo
    } else if lower.contains("comment") || lower.contains("authored") {
        Octicon::Comment
    } else if lower.contains("team") {
        Octicon::People
    } else if lower.contains("sponsor") {
        Octicon::Heart
    } else {
        Octicon::Person
    }
}

/// Formats `"owner/repo on 12 Dec"` for the top of a thread card.
fn thread_meta(repo: &str, created_at: &str) -> String {
    let date = time::parse(created_at).map(|unix| {
        let iso = time::iso_day(unix);
        let day = iso.get(8..10).unwrap_or("").trim_start_matches('0');
        let month = time::short_month(&iso);
        format!("on {day} {month}")
    });
    match (repo.is_empty(), date) {
        (false, Some(date)) => format!("{repo} {date}"),
        (false, None) => repo.to_string(),
        (true, Some(date)) => date,
        (true, None) => String::new(),
    }
}

fn short_sha(oid: &str) -> String {
    oid.chars().take(7).collect()
}

fn committed_text(who: &str, committed_at: &str, now: i64) -> String {
    let ago = time::ago(committed_at, now);
    match (who.is_empty(), ago.is_empty()) {
        (false, false) => format!("{who} committed {ago}"),
        (false, true) => format!("{who} committed"),
        (true, false) => format!("committed {ago}"),
        (true, true) => String::new(),
    }
}

fn check_icon(state: &str, p: &Palette) -> Option<(Octicon, u32, &'static str)> {
    match state {
        "SUCCESS" => Some((Octicon::Check, p.fg_success, "Checks passed")),
        "FAILURE" | "ERROR" => Some((Octicon::X, p.fg_danger, "Checks failed")),
        "PENDING" | "EXPECTED" => Some((Octicon::DotFill, p.fg_attention, "Checks pending")),
        _ => None,
    }
}

fn team_handle(org: &str, slug: &str) -> String {
    match (org.is_empty(), slug.is_empty()) {
        (false, false) => format!("{org}/{slug}"),
        (false, true) => org.to_string(),
        (true, false) => slug.to_string(),
        (true, true) => String::new(),
    }
}

fn label_counts(open_issues: u64, open_pulls: u64) -> String {
    format!(
        "{}, {}",
        plural(open_issues, "open issue", "open issues"),
        plural(open_pulls, "pull request", "pull requests")
    )
}

/// Returns the milestone due label and whether it should be shown as past due.
fn due_text(due_on: Option<&str>, open: bool, now: i64, offset: i64) -> (String, bool) {
    let Some(raw) = due_on else { return ("No due date".into(), false) };
    let Some(at) = time::parse(raw) else { return ("No due date".into(), false) };
    let days = (now + offset).div_euclid(86_400) - at.div_euclid(86_400);
    if open && days > 0 {
        (format!("Past due by {}", plural(days as u64, "day", "days")), true)
    } else if let Some(day) = time::day(raw) {
        (format!("Due by {day}"), false)
    } else {
        ("No due date".into(), false)
    }
}

fn clamp_progress(progress: f64) -> f64 {
    if progress.is_finite() { progress.clamp(0., 100.) } else { 0. }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use std::sync::Arc;

    use super::*;
    use crate::code::testing;

    #[test]
    fn formats_counts_and_texts() {
        assert_eq!(plural(0, "file", "files"), "0 files");
        assert_eq!(plural(1, "file", "files"), "1 file");
        assert_eq!(plural(2, "file", "files"), "2 files");
        assert_eq!(followers_text(1), "1 follower");
        assert_eq!(followers_text(42), "42 followers");
        assert_eq!(followers_text(1_500), "1.5k followers");
        assert_eq!(label_counts(3, 1), "3 open issues, 1 pull request");
        assert_eq!(label_counts(1, 0), "1 open issue, 0 pull requests");
        assert_eq!(team_handle("acme", "core"), "acme/core");
        assert_eq!(team_handle("acme", ""), "acme");
        assert_eq!(team_handle("", ""), "");
        assert_eq!(short_sha("a1b2c3d4e5f6"), "a1b2c3d");
        assert_eq!(short_sha("abc"), "abc");
        assert_eq!(short_sha(""), "");
        assert_eq!(parse_hex("#dea584"), Some(0xdea584ff));
        assert_eq!(parse_hex("bad"), None);
        assert_eq!(clamp_progress(f64::NAN), 0.);
        assert_eq!(clamp_progress(120.), 100.);
    }

    #[test]
    fn formats_dates_and_icons() {
        assert_eq!(thread_meta("acme/rocket", "2026-12-12T08:00:00Z"), "acme/rocket on 12 Dec");
        assert_eq!(thread_meta("acme/rocket", "2026-03-04T08:00:00Z"), "acme/rocket on 4 Mar");
        assert_eq!(thread_meta("acme/rocket", ""), "acme/rocket");
        assert_eq!(thread_meta("", "2026-12-12T08:00:00Z"), "on 12 Dec");
        assert_eq!(thread_meta("", ""), "");

        let now = time::parse("2026-12-23T12:00:00Z").unwrap();
        assert_eq!(committed_text("ada", "2026-12-23T09:00:00Z", now), "ada committed 3 hours ago");
        assert_eq!(committed_text("", "2026-12-23T09:00:00Z", now), "committed 3 hours ago");
        assert_eq!(committed_text("ada", "", now), "ada committed");
        assert_eq!(committed_text("", "", now), "");

        assert_eq!(due_text(None, true, now, 0), ("No due date".into(), false));
        assert_eq!(due_text(Some("bad"), true, now, 0), ("No due date".into(), false));
        assert_eq!(due_text(Some("2026-12-22T00:00:00Z"), true, now, 0), ("Past due by 1 day".into(), true));
        assert_eq!(due_text(Some("2026-12-20T00:00:00Z"), true, now, 0), ("Past due by 3 days".into(), true));
        // Closed milestones past their date are not flagged as past due.
        assert_eq!(due_text(Some("2026-12-20T00:00:00Z"), false, now, 0), ("Due by Dec 20, 2026".into(), false));
        assert_eq!(due_text(Some("2026-12-31T00:00:00Z"), true, now, 0), ("Due by Dec 31, 2026".into(), false));

        assert_eq!(why_icon("Member of Acme"), Octicon::Organization);
        assert_eq!(why_icon("Committed to this repository"), Octicon::GitCommit);
        assert_eq!(why_icon("Reviewed this pull request"), Octicon::GitPullRequest);
        assert_eq!(why_icon("Something else"), Octicon::Person);
    }

    fn sample_cards() -> Vec<Card> {
        let long = "superlongwordwithoutspaces".repeat(8);
        vec![
            Card::Person(PersonCard {
                login: "ada".into(),
                name: "Ada Lovelace".into(),
                avatar_url: "https://example.invalid/ada.png".into(),
                bio: format!("Writes engines {long}"),
                company: "@acme".into(),
                location: "London".into(),
                followers: 1200,
                organization: false,
                viewer_is_following: false,
                viewer_can_follow: true,
                is_viewer: false,
                busy: true,
                status: "In orbit".into(),
                status_emoji: "🚀".into(),
                status_expires_at: None,
                why: vec!["Member of Acme".into(), "Committed to this repository".into(), "Collaborator".into()],
            }),
            Card::Person(PersonCard {
                login: "acme".into(),
                name: "Acme Propulsion".into(),
                avatar_url: "https://example.invalid/acme.png".into(),
                bio: "Engines that start on the first try.".into(),
                location: "Low Earth Orbit".into(),
                organization: true,
                viewer_is_following: false,
                ..Default::default()
            }),
            Card::Person(PersonCard::default()),
            Card::Repo(RepoCard {
                name_with_owner: "acme/rocket".into(),
                description: format!("Engines that start {long}"),
                language: "Rust".into(),
                language_color: "#dea584".into(),
                stars: 521,
                forks: 32,
                is_private: false,
                is_archived: true,
                is_fork: true,
                viewer_has_starred: true,
            }),
            Card::Repo(RepoCard::default()),
            Card::Thread(ThreadCard {
                is_pull: true,
                repo: "acme/rocket".into(),
                number: 42,
                title: "Stream `telemetry` over radio".into(),
                state: ThreadState::Open,
                author: "ada".into(),
                author_avatar_url: "https://example.invalid/ada.png".into(),
                created_at: "2026-12-12T00:00:00Z".into(),
                excerpt: format!("Details {long}"),
                labels: (0..8)
                    .map(|i| Label { name: format!("label-{i}"), color: "d73a4a".into(), description: None })
                    .collect(),
                comments: 3,
                base: "main".into(),
                head: "feat/very-long-branch-name-that-truncates".into(),
            }),
            Card::Thread(ThreadCard::default()),
            Card::Commit(CommitCard {
                repo: "acme/rocket".into(),
                oid: "a1b2c3d4e5f6070809".into(),
                headline: "Fix ignition guard".into(),
                body: format!("Longer body {long}"),
                author_name: "Ada Lovelace".into(),
                author_login: "ada".into(),
                avatar_url: "https://example.invalid/ada.png".into(),
                committed_at: "2026-12-20T00:00:00Z".into(),
                additions: 12,
                deletions: 4,
                changed_files: 2,
                checks: Some("SUCCESS".into()),
                verified: true,
            }),
            Card::Commit(CommitCard::default()),
            Card::Team(TeamCard {
                org: "acme".into(),
                slug: "propulsion".into(),
                name: "Propulsion".into(),
                description: "Builds engines".into(),
                avatar_url: "https://example.invalid/team.png".into(),
                members: 14,
                repositories: 6,
                parent: "Engineering".into(),
            }),
            Card::Team(TeamCard::default()),
            Card::Label(LabelCard {
                repo: "acme/rocket".into(),
                name: "bug".into(),
                color: "d73a4a".into(),
                description: "Something isn't working".into(),
                open_issues: 3,
                open_pulls: 1,
            }),
            Card::Label(LabelCard::default()),
            Card::Milestone(MilestoneCard {
                repo: "acme/rocket".into(),
                number: 1,
                title: "v1.0 Launch".into(),
                description: "First orbital test".into(),
                due_on: Some("2020-01-01T00:00:00Z".into()),
                open: true,
                open_issues: 4,
                closed_issues: 6,
                progress: 60.0,
            }),
            Card::Milestone(MilestoneCard::default()),
        ]
    }

    struct Gallery {
        cards: Vec<Card>,
    }

    impl Render for Gallery {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            vstack(8.).w(px(340.)).children(self.cards.iter().map(|c| card(1, c, None, cx)))
        }
    }

    #[gpui_kit::test]
    fn draws_all_cards_light_and_dark(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        testing::install(dir.path(), cx);
        let (_, vcx) = cx.add_window_view(|_, _| Gallery { cards: sample_cards() });
        vcx.run_until_parked();
        vcx.update(|window, cx| {
            window.draw(cx).clear(cx);
            ui::theme::apply(ui::Look::default(), WindowAppearance::Dark, cx);
            window.draw(cx).clear(cx);
        });
    }

    struct ActionButtons;

    impl Render for ActionButtons {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            vstack(12.)
                .items_start()
                .p(px(16.))
                .child(div().debug_selector(|| "test-follow".into()).child(follow_button(1, "ada", false, true)))
                .child(div().debug_selector(|| "test-star".into()).child(star_button(1, "acme/rocket", false)))
        }
    }

    #[gpui_kit::test]
    fn follow_and_star_queue_one_action_each(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(store::Store::open(&dir.path().join("oxel.db")).unwrap());
        store.save_account(&github::models::User { id: 1, login: "ana".into(), ..Default::default() }).unwrap();
        testing::start(store.clone(), dir.path(), cx);

        let (_, vcx) = cx.add_window_view(|_, _| ActionButtons);
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));

        let follow_pos = vcx.debug_bounds("test-follow").expect("follow button bounds").center();
        vcx.simulate_click(follow_pos, Modifiers::default());
        vcx.run_until_parked();

        let actions = || -> Vec<Action> {
            store
                .outbox(Some(1))
                .unwrap()
                .into_iter()
                .map(|entry| serde_json::from_str(&entry.action).unwrap())
                .collect()
        };
        assert_eq!(actions(), vec![Action::Follow { login: "ada".into(), on: true }]);

        let star_pos = vcx.debug_bounds("test-star").expect("star button bounds").center();
        vcx.simulate_click(star_pos, Modifiers::default());
        vcx.run_until_parked();

        assert_eq!(
            actions(),
            vec![
                Action::Follow { login: "ada".into(), on: true },
                Action::Star { repo: "acme/rocket".into(), starred: true },
            ]
        );
    }
}
