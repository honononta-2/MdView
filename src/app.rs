use std::collections::HashMap;
use std::time::Duration;

use futures::StreamExt as _;
use gpui::component::Root;
use gpui::*;

use crate::document::DocumentView;
use crate::home::HomeView;
use crate::ipc;
use crate::settings::Settings;
use crate::state::{Bridge, UiEvent, WindowState};
use crate::store::history::HistoryStore;
use crate::store::i18n::I18n;
use crate::store::recent::RecentStore;
use crate::store::tags::TagStore;
use crate::watcher::FileWatcher;
use crate::LaunchRequest;

/// 開いているドキュメントウィンドウ
pub struct DocEntry {
    pub label: String,
    pub instance_id: String,
    pub window: WindowHandle<Root>,
    pub view: Entity<DocumentView>,
}

/// 親ウィンドウと子モーダルウィンドウの対応
pub struct ModalLink {
    pub parent: AnyWindowHandle,
    pub modal: AnyWindowHandle,
}

/// アプリ全体の状態
pub struct AppState {
    pub bridge: Bridge,
    pub tags: TagStore,
    pub recent: RecentStore,
    pub history: HistoryStore,
    pub i18n: I18n,
    pub settings: Settings,
    pub home: Option<(WindowHandle<Root>, Entity<HomeView>)>,
    pub docs: Vec<DocEntry>,
    pub modals: Vec<ModalLink>,
    pub watchers: HashMap<String, FileWatcher>,
    /// 常に最前面にしているウィンドウ
    pub always_on_top: std::collections::HashSet<WindowId>,
}

impl Global for AppState {}

impl AppState {
    pub fn get(cx: &App) -> &AppState {
        cx.global::<AppState>()
    }

    pub fn get_mut(cx: &mut App) -> &mut AppState {
        cx.global_mut::<AppState>()
    }
}

/// 翻訳文字列を取得する
pub fn t(cx: &App, key: &str) -> SharedString {
    AppState::get(cx).i18n.t(key).into()
}

/// {count}などの差し込みを含む翻訳文字列を取得する
pub fn tf(cx: &App, key: &str, name: &str, value: impl ToString) -> SharedString {
    AppState::get(cx)
        .i18n
        .t(key)
        .replace(&format!("{{{}}}", name), &value.to_string())
        .into()
}

pub fn run(launch: LaunchRequest) {
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<UiEvent>();
    let (url_tx, mut url_rx) = futures::channel::mpsc::unbounded::<Vec<String>>();

    crate::platform::set_app_user_model_id();
    let app = gpui::application()
        .with_assets(crate::icons::AppAssets)
        .with_quit_mode(QuitMode::LastWindowClosed);

    // macOSではFinderから開いたファイルが起動後のイベントとして届く
    app.on_open_urls(move |urls| {
        url_tx.unbounded_send(urls).ok();
    });
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_home(cx);
        }
    });

    app.run(move |cx| {
        gpui::init(cx);
        crate::platform::set_dock_icon();

        let bridge = Bridge::new(tx);
        ipc::start_primary_listener(bridge.clone());

        cx.set_global(AppState {
            bridge,
            tags: TagStore::load(),
            recent: RecentStore::load(),
            history: HistoryStore::load(),
            i18n: I18n::new(),
            settings: Settings::load(),
            home: None,
            docs: Vec::new(),
            modals: Vec::new(),
            watchers: HashMap::new(),
            always_on_top: Default::default(),
        });

        // 古い履歴の掃除
        AppState::get_mut(cx).history.cleanup_old_entries();

        apply_theme(None, cx);
        crate::menus::init(cx);

        cx.on_window_closed(|cx, window_id| on_window_closed(cx, window_id))
            .detach();

        // バックグラウンドスレッドからの要求をUIスレッドで処理する
        cx.spawn(async move |cx| {
            while let Some(event) = rx.next().await {
                cx.update(|cx| handle_ui_event(event, cx));
            }
        })
        .detach();

        cx.spawn(async move |cx| {
            while let Some(urls) = url_rx.next().await {
                cx.update(|cx| {
                    for url in urls {
                        if let Some(path) = file_url_to_path(&url) {
                            if let Err(e) = open_document(None, Some(path), None, None, cx) {
                                eprintln!("mdview: {}", e);
                            }
                        }
                    }
                });
            }
        })
        .detach();

        if launch.file.is_some() || launch.body.is_some() {
            if let Err(e) = open_document(launch.id, launch.file, launch.body, launch.title, cx) {
                eprintln!("mdview: {}", e);
                open_home(cx);
            }
        } else {
            // Finderからのファイルが届くのを待ってから、何も開かれなければホームを出す
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(400))
                    .await;
                cx.update(|cx| {
                    let state = AppState::get(cx);
                    if state.docs.is_empty() && state.home.is_none() {
                        open_home(cx);
                    }
                });
            })
            .detach();
        }
    });
}

