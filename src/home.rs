use std::collections::{HashMap, HashSet};

use gpui::component::input::{Input, InputEvent, InputState};
use gpui::prelude::FluentBuilder as _;
use gpui::*;

use crate::app::{self, t, tf, AppState};
use crate::icons::icon;
use crate::store::history::{self, DiffLine, EntryDiffPreview, HistoryEntryMeta, HistoryFileMeta};
use crate::store::recent::RecentEntry;
use crate::store::tags::TagEntry;
use crate::theme::{gray, pal, rgba8, white, Palette};
use crate::titlebar::TitleBar;
use crate::ui;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Home,
    Tags,
    History,
}

/// 履歴エントリ一覧のモーダルウィンドウ
struct HistoryEntryModal {
    focus_handle: FocusHandle,
    file: HistoryFileMeta,
    entries: Vec<HistoryEntryMeta>,
    previews: HashMap<u64, EntryDiffPreview>,
    selected: Option<usize>,
}

/// 差分の詳細モーダルウィンドウ
struct HistoryDiffModal {
    focus_handle: FocusHandle,
    lines: Result<Vec<DiffLine>, String>,
}

pub struct HomeView {
    focus_handle: FocusHandle,
    tab: Tab,
    recent: Vec<RecentEntry>,
    tag_entries: Vec<TagEntry>,
    tag_counts: Vec<(String, usize)>,
    exists: HashMap<String, bool>,
    history_files: Vec<HistoryFileMeta>,
    selected_tags: HashSet<String>,
    search: Entity<InputState>,
    memo_input: Entity<InputState>,
    editing_memo: Option<String>,
    history_select: bool,
    history_selected: HashSet<String>,
    title_bar: Entity<TitleBar>,
    _subscriptions: Vec<Subscription>,
}

