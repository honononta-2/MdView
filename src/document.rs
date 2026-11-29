use std::ops::Range;
use std::time::Duration;

use gpui::base::text::{RangeHighlight, TextViewState};
use gpui::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui::component::scroll::Scrollbar;
use gpui::prelude::FluentBuilder as _;
use gpui::*;

use crate::actions::*;
use crate::app::{self, t, tf, AppState};
use crate::preview;
use crate::store::history::{self, UnsavedDiffResult};
use crate::theme::{gray, pal, white};
use crate::titlebar::TitleBar;
use crate::ui;

/// Splitタブを出すウィンドウ幅
const SPLIT_MIN_WIDTH: f32 = 1800.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    View,
    Edit,
    Split,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AutoScrollTarget {
    View,
    SplitPreview,
    Editor,
}

#[derive(Clone, Copy)]
struct MiddleAutoScroll {
    target: AutoScrollTarget,
    origin: Point<Pixels>,
    current: Point<Pixels>,
    dragged: bool,
    cursor: crate::platform::AutoScrollCursor,
    hwnd: Option<isize>,
}

pub struct DocumentView {
    label: String,
    title: String,
    content: String,
    mode: Mode,
    editor: Entity<EditorState>,
    preview: Entity<TextViewState>,
    view_scroll: ScrollHandle,
    split_scroll: ScrollHandle,
    focus_handle: FocusHandle,

    /// Viewモードでのフォーム操作を元に戻すための履歴
    undo_stack: Vec<String>,
    redo_stack: Vec<String>,
    /// 定義リスト内のテキスト入力欄
    form_inputs: Vec<Entity<InputState>>,
    form_subscriptions: Vec<Subscription>,

    find_open: bool,
    replace_open: bool,
    find_input: Entity<InputState>,
    replace_input: Entity<InputState>,
    matches: Vec<Range<usize>>,
    match_index: Option<usize>,

    tag_sidebar: bool,
    tags: Vec<String>,
    tag_input: Entity<InputState>,
    all_tags: Vec<String>,
    suggestions: Vec<String>,
    suggestion_index: Option<usize>,

    closing_confirmed: bool,
    synced_ratio: f32,
    last_editor_scroll_y: f64,
    last_split_scroll_y: f32,
    auto_scroll: Option<MiddleAutoScroll>,
    auto_scroll_task: Option<Task<()>>,

    title_bar: Entity<TitleBar>,

