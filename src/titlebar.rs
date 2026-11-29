use gpui::prelude::FluentBuilder as _;
use gpui::*;

use crate::actions::*;
use crate::app::{t, AppState};
use crate::settings::ThemePref;
use crate::store::i18n::Locale;
use crate::theme::{gray, pal, rgba8, white};

enum Entry {
    Item {
        label: SharedString,
        accel: Option<&'static str>,
        action: Box<dyn Action>,
        checked: Option<bool>,
        editor_only: bool,
    },
    Separator,
    Submenu {
        label: SharedString,
        items: Vec<Entry>,
    },
}

fn item(label: SharedString, accel: Option<&'static str>, action: impl Action, editor_only: bool) -> Entry {
    Entry::Item {
        label,
        accel,
        action: Box::new(action),
        checked: None,
        editor_only,
    }
}

fn check(label: SharedString, action: impl Action, checked: bool) -> Entry {
    Entry::Item {
        label,
        accel: None,
        action: Box::new(action),
        checked: Some(checked),
        editor_only: false,
    }
}

/// 旧版のカスタムタイトルバーと同じメニュー構成
fn menus(window: &Window, cx: &App) -> Vec<(SharedString, Vec<Entry>)> {
    let theme = AppState::get(cx).settings.theme;
    let locale = AppState::get(cx).i18n.locale().clone();
    let on_top = AppState::get(cx).always_on_top.contains(&window.window_handle().window_id());
    vec![
        (
            t(cx, "menu.file"),
            vec![
                item(t(cx, "menu.file_new_window"), Some("Ctrl+N"), NewWindow, false),
                item(t(cx, "menu.file_open"), Some("Ctrl+O"), OpenFile, false),
                item(t(cx, "menu.file_home"), None, ShowHome, false),
                Entry::Separator,
                item(t(cx, "menu.file_save"), Some("Ctrl+S"), Save, true),
                item(t(cx, "menu.file_save_as"), Some("Ctrl+Shift+S"), SaveAs, true),
                Entry::Separator,
                item(t(cx, "menu.file_reload"), Some("Ctrl+R"), Reload, true),
                Entry::Separator,
                item(t(cx, "menu.file_history_settings"), None, HistorySettings, false),
                Entry::Separator,
                item(t(cx, "menu.file_export_pdf"), Some("Ctrl+Shift+E"), ExportPdf, true),
                item(t(cx, "menu.file_export_html"), None, ExportHtml, true),
                item(t(cx, "menu.file_print"), Some("Ctrl+P"), Print, true),
                Entry::Separator,
                item(t(cx, "menu.file_quit"), Some("Ctrl+Q"), Quit, false),
            ],
        ),
        (
            t(cx, "menu.edit"),
            vec![
                item(t(cx, "menu.edit_copy_markdown"), Some("Ctrl+Shift+C"), CopyMarkdown, true),
                item(t(cx, "menu.edit_copy_html"), None, CopyHtml, true),
                item(t(cx, "menu.edit_copy_plaintext"), None, CopyPlainText, true),
                Entry::Separator,
                item(t(cx, "menu.edit_find"), Some("Ctrl+F"), Find, true),
                item(t(cx, "menu.edit_find_replace"), Some("Ctrl+H"), FindReplace, true),
                item(t(cx, "menu.edit_find_next"), Some("Ctrl+G"), FindNext, true),
                item(t(cx, "menu.edit_find_prev"), Some("Ctrl+Shift+G"), FindPrev, true),
            ],
        ),
        (
            t(cx, "menu.tag"),
            vec![
                item(t(cx, "menu.tag_add"), Some("Ctrl+T"), TagAdd, true),
                item(t(cx, "menu.tag_edit"), None, TagEdit, true),
            ],
        ),
        (
            t(cx, "menu.view"),
            vec![
                Entry::Submenu {
                    label: t(cx, "menu.view_theme"),
                    items: vec![
                        check(t(cx, "menu.view_theme_dark"), ThemeDark, theme == ThemePref::Dark),
                        check(t(cx, "menu.view_theme_light"), ThemeLight, theme == ThemePref::Light),
                        check(t(cx, "menu.view_theme_auto"), ThemeAuto, theme == ThemePref::Auto),
                    ],
                },
                Entry::Submenu {
                    label: t(cx, "menu.view_font_size"),
                    items: vec![
                        item(t(cx, "menu.view_font_size_increase"), Some("Ctrl+="), FontIncrease, true),
                        item(t(cx, "menu.view_font_size_decrease"), Some("Ctrl+-"), FontDecrease, true),
                    ],
                },
                Entry::Submenu {
                    label: t(cx, "menu.view_language"),
                    items: vec![
                        check(t(cx, "menu.view_language_en"), LocaleEn, locale == Locale::En),
                        check(t(cx, "menu.view_language_ja"), LocaleJa, locale == Locale::Ja),
                        check(t(cx, "menu.view_language_custom"), LocaleCustom, locale == Locale::Custom),
                    ],
                },
                Entry::Separator,
                check(t(cx, "menu.view_always_on_top"), AlwaysOnTop, on_top),
            ],
        ),
        (t(cx, "menu.help"), vec![item(t(cx, "menu.help_about"), None, About, false)]),
    ]
}