impl HomeView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "ui.tm_search_placeholder")));
        let memo_input = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "ui.tm_memo_placeholder")));
        let library = AppState::get(cx).library.clone();
        let subscriptions = vec![
            cx.observe(&library, |this, _, cx| this.reload(cx)),
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe_in(&memo_input, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => this.commit_memo(window, cx),
                _ => {}
            }),
            cx.observe_window_appearance(window, |_, window, cx| {
                if AppState::get(cx).settings.theme == crate::settings::ThemePref::Auto {
                    app::apply_theme(Some(window), cx);
                }
            }),
        ];
        window.set_window_title("MdView");
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let mut this = Self {
            focus_handle,
            tab: Tab::Home,
            recent: Vec::new(),
            tag_entries: Vec::new(),
            tag_counts: Vec::new(),
            exists: Default::default(),
            history_files: Vec::new(),
            selected_tags: HashSet::new(),
            search,
            memo_input,
            editing_memo: None,
            history_select: false,
            history_selected: HashSet::new(),
            title_bar: cx.new(|_| TitleBar::new("", true)),
            _subscriptions: subscriptions,
        };
        this.reload(cx);
        this
    }

    /// 保存データを読み直す
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let library = AppState::get(cx).library.clone();
        library.update(cx, |l, _| l.reload_tags());
        let (recent, tag_entries, mut counts, exists, history_files) = {
            let lib = library.read(cx);
            (
                lib.recent().get_all(),
                lib.tags().get_all_entries(),
                lib.tags().get_counts(),
                lib.tags().validate_paths().into_iter().collect(),
                lib.history().get_files(),
            )
        };
        counts.sort_by(|a, b| b.1.cmp(&a.1));
        self.recent = recent;
        self.tag_entries = tag_entries;
        self.tag_counts = counts;
        self.exists = exists;
        self.history_files = history_files;
        cx.notify();
    }

    /// ファイルを開き、開けたらこのホームウィンドウを閉じる
    fn open_path(path: &str, window: &mut Window, cx: &mut App) {
        match app::open_document(None, Some(path.to_string()), None, None, cx) {
            Ok(_) => window.remove_window(),
            Err(e) => eprintln!("mdview: {}", e),
        }
    }

    fn commit_memo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.editing_memo.take() else { return };
        let memo: String = self.memo_input.read(cx).value().trim().chars().take(100).collect();
        let memo = if memo.is_empty() { None } else { Some(memo) };
        let library = AppState::get(cx).library.clone();
        library.update(cx, |l, cx| l.set_memo(&path, memo, cx));
        self.memo_input.update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    fn cancel_memo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_memo.take().is_some() {
            self.memo_input.update(cx, |i, cx| i.set_value("", window, cx));
            cx.notify();
        }
    }

    fn open_entry_modal(&mut self, file: &HistoryFileMeta, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(entries) = history::get_entries(&file.file_hash) else { return };
        let previews = history::get_entry_previews(&file.file_hash).unwrap_or_default();
        // スナップショットを除き、保存済みは最初の1件だけ残す
        let deltas: Vec<HistoryEntryMeta> = entries.into_iter().filter(|e| e.entry_type != "snapshot").collect();
        let first_saved = deltas.iter().position(|e| e.saved);
        let visible: Vec<HistoryEntryMeta> = deltas
            .into_iter()
            .enumerate()
            .filter(|(i, e)| !e.saved || Some(*i) == first_saved)
            .map(|(_, e)| e)
            .collect();
        let display_name = if file.file_path.is_empty() {
            t(cx, "ui.history_temp_file").to_string()
        } else {
            ui::file_name(&file.file_path)
        };
        let title = format!("{} - {}", t(cx, "ui.history_entry_modal_title"), display_name);
        let parent = window.window_handle();
        let file_meta = file.clone();
        let preview_map: HashMap<u64, EntryDiffPreview> = previews.into_iter().map(|p| (p.timestamp, p)).collect();
        app::open_modal(parent, &title, size(px(560.), px(480.)), true, cx, move |_, cx| HistoryEntryModal {
            focus_handle: cx.focus_handle(),
            file: file_meta,
            entries: visible,
            previews: preview_map,
            selected: None,
        });
    }

    // --- 共通部品 ---

    fn panel_header(&self, title: SharedString, cx: &App) -> Div {
        let p = pal(cx);
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(12.))
            .px(px(32.))
            .pt(px(16.))
            .pb(px(12.))
            .border_b_1()
            .border_color(p.border)
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title))
    }

    fn tag_badge(tag: String, p: &Palette) -> Div {
        div()
            .px(px(6.))
            .py(px(1.))
            .rounded(px(4.))
            .bg(p.link_tint(0.08))
            .text_color(p.link)
            .text_size(px(10.))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .child(tag)
    }

    fn icon_button(id: impl Into<ElementId>, name: &'static str, danger: bool, disabled: bool, p: &Palette) -> Stateful<Div> {
        let (text, border, text2, danger_color) = (p.text, p.border, p.text2, p.danger);
        div()
            .id(id)
            .group("home-icon-btn")
            .size(px(28.))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_color(text2)
            .when(disabled, |d| d.opacity(0.4))
            .when(!disabled, |d| {
                d.cursor_pointer().hover(move |s| {
                    if danger {
                        s.text_color(danger_color).border_color(danger_color)
                    } else {
                        s.bg(gray(0.2)).text_color(text).border_color(border)
                    }
                })
            })
            .child(
                svg()
                    .path(format!("mdview/{}.svg", name))
                    .size(px(14.))
                    .text_color(text2)
                    .when(!disabled, |s| {
                        s.group_hover("home-icon-btn", move |s| {
                            s.text_color(if danger { danger_color } else { text })
                        })
                    }),
            )
    }

    fn render_nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let item = |id: &'static str, name: &'static str, label: SharedString, tab: Tab, this: &Self, cx: &mut Context<Self>| {
            let active = this.tab == tab;
            div()
                .id(id)
                .group(id)
                .size(px(40.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(2.))
                .rounded(px(6.))
                .cursor_pointer()
                .map(|d| {
                    if active {
                        d.bg(p.link_tint(0.08)).text_color(p.link).hover(|s| s.bg(p.link_tint(0.14)))
                    } else {
                        d.text_color(p.text2).hover(|s| s.bg(gray(0.2)).text_color(p.text))
                    }
                })
                .child(
                    svg()
                        .path(format!("mdview/{}.svg", name))
                        .size(px(18.))
                        .map(|s| {
                            if active {
                                s.text_color(p.link)
                            } else {
                                s.text_color(p.text2).group_hover(id, |s| s.text_color(p.text))
                            }
                        }),
                )
                .child(div().text_size(px(9.)).line_height(relative(1.)).child(label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
        };
        div()
            .w(px(52.))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .items_center()
            .py(px(8.))
            .gap(px(2.))
            .bg(p.bg2)
            .border_r_1()
            .border_color(p.border)
            .child(item("nav-home", "home", t(cx, "ui.home_tab"), Tab::Home, self, cx))
            .child(item("nav-tags", "tag", t(cx, "ui.home_tags_tab"), Tab::Tags, self, cx))
            .child(item("nav-history", "clock", t(cx, "ui.history_tab"), Tab::History, self, cx))
    }

    // --- ホームタブ ---

    fn render_home_tab(&self, cx: &mut Context<Self>) -> Div {
        let p = pal(cx);
        let card = |id: &'static str, name: &'static str, title: SharedString, desc: SharedString| {
            div()
                .id(id)
                .flex_1()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(20.))
                .py(px(16.))
                .border_1()
                .border_color(p.border)
                .rounded(px(8.))
                .bg(p.bg2)
                .cursor_pointer()
                .hover(|s| s.border_color(p.link).bg(p.link_tint(0.08)))
                .child(
                    div()
                        .size(px(36.))
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .bg(p.link_tint(0.08))
                        .child(icon(name, 18., p.link)),
                )
                .child(
                    div()
                        .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).mb(px(2.)).child(title))
                        .child(div().text_size(px(11.)).text_color(p.text2).child(desc)),
                )
        };
        let tags_by_path: HashMap<&str, &Vec<String>> = self.tag_entries.iter().map(|e| (e.path.as_str(), &e.tags)).collect();

        let inner = div()
            .flex_shrink_0()
            .max_w(px(900.))
            .px(px(32.))
            .pt(px(32.))
            .child(div().text_size(px(24.)).font_weight(FontWeight::SEMIBOLD).line_height(relative(1.25)).mb(px(4.)).child(t(cx, "ui.home_greeting")))
            .child(div().text_size(px(13.)).text_color(p.text2).mb(px(24.)).child(t(cx, "ui.home_greeting_sub")))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .mb(px(32.))
                    .child(
                        card("card-new", "plus", t(cx, "ui.home_new_file"), t(cx, "ui.home_new_file_desc")).on_click(|_, window, cx| {
                            if app::new_document(cx) {
                                window.remove_window();
                            }
                        }),
                    )
                    .child(
                        card("card-open", "folder", t(cx, "ui.home_open_file"), t(cx, "ui.home_open_file_desc"))
                            .on_click(|_, _, cx| app::prompt_open_file(true, cx)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .mb(px(8.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.text2)
                            .whitespace_nowrap()
                            .child(t(cx, "ui.home_recent_files").to_uppercase()),
                    )
                    .child(div().flex_1().h(px(1.)).bg(p.border)),
            );

        let list = div()
            .id("home-recent-wrapper")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .max_w(px(900.))
            .px(px(32.))
            .pb(px(24.))
            .map(|d| {
                if self.recent.is_empty() {
                    return d.child(div().px(px(12.)).py(px(32.)).text_center().text_size(px(13.)).text_color(p.text2).child(t(cx, "ui.home_no_recent")));
                }
                d.children(self.recent.iter().enumerate().map(|(i, entry)| {
                    let path = entry.path.clone();
                    let path_rm = entry.path.clone();
                    let tags = tags_by_path.get(entry.path.as_str()).map(|t| (*t).clone()).unwrap_or_default();
                    div()
                        .id(("recent", i))
                        .group("recent-item")
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.bg(gray(0.08)))
                        .child(div().size(px(28.)).flex().flex_shrink_0().items_center().justify_center().child(icon("file", 16., p.text2)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(p.text).truncate().child(entry.title.clone()))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_family(Palette::mono())
                                        .text_color(p.text2)
                                        .truncate()
                                        .child(ui::shorten_dir(&entry.path)),
                                ),
                        )
                        .when(!tags.is_empty(), |d| {
                            d.child(div().flex().flex_shrink_0().gap(px(4.)).children(tags.into_iter().take(3).map(|tag| Self::tag_badge(tag, &p))))
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .text_size(px(11.))
                                .text_color(p.text2)
                                .child(ui::relative_time(entry.last_opened, cx)),
                        )
                        .child(
                            div()
                                .id(("recent-rm", i))
                                .flex_shrink_0()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded(px(4.))
                                .text_size(px(14.))
                                .line_height(relative(1.))
                                .text_color(p.text2)
                                .opacity(0.)
                                .group_hover("recent-item", |s| s.opacity(1.))
                                .hover(|s| s.text_color(p.danger).bg(gray(0.15)))
                                .child("×")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    let library = AppState::get(cx).library.clone();
                                    library.update(cx, |l, cx| l.remove_recent(&path_rm, cx));
                                })),
                        )
                        .on_click(move |_, window, cx| Self::open_path(&path, window, cx))
                }))
            });

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.panel_header(t(cx, "ui.home_tab"), cx))
            .child(inner)
            .child(list)
    }

    // --- タグタブ ---

    fn filtered_tag_entries(&self, cx: &App) -> Vec<TagEntry> {
        let query = self.search.read(cx).value().to_lowercase();
        let keywords: Vec<&str> = query.split(|c: char| c.is_whitespace() || c == ',').filter(|s| !s.is_empty()).collect();
        self.tag_entries
            .iter()
            .filter(|e| {
                if !self.selected_tags.is_empty() && !e.tags.iter().any(|t| self.selected_tags.contains(t)) {
                    return false;
                }
                keywords.iter().all(|k| {
                    e.path.to_lowercase().contains(k)
                        || e.tags.iter().any(|t| t.to_lowercase().contains(k))
                        || e.memo.as_deref().map_or(false, |m| m.to_lowercase().contains(k))
                })
            })
            .cloned()
            .collect()
    }

    fn render_tags_tab(&self, cx: &mut Context<Self>) -> Div {
        let p = pal(cx);
        let entries = self.filtered_tag_entries(cx);
        let chip = |id: SharedString, label: String, active: bool| {
            div()
                .id(ElementId::Name(id))
                .flex_shrink_0()
                .px(px(10.))
                .py(px(3.))
                .rounded(px(16.))
                .border_1()
                .text_size(px(11.))
                .whitespace_nowrap()
                .cursor_pointer()
                .map(|d| {
                    if active {
                        d.bg(p.link).text_color(white()).border_color(p.link)
                    } else {
                        d.border_color(p.border).text_color(p.text2).hover(|s| s.border_color(p.link).text_color(p.link))
                    }
                })
                .child(label)
        };
        let all_active = self.selected_tags.is_empty();
        let all_label = if all_active {
            format!("✓ {}", t(cx, "ui.tm_all_tags"))
        } else {
            t(cx, "ui.tm_all_tags").to_string()
        };

        let header = self
            .panel_header(t(cx, "ui.home_tags_tab"), cx)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .w(px(260.))
                    .px(px(10.))
                    .py(px(6.))
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(6.))
                    .bg(p.bg)
                    .text_size(px(12.))
                    .child(icon("search", 14., p.text2))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.search).appearance(false))),
            );

        let toolbar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(8.))
            .px(px(32.))
            .py(px(8.))
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .id("home-tag-chips")
                    .flex()
                    .flex_1()
                    .gap(px(4.))
                    .overflow_x_scroll()
                    .child(chip("chip-all".into(), all_label, all_active).on_click(cx.listener(|this, _, _, cx| {
                        this.selected_tags.clear();
                        cx.notify();
                    })))
                    .children(self.tag_counts.iter().map(|(tag, _)| {
                        let name = tag.clone();
                        let active = self.selected_tags.contains(tag);
                        chip(format!("chip-{}", tag).into(), tag.clone(), active).on_click(cx.listener(move |this, _, _, cx| {
                            if !this.selected_tags.remove(&name) {
                                this.selected_tags.insert(name.clone());
                            }
                            cx.notify();
                        }))
                    })),
            );

        let filtering = !self.search.read(cx).value().is_empty() || !self.selected_tags.is_empty();
        let table = div()
            .id("home-tag-table-wrapper")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(32.))
            .pb(px(24.))
            .map(|d| {
                if entries.is_empty() {
                    return d.child(
                        div()
                            .px(px(32.))
                            .py(px(48.))
                            .text_center()
                            .text_size(px(13.))
                            .text_color(p.text2)
                            .child(if filtering { t(cx, "ui.tm_no_results") } else { t(cx, "ui.tm_no_files") }),
                    );
                }
                let th = |label: SharedString, width: f32| {
                    div()
                        .w(relative(width))
                        .flex_shrink_0()
                        .px(px(12.))
                        .py(px(8.))
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text2)
                        .child(label.to_uppercase())
                };
                d.child(
                    div()
                        .flex()
                        .mt(px(8.))
                        .border_b_1()
                        .border_color(p.border)
                        .child(th("File".into(), 0.18))
                        .child(th("Path".into(), 0.24))
                        .child(th(t(cx, "ui.tm_memo_header"), 0.18))
                        .child(th(t(cx, "ui.home_tags_tab"), 0.22))
                        .child(th("".into(), 0.18)),
                )
                .children(entries.into_iter().enumerate().map(|(i, e)| self.render_tag_row(i, e, cx)))
            });

        div().flex().flex_col().size_full().child(header).child(toolbar).child(table)
    }

    fn render_tag_row(&self, i: usize, e: TagEntry, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let exists = self.exists.get(&e.path).copied().unwrap_or(true);
        let name = ui::file_name(&e.path);
        let editing = self.editing_memo.as_deref() == Some(e.path.as_str());
        let (path_open, path_reveal, path_del, path_memo) = (e.path.clone(), e.path.clone(), e.path.clone(), e.path.clone());
        let memo_text = e.memo.clone().unwrap_or_default();
        let cell = |width: f32| div().w(relative(width)).flex_shrink_0().min_w_0().px(px(12.)).py(px(8.));
        div()
            .id(("tag-row", i))
            .flex()
            .items_center()
            .border_b_1()
            .border_color(p.border)
            .text_size(px(13.))
            .hover(|s| s.bg(gray(0.08)))
            .when(!exists, |d| d.opacity(0.5))
            .child(
                cell(0.18)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text)
                    .truncate()
                    .child(if exists { name } else { format!("⚠ {}", name) }),
            )
            .child(
                cell(0.24)
                    .font_family(Palette::mono())
                    .text_size(px(11.))
                    .text_color(p.text2)
                    .truncate()
                    .child(ui::shorten_dir(&e.path)),
            )
            .child(cell(0.18).child(if editing {
                div()
                    .px(px(6.))
                    .py(px(2.))
                    .border_1()
                    .border_color(p.link)
                    .rounded(px(4.))
                    .bg(p.bg)
                    .text_size(px(12.))
                    .child(Input::new(&self.memo_input).appearance(false))
                    .into_any_element()
            } else {
                div()
                    .id(("memo", i))
                    .w_full()
                    .min_h(px(16.))
                    .truncate()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .text_color(p.text2)
                    .hover(|s| s.text_color(p.text))
                    .child(memo_text.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.editing_memo = Some(path_memo.clone());
                        let memo = memo_text.clone();
                        this.memo_input.update(cx, |input, cx| {
                            input.set_value(memo, window, cx);
                            input.focus(window, cx);
                        });
                        cx.notify();
                    }))
                    .into_any_element()
            }))
            .child(cell(0.22).child(div().flex().flex_wrap().gap(px(4.)).children(e.tags.iter().map(|tag| Self::tag_badge(tag.clone(), &p)))))
            .child(
                cell(0.18).child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(4.))
                        .child(Self::icon_button(("tm-open", i), "open", false, !exists, &p).when(exists, |d| {
                            d.on_click(move |_, window, cx| Self::open_path(&path_open, window, cx))
                        }))
                        .child(Self::icon_button(("tm-folder", i), "folder", false, !exists, &p).when(exists, |d| {
                            d.on_click(move |_, _, cx| cx.reveal_path(std::path::Path::new(&path_reveal)))
                        }))
                        .child(Self::icon_button(("tm-delete", i), "trash", true, false, &p).on_click(cx.listener(move |_, _, _, cx| {
                            let library = AppState::get(cx).library.clone();
                            library.update(cx, |l, cx| l.delete_tag_entry(&path_del, cx));
                        }))),
                ),
            )
    }

    // --- 履歴タブ ---

    fn render_history_tab(&self, cx: &mut Context<Self>) -> Div {
        let p = pal(cx);
        let selecting = self.history_select;
        let small_btn = |id: &'static str, label: SharedString, danger: bool, disabled: bool| {
            div()
                .id(id)
                .px(px(12.))
                .py(px(4.))
                .rounded(px(4.))
                .border_1()
                .text_size(px(12.))
                .map(|d| {
                    if disabled {
                        d.opacity(0.4).border_color(p.border).text_color(p.text2)
                    } else if danger {
                        d.cursor_pointer()
                            .border_color(rgb(0xee5555))
                            .text_color(rgb(0xee5555))
                            .hover(|s| s.bg(rgba8(238, 85, 85, 0.1)))
                    } else {
                        d.cursor_pointer()
                            .border_color(p.border)
                            .text_color(p.text2)
                            .hover(|s| s.bg(gray(0.1)).text_color(p.text))
                    }
                })
                .child(label)
        };

        let header = self.panel_header(t(cx, "ui.history_tab"), cx).when(!self.history_files.is_empty(), |d| {
            d.child(
                div()
                    .id("history-select-btn")
                    .ml_auto()
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.border)
                    .text_size(px(12.))
                    .text_color(p.text2)
                    .cursor_pointer()
                    .hover(|s| s.bg(gray(0.1)).text_color(p.text))
                    .child(if selecting { t(cx, "ui.history_settings_cancel") } else { t(cx, "ui.history_select") })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.history_select = !this.history_select;
                        if !this.history_select {
                            this.history_selected.clear();
                        }
                        cx.notify();
                    })),
            )
        });

        let toolbar = (selecting && !self.history_files.is_empty()).then(|| {
            let all_selected = self.history_selected.len() == self.history_files.len();
            let none = self.history_selected.is_empty();
            div()
                .flex()
                .flex_shrink_0()
                .gap(px(8.))
                .max_w(px(900.))
                .px(px(32.))
                .py(px(6.))
                .child(
                    small_btn(
                        "hist-toggle-all",
                        if all_selected { t(cx, "ui.history_deselect_all") } else { t(cx, "ui.history_select_all") },
                        false,
                        false,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if all_selected {
                            this.history_selected.clear();
                        } else {
                            this.history_selected = this.history_files.iter().map(|f| f.file_hash.clone()).collect();
                        }
                        cx.notify();
                    })),
                )
                .child(
                    small_btn(
                        "hist-delete-selected",
                        tf(cx, "ui.history_delete_selected", "count", self.history_selected.len()),
                        true,
                        none,
                    )
                    .when(!none, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            let selected = std::mem::take(&mut this.history_selected);
                            let library = AppState::get(cx).library.clone();
                            library.update(cx, |l, cx| {
                                for hash in &selected {
                                    l.delete_history_file(hash, cx).ok();
                                }
                            });
                            this.history_select = false;
                            cx.notify();
                        }))
                    }),
                )
        });

        let list = div()
            .id("home-history-wrapper")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .max_w(px(900.))
            .px(px(32.))
            .pb(px(24.))
            .map(|d| {
                if self.history_files.is_empty() {
                    return d.child(div().px(px(12.)).py(px(32.)).text_center().text_size(px(13.)).text_color(p.text2).child(t(cx, "ui.history_no_files")));
                }
                d.child(div().flex().flex_col().pt(px(8.)).children(self.history_files.iter().enumerate().map(|(i, f)| {
                    let meta = f.clone();
                    let hash_del = f.file_hash.clone();
                    let hash_sel = f.file_hash.clone();
                    let checked = self.history_selected.contains(&f.file_hash);
                    let name = if f.file_path.is_empty() {
                        t(cx, "ui.history_temp_file").to_string()
                    } else {
                        ui::file_name(&f.file_path)
                    };
                    let dir = if f.file_path.is_empty() { String::new() } else { ui::shorten_dir(&f.file_path) };
                    div()
                        .id(("hist", i))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(selecting && checked, |d| d.bg(gray(0.1)))
                        .hover(|s| s.bg(gray(0.08)))
                        .when(selecting, |d| d.child(ui::checkbox(checked, &p)))
                        .child(div().size(px(28.)).flex().flex_shrink_0().items_center().justify_center().child(icon("clock", 16., p.text2)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(p.text).truncate().child(name))
                                .child(div().text_size(px(11.)).font_family(Palette::mono()).text_color(p.text2).truncate().child(dir)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .text_size(px(11.))
                                .text_color(p.text2)
                                .child(tf(cx, "ui.history_entries", "count", f.entry_count)),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .whitespace_nowrap()
                                .text_size(px(11.))
                                .text_color(p.text2)
                                .child(ui::relative_time(f.last_timestamp, cx)),
                        )
                        .when(f.has_unsaved, |d| d.child(div().flex_shrink_0().text_size(px(10.)).text_color(p.link).child("●")))
                        .when(!selecting, |d| {
                            d.child(Self::icon_button(("hist-del", i), "trash", true, false, &p).on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                let library = AppState::get(cx).library.clone();
                                library.update(cx, |l, cx| {
                                    l.delete_history_file(&hash_del, cx).ok();
                                });
                            })))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.history_select {
                                if !this.history_selected.remove(&hash_sel) {
                                    this.history_selected.insert(hash_sel.clone());
                                }
                                cx.notify();
                            } else {
                                this.open_entry_modal(&meta, window, cx);
                            }
                        }))
                })))
            });

        div().flex().flex_col().size_full().child(header).children(toolbar).child(list)
    }

    fn render_status(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let bar = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(10.))
            .px(px(16.))
            .py(px(3.))
            .bg(p.bg2)
            .border_t_1()
            .border_color(p.border)
            .text_size(px(11.))
            .text_color(p.text2);
        match self.tab {
            Tab::Home => bar.child(tf(cx, "ui.tm_count", "count", self.recent.len())),
            Tab::Tags => bar
                .child(tf(cx, "ui.tm_count", "count", self.filtered_tag_entries(cx).len()))
                .child(div().flex_1())
                .child(tf(cx, "ui.tag_count", "count", self.tag_counts.len())),
            Tab::History => bar.child(tf(cx, "ui.tm_count", "count", self.history_files.len())),
        }
    }
}

