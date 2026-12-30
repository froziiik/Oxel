//! Profiles, stars and repository headers of the demo GitHub.

use serde_json::{Value, json};

use super::{DemoState, data::ago};

const DAY: u64 = 86_400;

/// Everyone with a page of their own: login, name, bio, company, location.
const PEOPLE: [(&str, &str, &str, &str, &str); 5] = [
    ("mona-dev", "Mona Dev", "Making things fly. Mostly on purpose.", "@acme", "Lisbon, Portugal"),
    ("sam-work", "Sam Work", "Telemetry by day, synthesizers by night.", "@moonbase", "Kyiv, Ukraine"),
    ("ada", "Ada Lin", "Compilers, control loops and very small fonts.", "@acme", "Taipei, Taiwan"),
    ("linus-k", "Linus K", "", "", ""),
    ("priya-ops", "Priya Ops", "Keeping the lights on since 2016.", "Acme Propulsion", "Pune, India"),
];

fn person(login: &str) -> Value {
    let known = PEOPLE.iter().find(|p| p.0 == login);
    let text = |t: &str| if t.is_empty() { Value::Null } else { json!(t) };
    json!({
        "login": login,
        "name": known.map(|p| p.1),
        "avatarUrl": "",
        "bio": known.map_or(Value::Null, |p| text(p.2)),
        "company": known.map_or(Value::Null, |p| text(p.3)),
        "location": known.map_or(Value::Null, |p| text(p.4)),
    })
}

/// Repositories that only have a card, for lists long enough to look real.
fn own_repos(login: &str) -> Vec<Value> {
    let rows = [
        ("orbit-notes", "Field notes on staying in orbit", "Rust", "#dea584", 128, 9, 0),
        ("tiny-gimbal", "A gimbal controller in 400 lines", "Rust", "#dea584", 2310, 87, 2),
        ("dotfiles", "", "Shell", "#89e051", 4, 0, 9),
        ("launch-window", "When can we go? A small calculator", "TypeScript", "#3178c6", 56, 3, 30),
        ("thermal-camera", "Drivers for a camera that sees heat", "Swift", "#F05138", 611, 40, 75),
        ("old-blog", "Archived. The new one lives elsewhere", "HTML", "#e34c26", 2, 0, 700),
    ];
    let card = |(name, about, language, color, stars, forks, days): (&str, &str, &str, &str, u64, u64, u64)| {
        json!({
            "nameWithOwner": format!("{login}/{name}"),
            "description": if about.is_empty() { Value::Null } else { json!(about) },
            "isPrivate": name == "dotfiles",
            "isArchived": name == "old-blog",
            "isFork": name == "thermal-camera",
            "isTemplate": false,
            "parent": if name == "thermal-camera" { json!({"nameWithOwner": "acme/thermal-camera"}) } else { Value::Null },
            "stargazerCount": stars,
            "forkCount": forks,
            "primaryLanguage": {"name": language, "color": color},
            "pushedAt": ago(days * DAY + 3600),
            "licenseInfo": {"name": "MIT License", "spdxId": "MIT"},
        })
    };
    rows.into_iter().map(card).collect()
}

fn card(repo: &Value, starred: bool) -> Value {
    let rust = repo["language"] == "Rust";
    let topics: Vec<Value> = repo["topics"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|t| json!({"topic": {"name": t}}))
        .collect();
    json!({
        "nameWithOwner": repo["full_name"],
        "description": repo["description"],
        "isPrivate": repo["private"], "isArchived": repo["archived"], "isFork": repo["fork"], "isTemplate": false,
        "parent": null,
        "stargazerCount": repo["stargazers_count"].as_u64().unwrap_or(0) + u64::from(starred),
        "forkCount": repo["forks_count"],
        "primaryLanguage": {"name": repo["language"], "color": if rust { "#dea584" } else { "#3178c6" }},
        "pushedAt": repo["pushed_at"],
        "licenseInfo": {"name": "MIT License", "spdxId": "MIT"},
        "repositoryTopics": {"nodes": topics},
    })
}

fn cards(st: &DemoState, keep: impl Fn(&str) -> bool) -> Vec<Value> {
    let mut names: Vec<_> = st.repos.keys().filter(|n| keep(n)).collect();
    names.sort();
    names.into_iter().map(|n| card(&st.repos[n], st.starred.contains(n))).collect()
}

