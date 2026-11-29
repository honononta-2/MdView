use gpui::component::{Theme, ThemeMode};
use gpui::*;

use crate::app::AppState;
use crate::settings::ThemePref;

/// 旧版のCSS変数と同じ配色
#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg: Hsla,
    pub bg2: Hsla,
    pub text: Hsla,
    pub text2: Hsla,
    pub border: Hsla,
    pub link: Hsla,
    pub code_bg: Hsla,
    pub find: Hsla,
    pub find_active: Hsla,
    pub danger: Hsla,
}

/// 0〜255のRGBと不透明度から色を作る
pub fn rgba8(r: u8, g: u8, b: u8, a: f32) -> Hsla {
    Rgba {
        r: r as f32 / 255.,
        g: g as f32 / 255.,
        b: b as f32 / 255.,
        a,
    }
    .into()
}

fn hex(v: u32) -> Hsla {
    rgb(v).into()
}

/// 旧版で多用していた半透明グレー
pub fn gray(a: f32) -> Hsla {
    rgba8(128, 128, 128, a)
}

pub fn white() -> Hsla {
    hex(0xffffff)
}

impl Palette {
    pub fn light() -> Self {
        Self {
            dark: false,
            bg: hex(0xffffff),
            bg2: hex(0xf6f8fa),
            text: hex(0x24292f),
            text2: hex(0x57606a),
            border: hex(0xd0d7de),
            link: hex(0x0969da),
            code_bg: hex(0xf6f8fa),
            find: hex(0xfff176),
            find_active: hex(0xf9a825),
            danger: hex(0xd1242f),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            bg: hex(0x0d1117),
            bg2: hex(0x161b22),
            text: hex(0xe6edf3),
            text2: hex(0x8b949e),
            border: hex(0x30363d),
            link: hex(0x58a6ff),
            code_bg: hex(0x161b22),
            find: hex(0x564800),
            find_active: hex(0x7a6400),
            danger: hex(0xf85149),
        }
    }

    /// リンク色を薄くした背景色
    pub fn link_tint(&self, a: f32) -> Hsla {
        if self.dark {
            rgba8(88, 166, 255, a)
        } else {
            rgba8(9, 105, 218, a)
        }
    }

    /// モーダル背後の暗幕
    pub fn overlay(&self) -> Hsla {
        rgba8(0, 0, 0, if self.dark { 0.5 } else { 0.3 })
    }

    /// 差分の追加行の文字色
    pub fn diff_insert_text(&self) -> Hsla {
        if self.dark {
            hex(0x3fb950)
        } else {
            hex(0x1a7f37)
        }
    }

    /// 差分の削除行の文字色
    pub fn diff_delete_text(&self) -> Hsla {
        if self.dark {
            hex(0xf85149)
        } else {
            hex(0xcf222e)
        }
    }

    /// 等幅フォント名
    pub fn mono() -> &'static str {
        if cfg!(target_os = "windows") {
            "Consolas"
        } else {
            "Menlo"
        }
    }
}

/// 現在のテーマに対応する配色を返す
pub fn pal(cx: &App) -> Palette {
    if Theme::global(cx).is_dark() {
        Palette::dark()
    } else {
        Palette::light()
    }
}

/// 設定に合わせてテーマを適用し、部品の色も旧版の配色にそろえる
pub fn apply_theme(window: Option<&mut Window>, cx: &mut App) {
    match AppState::get(cx).settings.theme {
        ThemePref::Auto => Theme::sync_system_appearance(window, cx),
        ThemePref::Light => Theme::change(ThemeMode::Light, window, cx),
        ThemePref::Dark => Theme::change(ThemeMode::Dark, window, cx),
    }
    let p = pal(cx);
    Theme::update(cx, |t| {
        t.background = p.bg;
        t.foreground = p.text;
        t.border = p.border;
        t.secondary = p.bg2;
        t.secondary_foreground = p.text;
        t.muted = p.bg2;
        t.muted_foreground = p.text2;
        t.link = p.link;
        t.link_hover = p.link;
        t.link_active = p.link;
        t.danger = p.danger;
        t.input = p.border;
        t.ring = p.link;
        t.caret = p.text;
        t.popover = p.bg;
        t.popover_foreground = p.text;
        t.primary = p.link;
        t.primary_hover = p.link;
        t.primary_active = p.link;
        t.primary_foreground = white();
        t.accent = gray(0.15);
        t.accent_foreground = p.text;
        t.title_bar = p.bg2;
        t.title_bar_border = p.border;
        t.selection = p.link_tint(0.3);
        t.scrollbar = gpui::transparent_black();
        t.scrollbar_thumb = gray(0.45);
        t.scrollbar_thumb_hover = gray(0.65);
        t.scrollbar_mode = gpui::component::scroll::ScrollbarMode::Always;
        t.font_size = px(16.);
        // 旧版の編集欄は等幅14px
        t.mono_font_size = px(14.);
    });
    cx.refresh_windows();
}