    history_task: Option<Task<()>>,
    preview_task: Option<Task<()>>,
    find_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl DocumentView {
    pub fn new(
        label: String,
        title: String,
        content: String,
        saved_path: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .soft_wrap(true)
                .line_number(true)
                .default_value(content.clone())
        });
        let prepared = preview::prepare(&content);
        let preview = cx.new(|cx| TextViewState::markdown(&prepared, cx));
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "ui.find_placeholder")));
        let replace_input = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "ui.replace_placeholder")));
        let tag_input = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "ui.tag_input_placeholder")));

        let mut subscriptions = vec![
            cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    this.on_editor_changed(window, cx);
                }
            }),
            cx.observe(&editor, |this, _, cx| {
                if this.mode == Mode::Split {
                    this.sync_from_editor(cx);
                }
            }),
            cx.subscribe_in(&find_input, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.search(cx),
                InputEvent::PressEnter { shift, .. } => {
                    if *shift {
                        this.find_step(-1, cx)
                    } else {
                        this.find_step(1, cx)
                    }
                }
                _ => {
                    let _ = window;
                }
            }),
            cx.subscribe_in(&replace_input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.replace(false, window, cx);
                }
            }),
            cx.subscribe_in(&tag_input, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.update_suggestions(cx),
                InputEvent::PressEnter { .. } => {
                    if let Some(i) = this.suggestion_index {
                        if let Some(tag) = this.suggestions.get(i).cloned() {
                            this.tag_input.update(cx, |input, cx| input.set_value(tag, window, cx));
                        }
                        this.hide_suggestions(cx);
                    } else {
                        this.add_tag_from_input(window, cx);
                    }
                }
                _ => {}
            }),
        ];

        subscriptions.push(cx.observe_window_appearance(window, |_, window, cx| {
            if AppState::get(cx).settings.theme == crate::settings::ThemePref::Auto {
                app::apply_theme(Some(window), cx);
            }
        }));

        // 未保存のまま閉じようとしたら別ウィンドウのモーダルで確認する
        let this_entity = cx.entity().downgrade();
        let label_for_close = label.clone();
        window.on_window_should_close(cx, move |window, cx| {
            if this_entity.upgrade().map_or(true, |e| e.read(cx).closing_confirmed) {
                return true;
            }
            if app::modal_for(window.window_handle().window_id(), cx).is_some() {
                return false;
            }
            let dirty = AppState::get(cx)
                .bridge
                .states
                .lock()
                .unwrap()
                .get(&label_for_close)
                .map_or(false, |s| s.dirty);
            if !dirty {
                return true;
            }
            let parent = window.window_handle();
            let this = this_entity.clone();
            let confirm_title = t(cx, "ui.unsaved_confirm");
            let save = t(cx, "ui.unsaved_save");
            let dont = t(cx, "ui.unsaved_dont_save");
            let cancel = t(cx, "ui.unsaved_cancel");
            ui::open_prompt(
                parent,
                &confirm_title,
                confirm_title.clone(),
                None,
                vec![(save, true), (dont, false), (cancel, false)],
                Some(2),
                cx,
                move |choice, cx| match choice {
                    0 => {
                        parent
                            .update(cx, |_, window, cx| {
                                let Some(doc) = this.upgrade() else { return };
                                let task = doc.update(cx, |d, cx| d.save(false, window, cx));
                                let doc_weak = this.clone();
                                window
                                    .spawn(cx, async move |cx| {
                                        if task.await {
                                            cx.update(|window, cx| {
                                                if let Some(d) = doc_weak.upgrade() {
                                                    d.update(cx, |d, _| d.closing_confirmed = true);
                                                }
                                                window.remove_window();
                                            })
                                            .ok();
                                        }
                                    })
                                    .detach();
                            })
                            .ok();
                    }
                    1 => {
                        parent
                            .update(cx, |_, window, cx| {
                                if let Some(doc) = this.upgrade() {
                                    doc.update(cx, |d, _| d.closing_confirmed = true);
                                }
                                window.remove_window();
                            })
                            .ok();
                    }
                    _ => {}
                },
            );
            false
        });

        let tags = saved_path
            .as_ref()
            .map(|p| AppState::get(cx).library.read(cx).tags().get_tags(p))
            .unwrap_or_default();

        // 前回保存されなかった変更があれば復元を別ウィンドウのモーダルで確認する
        let unsaved_diff = saved_path.as_ref().and_then(|p| {
            let hash = history::path_hash(p);
            history::get_unsaved_diff(&hash).map(|d| (hash, d))
        });
        if let Some((hash, diff)) = unsaved_diff {
            let parent = window.window_handle();
            let doc = cx.entity().downgrade();
            window
                .spawn(cx, async move |cx| {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    cx.update(|_, cx| {
                        open_unsaved_diff_modal(parent, hash, diff, doc, cx);
                    })
                    .ok();
                })
                .detach();
        }

        let title_bar = cx.new(|_| TitleBar::new(title.clone(), false));
        let mut this = Self {
            label,
            title,
            undo_stack: vec![content.clone()],
            redo_stack: Vec::new(),
            content,
            mode: Mode::View,
            editor,
            preview,
            view_scroll: ScrollHandle::new(),
            split_scroll: ScrollHandle::new(),
            focus_handle: cx.focus_handle(),
            form_inputs: Vec::new(),
            form_subscriptions: Vec::new(),
            find_open: false,
            replace_open: false,
            find_input,
            replace_input,
            matches: Vec::new(),
            match_index: None,
            tag_sidebar: false,
            tags,
            tag_input,
            all_tags: Vec::new(),
            suggestions: Vec::new(),
            suggestion_index: None,
            closing_confirmed: false,
            synced_ratio: 0.0,
            last_editor_scroll_y: 0.0,
            last_split_scroll_y: 0.0,
            auto_scroll: None,
            auto_scroll_task: None,
            title_bar,
            history_task: None,
            preview_task: None,
            find_task: None,
            _subscriptions: subscriptions,
        };
        this.sync_form_inputs(window, cx);
        this.update_window_title(window, cx);
        this.focus_handle.focus(window, cx);
        this
    }

    pub fn restore_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.mode {
            Mode::View => self.focus_handle.focus(window, cx),
            Mode::Edit | Mode::Split => self.editor.update(cx, |e, cx| e.focus(window, cx)),
        }
    }

    pub fn form_inputs(&self) -> &[Entity<InputState>] {
        &self.form_inputs
    }

    fn saved_path(&self, cx: &App) -> Option<String> {
        AppState::get(cx)
            .bridge
            .states
            .lock()
            .unwrap()
            .get(&self.label)
            .and_then(|s| s.saved_path.clone())
    }

    fn update_window_title(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.set_window_title(&format!("{} — MdView", self.title));
        let title = self.title.clone();
        self.title_bar.update(cx, |bar, cx| bar.set_title(title, cx));
    }

    /// 本文を共有状態に反映し、dirtyを判定する
    fn sync_content(&self, cx: &App) {
        let state = AppState::get(cx);
        let mut states = state.bridge.states.lock().unwrap();
        if let Some(s) = states.get_mut(&self.label) {
            s.current_content = self.content.clone();
            s.dirty = self.content != s.saved_content;
        }
    }

    /// プレビューを現在の本文で作り直す
    fn refresh_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prepared = preview::prepare(&self.content);
        self.preview.update(cx, |state, cx| state.set_text(&prepared, cx));
        self.sync_form_inputs(window, cx);
        if self.find_open {
            self.schedule_search(cx);
        }
    }

    /// 定義リストのテキスト入力欄を本文の[T:"..."]の数と値に合わせる
    fn sync_form_inputs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ranges = preview::text_input_ranges(&self.content);
        while self.form_inputs.len() < ranges.len() {
            let index = self.form_inputs.len();
            let input = cx.new(|cx| InputState::new(window, cx));
            self.form_subscriptions
                .push(cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Blur | InputEvent::PressEnter { .. } => this.commit_form_input(index, window, cx),
                    _ => {}
                }));
            self.form_inputs.push(input);
        }
        self.form_inputs.truncate(ranges.len());
        self.form_subscriptions.truncate(ranges.len());
        for (input, range) in self.form_inputs.iter().zip(ranges.iter()) {
            let value = self.content[range.start + 4..range.end - 2].to_string();
            if input.read(cx).value().as_ref() != value.as_str() {
                input.update(cx, |i, cx| i.set_value(value, window, cx));
            }
        }
    }

    /// テキスト入力欄の値を本文の[T:"..."]へ書き戻す
    fn commit_form_input(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.form_inputs.get(index) else { return };
        let value = input.read(cx).value().replace('"', "");
        let ranges = preview::text_input_ranges(&self.content);
        let Some(range) = ranges.get(index).cloned() else { return };
        if self.content[range.start + 4..range.end - 2] == value {
            return;
        }
        let mut content = self.content.clone();
        content.replace_range(range, &format!("[T:\"{}\"]", value));
        self.apply_form_edit(content, window, cx);
    }

    fn on_editor_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.editor.read(cx).value().to_string();
        if value == self.content {
            return;
        }
        self.content = value;
        self.sync_content(cx);
        self.schedule_history(cx);
        if self.mode == Mode::Split {
            self.schedule_preview(window, cx);
        }
        cx.notify();
    }

    /// 入力が2秒止まったら履歴に記録する
    fn schedule_history(&mut self, cx: &mut Context<Self>) {
        self.history_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |this, cx| this.record_history(cx)).ok();
        }));
    }

    fn record_history(&mut self, cx: &mut Context<Self>) {
        let (path, saved) = {
            let state = AppState::get(cx);
            let states = state.bridge.states.lock().unwrap();
            match states.get(&self.label) {
                Some(s) => (s.saved_path.clone(), !s.dirty),
                None => return,
            }
        };
        let content = self.content.clone();
        let label = self.label.clone();
        let library = AppState::get(cx).library.clone();
        library.update(cx, |l, _| l.record_change(&label, &content, path.as_deref(), saved));
    }

    /// Splitのプレビューは300ms待ってから更新する
    fn schedule_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preview_task = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            this.update_in(cx, |this, window, cx| {
                this.refresh_preview(window, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// IPC・HTTP・ファイル監視からの更新を反映する
    pub fn apply_external_update(
        &mut self,
        body: Option<String>,
        title: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(body) = body {
            self.replace_content(body, window, cx);
        }
        if let Some(t) = title {
            self.title = t;
            self.update_window_title(window, cx);
        }
        cx.notify();
    }

    /// 本文を丸ごと差し替え、元に戻す履歴も初期化する
    fn replace_content(&mut self, body: String, window: &mut Window, cx: &mut Context<Self>) {
        self.undo_stack = vec![body.clone()];
        self.redo_stack.clear();
        self.set_content(body, window, cx);
    }

    /// 本文をエディタとプレビューに反映する
    fn set_content(&mut self, body: String, window: &mut Window, cx: &mut Context<Self>) {
        self.content = body.clone();
        if self.editor.read(cx).value().as_ref() != body.as_str() {
            self.editor.update(cx, |e, cx| e.set_value(body, window, cx));
        }
        self.refresh_preview(window, cx);
    }

    /// Viewモードのフォーム操作による変更を反映し、元に戻せるようにする
    fn apply_form_edit(&mut self, content: String, window: &mut Window, cx: &mut Context<Self>) {
        self.set_content(content, window, cx);
        self.push_undo();
        self.sync_content(cx);
        self.schedule_history(cx);
        cx.notify();
    }

    fn push_undo(&mut self) {
        if self.undo_stack.last() != Some(&self.content) {
            self.undo_stack.push(self.content.clone());
            self.redo_stack.clear();
            if self.undo_stack.len() > 100 {
                self.undo_stack.remove(0);
            }
        }
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.undo_stack.len() <= 1 {
            return;
        }
        let current = self.undo_stack.pop().unwrap();
        self.redo_stack.push(current);
        let prev = self.undo_stack.last().cloned().unwrap_or_default();
        self.set_content(prev, window, cx);
        self.sync_content(cx);
        self.schedule_history(cx);
        cx.notify();
    }

    fn redo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(next) = self.redo_stack.pop() else { return };
        self.undo_stack.push(next.clone());
        self.set_content(next, window, cx);
        self.sync_content(cx);
        self.schedule_history(cx);
        cx.notify();
    }

    // --- モード切替・スクロール同期・中央クリック自動スクロール ---

    fn editor_max_scroll(&self, cx: &App) -> f64 {
        let e = self.editor.read(cx);
        let viewport_h = f64::from(f32::from(e.input_bounds().size.height));
        (e.content_height_f64() - viewport_h).max(0.0)
    }

    fn current_scroll_ratio(&self, cx: &App) -> f32 {
        match self.mode {
            Mode::View => {
                let max = f32::from(self.view_scroll.max_offset().y).max(0.0);
                if max > 0.0 {
                    (-f32::from(self.view_scroll.offset().y) / max).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            }
            Mode::Edit => {
                let max = self.editor_max_scroll(cx);
                if max > 0.0 {
                    (-self.editor.read(cx).scroll_y_f64() / max).clamp(0.0, 1.0) as f32
                } else {
                    0.0
                }
            }
            Mode::Split => self.synced_ratio,
        }
    }

    fn apply_scroll_ratio(&mut self, ratio: f32, cx: &mut Context<Self>) {
        let ratio = ratio.clamp(0.0, 1.0);
        self.synced_ratio = ratio;
        match self.mode {
            Mode::View => {
                let max = f32::from(self.view_scroll.max_offset().y).max(0.0);
                self.view_scroll.set_offset(point(px(0.), px(-max * ratio)));
            }
            Mode::Edit => {
                let max = self.editor_max_scroll(cx);
                let target = -max * (ratio as f64);
                self.last_editor_scroll_y = target;
                self.editor.update(cx, |e, cx| e.set_scroll_y_f64(target, cx));
            }
            Mode::Split => {
                let max_e = self.editor_max_scroll(cx);
                let target_e = -max_e * (ratio as f64);
                self.last_editor_scroll_y = target_e;
                self.editor.update(cx, |e, cx| e.set_scroll_y_f64(target_e, cx));

                let max_p = f32::from(self.split_scroll.max_offset().y).max(0.0);
                let target_p = -max_p * ratio;
                self.last_split_scroll_y = target_p;
                self.split_scroll.set_offset(point(px(0.), px(target_p)));
            }
        }
    }

    fn sync_from_editor(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Split {
            return;
        }
        let y = self.editor.read(cx).scroll_y_f64();
        if (y - self.last_editor_scroll_y).abs() < 0.5 {
            return;
        }
        self.last_editor_scroll_y = y;
        let max_e = self.editor_max_scroll(cx);
        let ratio = if max_e > 0.0 {
            (-y / max_e).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        self.synced_ratio = ratio;
        let max_p = f32::from(self.split_scroll.max_offset().y).max(0.0);
        let target_p = -max_p * ratio;
        self.last_split_scroll_y = target_p;
        self.split_scroll.set_offset(point(px(0.), px(target_p)));
        cx.notify();
    }

    fn sync_from_split_preview(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Split {
            return;
        }
        let y = f32::from(self.split_scroll.offset().y);
        if (y - self.last_split_scroll_y).abs() < 0.5 {
            return;
        }
        self.last_split_scroll_y = y;
        let max_p = f32::from(self.split_scroll.max_offset().y).max(0.0);
        let ratio = if max_p > 0.0 {
            (-y / max_p).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.synced_ratio = ratio;
        let max_e = self.editor_max_scroll(cx);
        let target_e = -max_e * (ratio as f64);
        self.last_editor_scroll_y = target_e;
        self.editor.update(cx, |e, cx| e.set_scroll_y_f64(target_e, cx));
    }

    fn can_auto_scroll(&self, target: AutoScrollTarget, cx: &App) -> bool {
        match target {
            AutoScrollTarget::View => f32::from(self.view_scroll.max_offset().y) > 0.5,
            AutoScrollTarget::SplitPreview => f32::from(self.split_scroll.max_offset().y) > 0.5,
            AutoScrollTarget::Editor => self.editor_max_scroll(cx) > 0.5,
        }
    }

    fn auto_scroll_cursor_for_dy(dy: f32) -> crate::platform::AutoScrollCursor {
        if dy < -8.0 {
            crate::platform::AutoScrollCursor::Up
        } else if dy > 8.0 {
            crate::platform::AutoScrollCursor::Down
        } else {
            crate::platform::AutoScrollCursor::Neutral
        }
    }

    fn start_auto_scroll(
        &mut self,
        target: AutoScrollTarget,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !cfg!(target_os = "windows") {
            return;
        }
        if self.auto_scroll.is_some() {
            cx.stop_propagation();
            self.stop_auto_scroll(window, cx);
            return;
        }
        if crate::platform::is_pointing_hand_cursor() || !self.can_auto_scroll(target, cx) {
            return;
        }
        cx.stop_propagation();
        let cursor = crate::platform::AutoScrollCursor::Neutral;
        let hwnd = crate::platform::window_hwnd(window);
        crate::platform::set_auto_scroll_cursor(window, Some(cursor));
        self.auto_scroll = Some(MiddleAutoScroll {
            target,
            origin: position,
            current: position,
            dragged: false,
            cursor,
            hwnd,
        });
        self.auto_scroll_task = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let keep_going = this
                    .update_in(cx, |this, window, cx| this.tick_auto_scroll(window, cx))
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn update_auto_scroll_cursor(
        &mut self,
        position: Point<Pixels>,
        pressed: Option<MouseButton>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        let Some(state) = self.auto_scroll.as_mut() else {
            return;
        };
        state.current = position;
        let dy = f32::from(position.y - state.origin.y);
        let next_cursor = Self::auto_scroll_cursor_for_dy(dy);
        if state.cursor != next_cursor {
            state.cursor = next_cursor;
            crate::platform::set_auto_scroll_cursor(window, Some(next_cursor));
        }
        if pressed == Some(MouseButton::Middle) {
            let dx = f32::from(position.x - state.origin.x);
            if dx * dx + dy * dy > 36.0 {
                state.dragged = true;
            }
        }
    }

    fn stop_auto_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.auto_scroll.take() {
            self.auto_scroll_task = None;
            crate::platform::set_auto_scroll_cursor(window, None);
            if let Some(hwnd) = state.hwnd {
                crate::platform::clear_auto_scroll_cursor_by_hwnd(hwnd);
            }
            cx.notify();
        }
    }

    fn handle_auto_scroll_wheel(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = self.auto_scroll else {
            return;
        };
        let base = 16. * AppState::get(cx).settings.font_size as f32 / 100.;
        let delta_y = event.delta.pixel_delta(px(base * 1.6)).y;
        self.stop_auto_scroll(window, cx);
        if f32::from(delta_y).abs() <= 0.01 {
            return;
        }
        match state.target {
            AutoScrollTarget::View => {
                let max = self.view_scroll.max_offset().y;
                let mut offset = self.view_scroll.offset();
                offset.y = (offset.y + delta_y).clamp(-max, px(0.));
                self.view_scroll.set_offset(offset);
            }
            AutoScrollTarget::SplitPreview => {
                let max = self.split_scroll.max_offset().y;
                let mut offset = self.split_scroll.offset();
                offset.y = (offset.y + delta_y).clamp(-max, px(0.));
                self.split_scroll.set_offset(offset);
                self.sync_from_split_preview(cx);
            }
            AutoScrollTarget::Editor => {
                self.editor.update(cx, |e, cx| {
                    e.scroll_by_y_f64(f32::from(delta_y) as f64, cx);
                });
            }
        }
    }

    fn tick_auto_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.auto_scroll else {
            return false;
        };
        if !window.is_window_active() {
            self.stop_auto_scroll(window, cx);
            return false;
        }
        let dy = f32::from(state.current.y - state.origin.y);
        const DEAD_ZONE: f32 = 8.0;
        if dy.abs() <= DEAD_ZONE {
            return true;
        }
        let excess = dy.abs() - DEAD_ZONE;
        let speed = ((excess * 0.22) + (excess * excess * 0.0015)).clamp(0.8, 60.0) * dy.signum();
        match state.target {
            AutoScrollTarget::View => {
                let max = self.view_scroll.max_offset().y;
                let mut offset = self.view_scroll.offset();
                let next_y = (offset.y - px(speed)).clamp(-max, px(0.));
                if f32::from(next_y - offset.y).abs() > 0.01 {
                    offset.y = next_y;
                    self.view_scroll.set_offset(offset);
                    cx.notify();
                }
            }
            AutoScrollTarget::SplitPreview => {
                let max = self.split_scroll.max_offset().y;
                let mut offset = self.split_scroll.offset();
                let next_y = (offset.y - px(speed)).clamp(-max, px(0.));
                if f32::from(next_y - offset.y).abs() > 0.01 {
                    offset.y = next_y;
                    self.split_scroll.set_offset(offset);
                    self.sync_from_split_preview(cx);
                    cx.notify();
                }
            }
            AutoScrollTarget::Editor => {
                self.editor.update(cx, |e, cx| {
                    e.scroll_by_y_f64(-(speed as f64), cx);
                });
            }
        }
        true
    }

    fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.stop_auto_scroll(window, cx);
        let ratio = self.current_scroll_ratio(cx);
        self.mode = mode;
        self.synced_ratio = ratio;
        self.refresh_preview(window, cx);
        match mode {
            Mode::View => {
                self.push_undo();
                self.focus_handle.focus(window, cx);
            }
            Mode::Edit | Mode::Split => {
                self.editor.update(cx, |e, cx| e.focus(window, cx));
            }
        }
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            this.update_in(cx, |this, _, cx| {
                this.apply_scroll_ratio(ratio, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    // --- 保存 ---

    /// 保存する。保存先の選択が必要ならダイアログを出し、成否を返す
    pub fn save(&mut self, save_as: bool, window: &mut Window, cx: &mut Context<Self>) -> Task<bool> {
        let existing = if save_as { None } else { self.saved_path(cx) };
        if let Some(path) = existing {
            return Task::ready(self.write_to(&path, window, cx));
        }
        let name = format!("{}.md", self.title);
        cx.spawn_in(window, async move |this, cx| {
            // OSのモーダルはアプリの状態を借用していない場所で動かす
            cx.background_executor().timer(Duration::from_millis(1)).await;
            let Some(path) = crate::platform::pick_save_file(None, &name, &["md", "markdown"]) else {
                return false;
            };
            this.update_in(cx, |this, window, cx| this.write_to(&path.to_string_lossy(), window, cx))
                .unwrap_or(false)
        })
    }

    fn write_to(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match crate::commands::save_file(path, &self.content) {
            Ok(abs) => {
                let abs = crate::normalize_path(&abs.to_string_lossy());
                self.notify_saved(&abs, window, cx);
                true
            }
            Err(e) => {
                ui::open_prompt(
                    window.window_handle(),
                    "MdView",
                    e,
                    None,
                    vec![("OK".into(), true)],
                    Some(0),
                    cx,
                    |_, _| {},
                );
                false
            }
        }
    }

    fn notify_saved(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        {
            let state = AppState::get(cx);
            let mut states = state.bridge.states.lock().unwrap();
            if let Some(s) = states.get_mut(&self.label) {
                s.saved_path = Some(path.to_string());
                s.path_disclosure = true;
                s.saved_content = self.content.clone();
                s.current_content = self.content.clone();
                s.dirty = false;
            }
        }
        let title = std::path::Path::new(path)
            .file_stem()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled".to_string());
        let content = self.content.clone();
        let label = self.label.clone();
        let library = AppState::get(cx).library.clone();
        library.update(cx, |l, cx| {
            l.add_recent(path, &title, cx);
            l.record_change(&label, &content, Some(path), true);
        });
        self.tags = library.read(cx).tags().get_tags(path);
        let _ = window;
        cx.notify();
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.saved_path(cx) else { return };
        if let Ok(content) = crate::commands::read_document(&path) {
            self.replace_content(content, window, cx);
            let state = AppState::get(cx);
            let mut states = state.bridge.states.lock().unwrap();
            if let Some(s) = states.get_mut(&self.label) {
                s.current_content = self.content.clone();
                s.dirty = false;
            }
            drop(states);
            cx.notify();
        }
    }

    // --- エクスポート・コピー ---

    fn open_export_html_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parent = window.window_handle();
        let doc = cx.entity().downgrade();
        app::open_modal(parent, "HTMLエクスポート", size(px(320.), px(210.)), false, cx, move |_, cx| {
            ExportHtmlModal {
                focus_handle: cx.focus_handle(),
                styled: true,
                doc_window: parent,
                doc,
            }
        });
    }

    fn run_export_html(&mut self, styled: bool, window: &mut Window, cx: &mut Context<Self>) {
        let name = format!("{}.html", self.title);
        let markdown = self.content.clone();
        let title = self.title.clone();
        let dark = pal(cx).dark;
        cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(1)).await;
            let Some(path) = crate::platform::pick_save_file(None, &name, &["html"]) else { return };
            let html = crate::export::build_html(&markdown, &title, styled, dark);
            if let Err(e) = crate::commands::save_file(&path.to_string_lossy(), &html) {
                eprintln!("mdview: {}", e);
            }
        })
        .detach();
        cx.notify();
    }

    fn export_pdf(&mut self, open_after: bool, window: &mut Window, cx: &mut Context<Self>) {
        let markdown = self.content.clone();
        let title = self.title.clone();
        if open_after {
            // 印刷はPDFを作って既定のアプリで開き、そこから印刷する
            let path = std::env::temp_dir().join(format!("mdview-print-{}.pdf", crate::rand_u16()));
            let path_str = path.to_string_lossy().to_string();
            cx.spawn_in(window, async move |_, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { crate::pdf::export_pdf(&markdown, &path_str) })
                    .await;
                match result {
                    Ok(()) => {
                        cx.update(|_, cx| cx.open_with_system(&path)).ok();
                    }
                    Err(e) => eprintln!("mdview: {}", e),
                }
            })
            .detach();
            return;
        }
        let name = format!("{}.pdf", title);
        cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(1)).await;
            let Some(path) = crate::platform::pick_save_file(None, &name, &["pdf"]) else { return };
            let path_str = path.to_string_lossy().to_string();
            let result = cx
                .background_executor()
                .spawn(async move { crate::pdf::export_pdf(&markdown, &path_str) })
                .await;
            if let Err(e) = result {
                cx.update(|window, cx| {
                    ui::open_prompt(
                        window.window_handle(),
                        "MdView",
                        e,
                        None,
                        vec![("OK".into(), true)],
                        Some(0),
                        cx,
                        |_, _| {},
                    );
                })
                .ok();
            }
        })
        .detach();
    }

    fn copy(&self, kind: u8, cx: &mut Context<Self>) {
        let text = match kind {
            0 => self.content.clone(),
            1 => crate::markdown::to_html(&self.content),
            _ => self.preview.read(cx).rendered_text().as_str().to_string(),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    // --- 検索・置換 ---

    fn show_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = true;
        if replace {
            self.replace_open = true;
        }
        self.find_input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    fn hide_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.find_open = false;
        self.replace_open = false;
        self.matches.clear();
        self.match_index = None;
        self.preview.update(cx, |state, cx| state.clear_range_highlights(cx));
        self.find_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.replace_input.update(cx, |i, cx| i.set_value("", window, cx));
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    /// プレビューの解析が終わるのを少し待ってから検索し直す
    fn schedule_search(&mut self, cx: &mut Context<Self>) {
        self.find_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(80)).await;
            this.update(cx, |this, cx| this.search(cx)).ok();
        }));
    }

    /// 描画されているテキストから検索語を探してハイライトする
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value().to_string();
        self.matches.clear();
        self.match_index = None;
        if !query.is_empty() {
            let rendered = self.preview.read(cx).rendered_text();
            if let Ok(re) = regex::Regex::new(&format!("(?i){}", regex::escape(&query))) {
                self.matches = re.find_iter(rendered.as_str()).map(|m| m.range()).collect();
            }
        }
        if !self.matches.is_empty() {
            self.match_index = Some(0);
        }
        self.apply_highlights(true, cx);
        cx.notify();
    }

    fn apply_highlights(&mut self, reveal: bool, cx: &mut Context<Self>) {
        let p = pal(cx);
        let active = self.match_index;
        let highlights: Vec<RangeHighlight> = self
            .matches
            .iter()
            .enumerate()
            .map(|(i, range)| RangeHighlight::new(range.clone(), if Some(i) == active { p.find_active } else { p.find }))
            .collect();
        let target = active.and_then(|i| self.matches.get(i).cloned());
        self.preview.update(cx, |state, cx| {
            if highlights.is_empty() {
                state.clear_range_highlights(cx);
            } else {
                state.set_range_highlights(highlights, cx).ok();
            }
            if reveal {
                if let Some(range) = target {
                    state.reveal_range(range, cx).ok();
                }
            }
        });
    }

    fn find_step(&mut self, dir: i32, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len() as i32;
        let current = self.match_index.map_or(-1, |i| i as i32);
        self.match_index = Some((current + dir).rem_euclid(n) as usize);
        self.apply_highlights(true, cx);
        cx.notify();
    }

    /// 旧版と同じく、1件置換は本文の先頭の一致を置き換える
    fn replace(&mut self, all: bool, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.find_input.read(cx).value().to_string();
        if query.is_empty() {
            return;
        }
        let replacement = self.replace_input.read(cx).value().to_string();
        let Ok(re) = regex::Regex::new(&format!("(?i){}", regex::escape(&query))) else { return };
        let content = if all {
            re.replace_all(&self.content, regex::NoExpand(&replacement)).to_string()
        } else {
            match re.find(&self.content) {
                Some(m) => {
                    let mut content = self.content.clone();
                    content.replace_range(m.range(), &replacement);
                    content
                }
                None => return,
            }
        };
        self.replace_content(content, window, cx);
        self.sync_content(cx);
        self.schedule_history(cx);
        cx.notify();
    }

    /// プレビュー原文の範囲に対応する表示位置までスクロールする
    pub fn reveal_source(&mut self, source: Range<usize>, cx: &mut Context<Self>) {
        self.preview.update(cx, |state, cx| {
            let rendered = state.rendered_text();
            if let Some(range) = rendered.range_for_source(source) {
                state.reveal_range(range.start..range.start, cx).ok();
            }
        });
    }

    /// #見出し へのリンクで該当する見出しまでスクロールする
    pub fn reveal_anchor(&mut self, anchor: &str, cx: &mut Context<Self>) {
        let prepared = preview::prepare(&self.content);
        let target = crate::markdown::heading_slugs(&prepared)
            .into_iter()
            .find(|(_, _, slug, _)| slug == anchor)
            .map(|(_, _, _, range)| range);
        if let Some(range) = target {
            self.reveal_source(range, cx);
        }
    }

    // --- フォーム操作 ---

    /// 本文中のindex番目のチェック記法を反転する
    pub fn toggle_checkbox(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let offsets = preview::checkbox_offsets(&self.content);
        let Some(&pos) = offsets.get(index) else { return };
        let mut content = self.content.clone();
        let next = if &content[pos + 1..pos + 2] == " " { "x" } else { " " };
        content.replace_range(pos + 1..pos + 2, next);
        self.apply_form_edit(content, window, cx);
    }

    /// プレビュー原文上の位置にあるタスクのチェックを反転する
    pub fn toggle_task_at(&mut self, marker_start: usize, window: &mut Window, cx: &mut Context<Self>) {
        let prepared = preview::prepare(&self.content);
        let index = preview::checkbox_offsets(&prepared).iter().filter(|o| **o < marker_start).count();
        self.toggle_checkbox(index, window, cx);
    }

    /// 同じグループのラジオのうちindex番目だけを選択状態にする
    pub fn select_radio(&mut self, index: usize, group: &[usize], window: &mut Window, cx: &mut Context<Self>) {
        let ranges = preview::radio_ranges(&self.content);
        let mut content = self.content.clone();
        // 後ろから置き換えて手前の位置がずれないようにする
        for (i, range) in ranges.iter().enumerate().rev() {
            if group.contains(&i) {
                content.replace_range(range.clone(), if i == index { "[R:\"x\"]" } else { "[R:\"\"]" });
            }
        }
        self.apply_form_edit(content, window, cx);
    }

    // --- タグ ---

    fn require_saved(&self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<String> {
        let path = self.saved_path(cx);
        if path.is_none() {
            let msg = t(cx, key);
            ui::open_prompt(
                window.window_handle(),
                "MdView",
                msg,
                None,
                vec![("OK".into(), true)],
                Some(0),
                cx,
                |_, _| {},
            );
        }
        path
    }

    fn tag_add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tag_sidebar {
            self.tag_input.update(cx, |i, cx| i.focus(window, cx));
            return;
        }
        if self.require_saved("ui.tag_save_first_add", window, cx).is_none() {
            return;
        }
        let parent = window.window_handle();
        let doc = cx.entity().downgrade();
        let title = t(cx, "menu.tag_add");
        app::open_modal(parent, &title, size(px(380.), px(140.)), false, cx, move |window, cx| {
            TagAddModal::new(doc, window, cx)
        });
    }

    fn tag_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tag_sidebar {
            self.tag_sidebar = false;
            self.hide_suggestions(cx);
            cx.notify();
            return;
        }
        let Some(path) = self.require_saved("ui.tag_save_first_edit", window, cx) else { return };
        self.tag_sidebar = true;
        self.tags = AppState::get(cx).library.read(cx).tags().get_tags(&path);
        cx.notify();
    }

    fn add_tag(&mut self, tag: &str, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.saved_path(cx) else { return false };
        let tag = tag.trim();
        if tag.is_empty() {
            return false;
        }
        let library = AppState::get(cx).library.clone();
        library.update(cx, |l, cx| l.add_tag(&path, tag, cx));
        self.tags = library.read(cx).tags().get_tags(&path);
        self.all_tags.clear();
        cx.notify();
        true
    }

    fn add_tag_from_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tag = self.tag_input.read(cx).value().to_string();
        if self.add_tag(&tag, cx) {
            self.tag_input.update(cx, |i, cx| i.set_value("", window, cx));
            self.hide_suggestions(cx);
        }
        cx.notify();
    }

    fn remove_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        let Some(path) = self.saved_path(cx) else { return };
        let library = AppState::get(cx).library.clone();
        library.update(cx, |l, cx| l.remove_tag(&path, tag, cx));
        self.tags = library.read(cx).tags().get_tags(&path);
        self.all_tags.clear();
        cx.notify();
    }

    /// 入力中の文字列を含む既存タグを最大8件まで候補にする
    fn update_suggestions(&mut self, cx: &mut Context<Self>) {
        let value = self.tag_input.read(cx).value().trim().to_lowercase();
        self.suggestion_index = None;
        if value.is_empty() {
            self.suggestions.clear();
            cx.notify();
            return;
        }
        if self.all_tags.is_empty() {
            self.all_tags = AppState::get(cx).library.read(cx).tags().get_all_unique_tags();
        }
        self.suggestions = self
            .all_tags
            .iter()
            .filter(|tag| {
                let lower = tag.to_lowercase();
                lower.contains(&value) && lower != value
            })
            .take(8)
            .cloned()
            .collect();
        cx.notify();
    }

    fn hide_suggestions(&mut self, cx: &mut Context<Self>) {
        self.suggestions.clear();
        self.suggestion_index = None;
        cx.notify();
    }

    fn move_suggestion(&mut self, delta: i32, cx: &mut Context<Self>) {
        if self.suggestions.is_empty() {
            return;
        }
        let n = self.suggestions.len() as i32;
        let next = match self.suggestion_index {
            Some(i) => (i as i32 + delta).rem_euclid(n),
            None if delta > 0 => 0,
            None => n - 1,
        };
        self.suggestion_index = Some(next as usize);
        cx.notify();
    }

    fn change_font(&mut self, delta: i32, cx: &mut Context<Self>) {
        let state = AppState::get_mut(cx);
        let size = (state.settings.font_size as i32 + delta).clamp(50, 200) as u32;
        state.settings.font_size = size;
        state.settings.save();
        cx.refresh_windows();
    }

    /// ドロップされたMarkdownファイルの内容で本文とタイトルを差し替える
    fn drop_files(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = paths.paths().first() else { return };
        let name = path.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
        if !(name.ends_with(".md") || name.ends_with(".markdown") || name.ends_with(".txt")) {
            return;
        }
        let Ok(text) = crate::commands::read_document(path) else { return };
        self.title = match name.rfind('.') {
            Some(i) => name[..i].to_string(),
            None => name,
        };
        self.replace_content(text, window, cx);
        self.sync_content(cx);
        self.update_window_title(window, cx);
        cx.notify();
    }

    // --- 描画 ---

    fn render_preview(&self, key: usize, scroll: &ScrollHandle, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let base = 16. * AppState::get(cx).settings.font_size as f32 / 100.;
        let scroll = scroll.clone();
        div()
            .w_full()
            .max_w(px(900.))
            .mx_auto()
            .px(px(32.))
            .py(px(24.))
            .text_size(px(base))
            .line_height(relative(1.6))
            .text_color(p.text)
            .child(
                preview::text_view(&self.preview, cx.entity().downgrade(), key, base, cx).on_reveal(move |bounds, _, cx| {
                    // 見つけた位置が表示領域の中央に来るようにする
                    let view = scroll.bounds();
                    let delta = bounds.center().y - view.center().y;
                    let max = scroll.max_offset().y;
                    let mut offset = scroll.offset();
                    offset.y = (offset.y - delta).clamp(-max, px(0.));
                    scroll.set_offset(offset);
                    cx.refresh_windows();
                }),
            )
    }

    fn render_editor(&self) -> impl IntoElement {
        Editor::new(&self.editor).h_full().appearance(false)
    }

    fn render_find_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let count: SharedString = if self.find_input.read(cx).value().is_empty() {
            "".into()
        } else if self.matches.is_empty() {
            "0/0".into()
        } else {
            format!("{}/{}", self.match_index.map_or(0, |i| i + 1), self.matches.len()).into()
        };
        let button = |id: &'static str, label: SharedString| {
            div()
                .id(id)
                .px(px(8.))
                .py(px(2.))
                .text_size(px(12.))
                .line_height(relative(1.4))
                .text_color(p.text2)
                .border_1()
                .border_color(p.border)
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(p.bg2).text_color(p.text))
                .child(label)
        };
        let field = |state: &Entity<InputState>| {
            div()
                .flex_1()
                .max_w(px(300.))
                .px(px(8.))
                .py(px(3.))
                .text_size(px(13.))
                .border_1()
                .border_color(p.border)
                .rounded(px(4.))
                .bg(p.bg)
                .child(Input::new(state).appearance(false))
        };
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .gap(px(4.))
            .px(px(12.))
            .py(px(4.))
            .bg(p.bg2)
            .border_b_1()
            .border_color(p.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(field(&self.find_input))
                    .child(div().text_size(px(12.)).text_color(p.text2).min_w(px(50.)).child(count))
                    .child(button("find-prev", "▲".into()).on_click(cx.listener(|this, _, _, cx| this.find_step(-1, cx))))
                    .child(button("find-next", "▼".into()).on_click(cx.listener(|this, _, _, cx| this.find_step(1, cx))))
                    .child(button("find-close", "×".into()).on_click(cx.listener(|this, _, window, cx| this.hide_find(window, cx)))),
            )
            .when(self.replace_open, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(field(&self.replace_input))
                        .child(button("replace-one", t(cx, "ui.replace_btn")).on_click(cx.listener(|this, _, window, cx| this.replace(false, window, cx))))
                        .child(button("replace-all", t(cx, "ui.replace_all_btn")).on_click(cx.listener(|this, _, window, cx| this.replace(true, window, cx)))),
                )
            })
    }

    fn render_tag_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let suggestions = (!self.suggestions.is_empty()).then(|| {
            deferred(
                div()
                    .absolute()
                    .top_full()
                    .left(px(16.))
                    .right(px(16.))
                    .max_h(px(200.))
                    .bg(p.bg)
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(4.))
                    .shadow_md()
                    .occlude()
                    .children(self.suggestions.iter().enumerate().map(|(i, tag)| {
                        let value = tag.clone();
                        let active = self.suggestion_index == Some(i);
                        div()
                            .id(("tag-suggestion", i))
                            .px(px(12.))
                            .py(px(6.))
                            .text_size(px(12.))
                            .cursor_pointer()
                            .text_color(p.text)
                            .when(active, |d| d.bg(p.link).text_color(white()))
                            .hover(|s| s.bg(p.link).text_color(white()))
                            .child(tag.clone())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    let value = value.clone();
                                    this.tag_input.update(cx, |input, cx| input.set_value(value, window, cx));
                                    this.hide_suggestions(cx);
                                }),
                            )
                    })),
            )
        });
        div()
            .w(px(280.))
            .h_full()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .border_l_1()
            .border_color(p.border)
            .bg(p.bg2)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .flex_shrink_0()
                    .px(px(16.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(div().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(t(cx, "ui.tag_sidebar_title")))
                    .child(
                        div()
                            .id("tag-sidebar-close")
                            .px(px(6.))
                            .py(px(2.))
                            .text_size(px(16.))
                            .line_height(relative(1.))
                            .text_color(p.text2)
                            .rounded(px(4.))
                            .cursor_pointer()
                            .hover(|s| s.text_color(p.text))
                            .child("×")
                            .on_click(cx.listener(|this, _, window, cx| this.tag_edit(window, cx))),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_shrink_0()
                    .gap(px(6.))
                    .px(px(16.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(12.))
                            .border_1()
                            .border_color(p.border)
                            .rounded(px(4.))
                            .bg(p.bg)
                            .child(Input::new(&self.tag_input).appearance(false)),
                    )
                    .child(
                        div()
                            .id("tag-add-btn")
                            .flex()
                            .items_center()
                            .px(px(10.))
                            .py(px(3.))
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .bg(p.text)
                            .text_color(p.bg)
                            .border_1()
                            .border_color(p.text)
                            .rounded(px(4.))
                            .cursor_pointer()
                            .whitespace_nowrap()
                            .hover(|s| s.opacity(0.8))
                            .child(t(cx, "ui.tag_add_action"))
                            .on_click(cx.listener(|this, _, window, cx| this.add_tag_from_input(window, cx))),
                    )
                    .children(suggestions),
            )
            .child(
                div()
                    .id("tag-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .py(px(8.))
                    .map(|d| {
                        if self.tags.is_empty() {
                            d.child(div().py(px(32.)).text_center().text_size(px(12.)).text_color(p.text2).child(t(cx, "ui.tag_empty")))
                        } else {
                            d.children(self.tags.iter().enumerate().map(|(i, tag)| {
                                let tag_name = tag.clone();
                                div()
                                    .id(("tag", i))
                                    .group("tag-item")
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.))
                                    .px(px(16.))
                                    .py(px(5.))
                                    .hover(|s| s.bg(gray(0.1)))
                                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(p.text).child(tag.clone()))
                                    .child(
                                        div()
                                            .id(("tag-x", i))
                                            .px(px(4.))
                                            .py(px(2.))
                                            .text_size(px(14.))
                                            .line_height(relative(1.))
                                            .rounded(px(3.))
                                            .text_color(p.text2)
                                            .cursor_pointer()
                                            .opacity(0.)
                                            .group_hover("tag-item", |s| s.opacity(1.))
                                            .hover(|s| s.text_color(p.danger).bg(gray(0.15)))
                                            .child("×")
                                            .on_click(cx.listener(move |this, _, _, cx| this.remove_tag(&tag_name, cx))),
                                    )
                            }))
                        }
                    }),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(16.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(p.border)
                    .text_size(px(11.))
                    .text_color(p.text2)
                    .child(if self.tags.is_empty() {
                        SharedString::default()
                    } else {
                        tf(cx, "ui.tag_count", "count", self.tags.len())
                    }),
            )
    }

    fn render_status_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let (chars, words, minutes) = crate::markdown::stats(&self.content);
        let read: SharedString = if minutes < 1.0 {
            t(cx, "ui.status_read_time_short")
        } else {
            tf(cx, "ui.status_read_time", "count", minutes.ceil() as usize)
        };
        let wide = window.bounds().size.width >= px(SPLIT_MIN_WIDTH);
        let tab = |id: &'static str, label: &'static str, mode: Mode, first: bool, last: bool, this: &Self, cx: &mut Context<Self>| {
            let active = this.mode == mode;
            div()
                .id(id)
                .px(px(10.))
                .py(px(1.))
                .text_size(px(11.))
                .line_height(relative(1.4))
                .border_t_1()
                .border_b_1()
                .border_r_1()
                .when(first, |d| d.border_l_1().rounded_l(px(3.)))
                .when(last, |d| d.rounded_r(px(3.)))
                .cursor_pointer()
                .map(|d| {
                    if active {
                        d.bg(p.text).text_color(p.bg).border_color(p.text)
                    } else {
                        d.border_color(p.border).text_color(p.text2).hover(|s| s.bg(gray(0.15)).text_color(p.text))
                    }
                })
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.set_mode(mode, window, cx)))
        };
        let sep = || div().text_color(p.border).child("|");
        let action = |id: &'static str, label: SharedString| {
            div()
                .id(id)
                .px(px(6.))
                .rounded(px(3.))
                .cursor_pointer()
                .hover(|s| s.bg(gray(0.2)).text_color(p.text))
                .child(label)
        };
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(10.))
            .px(px(16.))
            .py(px(5.))
            .bg(p.bg2)
            .border_t_1()
            .border_color(p.border)
            .text_size(px(11.))
            .text_color(p.text2)
            .child(
                div()
                    .flex()
                    .child(tab("mode-view", "View", Mode::View, true, false, self, cx))
                    .child(tab("mode-edit", "Edit", Mode::Edit, false, !wide, self, cx))
                    .when(wide, |d| d.child(tab("mode-split", "Split", Mode::Split, false, true, self, cx))),
            )
            .child(sep())
            .child(t(cx, "ui.status_chars").replace("{count}", &crate::markdown::group_digits(chars)))
            .child(sep())
            .child(t(cx, "ui.status_words").replace("{count}", &crate::markdown::group_digits(words)))
            .child(sep())
            .child(read)
            .child(div().flex_1())
            .child(action("status-tag-add", t(cx, "ui.status_tag_add")).on_click(cx.listener(|this, _, window, cx| this.tag_add(window, cx))))
            .child(sep())
            .child(action("status-tag-edit", t(cx, "ui.status_tag_edit")).on_click(cx.listener(|this, _, window, cx| this.tag_edit(window, cx))))
    }

    fn render_auto_scroll_overlay(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let state = self.auto_scroll?;
        let p = pal(cx);
        Some(
            div()
                .id("auto-scroll-capture")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                    this.update_auto_scroll_cursor(event.position, event.pressed_button, window, cx);
                }))
                .on_mouse_up(
                    MouseButton::Middle,
                    cx.listener(|this, _, window, cx| {
                        if this.auto_scroll.as_ref().is_some_and(|s| s.dragged) {
                            this.stop_auto_scroll(window, cx);
                        }
                    }),
                )
                .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.stop_auto_scroll(window, cx);
                }))
                .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                    cx.stop_propagation();
                    this.handle_auto_scroll_wheel(event, window, cx);
                }))
                .child(
                    div()
                        .absolute()
                        .left(state.origin.x - px(14.))
                        .top(state.origin.y - px(14.))
                        .size(px(28.))
                        .rounded_full()
                        .bg(p.bg)
                        .border_1()
                        .border_color(p.border)
                        .shadow_md()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::icons::icon("autoscroll", 18., p.text)),
                ),
        )
    }
}

