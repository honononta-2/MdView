use gpui::*;

use crate::actions::*;
use crate::app::{self, t, AppState};
use crate::settings::ThemePref;
use crate::store::i18n::{save_locale_setting, I18n, Locale};

/// secondaryをmacOSはcmd、それ以外はctrlに置き換えたキー割り当てを作る
fn kb<A: Action>(keys: &str, action: A, context: Option<&str>) -> KeyBinding {
    let modifier = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
    let keys: &'static str = Box::leak(keys.replace("secondary", modifier).into_boxed_str());
    KeyBinding::new(keys, action, context)
}

pub fn init(cx: &mut App) {
    cx.bind_keys([
        kb("secondary-n", NewWindow, None),
        kb("secondary-o", OpenFile, None),
        kb("secondary-q", Quit, None),
        kb("secondary-w", CloseWindow, None),
        kb("secondary-s", Save, Some("Document")),
        kb("secondary-shift-s", SaveAs, Some("Document")),
        kb("secondary-r", Reload, Some("Document")),
        kb("secondary-shift-e", ExportPdf, Some("Document")),
        kb("secondary-p", Print, Some("Document")),
        kb("secondary-shift-c", CopyMarkdown, Some("Document")),
        kb("secondary-f", Find, Some("Document")),
        kb("secondary-h", FindReplace, Some("Document")),
        kb("secondary-g", FindNext, Some("Document")),
        kb("secondary-shift-g", FindPrev, Some("Document")),
        kb("escape", CloseFind, Some("Document")),
        kb("secondary-t", TagAdd, Some("Document")),
        kb("secondary-=", FontIncrease, Some("Document")),
        kb("secondary-+", FontIncrease, Some("Document")),
        kb("secondary--", FontDecrease, Some("Document")),
        kb("secondary-z", DocUndo, Some("Document")),
        kb("secondary-shift-z", DocRedo, Some("Document")),
    ]);

    cx.on_action(|_: &NewWindow, cx| app::new_document(false, cx));
    cx.on_action(|_: &OpenFile, cx| app::prompt_open_file(false, cx));
    cx.on_action(|_: &ShowHome, cx| app::open_home(cx));
    cx.on_action(|_: &Quit, cx| {
        app::cleanup_instance_files(cx);
        cx.quit();
    });
    cx.on_action(|_: &CloseWindow, cx| {
        if let Some(window) = cx.active_window() {
            window
                .update(cx, |_, window, _| {
                    window.remove_window();
                })
                .ok();
        }
    });
    cx.on_action(|_: &ThemeDark, cx| set_theme(ThemePref::Dark, cx));
    cx.on_action(|_: &ThemeLight, cx| set_theme(ThemePref::Light, cx));
    cx.on_action(|_: &ThemeAuto, cx| set_theme(ThemePref::Auto, cx));
    cx.on_action(|_: &LocaleEn, cx| set_locale(Locale::En, cx));
    cx.on_action(|_: &LocaleJa, cx| set_locale(Locale::Ja, cx));
    cx.on_action(|_: &LocaleCustom, cx| set_locale(Locale::Custom, cx));
    cx.on_action(|_: &About, cx| open_about(cx));
    cx.on_action(|_: &AlwaysOnTop, cx| {
        if let Some(window) = cx.active_window() {
            let id = window.window_id();
            let state = AppState::get_mut(cx);
            let on = !state.always_on_top.contains(&id);
            if on {
                state.always_on_top.insert(id);
            } else {
                state.always_on_top.remove(&id);
            }
            window
                .update(cx, |_, window, _| crate::platform::set_always_on_top(window, on))
                .ok();
            set_menus(cx);
        }
    });
    cx.on_action(|_: &HistorySettings, cx| {
        // 前面のウィンドウに設定パネルを出す
        let docs: Vec<_> = AppState::get(cx).docs.iter().map(|d| (d.window, d.view.clone())).collect();
        let active = cx.active_window();
        for (window, view) in docs {
            if Some(window.window_id()) == active.map(|w| w.window_id()) {
                window
                    .update(cx, |_, window, cx| view.update(cx, |v, cx| v.show_history_settings(window, cx)))
                    .ok();
                return;
            }
        }
        if let Some((window, view)) = AppState::get(cx).home.clone() {
            window
                .update(cx, |_, window, cx| view.update(cx, |v, cx| v.show_history_settings(window, cx)))
                .ok();
        }
    });
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());

    set_menus(cx);
}

fn set_theme(pref: ThemePref, cx: &mut App) {
    let state = AppState::get_mut(cx);
    state.settings.theme = pref;
    state.settings.save();
    app::apply_theme(None, cx);
    set_menus(cx);
}

fn set_locale(locale: Locale, cx: &mut App) {
    save_locale_setting(&locale);
    AppState::get_mut(cx).i18n = I18n::with_locale(locale);
    set_menus(cx);
    app::refresh_all(cx);
}

/// メニューを登録し、Windows用のメニューバーにも渡す
pub fn set_menus(cx: &mut App) {
    let owned: Vec<OwnedMenu> = build_menus(cx).into_iter().map(|m| m.owned()).collect();
    gpui::component::GlobalState::global_mut(cx).set_app_menus(owned);
    let menus = build_menus(cx);
    cx.set_menus(menus);
}