/// Busier in the middle of the week and in some months, the same on every run.
fn day(login: &str, back: u64) -> (u64, &'static str) {
    let seed = login.bytes().fold(back.wrapping_mul(2_654_435_761), |a, b| a.wrapping_mul(31) ^ u64::from(b));
    let noise = (seed >> 7) % 17;
    let busy = (back / 41) % 3 != 1;
    let count = match () {
        () if !busy && noise < 13 => 0,
        () if noise < 5 => 0,
        // Now and then a lot, for the styles that go by the count.
        () if noise > 13 => (noise - 4) * ((seed >> 13) % 3 + 1),
        () => noise - 4,
    };
    let level = match count {
        0 => "NONE",
        1..=3 => "FIRST_QUARTILE",
        4..=6 => "SECOND_QUARTILE",
        7..=9 => "THIRD_QUARTILE",
        _ => "FOURTH_QUARTILE",
    };
    (count, level)
}

fn calendar(login: &str, vars: &Value) -> Value {
    // A year asked for is shown as the same number of weeks further back.
    let this_year: u64 = ago(0)[..4].parse().unwrap_or(2026);
    let asked = vars["from"].as_str().and_then(|f| f[..4].parse::<u64>().ok()).unwrap_or(this_year);
    let shift = this_year.saturating_sub(asked) * 364;
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // Day 0 was a Thursday.
    let weekday = (unix / DAY + 4) % 7;
    let first = 52 * 7 + weekday;
    let days: Vec<Value> = (0..=first)
        .rev()
        .map(|back| {
            let (count, level) = day(login, back + shift);
            let count = if vars["org"].is_string() { count / 2 } else { count };
            json!({
                "date": &ago((back + shift) * DAY)[..10],
                "contributionCount": count,
                "contributionLevel": level,
                "weekday": (first - back) % 7,
            })
        })
        .collect();
    let total: u64 = days.iter().filter_map(|d| d["contributionCount"].as_u64()).sum();
    let weeks: Vec<Value> = days.chunks(7).map(|week| json!({"contributionDays": week})).collect();
    // Mona is a member of the first two only: the others are organizations contributed to.
    let done = |rows: &[(&str, u64)]| -> Vec<Value> {
        rows.iter()
            .filter(|(repo, _)| vars["org"].as_str().is_none_or(|org| repo.split('/').next() == org.strip_prefix("O_")))
            .map(|(repo, n)| {
                let owner = repo.split('/').next().unwrap_or_default();
                let mut whose = json!({"login": owner, "avatarUrl": ""});
                if owner != login {
                    whose["id"] = json!(format!("O_{owner}"));
                }
                json!({"repository": {"nameWithOwner": repo, "owner": whose}, "contributions": {"totalCount": n}})
            })
            .collect()
    };
    let own = format!("{login}/dotfiles");
    let commits = done(&[
        ("acme/rocket", 40),
        (&own, 20),
        ("moonbase/api", 15),
        ("acme/website", 10),
        ("orbital-labs/sextant", 4),
    ]);
    let pulls = done(&[("moonbase/api", 7), ("deep-space-network/antenna", 2), ("acme/rocket", 1)]);
    let issues = done(&[("acme/rocket", 1)]);
    let sum = |rows: &[Value]| rows.iter().filter_map(|r| r["contributions"]["totalCount"].as_u64()).sum::<u64>();
    json!({
        "restrictedContributionsCount": 12,
        "totalCommitContributions": sum(&commits), "totalIssueContributions": sum(&issues),
        "totalPullRequestContributions": sum(&pulls), "totalPullRequestReviewContributions": 0,
        "commitContributionsByRepository": commits, "issueContributionsByRepository": issues,
        "pullRequestContributionsByRepository": pulls, "pullRequestReviewContributionsByRepository": [],
        "contributionCalendar": {"totalContributions": total, "weeks": weeks},
    })
}

