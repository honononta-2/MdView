use std::borrow::Cow;

use gpui::*;

const STROKE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"#;

/// 旧版で使っていたSVGアイコン
const ICONS: &[(&str, &str)] = &[
    ("home", r#"<path d="M3 9l9-7 9 7v11a2 2 0 01-2 2H5a2 2 0 01-2-2z"/>"#),
    ("tag", r#"<path d="M20.59 13.41l-7.17 7.17a2 2 0 01-2.83 0L2 12V2h10l8.59 8.59a2 2 0 010 2.82z"/><line x1="7" y1="7" x2="7.01" y2="7"/>"#),
    ("plus", r#"<line x1="12" y1="5" x2="12" y2="19"/><line x1="5" y1="12" x2="19" y2="12"/>"#),
    ("folder", r#"<path d="M22 19a2 2 0 01-2 2H4a2 2 0 01-2-2V5a2 2 0 012-2h5l2 3h9a2 2 0 012 2z"/>"#),
    ("file", r#"<path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/>"#),
    ("search", r#"<circle cx="11" cy="11" r="8"/><line x1="21" y1="21" x2="16.65" y2="16.65"/>"#),
    ("open", r#"<path d="M18 13v6a2 2 0 01-2 2H5a2 2 0 01-2-2V8a2 2 0 012-2h6"/><polyline points="15 3 21 3 21 9"/><line x1="10" y1="14" x2="21" y2="3"/>"#),
    ("trash", r#"<polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 01-2 2H7a2 2 0 01-2-2V6m3 0V4a2 2 0 012-2h4a2 2 0 012 2v2"/>"#),
    ("clock", r#"<circle cx="12" cy="12" r="10"/><polyline points="12 6 12 12 16 14"/>"#),
];

/// 旧版で個別に定義していたSVGアイコン
const RAW_ICONS: &[(&str, &str)] = &[
    ("copy", r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g stroke="currentColor" stroke-width="1" fill="none"><path d="M 10 11 L 10 5 L 4 5 L 4 2 L 13 2 L 13 11 L 10 11 L 10 15 L 1 15 L 1 5 L 4 5"/></g></svg>"#),
    ("check", r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path d="M13.78 4.22a.75.75 0 010 1.06l-7.25 7.25a.75.75 0 01-1.06 0L2.22 9.28a.75.75 0 011.06-1.06L6 10.94l6.72-6.72a.75.75 0 011.06 0z" fill="currentColor"/></svg>"#),
    ("win-minimize", r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" viewBox="0 0 10 10"><line x1="0" y1="5" x2="10" y2="5" stroke="currentColor" stroke-width="1"/></svg>"#),
    ("win-maximize", r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" viewBox="0 0 10 10"><rect x="0" y="0" width="10" height="10" stroke="currentColor" fill="none" stroke-width="1"/></svg>"#),
    ("win-restore", r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" viewBox="0 0 16 16" fill="none"><g stroke="currentColor" stroke-width="1"><path d="M 2 4 L 2 13 L 11 13 L 11 4 Z"/><path d="M 4 2 L 13 2 L 13 12"/></g></svg>"#),
    ("win-close", r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10" viewBox="0 0 10 10"><line x1="0" y1="0" x2="10" y2="10" stroke="currentColor" stroke-width="1"/><line x1="10" y1="0" x2="0" y2="10" stroke="currentColor" stroke-width="1"/></svg>"#),
    ("autoscroll", r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 24 24"><circle cx="12" cy="12" r="2.2" fill="currentColor"/><path d="M12 3.5L8.5 7.5h7L12 3.5z" fill="currentColor"/><path d="M12 20.5l-3.5-4h7l-3.5 4z" fill="currentColor"/></svg>"#),
];

const APP_ICON_PNG: &[u8] = include_bytes!("../assets/128x128.png");

/// アプリ独自のアイコンを返し、無ければ部品ライブラリのアイコンを返す
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path == "mdview/app-icon.png" {
            return Ok(Some(Cow::Borrowed(APP_ICON_PNG)));
        }
        if let Some(name) = path.strip_prefix("mdview/").and_then(|p| p.strip_suffix(".svg")) {
            if let Some((_, body)) = ICONS.iter().find(|(n, _)| *n == name) {
                return Ok(Some(Cow::Owned(format!("{}{}</svg>", STROKE, body).into_bytes())));
            }
            if let Some((_, svg)) = RAW_ICONS.iter().find(|(n, _)| *n == name) {
                return Ok(Some(Cow::Borrowed(svg.as_bytes())));
            }
            return Ok(None);
        }
        gpui::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui::assets::Assets.list(path)
    }
}

/// 指定サイズ・色のアイコン要素を作る
pub fn icon(name: &'static str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(format!("mdview/{}.svg", name))
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
}