/// file://形式のURLをパスに変換する
fn file_url_to_path(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let mut bytes = Vec::new();
    let raw = rest.as_bytes();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let Ok(b) = u8::from_str_radix(&rest[i + 1..i + 3], 16) {
                bytes.push(b);
                i += 3;
                continue;
            }
        }
        bytes.push(raw[i]);
        i += 1;
    }
    let path = String::from_utf8(bytes).ok()?;
    #[cfg(windows)]
    let path = path.trim_start_matches('/').to_string();
    Some(path)
}

fn handle_ui_event(event: UiEvent, cx: &mut App) {
    match event {
        UiEvent::ContentUpdated { label, body, title } => {
            let target = AppState::get(cx)
                .docs
                .iter()
                .find(|d| d.label == label)
                .map(|d| (d.window, d.view.clone()));
            if let Some((window, view)) = target {
                window
                    .update(cx, |_, window, cx| {
                        view.update(cx, |view, cx| view.apply_external_update(body, title, window, cx));
                    })
                    .ok();
            }
        }
        UiEvent::CreateWindow { id, file, body, title, reply } => {
            let result = open_document(id, file, body, title, cx);
            reply.send(result).ok();
        }
    }
}

/// 既定のウィンドウ設定
fn window_options(title: &str, cx: &App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(900.), px(700.)), cx);
    #[cfg(target_os = "windows")]
    let base = gpui::component::TitleBar::window_options();
    #[cfg(not(target_os = "windows"))]
    let base = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_string().into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let _ = title;
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(400.), px(300.))),
        app_id: Some("com.mdview.app".into()),
        ..base
    }
}