fn activity(login: &str, vars: &Value) -> Value {
    let from = vars["from"].as_str().unwrap_or_default();
    let to = vars["to"].as_str().unwrap_or_default();
    let from_day = from.get(..10).unwrap_or("2026-12-01");
    let to_day = to.get(..10).unwrap_or(from_day);
    let single_day = from_day == to_day;
    let month: usize = from_day.get(5..7).and_then(|m| m.parse().ok()).unwrap_or(1);
    let year_month = from_day.get(..7).unwrap_or("2026-12");

    let commit_rows = |rows: &[(&str, usize)]| -> Vec<Value> {
        rows.iter()
            .map(|(repo, n)| {
                json!({
                    "repository": {"nameWithOwner": repo, "isPrivate": *repo == "moonbase/api"},
                    "contributions": {"totalCount": n},
                })
            })
            .collect()
    };

    if let Some(org) = vars["org"].as_str() {
        let repo = match org {
            "O_moonbase" => "moonbase/api",
            "O_orbital-labs" => "orbital-labs/sextant",
            "O_deep-space-network" => "deep-space-network/antenna",
            _ => "acme/rocket",
        };
        return json!({"commitContributionsByRepository":commit_rows(&[(repo,2)])});
    }
    if single_day {
        // A single-day query returns focused activity for that specific UTC date.
        let day_num: u64 = from_day.get(8..10).and_then(|d| d.parse().ok()).unwrap_or(1);
        let at = format!("{from_day}T14:30:00Z");
        return json!({
            "restrictedContributionsCount": 1,
            "hasActivityInThePast": true,
            "commitContributionsByRepository": commit_rows(&[("acme/rocket", (day_num % 5 + 2) as usize)]),
            "issueContributionsByRepository": [{
                "repository": {"nameWithOwner": "acme/rocket", "isPrivate": false},
                "contributions": {
                    "totalCount": 1,
                    "nodes": [{
                        "occurredAt": at,
                        "issue": {"number": 400 + day_num, "title": format!("Telemetry spike on {from_day}"), "state": "OPEN"},
                    }],
                },
            }],
            "pullRequestContributionsByRepository": [{
                "repository": {"nameWithOwner": "acme/rocket", "isPrivate": false},
                "contributions": {
                    "totalCount": 1,
                    "nodes": [{
                        "occurredAt": at,
                        "pullRequest": {"number": 300 + day_num, "title": format!("Guidance tweak for {from_day}"), "state": "MERGED", "isDraft": false},
                    }],
                },
            }],
            "pullRequestReviewContributionsByRepository": [],
            "repositoryContributions": {"totalCount": 0, "nodes": []},
        });
    }

    // Three distinct months of activity of every kind, cycling by month.
    let (pr_titles, review_titles, issue_titles, commits) = match month % 3 {
        0 => (
            [
                ("acme/rocket", 142, "Stabilize gimbal loop at high thrust", "MERGED", false),
                ("acme/rocket", 148, "WIP: adaptive propellant valve timing", "OPEN", true),
                ("moonbase/cli", 27, "Add lunar ephemeris subcommand", "OPEN", false),
            ],
            [
                ("acme/rocket", 139, "Reduce telemetry frame overhead", "MERGED", false),
                ("acme/rocket", 145, "Retry uplink handshake on timeout", "OPEN", false),
            ],
            [
                ("acme/rocket", 204, "Sensor calibration drifts below -40C", "OPEN"),
                ("acme/rocket", 198, "Log file rotation drops last packet", "CLOSED"),
            ],
            [("acme/rocket", 31 + month), ("moonbase/api", 9), ("acme/website", 2)],
        ),
        1 => (
            [
                ("acme/rocket", 121, "Throttle curve interpolation table", "MERGED", false),
                ("acme/website", 54, "Update launch schedule timeline", "CLOSED", false),
                ("moonbase/cli", 19, "Cache orbit predictions locally", "MERGED", false),
            ],
            [
                ("acme/rocket", 118, "Switch watchdog timer to monotonic clock", "MERGED", false),
                ("moonbase/api", 63, "Validate crater coordinates", "MERGED", false),
            ],
            [
                ("acme/rocket", 180, "Cold-start latency in stage two", "CLOSED"),
                ("moonbase/cli", 14, "Color output on dumb terminals", "OPEN"),
            ],
            [("acme/rocket", 24 + month), ("moonbase/api", 6), ("acme/website", 4)],
        ),
        _ => (
            [
                ("acme/rocket", 104, "Zero-copy telemetry decoder", "MERGED", false),
                ("acme/rocket", 109, "Draft: dual-redundant IMU fusion", "OPEN", true),
                ("moonbase/api", 41, "Stream surface temperature readings", "MERGED", false),
            ],
            [
                ("acme/rocket", 101, "Fix checksum mismatch on fragmented packets", "MERGED", false),
                ("acme/website", 48, "Mission patch gallery layout", "MERGED", false),
            ],
            [
                ("acme/rocket", 162, "Document thruster test bench wiring", "CLOSED"),
                ("acme/website", 44, "Mobile nav overlaps mission clock", "OPEN"),
            ],
            [("acme/rocket", 18 + month), ("moonbase/api", 11), ("acme/website", 3)],
        ),
    };

    let pr_groups = |items: &[(&str, u64, &str, &str, bool)]| -> Vec<Value> {
        let mut by_repo: Vec<(&str, Vec<Value>)> = vec![];
        for (i, &(repo, num, title, state, draft)) in items.iter().enumerate() {
            let node = json!({
                "occurredAt": format!("{year_month}-{:02}T10:00:00Z", 20usize.saturating_sub(i * 4).max(1)),
                "pullRequest": {"number": num, "title": title, "state": state, "isDraft": draft},
            });
            if let Some(entry) = by_repo.iter_mut().find(|(r, _)| *r == repo) {
                entry.1.push(node);
            } else {
                by_repo.push((repo, vec![node]));
            }
        }
        by_repo
            .into_iter()
            .map(|(repo, nodes)| {
                json!({
                    "repository": {"nameWithOwner": repo, "isPrivate": repo == "moonbase/api"},
                    "contributions": {"totalCount": nodes.len(), "nodes": nodes},
                })
            })
            .collect()
    };

    let issue_groups = |items: &[(&str, u64, &str, &str)]| -> Vec<Value> {
        let mut by_repo: Vec<(&str, Vec<Value>)> = vec![];
        for (i, &(repo, num, title, state)) in items.iter().enumerate() {
            let node = json!({
                "occurredAt": format!("{year_month}-{:02}T09:00:00Z", 18usize.saturating_sub(i * 5).max(1)),
                "issue": {"number": num, "title": title, "state": state},
            });
            if let Some(entry) = by_repo.iter_mut().find(|(r, _)| *r == repo) {
                entry.1.push(node);
            } else {
                by_repo.push((repo, vec![node]));
            }
        }
        by_repo
            .into_iter()
            .map(|(repo, nodes)| {
                json!({
                    "repository": {"nameWithOwner": repo, "isPrivate": repo == "moonbase/api"},
                    "contributions": {"totalCount": nodes.len(), "nodes": nodes},
                })
            })
            .collect()
    };

    if login == "priya-ops" {
        // As much as Oxel asks for in one month: 25 repositories with 10 of each kind.
        let names: Vec<String> = (1..=25).map(|n| format!("acme/module-{n:02}")).collect();
        let pulls: Vec<_> = names
            .iter()
            .enumerate()
            .flat_map(|(r, name)| {
                (0..10).map(move |n| {
                    (name.as_str(), 10 * r as u64 + n + 1, "Tighten the bolts that hold it together", "MERGED", false)
                })
            })
            .collect();
        let commits: Vec<_> = names.iter().map(|name| (name.as_str(), 12)).collect();
        return json!({
            "hasActivityInThePast": true,
            "commitContributionsByRepository": commit_rows(&commits),
            "pullRequestContributionsByRepository": pr_groups(&pulls),
            "pullRequestReviewContributionsByRepository": pr_groups(&pulls),
        });
    }

    let created = &own_repos(login)[month % 6];
    json!({
        "restrictedContributionsCount": 1 + month % 4,
        "hasActivityInThePast": true,
        "commitContributionsByRepository": commit_rows(&commits),
        "issueContributionsByRepository": issue_groups(&issue_titles),
        "pullRequestContributionsByRepository": pr_groups(&pr_titles),
        "pullRequestReviewContributionsByRepository": pr_groups(&review_titles),
        "repositoryContributions": {
            "totalCount": 1,
            "nodes": [{"occurredAt": to, "repository": created}],
        },
    })
}

