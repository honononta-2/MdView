use gpui::component::input::{Input, InputState};
use gpui::prelude::FluentBuilder as _;
use gpui::*;

use crate::app::{t, AppState};
use crate::icons::icon;
use crate::store::history::{DiffLine, HistoryConfig};
use crate::theme::{gray, pal, rgba8, white, Palette};

/// Aboutウィンドウの中身
pub struct AboutView {
    focus_handle: FocusHandle,
}

impl AboutView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
        }
    }
}

impl Focusable for AboutView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for AboutView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let text = format!(
            "# MdView\n\n**Version {}**\n\nMarkdown viewer for the AI age.\n\n---\n\n- License: MIT\n",
            env!("CARGO_PKG_VERSION")
        );
        div()
            .id("about-view")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .bg(p.bg)
            .text_color(p.text)
            .px(px(32.))
            .py(px(24.))
            .on_key_down(|event: &KeyDownEvent, window, _| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(gpui::component::text::TextView::markdown("about", text))
            .children(modal_backdrop(window, cx))
    }
}

/// 子モーダルウィンドウが開いている間、親ウィンドウ全体を暗くして操作を遮断する暗幕
pub fn modal_backdrop(window: &Window, cx: &App) -> Option<Stateful<Div>> {
    let modal = crate::app::modal_for(window.window_handle().window_id(), cx)?;
    Some(
        div()
            .id("modal-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .bg(pal(cx).overlay())
            .on_any_mouse_down(move |_, _, cx| {
                cx.stop_propagation();
                modal
                    .update(cx, |_, w, _| {
                        w.activate_window();
                        crate::platform::force_foreground(w);
                    })
                    .ok();
            })
            .on_scroll(|_, _, cx| {
                cx.stop_propagation();
            }),
    )
}

/// 汎用確認・通知モーダルウィンドウ
pub struct PromptModal {
    focus_handle: FocusHandle,
    message: SharedString,
    detail: Option<SharedString>,
    buttons: Vec<(SharedString, bool)>,
    cancel_index: Option<usize>,
    on_select: Option<Box<dyn FnOnce(usize, &mut App)>>,
}

impl PromptModal {
    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let cb = self.on_select.take();
        window.remove_window();
        if let Some(cb) = cb {
            cx.defer(move |cx| cb(index, cx));
        }
    }
}

impl Focusable for PromptModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PromptModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let cancel_index = self.cancel_index;
        div()
            .id("prompt-modal")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .justify_between()
            .p(px(20.))
            .bg(p.bg)
            .text_color(p.text)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => {
                        if let Some(idx) = cancel_index {
                            this.choose(idx, window, cx);
                        } else {
                            window.remove_window();
                        }
                    }
                    "enter" => {
                        if !this.buttons.is_empty() {
                            this.choose(0, window, cx);
                        }
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .line_height(relative(1.5))
                            .child(self.message.clone()),
                    )
                    .when_some(self.detail.clone(), |d, detail| {
                        d.child(div().text_size(px(12.)).line_height(relative(1.4)).text_color(p.text2).child(detail))
                    }),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(16.))
                    .children(self.buttons.iter().enumerate().map(|(i, (label, primary))| {
                        modal_btn(("prompt-btn", i), label.clone(), *primary, cx)
                            .on_click(cx.listener(move |this, _, window, cx| this.choose(i, window, cx)))
                    })),
            )
            .children(modal_backdrop(window, cx))
    }
}

/// 確認・案内・エラー用の別ウィンドウモーダルを開く
pub fn open_prompt(
    parent: AnyWindowHandle,
    title: &str,
    message: impl Into<SharedString>,
    detail: Option<SharedString>,
    buttons: Vec<(SharedString, bool)>,
    cancel_index: Option<usize>,
    cx: &mut App,
    on_select: impl FnOnce(usize, &mut App) + 'static,
) {
    let message = message.into();
    let h = if detail.is_some() { 200. } else { 160. };
    crate::app::open_modal(parent, title, size(px(420.), px(h)), false, cx, move |_, cx| PromptModal {
        focus_handle: cx.focus_handle(),
        message,
        detail,
        buttons,
        cancel_index,
        on_select: Some(Box::new(on_select)),
    });
}