/// Windows用のタイトルバーとメニューバー
pub struct TitleBar {
    title: SharedString,
    home: bool,
    open: Option<usize>,
    submenu: Option<usize>,
}

impl TitleBar {
    pub fn new(title: impl Into<SharedString>, home: bool) -> Self {
        Self {
            title: title.into(),
            home,
            open: None,
            submenu: None,
        }
    }

    pub fn set_title(&mut self, title: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.title = title.into();
        cx.notify();
    }

    pub fn close_all(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.submenu = None;
        cx.notify();
    }

    fn render_entries(&self, menu: usize, parent: Option<usize>, entries: Vec<Entry>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let p = pal(cx);
        let home = self.home;
        let mut out = Vec::new();
        for (i, entry) in entries.into_iter().enumerate() {
            let id = menu * 10000 + parent.map_or(0, |p| (p + 1) * 100) + i;
            match entry {
                Entry::Separator => out.push(div().h(px(1.)).my(px(4.)).bg(p.border).into_any_element()),
                Entry::Item { label, accel, action, checked, editor_only } => {
                    let disabled = home && editor_only;
                    out.push(
                        div()
                            .id(("menu-entry", id))
                            .group("menu-entry")
                            .flex()
                            .items_center()
                            .pl(px(8.))
                            .pr(px(16.))
                            .py(px(5.))
                            .whitespace_nowrap()
                            .map(|d| {
                                if disabled {
                                    d.text_color(p.text2).opacity(0.5)
                                } else {
                                    d.text_color(p.text).hover(|s| s.bg(p.link).text_color(white()))
                                }
                            })
                            .child(div().w(px(20.)).flex_shrink_0().text_center().child(if checked == Some(true) { "✓" } else { "" }))
                            .child(div().flex_1().child(label))
                            .when_some(accel, |d, accel| {
                                d.child(
                                    div()
                                        .ml(px(24.))
                                        .text_size(px(11.))
                                        .text_color(p.text2)
                                        .when(!disabled, |d| d.group_hover("menu-entry", |s| s.text_color(rgba8(255, 255, 255, 0.75))))
                                        .child(accel),
                                )
                            })
                            .when(parent.is_none(), |d| {
                                d.on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                    if *hovered && this.submenu.is_some() {
                                        this.submenu = None;
                                        cx.notify();
                                    }
                                }))
                            })
                            .when(!disabled, |d| {
                                d.on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.close_all(cx);
                                        window.dispatch_action(action.boxed_clone(), cx);
                                    }),
                                )
                            })
                            .into_any_element(),
                    );
                }
                Entry::Submenu { label, items } => {
                    let open = self.submenu == Some(i);
                    let children = if open { self.render_entries(menu, Some(i), items, cx) } else { Vec::new() };
                    out.push(
                        div()
                            .id(("menu-sub", id))
                            .relative()
                            .flex()
                            .items_center()
                            .pl(px(8.))
                            .pr(px(16.))
                            .py(px(5.))
                            .whitespace_nowrap()
                            .text_color(p.text)
                            .when(open, |d| d.bg(p.link).text_color(white()))
                            .hover(|s| s.bg(p.link).text_color(white()))
                            .child(div().w(px(20.)).flex_shrink_0())
                            .child(div().flex_1().child(label))
                            .child(div().ml(px(16.)).text_size(px(9.)).child("▸"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open = Some(menu);
                                    this.submenu = Some(i);
                                    cx.notify();
                                }),
                            )
                            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                                if *hovered && this.submenu != Some(i) {
                                    this.submenu = Some(i);
                                    cx.notify();
                                }
                            }))
                            .when(open, |d| {
                                d.child(deferred(
                                    div()
                                        .absolute()
                                        .top(px(-4.))
                                        .left_full()
                                        .min_w(px(160.))
                                        .py(px(4.))
                                        .bg(p.bg)
                                        .text_color(p.text)
                                        .border_1()
                                        .border_color(p.border)
                                        .shadow_md()
                                        .occlude()
                                        .children(children),
                                ))
                            })
                            .into_any_element(),
                    );
                }
            }
        }
        out
    }
}