fn org(st: &DemoState, login: &str) -> Option<Value> {
    let repos = cards(st, |n| n.split('/').next() == Some(login));
    if repos.is_empty() {
        return None;
    }
    let people: Vec<Value> = PEOPLE.iter().map(|p| person(p.0)).collect();
    Some(json!({
        "__typename": "Organization",
        "login": login,
        "name": if login == "acme" { "Acme Propulsion" } else { "Moonbase" },
        "avatarUrl": "",
        "description": if login == "acme" { "Engines that start on the first try." } else { "Software for living on the Moon." },
        "location": "Low Earth Orbit",
        "websiteUrl": format!("https://{login}.example"),
        "twitterUsername": null,
        "email": format!("hello@{login}.example"),
        "createdAt": ago(2900 * DAY),
        "isVerified": login == "acme",
        "viewerIsFollowing": st.following.contains(&login.to_ascii_lowercase()),
        "repositories": {"totalCount": repos.len()},
        "membersWithRole": {"totalCount": super::orgs::member_count(login), "nodes": people},
        "itemShowcase": {"hasPinnedItems": login == "acme", "items": {"nodes": repos}},
    }))
}

fn user(st: &DemoState, login: &str, me: &Value) -> Option<Value> {
    PEOPLE.iter().find(|p| p.0 == login)?;
    let mut out = person(login);
    let mut pinned = cards(st, |n| n == "acme/rocket");
    pinned.extend(own_repos(login).into_iter().filter(|r| r["isPrivate"] == false).take(3));
    let following = st.following.contains(&login.to_ascii_lowercase());
    let status = match st.statuses.get(login) {
        Some(Some(saved)) => saved.clone(),
        Some(None) => Value::Null,
        None if login == "linus-k" => Value::Null,
        None => json!({
            "emoji": ":rocket:",
            "emojiHTML": "<div><g-emoji>🚀</g-emoji></div>",
            "message": "Preparing the next launch",
            "indicatesLimitedAvailability": login == "ada",
            "expiresAt": null,
            "organization": null,
        }),
    };
    let social_urls: Vec<String> =
        st.social_accounts.get(login).cloned().unwrap_or_else(|| vec!["https://space.example".into()]);
    let social_nodes: Vec<Value> = social_urls
        .iter()
        .map(|url| {
            let display = if url == "https://space.example" {
                format!("@{login}@space.example")
            } else {
                url.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_string()
            };
            let provider = if url == "https://space.example" { "MASTODON" } else { "GENERIC" };
            json!({"provider": provider, "displayName": display, "url": url})
        })
        .collect();
    let more = json!({
        "__typename": "User",
        "pronouns": if login == "ada" { json!("she/her") } else { Value::Null },
        "websiteUrl": format!("https://{login}.example"),
        "twitterUsername": null,
        "createdAt": ago(1900 * DAY),
        "isViewer": me["login"] == login,
        "isFollowingViewer": login == "ada",
        "viewerIsFollowing": following,
        "status": status,
        "followers": {"totalCount": 1284 + u64::from(following)},
        "following": {"totalCount": 4},
        "starredRepositories": {"totalCount": st.starred.len()},
        "repositories": {"totalCount": own_repos(login).len()},
        "organizations": {"nodes": [
            {"id": "O_acme", "login": "acme", "name": "Acme Propulsion", "avatarUrl": ""},
            {"id": "O_moonbase", "login": "moonbase", "name": "Moonbase", "avatarUrl": ""},
        ]},
        "socialAccounts": {"nodes": social_nodes},
        "itemShowcase": {"hasPinnedItems": true, "items": {"nodes": pinned}},
        "contributionsCollection": {"contributionYears": [2026, 2025, 2024, 2023]},
    });
    if let (Some(out), Value::Object(more)) = (out.as_object_mut(), more) {
        out.extend(more);
        if let Some(Value::Object(edits)) = st.profile_edits.get(login) {
            for (k, v) in edits {
                let val = if v.as_str() == Some("") { Value::Null } else { v.clone() };
                out.insert(k.clone(), val);
            }
        }
    }
    Some(out)
}