/// モーダルのボタン。primaryはリンク色の枠と文字にする
pub fn modal_btn(id: impl Into<ElementId>, label: impl Into<SharedString>, primary: bool, cx: &App) -> Stateful<Div> {
    let p = pal(cx);
    div()
        .id(id)
        .px(px(10.))
        .py(px(3.))
        .text_size(px(12.))
        .rounded(px(4.))
        .border_1()
        .cursor_pointer()
        .map(|d| {
            if primary {
                d.border_color(p.link).text_color(p.link).hover(|s| s.bg(p.link).text_color(white()))
            } else {
                d.border_color(p.border).text_color(p.text).hover(|s| s.bg(gray(0.15)))
            }
        })
        .child(label.into())
}

/// チェックボックスの見た目
pub fn checkbox(checked: bool, p: &Palette) -> Div {
    div()
        .size(px(13.))
        .flex_shrink_0()
        .rounded(px(3.))
        .border_1()
        .border_color(if checked { p.link } else { p.text2 })
        .when(checked, |d| d.bg(p.link))
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |d| d.child(icon("check", 11., white())))
}

/// 枠付きの1行入力欄
pub fn text_field(state: &Entity<InputState>, font_size: f32, cx: &App) -> Div {
    let p = pal(cx);
    div()
        .border_1()
        .border_color(p.border)
        .rounded(px(4.))
        .bg(p.bg)
        .text_color(p.text)
        .text_size(px(font_size))
        .child(Input::new(state).appearance(false))
}

/// 差分行を旧版と同じ色で並べる
pub fn diff_lines(lines: &[DiffLine], limit: usize, cx: &App) -> Div {
    let p = pal(cx);
    div()
        .flex()
        .flex_col()
        .font_family(Palette::mono())
        .text_size(px(12.))
        .line_height(relative(1.5))
        .children(lines.iter().take(limit).map(|l| {
            let (prefix, bg) = match l.op.as_str() {
                "insert" => ("+", Some(rgba8(63, 185, 80, 0.15))),
                "delete" => ("-", Some(rgba8(209, 36, 47, 0.15))),
                _ => (" ", None),
            };
            div()
                .flex()
                .px(px(8.))
                .when_some(bg, |d, bg| d.bg(bg))
                .child(div().w(px(18.)).flex_shrink_0().text_color(p.text2).child(prefix))
                .child(div().flex_1().min_w_0().child(l.text.clone()))
        }))
}

/// 履歴設定モーダルウィンドウ
pub struct HistorySettingsModal {
    focus_handle: FocusHandle,
    config: HistoryConfig,
    interval: Entity<InputState>,
}

impl HistorySettingsModal {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = AppState::get(cx).library.read(cx).history().config().clone();
        let value = config.snapshot_interval.to_string();
        let interval = cx.new(|cx| InputState::new(window, cx));
        interval.update(cx, |i, cx| i.set_value(value, window, cx));
        Self {
            focus_handle: cx.focus_handle(),
            config,
            interval,
        }
    }

    fn check_row(
        &self,
        id: &'static str,
        label: SharedString,
        on: bool,
        f: fn(&mut HistoryConfig),
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = pal(cx);
        div().flex().items_center().mb(px(12.)).child(
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .text_size(px(13.))
                .child(checkbox(on, &p))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    f(&mut this.config);
                    cx.notify();
                })),
        )
    }
}

