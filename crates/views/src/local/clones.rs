//! Local repositories page: lists clones found on disk, filters them, and clones new repositories.

use std::{ops::Range, path::PathBuf};

use git::{CloneOptions, Progress, Repo};
use gpui_kit::{prelude::*, *};
use ui::{
    ActiveLook, Button, ButtonVariants, Checkbox, Disableable, Input, InputEvent, InputState, Octicon, Scrollbar,
    Spinner, color, octicon,
};

use crate::{
    CloneInfo, ClonesChanged, Page, Route, SettingsChanged,
    bits::{EMPTY_LIST, counter, heading, hstack, list_box, page_column, row_height, strong, tag, vstack},
    hub,
    local::util::{describe_git_error, display_path, expand_tilde, scan_roots},
};

const ROW_HEIGHT: f32 = 64.;

struct CloneError {
    summary: String,
    details: Option<String>,
    show_details: bool,
}

pub struct ClonesPage {
    filter: Entity<InputState>,
    filtered: Vec<CloneInfo>,
    scroll: UniformListScrollHandle,
    clone_open: bool,
    no_history: bool,
    no_contents: bool,
    skip_lfs: bool,
    folders: Entity<InputState>,
    pub(super) show_hidden: bool,
    url_input: Entity<InputState>,
    dir_input: Entity<InputState>,
    cloning: bool,
    progress: Option<Progress>,
    error: Option<CloneError>,
    focus: FocusHandle,
}