fn demo_emoji_glyph(emoji: &str) -> &str {
    match emoji {
        ":palm_tree:" => "🌴",
        ":face_with_thermometer:" => "🤒",
        ":house:" => "🏠",
        ":dart:" => "🎯",
        ":rocket:" => "🚀",
        ":tada:" => "🎉",
        ":coffee:" => "☕",
        ":bulb:" => "💡",
        ":headphones:" => "🎧",
        ":speech_balloon:" => "💬",
        ":sparkles:" => "✨",
        ":fire:" => "🔥",
        ":heart:" => "❤️",
        ":computer:" => "💻",
        ":airplane:" => "✈️",
        ":calendar:" => "📆",
        other if !(other.starts_with(':') && other.ends_with(':')) => other,
        _ => "💬",
    }
}

fn change_status(st: &mut DemoState, vars: &Value, me: &Value) -> (u16, Value) {
    if let Ok(scopes) = std::env::var("DEMO_SCOPES").or_else(|_| std::env::var("OXEL_FAKE_SCOPES"))
        && !scopes.split([',', ' ']).any(|s| s == "user")
    {
        return (
            200,
            json!({
                "errors": [{
                    "type": "INSUFFICIENT_SCOPES",
                    "message": "Your token has not been granted the required scopes to execute this query. The 'changeUserStatus' mutation requires one of the following scopes: ['user']."
                }]
            }),
        );
    }
    let input = &vars["input"];
    let message = input.get("message").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    if message == Some("refuse me") {
        return (200, json!({"errors": [{"message": "Status could not be updated."}]}));
    }
    let emoji = input.get("emoji").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let busy = input.get("limitedAvailability").and_then(Value::as_bool).unwrap_or(false);
    let expires_at = input.get("expiresAt").and_then(Value::as_str).filter(|s| !s.is_empty());
    let org_id = input.get("organizationId").and_then(Value::as_str).filter(|s| !s.is_empty());
    let login = me["login"].as_str().unwrap_or("mona-dev").to_string();
    if emoji.is_none() && message.is_none() && !busy {
        st.statuses.insert(login, None);
        return (200, json!({"data": {"changeUserStatus": {"status": null}}}));
    }
    let emoji_html = emoji.map(|e| format!("<div><g-emoji>{}</g-emoji></div>", demo_emoji_glyph(e)));
    let organization = org_id.map(|id| match id {
        "O_acme" => json!({"id": "O_acme", "login": "acme", "name": "Acme Propulsion"}),
        "O_moonbase" => json!({"id": "O_moonbase", "login": "moonbase", "name": "Moonbase"}),
        other => json!({"id": other, "login": other, "name": other}),
    });
    let status = json!({
        "emoji": emoji,
        "emojiHTML": emoji_html,
        "message": message,
        "indicatesLimitedAvailability": busy,
        "expiresAt": expires_at,
        "organization": organization,
    });
    st.statuses.insert(login, Some(status.clone()));
    (200, json!({"data": {"changeUserStatus": {"status": status}}}))
}

