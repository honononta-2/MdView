use std::ops::Range;
use std::time::Duration;

use gpui::base::text::{RangeHighlight, TextViewState};
use gpui::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui::prelude::FluentBuilder as _;
use gpui::*;

use crate::actions::*;
use crate::app::{self, t, tf, AppState};
use crate::preview;
use crate::store::history::{self, UnsavedDiffResult};
use crate::theme::{gray, pal, white};
use crate::titlebar::TitleBar;
use crate::ui::{self, HistorySettingsPanel};

/// Splitタブを出すウィンドウ幅
const SPLIT_MIN_WIDTH: f32 = 1800.;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    View,
    Edit,
    Split,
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
    tag_modal: bool,
    tags: Vec<String>,
    tag_input: Entity<InputState>,
    tag_modal_input: Entity<InputState>,
    all_tags: Vec<String>,
    suggestions: Vec<String>,
    suggestion_index: Option<usize>,

    /// HTMLエクスポートの形式選択。値はスタイル付きかどうか
    export_dialog: Option<bool>,
    unsaved_diff: Option<(String, UnsavedDiffResult)>,
    history_settings: Entity<HistorySettingsPanel>,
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
        let tag_modal_input = cx.new(|cx| InputState::new(window, cx).placeholder(t(cx, "ui.tag_modal_placeholder")));

        let mut subscriptions = vec![
            cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::Change = event {
                    this.on_editor_changed(window, cx);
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
            cx.subscribe_in(&tag_modal_input, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.add_tag_from_modal(window, cx);
                }
            }),
        ];

        subscriptions.push(cx.observe_window_appearance(window, |_, window, cx| {
            if AppState::get(cx).settings.theme == crate::settings::ThemePref::Auto {
                app::apply_theme(Some(window), cx);
            }
        }));

        // 未保存のまま閉じようとしたら確認する
        let this_entity = cx.entity().downgrade();
        let label_for_close = label.clone();
        window.on_window_should_close(cx, move |window, cx| {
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
            let save = t(cx, "ui.unsaved_save");
            let dont = t(cx, "ui.unsaved_dont_save");
            let cancel = t(cx, "ui.unsaved_cancel");
            let answers = [save.as_ref(), dont.as_ref(), cancel.as_ref()];
            let rx = window.prompt(PromptLevel::Warning, &t(cx, "ui.unsaved_confirm"), None, &answers, cx);
            let this = this_entity.clone();
            window
                .spawn(cx, async move |cx| match rx.await {
                    Ok(0) => {
                        let saved = this.update_in(cx, |this, window, cx| this.save(false, window, cx));
                        if let Ok(task) = saved {
                            if task.await {
                                cx.update(|window, _| window.remove_window()).ok();
                            }
                        }
                    }
                    Ok(1) => {
                        cx.update(|window, _| window.remove_window()).ok();
                    }
                    _ => {}
                })
                .detach();
            false
        });

        let tags = saved_path
            .as_ref()
            .map(|p| AppState::get(cx).tags.get_tags(p))
            .unwrap_or_default();

        // 前回保存されなかった変更があれば復元を確認する
        let unsaved_diff = saved_path.as_ref().and_then(|p| {
            let hash = history::path_hash(p);
            history::get_unsaved_diff(&hash).map(|d| (hash, d))
        });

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
            tag_modal: false,
            tags,
            tag_input,
            tag_modal_input,
            all_tags: Vec::new(),
            suggestions: Vec::new(),
            suggestion_index: None,
            export_dialog: None,
            unsaved_diff,
            history_settings: cx.new(|cx| HistorySettingsPanel::new(window, cx)),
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
        AppState::get_mut(cx)
            .history
            .record_change(&self.label, &content, path.as_deref(), saved);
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

    // --- モード切替 ---

    fn set_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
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
                let _ = window.prompt(PromptLevel::Critical, &e, None, &["OK"], cx);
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
        let state = AppState::get_mut(cx);
        state.recent.add(path, &title);
        state.history.record_change(&label, &content, Some(path), true);
        self.tags = AppState::get(cx).tags.get_tags(path);
        let _ = window;
        app::refresh_home(cx);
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

    fn run_export_html(&mut self, styled: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.export_dialog = None;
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
                    let _ = window.prompt(PromptLevel::Critical, &e, None, &["OK"], cx);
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
            let _ = window.prompt(PromptLevel::Info, &t(cx, key), None, &["OK"], cx);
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
        self.tag_modal = true;
        self.tag_modal_input.update(cx, |i, cx| {
            i.set_value("", window, cx);
            i.focus(window, cx);
        });
        cx.notify();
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
        self.tags = AppState::get(cx).tags.get_tags(&path);
        cx.notify();
    }

    fn add_tag(&mut self, tag: &str, cx: &mut Context<Self>) -> bool {
        let Some(path) = self.saved_path(cx) else { return false };
        let tag = tag.trim();
        if tag.is_empty() {
            return false;
        }
        let state = AppState::get_mut(cx);
        state.tags.add_tag(&path, tag);
        self.tags = state.tags.get_tags(&path);
        self.all_tags.clear();
        app::refresh_home(cx);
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

    fn add_tag_from_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tag = self.tag_modal_input.read(cx).value().to_string();
        if self.add_tag(&tag, cx) {
            self.tag_modal = false;
            self.focus_handle.focus(window, cx);
        }
        cx.notify();
    }

    fn remove_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        let Some(path) = self.saved_path(cx) else { return };
        let state = AppState::get_mut(cx);
        state.tags.remove_tag(&path, tag);
        self.tags = state.tags.get_tags(&path);
        self.all_tags.clear();
        app::refresh_home(cx);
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
            self.all_tags = AppState::get(cx).tags.get_all_unique_tags();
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

    pub fn show_history_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.history_settings.update(cx, |p, cx| p.show(window, cx));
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

    // --- 未保存差分の復元 ---

    fn resolve_unsaved(&mut self, choice: u8, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            0 => {
                if let Some((hash, _)) = self.unsaved_diff.take() {
                    AppState::get_mut(cx).history.delete_unsaved_entries(&hash).ok();
                }
            }
            1 => {
                // 一時ファイルで開いてもモーダルは閉じない
                if let Some((_, diff)) = self.unsaved_diff.as_ref() {
                    let latest = diff.latest_content.clone();
                    let _ = app::open_document(None, None, Some(latest), None, cx);
                }
            }
            _ => {
                if let Some((_, diff)) = self.unsaved_diff.take() {
                    self.replace_content(diff.latest_content.clone(), window, cx);
                    self.sync_content(cx);
                    self.save(false, window, cx).detach();
                }
            }
        }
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

    fn render_tag_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        // 旧版と同じく、暗幕の右下に入力欄を出す
        div()
            .id("tag-add-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_end()
            .justify_end()
            .p(px(16.))
            .occlude()
            .bg(p.overlay())
            .child(
                div()
                    .w(px(360.))
                    .p(px(4.))
                    .bg(p.bg)
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(8.))
                    .shadow_lg()
                    .child(
                        div()
                            .px(px(14.))
                            .py(px(10.))
                            .text_size(px(15.))
                            .text_color(p.text)
                            .child(Input::new(&self.tag_modal_input).appearance(false)),
                    ),
            )
    }

    fn render_export_dialog(&self, styled: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let p = pal(cx);
        let radio = |id: &'static str, label: &'static str, value: bool, cx: &mut Context<Self>| {
            let checked = styled == value;
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(6.))
                .mb(px(4.))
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
                    this.export_dialog = Some(value);
                    cx.notify();
                }))
        };
        ui::overlay(cx).child(
            ui::modal_box(300., cx)
                .p(px(20.))
                .child(div().text_size(px(14.)).font_weight(FontWeight::BOLD).mb(px(12.)).child("HTMLエクスポート"))
                .child(div().text_size(px(14.)).mb(px(8.)).child("スタイル:"))
                .child(
                    div()
                        .mb(px(16.))
                        .child(radio("export-styled", "スタイル付き", true, cx))
                        .child(radio("export-structure", "構造のみ", false, cx)),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .mt(px(16.))
                        .child(ui::modal_btn("export-cancel", "キャンセル", false, cx).on_click(cx.listener(|this, _, _, cx| {
                            this.export_dialog = None;
                            cx.notify();
                        })))
                        .child(ui::modal_btn("export-ok", "エクスポート", true, cx).on_click(cx.listener(move |this, _, window, cx| {
                            this.run_export_html(styled, window, cx);
                        }))),
                ),
        )
    }

    fn render_unsaved_modal(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (_, diff) = self.unsaved_diff.as_ref()?;
        let p = pal(cx);
        let content = ui::modal_box(600., cx)
            .p(px(20.))
            .max_h(relative(0.8))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).mb(px(16.)).child(t(cx, "ui.history_unsaved_diff_title")))
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(relative(1.5))
                    .child(tf(cx, "ui.history_unsaved_diff_desc", "count", diff.unsaved_count)),
            )
            .child(
                div()
                    .id("unsaved-diff-view")
                    .mt(px(12.))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .border_1()
                    .border_color(p.border)
                    .rounded(px(4.))
                    .child(ui::diff_lines(&diff.diff_lines, 5000, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .justify_end()
                    .gap(px(8.))
                    .mt(px(16.))
                    .child(ui::modal_btn("unsaved-discard", t(cx, "ui.history_unsaved_discard"), false, cx).on_click(cx.listener(|this, _, window, cx| this.resolve_unsaved(0, window, cx))))
                    .child(ui::modal_btn("unsaved-temp", t(cx, "ui.history_unsaved_open_temp"), false, cx).on_click(cx.listener(|this, _, window, cx| this.resolve_unsaved(1, window, cx))))
                    .child(ui::modal_btn("unsaved-save", t(cx, "ui.history_unsaved_save"), true, cx).on_click(cx.listener(|this, _, window, cx| this.resolve_unsaved(2, window, cx)))),
            );
        Some(ui::overlay(cx).child(content))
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

        let body = match self.mode {
            Mode::View => div()
                .id("scroll-area")
                .size_full()
                .overflow_y_scroll()
                .track_scroll(&self.view_scroll)
                .child(self.render_preview(0, &self.view_scroll, cx))
                .into_any_element(),
            Mode::Edit => div()
                .size_full()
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
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .border_r_1()
                        .border_color(p.border)
                        .child(self.render_editor()),
                )
                .child(
                    div()
                        .id("split-preview")
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.split_scroll)
                        .child(self.render_preview(1, &self.split_scroll, cx)),
                )
                .into_any_element(),
        };

        let root = div()
            .id("document")
            .key_context("Document")
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .size_full()
            .bg(p.bg)
            .text_color(p.text)
            .on_action(cx.listener(|this, _: &Save, window, cx| {
                this.save(false, window, cx).detach();
            }))
            .on_action(cx.listener(|this, _: &SaveAs, window, cx| {
                this.save(true, window, cx).detach();
            }))
            .on_action(cx.listener(|this, _: &Reload, window, cx| this.reload(window, cx)))
            .on_action(cx.listener(|this, _: &ExportPdf, window, cx| this.export_pdf(false, window, cx)))
            .on_action(cx.listener(|this, _: &ExportHtml, _, cx| {
                this.export_dialog = Some(true);
                cx.notify();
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
                if this.tag_modal {
                    this.tag_modal = false;
                    this.focus_handle.focus(window, cx);
                    cx.notify();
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
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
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
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.drop_files(paths, window, cx)));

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
                .child(self.render_status_bar(window, cx))
                .when(self.tag_modal, |d| d.child(self.render_tag_modal(cx)))
                .when_some(self.export_dialog, |d, styled| d.child(self.render_export_dialog(styled, cx)))
                .children(self.render_unsaved_modal(cx))
                .child(self.history_settings.clone()),
        )
    }
}