impl Drop for DocumentView {
    fn drop(&mut self) {
        if let Some(hwnd) = self.auto_scroll.and_then(|s| s.hwnd) {
            crate::platform::clear_auto_scroll_cursor_by_hwnd(hwnd);
        }
    }
}

/// タグ追加用の別ウィンドウモーダル
struct TagAddModal {
    input: Entity<InputState>,
    doc: WeakEntity<DocumentView>,
    _sub: Subscription,
}

impl TagAddModal {
    fn new(doc: WeakEntity<DocumentView>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "ui.tag_modal_placeholder")));
        let sub = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit(window, cx);
            }
        });
        Self { input, doc, _sub: sub }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tag = self.input.read(cx).value().to_string();
        if tag.trim().is_empty() {
            return;
        }
        let added = self
            .doc
            .upgrade()
            .map_or(false, |d| d.update(cx, |d, cx| d.add_tag(&tag, cx)));
        if added {
            window.remove_window();
        }
    }
}

impl Focusable for TagAddModal {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Render for TagAddModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        div()
            .id("tag-add-modal")
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .justify_between()
            .p(px(16.))
            .bg(p.bg)
            .text_color(p.text)
            .on_key_down(|event: &KeyDownEvent, window, _| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(ui::text_field(&self.input, 14., cx).px(px(10.)).py(px(6.)))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(ui::modal_btn("tag-modal-cancel", t(cx, "ui.unsaved_cancel"), false, cx).on_click(|_, window, _| {
                        window.remove_window();
                    }))
                    .child(ui::modal_btn("tag-modal-ok", t(cx, "ui.tag_add_action"), true, cx).on_click(cx.listener(|this, _, window, cx| {
                        this.submit(window, cx);
                    }))),
            )
            .children(ui::modal_backdrop(window, cx))
    }
}