pub fn handle_graphql(st: &mut DemoState, body: &str, me: &Value) -> Option<(u16, Value)> {
    let request: Value = serde_json::from_str(body).ok()?;
    let query = request["query"].as_str()?;
    let vars = &request["variables"];
    if query.contains("changeUserStatus") {
        return Some(change_status(st, vars, me));
    }
    let login = vars["login"].as_str().unwrap_or_default();
    let name = query.trim_start().strip_prefix("query ")?.split(['(', ' ']).next()?;
    let list = |rows: Vec<Value>| json!({"totalCount": rows.len(), "pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": rows});
    let others = || PEOPLE.iter().filter(|p| p.0 != login).map(|p| person(p.0)).collect::<Vec<_>>();
    let data = match name {
        "Profile" => match user(st, login, me).or_else(|| org(st, login)) {
            Some(owner) => json!({"repositoryOwner": owner}),
            None => json!({"repositoryOwner": null}),
        },
        "PersonId" => {
            let known = PEOPLE.iter().any(|p| p.0 == login) || me["login"] == login;
            json!({"repositoryOwner": known.then(|| json!({"id": format!("U_{login}")}))})
        }
        "Calendar" => json!({"user": {"contributionsCollection": calendar(login, vars)}}),
        "Activity" => json!({"user": {"contributionsCollection": activity(login, vars)}}),
        "OwnedRepos" if PEOPLE.iter().any(|p| p.0 == login) => {
            json!({"repositoryOwner": {"repositories": list(own_repos(login))}})
        }
        "OwnedRepos" => {
            json!({"repositoryOwner": {"repositories": list(cards(st, |n| n.split('/').next() == Some(login)))}})
        }
        "StarredRepos" => json!({"user": {"starredRepositories": list(cards(st, |n| st.starred.contains(n)))}}),
        "Followers" => json!({"user": {"followers": list(others())}}),
        "Following" => json!({"user": {"following": list(others())}}),
        "ReleaseCategories" => {
            let nodes = json!([{ "name": "Announcements" }, { "name": "General" }]);
            let answer = json!({ "data": { "repository": { "discussionCategories": { "nodes": nodes } } } });
            return Some((200, answer));
        }
        "SavedReplies" => json!({"viewer": {"savedReplies": {"nodes": [
            {"id": "SR_1", "title": "Thanks for the report", "body": "Thanks for the report! We'll look into it this week."},
            {"id": "SR_2", "title": "Needs steps", "body": "Could you add:\n\n1. What you did\n2. What you saw\n3. Which version you use"},
            {"id": "SR_3", "title": "Stale", "body": "Closing this because nothing happened here for a while. Please open a new issue if it comes back."},
        ]}}}),
        "MyForks" => return Some((200, super::repos::my_forks(st))),
        "RepoHead" => {
            let full = format!("{}/{}", vars["owner"].as_str()?, vars["name"].as_str()?);
            let repo = st.repos.get(&full)?;
            let open = |pulls: bool| super::lists::open_count(st, &full, pulls);
            let starred = st.starred.contains(&full);
            json!({"repository": {
                "nameWithOwner": full,
                "isPrivate": repo["private"], "isArchived": repo["archived"], "isFork": repo["fork"], "parent": repo["parent"]["full_name"].as_str().map(|p| json!({"nameWithOwner": p})),
                "isTemplate": repo["is_template"] == true, "isEmpty": super::repos::is_empty(st, &full),
                "defaultBranchRef": {"name": repo["default_branch"]},
                "viewerHasStarred": starred,
                "viewerSubscription": st.watching.get(&full).map_or("UNSUBSCRIBED", String::as_str),
                "stargazerCount": repo["stargazers_count"].as_u64().unwrap_or(0) + u64::from(starred),
                "forkCount": repo["forks_count"],
                "watchers": {"totalCount": repo["subscribers_count"]},
                "issues": {"totalCount": open(false)},
                "pullRequests": {"totalCount": open(true)},
                "discussions": {"totalCount": super::discussions::open(st, &full)},
                "hasIssuesEnabled": repo["has_issues"].as_bool().unwrap_or(true),
                "hasDiscussionsEnabled": repo["has_discussions"].as_bool().unwrap_or(false),
                "hasWikiEnabled": repo["has_wiki"].as_bool().unwrap_or(true),
                "hasProjectsEnabled": repo["has_projects"].as_bool().unwrap_or(true),
                "branches": {"totalCount": st.code.branches.get(&full).map_or(1, Vec::len)},
                "tags": {"totalCount": 3},
                "releases": {"totalCount": 2},
                "owner": {"login": vars["owner"], "avatarUrl": ""},
            }})
        }
        _ => return None,
    };
    Some((200, json!({ "data": data })))
}