fn footer_btn(id: &'static str, label: SharedString, primary: bool, disabled: bool, p: &Palette) -> Stateful<Div> {
    let (link, border, text) = (p.link, p.border, p.text);
    div()
        .id(id)
        .px(px(12.))
        .py(px(5.))
        .rounded(px(6.))
        .border_1()
        .text_size(px(12.))
        .whitespace_nowrap()
        .map(|d| {
            if primary {
                d.bg(link).text_color(white()).border_color(link)
            } else {
                d.border_color(border).text_color(text)
            }
        })
        .when(disabled, |d| d.opacity(0.4))
        .when(!disabled, |d| {
            d.cursor_pointer().hover(move |s| if primary { s.opacity(0.85) } else { s.bg(gray(0.15)) })
        })
        .child(label)
}

impl Focusable for HistoryEntryModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for HistoryEntryModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let has_child_modal = app::modal_for(window.window_handle().window_id(), cx).is_some();
        let saved_label = if p.dark {
            (rgba8(63, 185, 80, 0.15), p.diff_insert_text())
        } else {
            (rgba8(26, 127, 55, 0.12), p.diff_insert_text())
        };
        let rows = self.entries.iter().enumerate().map(|(i, entry)| {
            let selected = self.selected == Some(i);
            let ts = entry.timestamp;
            let hash = self.file.file_hash.clone();
            let preview = (!entry.saved)
                .then(|| self.previews.get(&ts))
                .flatten()
                .filter(|pv| !pv.preview_lines.is_empty());
            div()
                .id(("entry", i))
                .flex()
                .flex_wrap()
                .items_start()
                .flex_shrink_0()
                .gap(px(8.))
                .px(px(8.))
                .py(px(6.))
                .border_1()
                .border_color(if selected { p.link } else { gray(0.2) })
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(gray(0.08)))
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .text_size(px(10.))
                        .line_height(relative(1.6))
                        .font_weight(FontWeight::MEDIUM)
                        .map(|d| {
                            if entry.saved {
                                d.bg(saved_label.0).text_color(saved_label.1).child(t(cx, "ui.history_label_saved"))
                            } else {
                                d.bg(gray(0.15)).text_color(p.text2).child(t(cx, "ui.history_label_log"))
                            }
                        }),
                )
                .child(div().flex_1().min_w_0().text_size(px(11.)).text_color(p.text2).child(ui::absolute_time(ts)))
                .when(!entry.saved, |d| {
                    d.child(
                        div()
                            .id(("entry-diff", i))
                            .flex_shrink_0()
                            .px(px(8.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(p.border)
                            .text_size(px(11.))
                            .text_color(p.text2)
                            .cursor_pointer()
                            .hover(|s| s.bg(gray(0.15)).text_color(p.text))
                            .child(t(cx, "ui.history_diff_btn"))
                            .on_click(cx.listener(move |_, _, window, cx| {
                                cx.stop_propagation();
                                let lines = history::get_entry_diff(&hash, ts).map(|d| d.diff_lines);
                                let title = t(cx, "ui.history_diff_title");
                                let parent = window.window_handle();
                                app::open_modal(parent, &title, size(px(620.), px(480.)), true, cx, move |_, cx| HistoryDiffModal {
                                    focus_handle: cx.focus_handle(),
                                    lines,
                                });
                            })),
                    )
                })
                .when_some(preview, |d, preview| {
                    d.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .mt(px(2.))
                            .children(preview.preview_lines.iter().map(|line| {
                                let delete = line.op == "delete";
                                div()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(2.))
                                    .font_family(Palette::mono())
                                    .text_size(px(11.))
                                    .truncate()
                                    .map(|d| {
                                        if delete {
                                            d.bg(rgba8(209, 36, 47, 0.12)).text_color(p.diff_delete_text())
                                        } else {
                                            d.bg(rgba8(63, 185, 80, 0.12)).text_color(p.diff_insert_text())
                                        }
                                    })
                                    .child(format!("{} {}", if delete { "-" } else { "+" }, line.text))
                            })),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = if this.selected == Some(i) { None } else { Some(i) };
                    cx.notify();
                }))
        });

        let selected_entry = self.selected.and_then(|i| self.entries.get(i));
        let can_open_file = selected_entry.map_or(false, |e| e.saved && !e.file_path.is_empty());
        let can_open_temp = selected_entry.is_some();
        let footer = div()
            .flex()
            .flex_shrink_0()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(p.border)
            .child(footer_btn("entry-open-file", t(cx, "ui.history_open_file"), true, !can_open_file, &p).when(can_open_file, |d| {
                d.on_click(cx.listener(|this, _, window, cx| {
                    let path = this.selected.and_then(|i| this.entries.get(i)).map(|e| e.file_path.clone());
                    if let Some(path) = path {
                        window.remove_window();
                        cx.defer(move |cx| {
                            if app::open_document(None, Some(path), None, None, cx).is_ok() {
                                app::close_home(cx);
                            }
                        });
                    }
                }))
            }))
            .child(footer_btn("entry-open-temp", t(cx, "ui.history_open_as_temp"), false, !can_open_temp, &p).when(can_open_temp, |d| {
                d.on_click(cx.listener(|this, _, window, cx| {
                    let target = this
                        .selected
                        .and_then(|i| this.entries.get(i).map(|e| (this.file.file_hash.clone(), e.timestamp)));
                    if let Some((hash, ts)) = target {
                        match history::restore_at(&hash, ts) {
                            Ok(body) => {
                                window.remove_window();
                                cx.defer(move |cx| {
                                    let _ = app::open_document(None, None, Some(body), None, cx);
                                });
                            }
                            Err(e) => eprintln!("mdview: History restore failed: {}", e),
                        }
                    }
                }))
            }))
            .child(div().flex_1())
            .child(footer_btn("entry-close-btn", t(cx, "ui.history_diff_close"), false, false, &p).on_click(|_, window, _| {
                window.remove_window();
            }));

        div()
            .id("history-entry-modal")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .on_key_down(move |event: &KeyDownEvent, window, _| {
                if !has_child_modal && event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(
                div()
                    .id("history-entry-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(4.))
                    .px(px(16.))
                    .py(px(12.))
                    .children(rows),
            )
            .child(footer)
            .children(ui::modal_backdrop(window, cx))
    }
}

impl Focusable for HistoryDiffModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for HistoryDiffModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let content = div().id("history-diff-content").flex_1().min_h_0().overflow_y_scroll().map(|d| match &self.lines {
            Ok(lines) => d.py(px(8.)).child(ui::diff_lines(lines, usize::MAX, cx)),
            Err(e) => d.p(px(24.)).text_color(p.danger).child(e.clone()),
        });
        let footer = div()
            .flex()
            .flex_shrink_0()
            .justify_end()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_t_1()
            .border_color(p.border)
            .child(footer_btn("diff-close-btn", t(cx, "ui.history_diff_close"), false, false, &p).on_click(|_, window, _| {
                window.remove_window();
            }));
        div()
            .id("history-diff-modal")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .on_key_down(|event: &KeyDownEvent, window, _| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(content)
            .child(footer)
            .children(ui::modal_backdrop(window, cx))
    }
}

impl Focusable for HomeView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for HomeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let has_modal = app::modal_for(window.window_handle().window_id(), cx).is_some();
        let body = match self.tab {
            Tab::Home => self.render_home_tab(cx),
            Tab::Tags => self.render_tags_tab(cx),
            Tab::History => self.render_history_tab(cx),
        };
        div()
            .id("home")
            .key_context("Home")
            .track_focus(&self.focus_handle)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(p.bg)
            .text_color(p.text)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if has_modal {
                    return;
                }
                if event.keystroke.key == "escape" {
                    this.title_bar.update(cx, |bar, cx| bar.close_all(cx));
                    this.cancel_memo(window, cx);
                }
            }))
            .when(cfg!(target_os = "windows"), |d| d.child(self.title_bar.clone()))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .child(self.render_nav(cx))
                            .child(div().flex_1().min_w_0().h_full().child(body)),
                    )
                    .child(self.render_status(cx)),
            )
            .children(ui::modal_backdrop(window, cx))
    }
}