/// ドキュメントウィンドウを開き、インスタンスIDを返す
pub fn open_document(
    id: Option<String>,
    file: Option<String>,
    body: Option<String>,
    title: Option<String>,
    cx: &mut App,
) -> Result<String, String> {
    // 同じファイルが開いていればそのウィンドウを前面に出す
    let abs_file = file.as_ref().map(|f| {
        let abs = dunce::canonicalize(f).unwrap_or_else(|_| std::path::PathBuf::from(f));
        crate::normalize_path(&abs.to_string_lossy())
    });
    if let Some(ref abs) = abs_file {
        let existing = {
            let state = AppState::get(cx);
            let states = state.bridge.states.lock().unwrap();
            state
                .docs
                .iter()
                .find(|d| states.get(&d.label).and_then(|s| s.saved_path.as_deref()) == Some(abs.as_str()))
                .map(|d| (d.window, d.instance_id.clone()))
        };
        if let Some((window, existing_id)) = existing {
            window
                .update(cx, |_, window, _| {
                    window.activate_window();
                    crate::platform::force_foreground(window);
                })
                .ok();
            return Ok(existing_id);
        }
        crate::commands::validate_path(abs)?;
    }

    let (content, doc_title) = if let Some(ref abs) = abs_file {
        let content = crate::commands::read_document(abs).map_err(|e| format!("Failed to read file: {}", e))?;
        let stem = std::path::Path::new(abs)
            .file_stem()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled".to_string());
        (content, stem)
    } else {
        (
            body.clone().unwrap_or_default(),
            title.clone().unwrap_or_else(|| "Untitled".to_string()),
        )
    };

    let label = format!("doc-{:04x}", crate::rand_u16());
    let instance_id = id.unwrap_or_else(|| {
        if let Some(ref f) = abs_file {
            crate::file_to_id(f)
        } else if body.is_some() {
            format!("body-{:04x}", crate::rand_u16())
        } else {
            format!("gui-{:04x}", crate::rand_u16())
        }
    });

    {
        let state = AppState::get(cx);
        let mut ws = WindowState::new(doc_title.clone(), content.clone());
        if let Some(ref fp) = abs_file {
            ws.saved_path = Some(fp.clone());
            ws.path_disclosure = true;
        }
        state.bridge.states.lock().unwrap().insert(label.clone(), ws);
    }

    // 履歴追跡と最近使ったファイルはウィンドウより先に用意する
    {
        let state = AppState::get_mut(cx);
        state.history.start_tracking(&label, &content, abs_file.as_deref());
        if let Some(ref fp) = abs_file {
            state.recent.add(fp, &doc_title);
        }
    }

    let options = window_options(&format!("{} — MdView", doc_title), cx);
    let label_for_view = label.clone();
    let mut view_slot: Option<Entity<DocumentView>> = None;
    let window = cx
        .open_window(options, |window, cx| {
            let view = cx.new(|cx| {
                DocumentView::new(label_for_view.clone(), doc_title.clone(), content.clone(), abs_file.clone(), window, cx)
            });
            view_slot = Some(view.clone());
            cx.new(|cx| Root::new(view, window, cx))
        })
        .map_err(|e| e.to_string())?;
    let view = view_slot.ok_or_else(|| "failed to create view".to_string())?;
    window
        .update(cx, |_, window, _| {
            window.activate_window();
            crate::platform::force_foreground(window);
        })
        .ok();

    let bridge = AppState::get(cx).bridge.clone();
    ipc::start_listener(instance_id.clone(), label.clone(), bridge.clone());
    if let Some(ref fp) = abs_file {
        let mut fw = FileWatcher::new();
        fw.watch(bridge.clone(), label.clone(), fp.clone());
        AppState::get_mut(cx).watchers.insert(label.clone(), fw);
    }

    AppState::get_mut(cx).docs.push(DocEntry {
        label,
        instance_id: instance_id.clone(),
        window,
        view,
    });

    refresh_home(cx);
    Ok(instance_id)
}

/// ホームウィンドウを表示する
pub fn open_home(cx: &mut App) {
    if let Some((window, _)) = AppState::get(cx).home.as_ref().map(|(w, v)| (*w, v.clone())) {
        window.update(cx, |_, window, _| window.activate_window()).ok();
        return;
    }
    let options = WindowOptions {
        is_resizable: false,
        ..window_options("MdView", cx)
    };
    let mut view_slot = None;
    let window = cx.open_window(options, |window, cx| {
        let view = cx.new(|cx| HomeView::new(window, cx));
        view_slot = Some(view.clone());
        cx.new(|cx| Root::new(view, window, cx))
    });
    if let (Ok(window), Some(view)) = (window, view_slot) {
        window.update(cx, |_, window, _| window.activate_window()).ok();
        AppState::get_mut(cx).home = Some((window, view));
    }
}

/// ホームウィンドウを閉じる
pub fn close_home(cx: &mut App) {
    if let Some((window, _)) = AppState::get_mut(cx).home.take() {
        window.update(cx, |_, window, _| window.remove_window()).ok();
    }
}

/// ホームの一覧を最新にする
pub fn refresh_home(cx: &mut App) {
    if let Some((_, view)) = AppState::get(cx).home.clone() {
        view.update(cx, |view, cx| view.reload(cx));
    }
}