/// Mona's page starts with this one.
const README: &str = "<h3>Hi, I'm Mona 👋</h3><p>I write <strong>flight software</strong> at \
    <a class=\"user-mention\" href=\"https://github.com/acme\">@acme</a>, mostly in Rust.</p>\
    <ul><li>🔭 Working on <a href=\"https://github.com/acme/rocket\">rocket</a></li>\
    <li>🌱 Learning orbital mechanics, slowly</li></ul>";

/// Acme's organization profile README (`acme/.github/profile/README.md`).
const ORG_README: &str = "<h3>Acme Propulsion</h3><p>Open flight software and ground tools built for \
    <a href=\"https://github.com/acme/rocket\">reliable launches</a>.</p>\
    <ul><li>Flight controllers in Rust</li><li>Telemetry decoders and test benches</li></ul>";

fn missing_user_scope() -> Option<(u16, Value)> {
    let scopes = std::env::var("DEMO_SCOPES").or_else(|_| std::env::var("OXEL_FAKE_SCOPES")).ok()?;
    if scopes.split([',', ' ']).any(|s| s == "user") {
        return None;
    }
    Some((403, json!({"message": "You need at least user scope to edit your profile."})))
}

fn social_list_json(urls: &[String]) -> Value {
    Value::Array(
        urls.iter()
            .map(|u| {
                let provider = if u == "https://space.example" { "mastodon" } else { "generic" };
                json!({"provider": provider, "url": u})
            })
            .collect(),
    )
}