impl ClonesPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter local repositories…"));
        cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.refilter(cx);
                cx.notify();
            }
        })
        .detach();

        let default_dir = default_clone_parent(cx);
        let url_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://github.com/owner/repo.git or owner/repo"));
        let dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Destination folder")
                .default_value(default_dir.display().to_string())
        });
        cx.subscribe_in(&url_input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.start_clone(window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&dir_input, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.start_clone(window, cx);
            }
        })
        .detach();

        let h = hub(cx).clone();
        cx.subscribe(&h, |this, _, _: &ClonesChanged, cx| {
            this.refilter(cx);
            cx.notify();
        })
        .detach();
        let mut folders = h.read(cx).settings.git.folders.clone();
        let mut hidden = h.read(cx).settings.git.hidden.clone();
        cx.subscribe(&h, move |_, h, _: &SettingsChanged, cx| {
            h.update(cx, |hub, cx| {
                let git = &hub.settings.git;
                if folders != git.folders {
                    folders = git.folders.clone();
                    hidden = git.hidden.clone();
                    hub.refresh_clones(cx);
                } else if hidden != git.hidden {
                    let old = std::mem::replace(&mut hidden, git.hidden.clone());
                    hub.clones.retain(|c| !hidden.iter().any(|p| std::path::Path::new(p) == c.path));
                    for path in old.into_iter().filter(|p| !hidden.contains(p)) {
                        hub.register_clone(path.into(), cx);
                    }
                    cx.emit(ClonesChanged);
                }
            });
        })
        .detach();

        cx.subscribe_in(&h, window, |this, h, open: &crate::hub::Open, window, cx| {
            if open.place.route == Route::Clones
                && !this.cloning
                && let Some(url) = h.update(cx, |hub, _| hub.clone_prefill.take())
            {
                this.clone_open = true;
                this.url_input.update(cx, |input, cx| {
                    input.set_value(url, window, cx);
                    input.focus(window, cx);
                });
                cx.notify();
            }
        })
        .detach();

        let prefill = h.update(cx, |hub, cx| {
            hub.refresh_clones(cx);
            hub.clone_prefill.take()
        });

        let clone_open = prefill.is_some();
        if let Some(url) = prefill {
            url_input.update(cx, |input, cx| {
                input.set_value(url, window, cx);
                input.focus(window, cx);
            });
        }

        let mut this = Self {
            filter,
            filtered: vec![],
            scroll: UniformListScrollHandle::new(),
            clone_open,
            no_history: false,
            no_contents: false,
            skip_lfs: false,
            folders: cx
                .new(|cx| InputState::new(window, cx).placeholder("Only these folders, with commas between them")),
            show_hidden: false,
            url_input,
            dir_input,
            cloning: false,
            progress: None,
            error: None,
            focus: cx.focus_handle(),
        };
        this.refilter(cx);
        this
    }

    pub(super) fn clone_error(&mut self, err: git::GitError, cx: &mut Context<Self>) {
        let (summary, details) = describe_git_error(&err);
        self.error = Some(CloneError { summary, details, show_details: false });
        cx.notify();
    }

    fn refilter(&mut self, cx: &App) {
        let q = self.filter.read(cx).value().trim().to_lowercase();
        let words: Vec<&str> = q.split_whitespace().collect();
        let clones = &hub(cx).read(cx).clones;
        self.filtered = clones
            .iter()
            .filter(|c| {
                if words.is_empty() {
                    return true;
                }
                let name = c.name.to_lowercase();
                let path = c.path.to_string_lossy().to_lowercase();
                let branch = c.branch.as_deref().unwrap_or("").to_lowercase();
                let github = c.github.as_deref().unwrap_or("").to_lowercase();
                words.iter().all(|w| name.contains(w) || path.contains(w) || branch.contains(w) || github.contains(w))
            })
            .cloned()
            .collect();
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose destination folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(dir) = paths.into_iter().next() else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                this.dir_input.update(cx, |input, cx| input.set_value(dir.display().to_string(), window, cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn start_clone(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.cloning {
            return;
        }
        let raw_url = self.url_input.read(cx).value().trim().to_string();
        if raw_url.is_empty() {
            self.error = Some(CloneError {
                summary: "Enter a repository URL or owner/name to clone.".into(),
                details: None,
                show_details: false,
            });
            cx.notify();
            return;
        }
        let url = normalize_clone_url(&raw_url);
        let raw_dir = self.dir_input.read(cx).value().trim().to_string();
        let parent = if raw_dir.is_empty() {
            default_clone_parent(cx)
        } else {
            expand_tilde(&raw_dir, std::env::home_dir().as_deref())
        };
        let repo_name = repo_name_from_url(&url).unwrap_or_else(|| "repo".into());
        let target = parent.join(&repo_name);
        if target.exists() {
            self.error = Some(CloneError {
                summary: format!("Folder already exists: {}", display_path(&target)),
                details: None,
                show_details: false,
            });
            cx.notify();
            return;
        }

        self.cloning = true;
        self.progress = Some(Progress { phase: "Cloning".into(), percent: None });
        self.error = None;
        cx.notify();

        let (tx, rx) = async_channel::bounded::<Progress>(32);
        let target_bg = target.clone();
        let options = CloneOptions {
            no_history: self.no_history,
            no_contents: self.no_contents,
            skip_lfs: self.skip_lfs,
            folders: self
                .folders
                .read(cx)
                .value()
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        };
        let work = cx.background_spawn(async move {
            if let Some(p) = target_bg.parent()
                && let Err(e) = std::fs::create_dir_all(p)
            {
                return Err(git::GitError::Io(e));
            }
            Repo::clone_with(&url, &target_bg, &options, &mut |p| {
                let _ = tx.try_send(p);
            })
            .map(|_| target_bg)
        });

        cx.spawn(async move |this, cx| {
            while let Ok(p) = rx.recv().await {
                if this
                    .update(cx, |this, cx| {
                        this.progress = Some(p);
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let res = work.await;
            let _ = this.update(cx, |this, cx| {
                this.cloning = false;
                this.progress = None;
                match res {
                    Ok(cloned_path) => {
                        this.clone_open = false;
                        hub(cx).clone().update(cx, |hub, cx| {
                            hub.register_clone(cloned_path.clone(), cx);
                            hub.open(0, Route::Local { path: cloned_path }, false, cx);
                        });
                    }
                    Err(err) => {
                        this.clone_error(err, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(info) = self.filtered.get(ix) else {
            return Empty.into_any_element();
        };
        let p = cx.palette();
        let path = info.path.clone();
        let folder = display_path(&info.path);
        let branch = info.branch.clone().unwrap_or_else(|| "detached".into());
        let github = info.github.clone();
        let ahead_behind = match (info.ahead, info.behind) {
            (0, 0) => None,
            (a, 0) => Some(format!("↑{a}")),
            (0, b) => Some(format!("↓{b}")),
            (a, b) => Some(format!("↑{a} ↓{b}")),
        };

        hstack(12.)
            .id(("clone-row", ix))
            .role(Role::ListItem)
            .aria_label(format!("Open local repository {}", info.name))
            .w_full()
            .h(row_height(ROW_HEIGHT, 48., cx))
            .px(px(16.))
            .when(ix + 1 < self.filtered.len(), |d| d.border_b_1().border_color(color(p.border_muted)))
            .cursor_pointer()
            .hover(|s| s.bg(color(p.control_transparent_bg_hover)))
            .on_click(move |e, _, cx| {
                hub(cx).clone().update(cx, |h, cx| {
                    h.open(0, Route::Local { path: path.clone() }, e.modifiers().secondary(cx), cx)
                });
            })
            .child(octicon(Octicon::Repo, p.fg_muted).size(px(16.)))
            .child(
                vstack(2.)
                    .flex_1()
                    .min_w_0()
                    .child(
                        hstack(8.)
                            .child(strong(info.name.clone()))
                            .children(github.map(|repo| tag(repo, p.fg_link, p.border_accent_muted))),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(cx.look().code_font.clone())
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(folder),
                    ),
            )
            .child(
                hstack(8.)
                    .flex_none()
                    .child(
                        hstack(4.)
                            .px(px(8.))
                            .py(px(2.))
                            .rounded(px(6.))
                            .bg(color(p.bg_muted))
                            .border_1()
                            .border_color(color(p.border_muted))
                            .text_size(px(12.))
                            .child(octicon(Octicon::GitBranch, p.fg_muted).size(px(12.)))
                            .child(branch),
                    )
                    .children(ahead_behind.map(|ab| {
                        div()
                            .font_family(cx.look().code_font.clone())
                            .text_size(px(12.))
                            .text_color(color(p.fg_muted))
                            .child(ab)
                    }))
                    .when(info.changes > 0, |d| {
                        d.child(tag(
                            if info.changes == 1 { "1 change".into() } else { format!("{} changes", info.changes) },
                            p.fg_attention,
                            p.border_attention_muted,
                        ))
                    }),
            )
            .child(div().id(("clone-actions", ix)).on_click(|_, _, cx| cx.stop_propagation()).child(self.clone_menu(
                ix,
                info.path.clone(),
                cx,
            )))
            .into_any_element()
    }
}

fn default_clone_parent(cx: &App) -> PathBuf {
    let configured = &hub(cx).read(cx).settings.git.folders;
    let roots = scan_roots(configured);
    if let Some(first) = roots.into_iter().next() {
        return first;
    }
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("/tmp")).join("Code")
}

/// Turns `owner/repo` shorthand into a GitHub HTTPS clone URL; leaves full URLs and paths intact.
pub fn normalize_clone_url(input: &str) -> String {
    let s = input.trim();
    if !s.contains("://") && !s.starts_with("git@") && !s.starts_with('/') && !s.starts_with('.') {
        let mut parts = s.split('/');
        if let (Some(owner), Some(repo), None) = (parts.next(), parts.next(), parts.next())
            && !owner.is_empty()
            && !repo.is_empty()
        {
            let clean = repo.strip_suffix(".git").unwrap_or(repo);
            return format!("https://github.com/{owner}/{clean}.git");
        }
    }
    s.to_owned()
}

pub fn repo_name_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim().trim_end_matches('/');
    let last = trimmed.rsplit(['/', ':']).next()?;
    let name = last.strip_suffix(".git").unwrap_or(last);
    (!name.is_empty()).then(|| name.to_owned())
}

impl Focusable for ClonesPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Page for ClonesPage {
    fn title(&self, _: &App) -> SharedString {
        "Local repositories".into()
    }
    fn icon(&self, cx: &App) -> (Octicon, u32) {
        (Octicon::DeviceDesktop, cx.palette().fg_muted)
    }
}

impl Render for ClonesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.palette();
        let scanning = hub(cx).read(cx).clones_scanning;
        let count = self.filtered.len();

        let error_bar = self.error.as_ref().map(|err| {
            let show = err.show_details;
            vstack(6.)
                .flex_none()
                .px(px(16.))
                .py(px(10.))
                .rounded(px(6.))
                .bg(color(p.bg_danger_muted))
                .border_1()
                .border_color(color(p.border_danger_muted))
                .child(
                    hstack(8.)
                        .child(octicon(Octicon::Alert, p.fg_danger))
                        .child(div().flex_1().text_color(color(p.fg_danger)).child(err.summary.clone()))
                        .when(err.details.is_some(), |d| {
                            d.child(
                                Button::new("clone-err-details")
                                    .small()
                                    .ghost()
                                    .label(if show { "Hide details" } else { "Show details" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(e) = &mut this.error {
                                            e.show_details = !e.show_details;
                                            cx.notify();
                                        }
                                    })),
                            )
                        })
                        .child(
                            Button::new("clone-err-close")
                                .small()
                                .ghost()
                                .icon(Octicon::X)
                                .accessibility_label("Dismiss error")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.error = None;
                                    cx.notify();
                                })),
                        ),
                )
                .when(show, |d| {
                    d.children(err.details.as_ref().map(|det| {
                        div()
                            .p(px(8.))
                            .rounded(px(4.))
                            .bg(color(p.bg_default))
                            .font_family(cx.look().code_font.clone())
                            .text_size(px(12.))
                            .child(det.clone())
                    }))
                })
        });

        let clone_panel = self.clone_open.then(|| {
            let progress_text = self.progress.as_ref().map(|pr| match pr.percent {
                Some(pct) => format!("{}… {pct}%", pr.phase),
                None => format!("{}…", pr.phase),
            });
            vstack(10.)
                .flex_none()
                .p(px(16.))
                .rounded(px(6.))
                .bg(color(p.bg_muted))
                .border_1()
                .border_color(color(p.border_default))
                .child(
                    hstack(8.)
                        .child(div().w(px(72.)).text_size(px(12.)).text_color(color(p.fg_muted)).child("Repository"))
                        .child(div().flex_1().child(Input::new(&self.url_input))),
                )
                .child(strong("Leave out"))
                .child(
                    Checkbox::new("no-history")
                        .label("History (only the newest commit of each branch)")
                        .checked(self.no_history)
                        .on_change(cx.listener(|this, on: &bool, _, cx| {
                            this.no_history = *on;
                            cx.notify()
                        })),
                )
                .child(
                    Checkbox::new("no-contents")
                        .label("Contents of files until something needs them")
                        .checked(self.no_contents)
                        .on_change(cx.listener(|this, on: &bool, _, cx| {
                            this.no_contents = *on;
                            cx.notify()
                        })),
                )
                .child(
                    Checkbox::new("skip-lfs")
                        .label("Git LFS files (keep pointers until downloaded)")
                        .checked(self.skip_lfs)
                        .on_change(cx.listener(|this, on: &bool, _, cx| {
                            this.skip_lfs = *on;
                            cx.notify()
                        })),
                )
                .child(Input::new(&self.folders))
                .child(
                    hstack(8.)
                        .child(div().w(px(72.)).text_size(px(12.)).text_color(color(p.fg_muted)).child("Folder"))
                        .child(div().flex_1().child(Input::new(&self.dir_input)))
                        .child(
                            Button::new("clone-choose-dir")
                                .small()
                                .label("Choose…")
                                .disabled(self.cloning)
                                .on_click(cx.listener(|this, _, window, cx| this.choose_folder(window, cx))),
                        ),
                )
                .child(
                    hstack(8.)
                        .justify_end()
                        .children(progress_text.map(|msg| {
                            hstack(6.)
                                .flex_1()
                                .text_size(px(12.))
                                .text_color(color(p.fg_muted))
                                .child(Spinner::new())
                                .child(msg)
                        }))
                        .child(Button::new("clone-cancel").small().label("Cancel").disabled(self.cloning).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.clone_open = false;
                                this.error = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            Button::new("clone-start")
                                .small()
                                .primary()
                                .label(if self.cloning { "Cloning…" } else { "Clone" })
                                .loading(self.cloning)
                                .disabled(self.cloning)
                                .on_click(cx.listener(|this, _, window, cx| this.start_clone(window, cx))),
                        ),
                )
        });

        let body: AnyElement = if count == 0 {
            let msg = if scanning {
                "Scanning folders for git repositories…"
            } else if !self.filter.read(cx).value().trim().is_empty() {
                "No local repositories match that filter."
            } else {
                "No local repositories found. Add clone folders in Settings or clone a repository."
            };
            vstack(10.)
                .flex_1()
                .items_center()
                .justify_center()
                .p(px(32.))
                .when(scanning, |d| d.child(Spinner::new()))
                .child(div().text_color(color(p.fg_muted)).child(msg))
                .into_any_element()
        } else {
            let list_el = uniform_list(
                "clones-list",
                count,
                cx.processor(|this, range: Range<usize>, _, cx| range.map(|i| this.row(i, cx)).collect::<Vec<_>>()),
            )
            .track_scroll(&self.scroll)
            .size_full();
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(list_el)
                .child(Scrollbar::vertical(&self.scroll))
                .into_any_element()
        };

        let rows = f32::from(row_height(ROW_HEIGHT, 48., cx)) * count as f32;
        page_column(window)
            .id("clones-page")
            .track_focus(&self.focus)
            .h_full()
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                hstack(10.)
                    .flex_none()
                    .child(heading("Local repositories"))
                    .child(counter(count, p))
                    .child(div().flex_1().max_w(px(320.)).child(Input::new(&self.filter)))
                    .child(div().flex_1())
                    .child(
                        Button::new("clones-refresh")
                            .icon(Octicon::Sync)
                            .label("Refresh")
                            .loading(scanning)
                            .disabled(scanning)
                            .on_click(|_, _, cx| {
                                hub(cx).clone().update(cx, |h, cx| h.refresh_clones(cx));
                            }),
                    )
                    .child(Button::new("clones-publish").icon(Octicon::RepoPush).label("Publish a folder…").on_click(
                        |_, _, cx| {
                            let account = hub(cx).read(cx).main_account().map_or(0, |a| a.id);
                            crate::repos::setup::choose_folder(account, None, cx);
                        },
                    ))
                    .child(
                        Button::new("clones-clone")
                            .primary()
                            .icon(Octicon::RepoClone)
                            .label("Clone a repository…")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.clone_open = !this.clone_open;
                                if this.clone_open {
                                    this.url_input.update(cx, |i, cx| i.focus(window, cx));
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                hstack(12.)
                    .child(
                        Button::new("init")
                            .label("Make a repository of a folder…")
                            .on_click(cx.listener(|this, _, window, cx| this.choose_repository(window, cx))),
                    )
                    .children(self.hidden_line(cx)),
            )
            .children(error_bar)
            .children(clone_panel)
            .child(list_box(if count == 0 { EMPTY_LIST } else { rows }, p).child(body))
    }
}