/// 指定した親ウィンドウの上に開いているモーダルウィンドウを返す
pub fn modal_for(parent_id: WindowId, cx: &App) -> Option<AnyWindowHandle> {
    AppState::get(cx)
        .modals
        .iter()
        .find(|m| m.parent.window_id() == parent_id)
        .map(|m| m.modal)
}

/// モーダルの親にする前面ウィンドウを返す
pub fn active_parent_window(cx: &App) -> Option<AnyWindowHandle> {
    let state = AppState::get(cx);
    if let Some(active) = cx.active_window() {
        let mut cur = active;
        // 既にモーダルが前面にあれば一番下の親まで辿らず直近のウィンドウを返す
        while let Some(child) = state.modals.iter().find(|m| m.parent.window_id() == cur.window_id()) {
            cur = child.modal;
        }
        return Some(cur);
    }
    if let Some(doc) = state.docs.last() {
        return Some(doc.window.into());
    }
    state.home.as_ref().map(|(w, _)| (*w).into())
}

/// 親ウィンドウを暗転・ロックして別ウィンドウのモーダルを開く
pub fn open_modal<V: Render + Focusable>(
    parent: AnyWindowHandle,
    title: &str,
    modal_size: Size<Pixels>,
    resizable: bool,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V + 'static,
) {
    let title = title.to_string();
    cx.defer(move |cx| {
        if let Some(existing) = modal_for(parent.window_id(), cx) {
            existing
                .update(cx, |_, w, _| {
                    w.activate_window();
                    crate::platform::force_foreground(w);
                })
                .ok();
            return;
        }

        let Ok((parent_bounds, display_id, parent_ptr)) = parent.update(cx, |_, w, cx| {
            w.activate_window();
            crate::platform::force_foreground(w);
            (
                w.bounds(),
                w.display(cx).map(|d| d.id()),
                crate::platform::ns_window_ptr(w),
            )
        }) else {
            return;
        };

        let mut bounds = Bounds::centered_at(parent_bounds.center(), modal_size);
        if let Some(disp) = display_id.and_then(|id| cx.find_display(id)).or_else(|| cx.primary_display()) {
            let vb = disp.visible_bounds();
            bounds.origin.x = bounds.origin.x.max(vb.left()).min((vb.right() - bounds.size.width).max(vb.left()));
            bounds.origin.y = bounds.origin.y.max(vb.top()).min((vb.bottom() - bounds.size.height).max(vb.top()));
        }

        #[cfg(target_os = "windows")]
        let kind = WindowKind::Dialog;
        #[cfg(not(target_os = "windows"))]
        let kind = WindowKind::Floating;

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                appears_transparent: false,
                ..Default::default()
            }),
            kind,
            is_resizable: resizable,
            is_minimizable: false,
            focus: true,
            show: true,
            window_min_size: resizable.then(|| size(px(360.), px(240.))),
            app_id: Some("com.mdview.app".into()),
            ..Default::default()
        };

        let Ok(modal) = cx.open_window(options, |window, cx| {
            crate::platform::attach_child_window(parent_ptr, window);
            let view = cx.new(|cx| build(window, cx));
            let fh = view.focus_handle(cx);
            window.focus(&fh, cx);
            cx.new(|cx| Root::new(view, window, cx))
        }) else {
            return;
        };

        AppState::get_mut(cx).modals.push(ModalLink {
            parent,
            modal: modal.into(),
        });
        modal
            .update(cx, |_, w, _| {
                w.activate_window();
                crate::platform::force_foreground(w);
            })
            .ok();
        cx.refresh_windows();
    });
}