impl Render for TitleBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let home = self.home;
        let title: SharedString = if self.title.is_empty() {
            "MdView".into()
        } else {
            format!("{} \u{2014} MdView", self.title).into()
        };
        let maximized = window.is_maximized();

        let ctrl = |id: &'static str, name: &'static str, area: WindowControlArea, close: bool| {
            div()
                .id(id)
                .group(id)
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.text)
                .window_control_area(area)
                .map(|d| {
                    if close {
                        d.hover(|s| s.bg(rgb(0xe81123)).text_color(white()))
                            .active(|s| s.bg(rgba8(0xe8, 0x11, 0x23, 0.8)).text_color(rgba8(255, 255, 255, 0.8)))
                    } else {
                        d.hover(|s| s.bg(gray(0.15))).active(|s| s.bg(gray(0.22)))
                    }
                })
                .child(
                    svg()
                        .path(format!("mdview/{}.svg", name))
                        .size(px(10.))
                        .text_color(p.text)
                        .when(close, |s| s.group_hover(id, |s| s.text_color(white()))),
                )
        };

        let title_row = div()
            .flex()
            .items_center()
            .h(px(40.))
            .child(img("mdview/app-icon.png").size(px(16.)).ml(px(12.)).mr(px(8.)).flex_shrink_0())
            .child(
                div()
                    .id("titlebar-drag")
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .window_control_area(WindowControlArea::Drag)
                    .child(div().text_size(px(12.)).text_color(p.text).truncate().child(title))
                    .when(!home, |d| {
                        d.on_click(|event, window, _| {
                            if event.click_count() == 2 {
                                window.zoom_window();
                            }
                        })
                    }),
            )
            .child(
                div()
                    .flex()
                    .h_full()
                    .flex_shrink_0()
                    .child(ctrl("tb-minimize", "win-minimize", WindowControlArea::Min, false).on_click(|_, window, _| window.minimize_window()))
                    .when(!home, |d| {
                        d.child(
                            ctrl("tb-maximize", if maximized { "win-restore" } else { "win-maximize" }, WindowControlArea::Max, false)
                                .on_click(|_, window, _| window.zoom_window()),
                        )
                    })
                    .child(ctrl("tb-close", "win-close", WindowControlArea::Close, true).on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(CloseWindow), cx);
                    })),
            );

        let defs = menus(window, cx);
        let mut menu_bar = div().flex().items_center().h_full();
        for (i, (label, entries)) in defs.into_iter().enumerate() {
            let open = self.open == Some(i);
            let children = if open { self.render_entries(i, None, entries, cx) } else { Vec::new() };
            menu_bar = menu_bar.child(
                div()
                    .id(("menu-top", i))
                    .relative()
                    .h_full()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .id(("menu-top-label", i))
                            .px(px(10.))
                            .h_full()
                            .flex()
                            .items_center()
                            .text_color(p.text)
                            .when(open, |d| d.bg(gray(0.15)))
                            .hover(|s| s.bg(gray(0.15)))
                            .child(label)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.open = if this.open == Some(i) { None } else { Some(i) };
                                    this.submenu = None;
                                    cx.notify();
                                }),
                            ),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        // メニューを開いている間は、隣に乗っただけで切り替える
                        if *hovered && this.open.is_some() && this.open != Some(i) {
                            this.open = Some(i);
                            this.submenu = None;
                            cx.notify();
                        }
                    }))
                    .when(open, |d| {
                        d.child(deferred(
                            div()
                                .id(("menu-dropdown", i))
                                .absolute()
                                .top_full()
                                .left_0()
                                .min_w(px(240.))
                                .py(px(4.))
                                .bg(p.bg)
                                .border_1()
                                .border_color(p.border)
                                .shadow_md()
                                .occlude()
                                .children(children),
                        ))
                    }),
            );
        }

        div()
            .id("custom-titlebar")
            .flex()
            .flex_col()
            .flex_shrink_0()
            .bg(p.bg2)
            .border_b_1()
            .border_color(p.border)
            .text_size(px(12.))
            .child(title_row)
            .child(
                div()
                    .id("menu-row")
                    .flex()
                    .items_center()
                    .h(px(24.))
                    .child(menu_bar)
                    .when(self.open.is_some(), |d| d.on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_all(cx)))),
            )
    }
}