/// 現在の言語・テーマでメニューを組み立てる
fn build_menus(cx: &App) -> Vec<Menu> {
    let theme = AppState::get(cx).settings.theme;
    let locale = AppState::get(cx).i18n.locale().clone();
    let always_on_top = cx
        .active_window()
        .map_or(false, |w| AppState::get(cx).always_on_top.contains(&w.window_id()));

    let mut menus = Vec::new();

    #[cfg(target_os = "macos")]
    menus.push(Menu {
        name: "MdView".into(),
        items: vec![
            MenuItem::action(t(cx, "menu.help_about"), About),
            MenuItem::separator(),
            MenuItem::action("Hide MdView", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action(t(cx, "menu.file_quit"), Quit),
        ],
        disabled: false,
    });

    menus.push(Menu {
        name: t(cx, "menu.file"),
        items: vec![
            MenuItem::action(t(cx, "menu.file_new_window"), NewWindow),
            MenuItem::action(t(cx, "menu.file_open"), OpenFile),
            MenuItem::action(t(cx, "menu.file_home"), ShowHome),
            MenuItem::separator(),
            MenuItem::action(t(cx, "menu.file_save"), Save),
            MenuItem::action(t(cx, "menu.file_save_as"), SaveAs),
            MenuItem::separator(),
            MenuItem::action(t(cx, "menu.file_reload"), Reload),
            MenuItem::separator(),
            MenuItem::action(t(cx, "menu.file_history_settings"), HistorySettings),
            MenuItem::separator(),
            MenuItem::action(t(cx, "menu.file_export_pdf"), ExportPdf),
            MenuItem::action(t(cx, "menu.file_export_html"), ExportHtml),
            MenuItem::action(t(cx, "menu.file_print"), Print),
            MenuItem::separator(),
            MenuItem::action(t(cx, "menu.file_quit"), Quit),
        ],
        disabled: false,
    });

    let mut edit_items = Vec::new();
    #[cfg(target_os = "macos")]
    {
        use gpui::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
        edit_items.extend([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
        ]);
    }
    edit_items.extend([
        MenuItem::action(t(cx, "menu.edit_copy_markdown"), CopyMarkdown),
        MenuItem::action(t(cx, "menu.edit_copy_html"), CopyHtml),
        MenuItem::action(t(cx, "menu.edit_copy_plaintext"), CopyPlainText),
        MenuItem::separator(),
        MenuItem::action(t(cx, "menu.edit_find"), Find),
        MenuItem::action(t(cx, "menu.edit_find_replace"), FindReplace),
        MenuItem::action(t(cx, "menu.edit_find_next"), FindNext),
        MenuItem::action(t(cx, "menu.edit_find_prev"), FindPrev),
    ]);
    menus.push(Menu {
        name: t(cx, "menu.edit"),
        items: edit_items,
        disabled: false,
    });

    menus.push(Menu {
        name: t(cx, "menu.tag"),
        items: vec![
            MenuItem::action(t(cx, "menu.tag_add"), TagAdd),
            MenuItem::action(t(cx, "menu.tag_edit"), TagEdit),
        ],
        disabled: false,
    });

    menus.push(Menu {
        name: t(cx, "menu.view"),
        items: vec![
            MenuItem::submenu(Menu {
                name: t(cx, "menu.view_theme"),
                items: vec![
                    MenuItem::action(t(cx, "menu.view_theme_dark"), ThemeDark).checked(theme == ThemePref::Dark),
                    MenuItem::action(t(cx, "menu.view_theme_light"), ThemeLight).checked(theme == ThemePref::Light),
                    MenuItem::action(t(cx, "menu.view_theme_auto"), ThemeAuto).checked(theme == ThemePref::Auto),
                ],
                disabled: false,
            }),
            MenuItem::submenu(Menu {
                name: t(cx, "menu.view_font_size"),
                items: vec![
                    MenuItem::action(t(cx, "menu.view_font_size_increase"), FontIncrease),
                    MenuItem::action(t(cx, "menu.view_font_size_decrease"), FontDecrease),
                ],
                disabled: false,
            }),
            MenuItem::submenu(Menu {
                name: t(cx, "menu.view_language"),
                items: vec![
                    MenuItem::action(t(cx, "menu.view_language_en"), LocaleEn).checked(locale == Locale::En),
                    MenuItem::action(t(cx, "menu.view_language_ja"), LocaleJa).checked(locale == Locale::Ja),
                    MenuItem::action(t(cx, "menu.view_language_custom"), LocaleCustom).checked(locale == Locale::Custom),
                ],
                disabled: false,
            }),
            MenuItem::separator(),
            MenuItem::action(t(cx, "menu.view_always_on_top"), AlwaysOnTop).checked(always_on_top),
        ],
        disabled: false,
    });

    menus.push(Menu {
        name: t(cx, "menu.help"),
        items: vec![MenuItem::action(t(cx, "menu.help_about"), About)],
        disabled: false,
    });

    menus
}

/// Aboutウィンドウを開く
fn open_about(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(500.), px(400.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("About MdView".into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(300.), px(200.))),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        let view = cx.new(|_| crate::ui::AboutView);
        cx.new(|cx| gpui::component::Root::new(view, window, cx))
    })
    .ok();
}