/// HTMLエクスポート形式選択用の別ウィンドウモーダル
struct ExportHtmlModal {
    focus_handle: FocusHandle,
    styled: bool,
    doc_window: AnyWindowHandle,
    doc: WeakEntity<DocumentView>,
}

impl ExportHtmlModal {
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let styled = self.styled;
        let doc_window = self.doc_window;
        let doc = self.doc.clone();
        window.remove_window();
        cx.defer(move |cx| {
            doc_window
                .update(cx, |_, w, cx| {
                    if let Some(d) = doc.upgrade() {
                        d.update(cx, |d, cx| d.run_export_html(styled, w, cx));
                    }
                })
                .ok();
        });
    }
}

impl Focusable for ExportHtmlModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ExportHtmlModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let styled = self.styled;
        let radio = |id: &'static str, label: &'static str, value: bool, cx: &mut Context<Self>| {
            let checked = styled == value;
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .mb(px(6.))
                .text_size(px(14.))
                .text_color(p.text)
                .cursor_pointer()
                .child(
                    div()
                        .size(px(13.))
                        .rounded_full()
                        .border_1()
                        .border_color(if checked { p.link } else { p.text2 })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(checked, |d| d.child(div().size(px(7.)).rounded_full().bg(p.link))),
                )
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.styled = value;
                    cx.notify();
                }))
        };
        div()
            .id("export-html-modal")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .justify_between()
            .p(px(20.))
            .bg(p.bg)
            .text_color(p.text)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| match event.keystroke.key.as_str() {
                "escape" => window.remove_window(),
                "enter" => this.confirm(window, cx),
                _ => {}
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(14.)).mb(px(10.)).child("スタイル:"))
                    .child(radio("export-styled", "スタイル付き", true, cx))
                    .child(radio("export-structure", "構造のみ", false, cx)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(ui::modal_btn("export-cancel", "キャンセル", false, cx).on_click(|_, window, _| {
                        window.remove_window();
                    }))
                    .child(ui::modal_btn("export-ok", "エクスポート", true, cx).on_click(cx.listener(|this, _, window, cx| {
                        this.confirm(window, cx);
                    }))),
            )
            .children(ui::modal_backdrop(window, cx))
    }
}