impl Focusable for HistorySettingsModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for HistorySettingsModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        div()
            .id("history-settings-modal")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .justify_between()
            .p(px(20.))
            .bg(p.bg)
            .text_color(p.text)
            .on_key_down(|event: &KeyDownEvent, window, _| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).mb(px(16.)).child(t(cx, "ui.history_settings_title")))
                    .child(self.check_row("hs-enabled", t(cx, "ui.history_settings_enabled"), self.config.enabled, |c| c.enabled = !c.enabled, cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.))
                            .mb(px(12.))
                            .child(div().text_size(px(13.)).child(t(cx, "ui.history_settings_snapshot_interval")))
                            .child(text_field(&self.interval, 13., cx).w(px(70.)).px(px(8.)).py(px(4.))),
                    )
                    .child(self.check_row(
                        "hs-network",
                        t(cx, "ui.history_settings_network_paths"),
                        self.config.include_network_paths,
                        |c| c.include_network_paths = !c.include_network_paths,
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(relative(1.4))
                            .text_color(p.text2)
                            .mt(px(-4.))
                            .mb(px(8.))
                            .ml(px(21.))
                            .child(t(cx, "ui.history_settings_network_paths_note")),
                    )
                    .child(self.check_row(
                        "hs-temp",
                        t(cx, "ui.history_settings_temp_files"),
                        self.config.include_temp_files,
                        |c| c.include_temp_files = !c.include_temp_files,
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(12.))
                    .child(modal_btn("hs-cancel", t(cx, "ui.history_settings_cancel"), false, cx).on_click(|_, window, _| {
                        window.remove_window();
                    }))
                    .child(modal_btn("hs-save", t(cx, "ui.history_settings_save"), true, cx).on_click(cx.listener(|this, _, window, cx| {
                        let mut config = this.config.clone();
                        let value = this.interval.read(cx).value().trim().parse::<u32>().unwrap_or(20);
                        config.snapshot_interval = value.clamp(5, 100);
                        let library = AppState::get(cx).library.clone();
                        library.update(cx, |l, _| l.set_history_config(config));
                        window.remove_window();
                    }))),
            )
            .children(modal_backdrop(window, cx))
    }
}

/// 履歴設定を別ウィンドウのモーダルで開く
pub fn open_history_settings(parent: AnyWindowHandle, cx: &mut App) {
    let title = t(cx, "ui.history_settings_title");
    crate::app::open_modal(parent, &title, size(px(420.), px(310.)), false, cx, HistorySettingsModal::new);
}

/// UNIX秒を旧版と同じ相対表記にする
pub fn relative_time(secs: u64, cx: &App) -> SharedString {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let diff = now.saturating_sub(secs);
    if diff < 60 {
        t(cx, "ui.home_time_now")
    } else if diff < 3600 {
        crate::app::tf(cx, "ui.home_time_minutes", "count", diff / 60)
    } else if diff < 86400 {
        crate::app::tf(cx, "ui.home_time_hours", "count", diff / 3600)
    } else if diff < 172800 {
        t(cx, "ui.home_time_yesterday")
    } else if diff < 604800 {
        crate::app::tf(cx, "ui.home_time_days", "count", diff / 86400)
    } else if diff < 2592000 {
        crate::app::tf(cx, "ui.home_time_weeks", "count", diff / 604800)
    } else {
        t(cx, "ui.home_time_older")
    }
}

/// UNIX秒をローカル時刻の日時表記にする
pub fn absolute_time(secs: u64) -> String {
    #[cfg(unix)]
    {
        let t = secs as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&t, &mut tm) };
        format!(
            "{}/{}/{} {}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
    #[cfg(not(unix))]
    {
        // 協定世界時からの暦計算
        let days = secs / 86400;
        let rem = secs % 86400;
        let z = days as i64 + 719468;
        let era = z.div_euclid(146097);
        let doe = z.rem_euclid(146097);
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
        format!("{}/{}/{} {}:{:02}:{:02}", y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
    }
}

/// 旧版と同じ規則でパスをディレクトリだけの短縮表記にする
pub fn shorten_dir(full: &str) -> String {
    let mut path = full.replace('\\', "/");
    if let Some(rest) = path.strip_prefix("//?/UNC/") {
        path = format!("//{}", rest);
    } else if let Some(rest) = path.strip_prefix("//?/") {
        path = rest.to_string();
    }
    // 先頭の/Users/名前を~にする
    let without_drive = if path.len() > 2 && path.as_bytes()[1] == b':' { &path[2..] } else { &path[..] };
    let shortened = match without_drive.strip_prefix("/Users/") {
        Some(rest) => match rest.find('/') {
            Some(i) => format!("~{}", &rest[i..]),
            None => "~".to_string(),
        },
        None => path.clone(),
    };
    match shortened.rfind('/') {
        Some(i) if i > 0 => shortened[..i + 1].to_string(),
        _ => shortened,
    }
}

/// パスからファイル名を取り出す
pub fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().filter(|s| !s.is_empty()).unwrap_or(path).to_string()
}