pub fn handle_rest(st: &mut DemoState, method: &str, segs: &[&str], body: &str, me: &Value) -> Option<(u16, Value)> {
    let login = me["login"].as_str().unwrap_or("mona-dev").to_string();
    match (method, segs) {
        ("PATCH", ["user"]) => {
            if let Some(refusal) = missing_user_scope() {
                return Some(refusal);
            }
            let payload: Value = serde_json::from_str(body).unwrap_or_else(|_| json!({}));
            if let Some(obj) = payload.as_object() {
                for key in ["name", "bio", "company", "location", "blog"] {
                    if obj.get(key).and_then(Value::as_str) == Some("refuse me") {
                        return Some((422, json!({"message": "Profile could not be updated."})));
                    }
                }
                let entry = st.profile_edits.entry(login.clone()).or_insert_with(|| json!({}));
                if let Some(map) = entry.as_object_mut() {
                    for (k, v) in obj {
                        let target = if k == "blog" { "websiteUrl" } else { k.as_str() };
                        map.insert(target.into(), v.clone());
                    }
                }
            }
            Some((200, me.clone()))
        }
        ("GET", ["user", "social_accounts"]) => {
            let urls = st.social_accounts.get(&login).cloned().unwrap_or_else(|| vec!["https://space.example".into()]);
            Some((200, social_list_json(&urls)))
        }
        ("POST", ["user", "social_accounts"]) => {
            if let Some(refusal) = missing_user_scope() {
                return Some(refusal);
            }
            let payload: Value = serde_json::from_str(body).unwrap_or_else(|_| json!({}));
            let urls: Vec<String> = payload["account_urls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            if urls.iter().any(|u| u.contains("refuse")) {
                return Some((422, json!({"message": "Social account URL was refused."})));
            }
            let list = st.social_accounts.entry(login).or_insert_with(|| vec!["https://space.example".into()]);
            let to_add: Vec<String> = urls.into_iter().filter(|u| !list.contains(u)).collect();
            if list.len() + to_add.len() > 4 {
                return Some((422, json!({"message": "You may have at most 4 social accounts."})));
            }
            list.extend(to_add);
            Some((201, social_list_json(list)))
        }
        ("DELETE", ["user", "social_accounts"]) => {
            if let Some(refusal) = missing_user_scope() {
                return Some(refusal);
            }
            let payload: Value = serde_json::from_str(body).unwrap_or_else(|_| json!({}));
            let urls: Vec<String> = payload["account_urls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect();
            let list = st.social_accounts.entry(login).or_insert_with(|| vec!["https://space.example".into()]);
            list.retain(|u| !urls.contains(u));
            Some((204, json!({})))
        }
        ("GET", ["repos", "mona-dev", "mona-dev", "readme"]) => Some((200, Value::String(README.into()))),
        ("GET", ["repos", "acme", ".github", "contents", "profile", "README.md"]) => {
            Some((200, Value::String(ORG_README.into())))
        }
        ("GET", ["user", "repos"]) => {
            let seen = st.repos.iter().filter(|(name, _)| *name != super::walled::REPO);
            let mut repos: Vec<_> = seen.map(|(_, repo)| repo.clone()).collect();
            repos.sort_by_key(|r| r["id"].as_u64());
            Some((200, Value::Array(repos)))
        }
        ("PUT" | "DELETE", ["user", "starred", owner, name]) => {
            let repo = format!("{owner}/{name}");
            if method == "PUT" {
                st.starred.insert(repo)
            } else {
                st.starred.remove(&repo)
            };
            Some((204, json!({})))
        }
        ("PUT" | "DELETE", ["user", "following", login]) => {
            let key = login.to_ascii_lowercase();
            if method == "PUT" {
                st.following.insert(key);
            } else {
                st.following.remove(&key);
            }
            Some((204, json!({})))
        }
        ("PUT" | "DELETE", ["repos", owner, name, "subscription"]) => {
            if (*owner, *name) == ("umbrella", "locked") {
                return Some((403, json!({"message": "You cannot change notifications for this repository."})));
            }
            let ignored = body.contains("ignored");
            let state = match method {
                "DELETE" => "UNSUBSCRIBED",
                _ if ignored => "IGNORED",
                _ => "SUBSCRIBED",
            };
            st.watching.insert(format!("{owner}/{name}"), state.into());
            Some((if method == "PUT" { 200 } else { 204 }, json!({"subscribed": !ignored, "ignored": ignored})))
        }
        _ => None,
    }
}