/// 前回未保存だった変更の復元確認モーダルウィンドウ
struct UnsavedDiffModal {
    focus_handle: FocusHandle,
    hash: String,
    diff: UnsavedDiffResult,
    doc_window: AnyWindowHandle,
    doc: WeakEntity<DocumentView>,
    scroll: ScrollHandle,
}

fn open_unsaved_diff_modal(
    parent: AnyWindowHandle,
    hash: String,
    diff: UnsavedDiffResult,
    doc: WeakEntity<DocumentView>,
    cx: &mut App,
) {
    let title = t(cx, "ui.history_unsaved_diff_title");
    app::open_modal(parent, &title, size(px(620.), px(460.)), true, cx, move |_, cx| UnsavedDiffModal {
        focus_handle: cx.focus_handle(),
        hash,
        diff,
        doc_window: parent,
        doc,
        scroll: ScrollHandle::new(),
    });
}

impl Focusable for UnsavedDiffModal {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for UnsavedDiffModal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        div()
            .id("unsaved-diff-modal")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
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
                    .text_size(px(14.))
                    .line_height(relative(1.5))
                    .child(tf(cx, "ui.history_unsaved_diff_desc", "count", self.diff.unsaved_count)),
            )
            .child(
                div()
                    .relative()
                    .mt(px(12.))
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(4.))
                    .child(
                        div()
                            .id("unsaved-diff-view")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .child(ui::diff_lines(&self.diff.diff_lines, 5000, cx)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .child(Scrollbar::vertical(&self.scroll).id("unsaved-diff-scrollbar").viewport_from_layout()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(16.))
                    .child(
                        ui::modal_btn("unsaved-discard", t(cx, "ui.history_unsaved_discard"), false, cx).on_click(cx.listener(
                            |this, _, window, cx| {
                                let hash = this.hash.clone();
                                let library = AppState::get(cx).library.clone();
                                library.update(cx, |l, _| {
                                    l.delete_unsaved_entries(&hash).ok();
                                });
                                window.remove_window();
                            },
                        )),
                    )
                    .child(
                        ui::modal_btn("unsaved-temp", t(cx, "ui.history_unsaved_open_temp"), false, cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                let latest = this.diff.latest_content.clone();
                                let _ = app::open_document(None, None, Some(latest), None, cx);
                            },
                        )),
                    )
                    .child(
                        ui::modal_btn("unsaved-save", t(cx, "ui.history_unsaved_save"), true, cx).on_click(cx.listener(
                            |this, _, window, cx| {
                                let latest = this.diff.latest_content.clone();
                                let doc_window = this.doc_window;
                                let doc = this.doc.clone();
                                window.remove_window();
                                cx.defer(move |cx| {
                                    doc_window
                                        .update(cx, |_, w, cx| {
                                            if let Some(d) = doc.upgrade() {
                                                d.update(cx, |d, cx| {
                                                    d.replace_content(latest, w, cx);
                                                    d.sync_content(cx);
                                                    d.save(false, w, cx).detach();
                                                });
                                            }
                                        })
                                        .ok();
                                });
                            },
                        )),
                    ),
            )
            .children(ui::modal_backdrop(window, cx))
    }
}