fn on_window_closed(cx: &mut App, window_id: WindowId) {
    // 親ウィンドウが閉じた場合は紐付くモーダルも閉じる
    let orphan_modals: Vec<AnyWindowHandle> = {
        let modals = &mut AppState::get_mut(cx).modals;
        let mut orphans = Vec::new();
        let mut i = 0;
        while i < modals.len() {
            if modals[i].parent.window_id() == window_id {
                orphans.push(modals.remove(i).modal);
            } else {
                i += 1;
            }
        }
        orphans
    };
    for m in orphan_modals {
        m.update(cx, |_, w, _| w.remove_window()).ok();
    }

    // モーダルウィンドウが閉じた場合は親ウィンドウのロック・暗幕を解除してフォーカスを戻す
    let closed_parents: Vec<AnyWindowHandle> = {
        let modals = &mut AppState::get_mut(cx).modals;
        let mut parents = Vec::new();
        let mut i = 0;
        while i < modals.len() {
            if modals[i].modal.window_id() == window_id {
                parents.push(modals.remove(i).parent);
            } else {
                i += 1;
            }
        }
        parents
    };
    if !closed_parents.is_empty() {
        for parent in closed_parents {
            let doc_view = AppState::get(cx)
                .docs
                .iter()
                .find(|d| d.window.window_id() == parent.window_id())
                .map(|d| d.view.clone());
            parent
                .update(cx, |_, w, cx| {
                    w.activate_window();
                    crate::platform::force_foreground(w);
                    if let Some(view) = doc_view {
                        view.update(cx, |v, cx| v.restore_focus(w, cx));
                    }
                })
                .ok();
        }
        cx.refresh_windows();
        return;
    }

    let state = AppState::get_mut(cx);
    state.always_on_top.remove(&window_id);
    if state.home.as_ref().map(|(w, _)| w.window_id()) == Some(window_id) {
        state.home = None;
        return;
    }
    let Some(pos) = state.docs.iter().position(|d| d.window.window_id() == window_id) else {
        return;
    };
    let entry = state.docs.remove(pos);
    state.bridge.states.lock().unwrap().remove(&entry.label);
    let path = ipc::instance_file(&entry.instance_id);
    std::fs::remove_file(&path).ok();
    state.watchers.remove(&entry.label);
    state.history.stop_tracking(&entry.label);
}

/// 終了時にソケット類を片付ける
pub fn cleanup_instance_files(cx: &App) {
    for doc in &AppState::get(cx).docs {
        let path = ipc::instance_file(&doc.instance_id);
        std::fs::remove_file(&path).ok();
    }
    let primary = ipc::instance_file("mdview-primary");
    std::fs::remove_file(&primary).ok();
}

/// 設定に合わせてテーマを適用する
pub fn apply_theme(window: Option<&mut Window>, cx: &mut App) {
    crate::theme::apply_theme(window, cx);
}

/// 全ウィンドウを再描画する
pub fn refresh_all(cx: &mut App) {
    cx.refresh_windows();
}

/// ファイル選択ダイアログを開いてドキュメントを開く
///
/// ホームから呼ぶときは、開けたあとにホームを閉じる
pub fn prompt_open_file(from_home: bool, cx: &mut App) {
    cx.spawn(async move |cx| {
        // OSのモーダルはアプリの状態を借用していないここで動かす
        cx.background_executor().timer(Duration::from_millis(1)).await;
        let Some(path) = crate::platform::pick_open_file(&["md", "markdown", "txt"]) else {
            return;
        };
        cx.update(|cx| {
            match open_document(None, Some(path.to_string_lossy().to_string()), None, None, cx) {
                Ok(_) => {
                    if from_home {
                        close_home(cx);
                    }
                }
                Err(e) => eprintln!("mdview: {}", e),
            }
        });
    })
    .detach();
}

/// 空のドキュメントを開く
pub fn new_document(from_home: bool, cx: &mut App) {
    match open_document(None, None, Some(String::new()), None, cx) {
        Ok(_) => {
            if from_home {
                close_home(cx);
            }
        }
        Err(e) => eprintln!("mdview: {}", e),
    }
}