impl Focusable for DocumentView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DocumentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        // 幅が狭くなったらSplitからEditに戻す
        if self.mode == Mode::Split && window.bounds().size.width < px(SPLIT_MIN_WIDTH) {
            self.mode = Mode::Edit;
        }

        let has_modal = app::modal_for(window.window_handle().window_id(), cx).is_some();
        if !has_modal && window.focused(cx).is_none() {
            self.restore_focus(window, cx);
        }

        if self.mode == Mode::Split {
            let split_y = f32::from(self.split_scroll.offset().y);
            let editor_y = self.editor.read(cx).scroll_y_f64();
            if (split_y - self.last_split_scroll_y).abs() >= 0.5 {
                self.sync_from_split_preview(cx);
            } else if (editor_y - self.last_editor_scroll_y).abs() >= 0.5 {
                self.sync_from_editor(cx);
            }
        }

        let body = match self.mode {
            Mode::View => div()
                .id("view-pane")
                .relative()
                .size_full()
                .when(cfg!(target_os = "windows"), |d| {
                    d.on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.start_auto_scroll(AutoScrollTarget::View, event.position, window, cx);
                        }),
                    )
                })
                .child(
                    div()
                        .id("scroll-area")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.view_scroll)
                        .child(self.render_preview(0, &self.view_scroll, cx)),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .child(Scrollbar::vertical(&self.view_scroll).id("view-scrollbar").viewport_from_layout()),
                )
                .into_any_element(),
            Mode::Edit => div()
                .id("edit-pane")
                .size_full()
                .when(cfg!(target_os = "windows"), |d| {
                    d.on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(|this, event: &MouseDownEvent, window, cx| {
                            this.start_auto_scroll(AutoScrollTarget::Editor, event.position, window, cx);
                        }),
                    )
                })
                .child(
                    div()
                        .w_full()
                        .h_full()
                        .max_w(px(900.))
                        .mx_auto()
                        .px(px(32.))
                        .py(px(24.))
                        .child(self.render_editor()),
                )
                .into_any_element(),
            Mode::Split => div()
                .flex()
                .size_full()
                .child(
                    div()
                        .id("split-editor-pane")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .border_r_1()
                        .border_color(p.border)
                        .when(cfg!(target_os = "windows"), |d| {
                            d.on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                    this.start_auto_scroll(AutoScrollTarget::Editor, event.position, window, cx);
                                }),
                            )
                        })
                        .child(self.render_editor()),
                )
                .child(
                    div()
                        .id("split-preview-pane")
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .when(cfg!(target_os = "windows"), |d| {
                            d.on_mouse_down(
                                MouseButton::Middle,
                                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                    this.start_auto_scroll(AutoScrollTarget::SplitPreview, event.position, window, cx);
                                }),
                            )
                        })
                        .child(
                            div()
                                .id("split-preview")
                                .size_full()
                                .overflow_y_scroll()
                                .track_scroll(&self.split_scroll)
                                .on_scroll(cx.listener(|this, _, _, cx| {
                                    this.sync_from_split_preview(cx);
                                }))
                                .child(self.render_preview(1, &self.split_scroll, cx)),
                        )
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .child(Scrollbar::vertical(&self.split_scroll).id("split-scrollbar").viewport_from_layout()),
                        ),
                )
                .into_any_element(),
        };

        let root = div()
            .id("document")
            .key_context("Document")
            .track_focus(&self.focus_handle)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(p.bg)
            .text_color(p.text)
            .when(!has_modal, |d| {
                d.on_action(cx.listener(|this, _: &Save, window, cx| {
                    this.save(false, window, cx).detach();
                }))
                .on_action(cx.listener(|this, _: &SaveAs, window, cx| {
                    this.save(true, window, cx).detach();
                }))
                .on_action(cx.listener(|this, _: &Reload, window, cx| this.reload(window, cx)))
                .on_action(cx.listener(|this, _: &ExportPdf, window, cx| this.export_pdf(false, window, cx)))
                .on_action(cx.listener(|this, _: &ExportHtml, window, cx| {
                    this.open_export_html_modal(window, cx);
                }))
                .on_action(cx.listener(|this, _: &Print, window, cx| this.export_pdf(true, window, cx)))
                .on_action(cx.listener(|this, _: &CopyMarkdown, _, cx| this.copy(0, cx)))
                .on_action(cx.listener(|this, _: &CopyHtml, _, cx| this.copy(1, cx)))
                .on_action(cx.listener(|this, _: &CopyPlainText, _, cx| this.copy(2, cx)))
                .on_action(cx.listener(|this, _: &Find, window, cx| {
                    if this.find_open {
                        this.hide_find(window, cx)
                    } else {
                        this.show_find(false, window, cx)
                    }
                }))
                .on_action(cx.listener(|this, _: &FindReplace, window, cx| {
                    if this.find_open && this.replace_open {
                        this.hide_find(window, cx)
                    } else {
                        this.show_find(true, window, cx)
                    }
                }))
                .on_action(cx.listener(|this, _: &FindNext, window, cx| {
                    this.show_find(false, window, cx);
                    this.find_step(1, cx);
                }))
                .on_action(cx.listener(|this, _: &FindPrev, window, cx| {
                    this.show_find(false, window, cx);
                    this.find_step(-1, cx);
                }))
                .on_action(cx.listener(|this, _: &CloseFind, window, cx| {
                    this.title_bar.update(cx, |bar, cx| bar.close_all(cx));
                    if this.auto_scroll.is_some() {
                        this.stop_auto_scroll(window, cx);
                    } else if !this.suggestions.is_empty() {
                        this.hide_suggestions(cx);
                    } else if this.find_open {
                        this.hide_find(window, cx);
                    }
                }))
                .on_action(cx.listener(|this, _: &TagAdd, window, cx| this.tag_add(window, cx)))
                .on_action(cx.listener(|this, _: &TagEdit, window, cx| this.tag_edit(window, cx)))
                .on_action(cx.listener(|this, _: &FontIncrease, _, cx| this.change_font(10, cx)))
                .on_action(cx.listener(|this, _: &FontDecrease, _, cx| this.change_font(-10, cx)))
                .on_action(cx.listener(|this, _: &ModeView, window, cx| this.set_mode(Mode::View, window, cx)))
                .on_action(cx.listener(|this, _: &ModeEdit, window, cx| this.set_mode(Mode::Edit, window, cx)))
                .on_action(cx.listener(|this, _: &ModeSplit, window, cx| this.set_mode(Mode::Split, window, cx)))
                .on_action(cx.listener(|this, _: &DocUndo, window, cx| this.undo(window, cx)))
                .on_action(cx.listener(|this, _: &DocRedo, window, cx| this.redo(window, cx)))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" && this.auto_scroll.is_some() {
                        this.stop_auto_scroll(window, cx);
                        return;
                    }
                    // タグ入力中の上下キーで候補を選ぶ
                    if this.suggestions.is_empty() {
                        return;
                    }
                    match event.keystroke.key.as_str() {
                        "down" => this.move_suggestion(1, cx),
                        "up" => this.move_suggestion(-1, cx),
                        _ => {}
                    }
                }))
                .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.drop_files(paths, window, cx)))
            });

        let root = root.when(cfg!(target_os = "windows"), |d| d.child(self.title_bar.clone()));

        root.child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .when(self.find_open, |d| d.child(self.render_find_bar(cx)))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(div().flex_1().h_full().min_w_0().child(body))
                        .when(self.tag_sidebar, |d| d.child(self.render_tag_sidebar(cx))),
                )
                .child(self.render_status_bar(window, cx)),
        )
        .children(self.render_auto_scroll_overlay(cx))
        .children(ui::modal_backdrop(window, cx))
    }
}
