use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use gpui::base::text::markdown_ast as mdast;
use gpui::base::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
    TextView, TextViewState, TextViewStyle,
};
use gpui::component::input::Input;
use gpui::prelude::FluentBuilder as _;
use gpui::*;

use crate::document::DocumentView;
use crate::icons::icon;
use crate::theme::{pal, Palette};

/// 上付き・下付きをインラインコードに偽装するときの目印
const SUP_MARK: char = '\u{E000}';
const SUB_MARK: char = '\u{E001}';

// --- プレビュー用の前処理 ---

fn is_fence(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("```") || t.starts_with("~~~")
}

/// コードや数式の外にある文字列を旧版のtypographer・mark・上付き・下付きの規則で書き換える
fn transform_text(text: &str) -> String {
    let mut s = text
        .replace("(c)", "©")
        .replace("(C)", "©")
        .replace("(r)", "®")
        .replace("(R)", "®")
        .replace("(tm)", "™")
        .replace("(TM)", "™")
        .replace("+-", "±");
    while s.contains("....") {
        s = s.replace("....", "...");
    }
    s = s.replace("...", "…");

    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 16);
    let mut i = 0;
    let n = chars.len();
    let find_close = |from: usize, pat: &[char]| -> Option<usize> {
        let mut j = from;
        while j + pat.len() <= n {
            if chars[j..j + pat.len()] == *pat {
                return Some(j);
            }
            j += 1;
        }
        None
    };
    while i < n {
        let c = chars[i];
        let prev = if i > 0 { Some(chars[i - 1]) } else { None };
        let next = chars.get(i + 1).copied();
        match c {
            // 旧版はhtml:falseのため生HTMLは文字として表示する
            '<' => {
                let rest: String = chars[i + 1..].iter().take(12).collect();
                let autolink = rest.starts_with("http://")
                    || rest.starts_with("https://")
                    || rest.starts_with("mailto:")
                    || rest.starts_with("tel:");
                if autolink {
                    out.push('<');
                } else {
                    out.push_str("\\<");
                }
                i += 1;
            }
            '=' if next == Some('=') => {
                let close = find_close(i + 2, &['=', '=']);
                match close {
                    Some(j) if j > i + 2 && !chars[i + 2].is_whitespace() => {
                        out.push_str("<mark>");
                        out.extend(chars[i + 2..j].iter());
                        out.push_str("</mark>");
                        i = j + 2;
                    }
                    _ => {
                        out.push_str("==");
                        i += 2;
                    }
                }
            }
            '^' => {
                let close = find_close(i + 1, &['^']);
                match close {
                    // [^1]は脚注なので上付きにしない
                    Some(j) if j > i + 1 && prev != Some('[') && !chars[i + 1..j].iter().any(|c| c.is_whitespace()) => {
                        out.push('`');
                        out.push(SUP_MARK);
                        out.extend(chars[i + 1..j].iter());
                        out.push('`');
                        i = j + 1;
                    }
                    _ => {
                        out.push('^');
                        i += 1;
                    }
                }
            }
            '~' if next != Some('~') && prev != Some('~') => {
                let close = find_close(i + 1, &['~']);
                match close {
                    Some(j)
                        if j > i + 1
                            && chars.get(j + 1) != Some(&'~')
                            && !chars[i + 1..j].iter().any(|c| c.is_whitespace()) =>
                    {
                        out.push('`');
                        out.push(SUB_MARK);
                        out.extend(chars[i + 1..j].iter());
                        out.push('`');
                        i = j + 1;
                    }
                    _ => {
                        out.push('~');
                        i += 1;
                    }
                }
            }
            '"' => {
                let open = prev.map_or(true, |p| p.is_whitespace() || "([{".contains(p));
                out.push(if open { '“' } else { '”' });
                i += 1;
            }
            '\'' => {
                let open = prev.map_or(true, |p| p.is_whitespace() || "([{".contains(p));
                out.push(if open { '‘' } else { '’' });
                i += 1;
            }
            '-' if next == Some('-') && prev != Some('-') => {
                let mut j = i;
                while j < n && chars[j] == '-' {
                    j += 1;
                }
                match j - i {
                    2 => out.push('–'),
                    3 => out.push('—'),
                    k => out.extend(std::iter::repeat('-').take(k)),
                }
                i = j;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// 1行をコード・数式とそれ以外に分け、それ以外だけを書き換える
fn transform_line(line: &str) -> String {
    let trimmed = line.trim_start();
    // 見出し記号・引用・リスト・表・定義・区切り線などの行頭記法は書き換えない
    let lead_len = line.len() - trimmed.len();
    let mut head_len = 0;
    let bytes = trimmed.as_bytes();
    while head_len < bytes.len() && matches!(bytes[head_len], b'>' | b' ' | b'#') {
        head_len += 1;
    }
    for marker in ["- ", "* ", "+ ", ": "] {
        if trimmed[head_len..].starts_with(marker) {
            head_len += marker.len();
            break;
        }
    }
    let rest_trim = trimmed[head_len..].trim();
    if !rest_trim.is_empty() && rest_trim.chars().all(|c| matches!(c, '-' | '*' | '_' | '=' | ' ' | '|' | ':')) {
        return line.to_string();
    }
    let (head, body) = line.split_at(lead_len + head_len);

    let mut out = String::from(head);
    let mut text = String::new();
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            out.push_str(&transform_text(&text));
            text.clear();
            out.push(c);
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '`' || c == '$' {
            let mut run = 0;
            while i + run < chars.len() && chars[i + run] == c {
                run += 1;
            }
            // 同じ長さの閉じ記号を探す
            let mut j = i + run;
            let mut close = None;
            while j < chars.len() {
                if chars[j] == c {
                    let mut r = 0;
                    while j + r < chars.len() && chars[j + r] == c {
                        r += 1;
                    }
                    if r == run {
                        close = Some(j);
                        break;
                    }
                    j += r;
                } else {
                    j += 1;
                }
            }
            if let Some(j) = close {
                out.push_str(&transform_text(&text));
                text.clear();
                out.extend(chars[i..j + run].iter());
                i = j + run;
                continue;
            }
        }
        // リンクや画像の宛先・フォーム記法は書き換えない
        if c == ']' && chars.get(i + 1) == Some(&'(') {
            if let Some(end) = chars[i..].iter().position(|c| *c == ')') {
                out.push_str(&transform_text(&text));
                text.clear();
                out.extend(chars[i..i + end + 1].iter());
                i += end + 1;
                continue;
            }
        }
        if c == '[' && (chars[i..].starts_with(&['[', 'R', ':', '"']) || chars[i..].starts_with(&['[', 'T', ':', '"'])) {
            if let Some(end) = chars[i..].iter().position(|c| *c == ']') {
                out.push_str(&transform_text(&text));
                text.clear();
                out.extend(chars[i..i + end + 1].iter());
                i += end + 1;
                continue;
            }
        }
        text.push(c);
        i += 1;
    }
    out.push_str(&transform_text(&text));
    out
}

/// プレビュー表示用にMarkdownを整形する
pub fn prepare(source: &str) -> String {
    let (fm, body) = crate::markdown::split_front_matter(source);
    let mut out = String::with_capacity(source.len() + source.len() / 8);
    if let Some(fm) = fm {
        out.push_str("```yaml\n");
        out.push_str(fm);
        out.push_str("```\n\n");
    }
    let mut in_fence = false;
    let mut in_math = false;
    for line in body.split_inclusive('\n') {
        let text = line.trim_end_matches(['\n', '\r']);
        let has_newline = line.ends_with('\n');
        if is_fence(text) {
            in_fence = !in_fence;
            out.push_str(line);
            continue;
        }
        if !in_fence && text.trim() == "$$" {
            in_math = !in_math;
            out.push_str(line);
            continue;
        }
        if in_fence || in_math || text.trim().is_empty() || text.starts_with("    ") || text.starts_with('\t') {
            out.push_str(line);
            continue;
        }
        let transformed = transform_line(text);
        out.push_str(&transformed);
        // 旧版のbreaks:trueに合わせ、段落内の改行を強制改行にする
        let is_table = text.trim_start().starts_with('|');
        if has_newline && !is_table && !text.ends_with("  ") {
            out.push_str("  ");
        }
        if has_newline {
            out.push('\n');
        }
    }
    out
}

// --- 数式・図のSVG ---

#[derive(Clone)]
struct Rendered {
    image: Arc<Image>,
    width: f32,
    height: f32,
    /// 上端からベースラインまでの距離
    baseline: f32,
}

static SVG_CACHE: LazyLock<Mutex<HashMap<String, Option<Rendered>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn cached(key: String, build: impl FnOnce() -> Option<Rendered>) -> Option<Rendered> {
    if let Some(hit) = SVG_CACHE.lock().unwrap().get(&key) {
        return hit.clone();
    }
    let built = build();
    let mut cache = SVG_CACHE.lock().unwrap();
    if cache.len() > 512 {
        cache.clear();
    }
    cache.insert(key, built.clone());
    built
}

/// 数式をKaTeXフォント埋め込みのSVGにする。寸法はem単位で返す
fn math_svg(tex: &str, display: bool, color: Hsla) -> Option<Rendered> {
    let rgba: Rgba = color.into();
    let key = format!("math|{}|{}|{:?}", display, tex, (rgba.r, rgba.g, rgba.b));
    cached(key, || {
        let nodes = ratex_parser::parse(tex).ok()?;
        let options = ratex_layout::LayoutOptions {
            style: if display {
                ratex_types::math_style::MathStyle::Display
            } else {
                ratex_types::math_style::MathStyle::Text
            },
            color: ratex_types::color::Color {
                r: rgba.r,
                g: rgba.g,
                b: rgba.b,
                a: 1.0,
            },
            ..Default::default()
        };
        let layout = ratex_layout::layout(&nodes, &options);
        let list = ratex_layout::to_display_list(&layout);
        let svg_options = ratex_svg::SvgOptions {
            font_size: 40.0,
            padding: 0.0,
            stroke_width: 1.5,
            embed_glyphs: true,
            font_dir: String::new(),
        };
        let svg = ratex_svg::render_to_svg(&list, &svg_options);
        Some(Rendered {
            image: Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())),
            width: list.width as f32,
            height: (list.height + list.depth) as f32,
            baseline: list.height as f32,
        })
    })
}

/// SVGのルート要素からwidthとheightを読む
fn svg_size(svg: &str) -> Option<(f32, f32)> {
    let root = svg.find("<svg")?;
    let head = &svg[root..root + svg[root..].find('>')?];
    let attr = |name: &str| -> Option<f32> {
        let start = head.find(&format!(" {}=\"", name))? + name.len() + 3;
        let end = head[start..].find('"')? + start;
        head[start..end].trim_end_matches("px").parse().ok()
    };
    if let (Some(w), Some(h)) = (attr("width"), attr("height")) {
        return Some((w, h));
    }
    let start = head.find("viewBox=\"")? + 9;
    let end = head[start..].find('"')? + start;
    let parts: Vec<f32> = head[start..end].split_whitespace().filter_map(|p| p.parse().ok()).collect();
    (parts.len() == 4).then(|| (parts[2], parts[3]))
}

/// Mermaidの図をSVGにする。寸法はpx単位で返す
fn mermaid_svg(source: &str) -> Option<Rendered> {
    cached(format!("mermaid|{}", source), || {
        let options = mermaid_rs_renderer::RenderOptions {
            theme: mermaid_rs_renderer::Theme::mermaid_default(),
            layout: Default::default(),
        };
        let svg = mermaid_rs_renderer::render_with_options(source, options).ok()?;
        let (width, height) = svg_size(&svg)?;
        Some(Rendered {
            image: Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())),
            width,
            height,
            baseline: height,
        })
    })
}

/// エクスポート用に数式のSVG文字列を返す
pub fn math_svg_string(tex: &str, display: bool) -> Option<String> {
    let nodes = ratex_parser::parse(tex).ok()?;
    let options = ratex_layout::LayoutOptions {
        style: if display {
            ratex_types::math_style::MathStyle::Display
        } else {
            ratex_types::math_style::MathStyle::Text
        },
        ..Default::default()
    };
    let layout = ratex_layout::layout(&nodes, &options);
    let list = ratex_layout::to_display_list(&layout);
    let svg_options = ratex_svg::SvgOptions {
        font_size: 19.36,
        padding: 2.0,
        stroke_width: 1.0,
        embed_glyphs: true,
        font_dir: String::new(),
    };
    Some(ratex_svg::render_to_svg(&list, &svg_options))
}

/// エクスポート用にMermaidのSVG文字列を返す
pub fn mermaid_svg_string(source: &str) -> Option<String> {
    let options = mermaid_rs_renderer::RenderOptions {
        theme: mermaid_rs_renderer::Theme::mermaid_default(),
        layout: Default::default(),
    };
    mermaid_rs_renderer::render_with_options(source, options).ok()
}

// --- 独自ノード ---

struct MathData {
    tex: String,
}

struct MermaidData {
    source: String,
}

struct TocData {
    /// レベル・表示テキスト・プレビュー原文内の見出し位置
    entries: Vec<(usize, String, std::ops::Range<usize>)>,
}

/// 定義リストの1行
enum DlRow {
    Term(String),
    Text(String),
    Check { index: usize, checked: bool, label: String },
    Radio { index: usize, group: Vec<usize>, checked: bool, label: String },
    Input { index: usize, placeholder: String },
    RadioInput { radio: usize, group: Vec<usize>, checked: bool, input: usize, placeholder: String },
}

struct DlData {
    rows: Vec<DlRow>,
}

/// 文字列中のチェック記法の位置を列挙する
pub fn checkbox_offsets(source: &str) -> Vec<usize> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 < bytes.len() {
        if bytes[i] == b'[' && matches!(bytes[i + 1], b' ' | b'x' | b'X') && bytes[i + 2] == b']' {
            out.push(i);
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}

/// 文字列中の[R:"..."]の位置と長さを列挙する
pub fn radio_ranges(source: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = source[from..].find("[R:\"") {
        let start = from + pos;
        let rest = &source[start + 4..];
        let len = if rest.starts_with("\"]") {
            6
        } else if rest.starts_with("x\"]") {
            7
        } else {
            0
        };
        if len > 0 {
            out.push(start..start + len);
            from = start + len;
        } else {
            from = start + 4;
        }
    }
    out
}

/// 文字列中の[T:"..."]の位置と長さを列挙する
pub fn text_input_ranges(source: &str) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(pos) = source[from..].find("[T:\"") {
        let start = from + pos;
        let rest = &source[start + 4..];
        match rest.find('"') {
            Some(q) if rest[q + 1..].starts_with(']') => {
                out.push(start..start + 4 + q + 2);
                from = start + 4 + q + 2;
            }
            _ => from = start + 4,
        }
    }
    out
}

/// 段落が定義リストなら行に分解する
fn parse_deflist(node: &mdast::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
    let mdast::Node::Paragraph(_) = node else { return None };
    let position = node.position()?;
    let source = cx.node_source(node)?;
    let full = cx.source();
    let is_def = |line: &str| {
        let t = line.trim_start();
        t.starts_with(": ") || t.starts_with(":\t")
    };
    let mut lines = source.split_inclusive('\n');
    let first = lines.next()?;
    if is_def(first) || !source.lines().any(is_def) {
        return None;
    }

    let checks = checkbox_offsets(full);
    let radios = radio_ranges(full);
    let inputs = text_input_ranges(full);
    let ordinal = |list: &[usize], at: usize| list.iter().filter(|o| **o < at).count();
    let radio_starts: Vec<usize> = radios.iter().map(|r| r.start).collect();
    let input_starts: Vec<usize> = inputs.iter().map(|r| r.start).collect();

    let mut rows = Vec::new();
    // dtごとにラジオのグループを分ける
    let mut group_rows: Vec<usize> = Vec::new();
    let mut offset = position.start.offset;
    let close_group = |rows: &mut Vec<DlRow>, group_rows: &mut Vec<usize>| {
        let indices: Vec<usize> = group_rows
            .iter()
            .filter_map(|r| match &rows[*r] {
                DlRow::Radio { index, .. } => Some(*index),
                DlRow::RadioInput { radio, .. } => Some(*radio),
                _ => None,
            })
            .collect();
        for r in group_rows.iter() {
            match &mut rows[*r] {
                DlRow::Radio { group, .. } | DlRow::RadioInput { group, .. } => *group = indices.clone(),
                _ => {}
            }
        }
        group_rows.clear();
    };
    for line in source.split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        let text = line.trim_end();
        if text.is_empty() {
            continue;
        }
        if !is_def(text) {
            close_group(&mut rows, &mut group_rows);
            rows.push(DlRow::Term(text.trim().to_string()));
            continue;
        }
        let indent = text.len() - text.trim_start().len();
        let body_start = line_start + indent + 2;
        let body = text.trim_start()[2..].trim_start();
        let body_start = body_start + (text.trim_start()[2..].len() - body.len());
        let row = if body.starts_with("[R:\"") && radio_starts.contains(&body_start) {
            let radio = ordinal(&radio_starts, body_start);
            let range = radios[radio].clone();
            let checked = range.len() == 7;
            let after = &body[range.len()..];
            let after_start = body_start + range.len();
            if after.starts_with("[T:\"") && input_starts.contains(&after_start) {
                let input = ordinal(&input_starts, after_start);
                let placeholder = full[inputs[input].end..line_start + text.len()].trim().to_string();
                group_rows.push(rows.len());
                DlRow::RadioInput { radio, group: Vec::new(), checked, input, placeholder }
            } else {
                group_rows.push(rows.len());
                DlRow::Radio { index: radio, group: Vec::new(), checked, label: after.trim_start().to_string() }
            }
        } else if body.starts_with("[T:\"") && input_starts.contains(&body_start) {
            let input = ordinal(&input_starts, body_start);
            let placeholder = full[inputs[input].end..line_start + text.len()].trim().to_string();
            DlRow::Input { index: input, placeholder }
        } else if checks.contains(&body_start) {
            let index = ordinal(&checks, body_start);
            let checked = body.as_bytes()[1] != b' ';
            DlRow::Check { index, checked, label: body[3..].trim_start().to_string() }
        } else {
            DlRow::Text(body.to_string())
        };
        rows.push(row);
    }
    close_group(&mut rows, &mut group_rows);
    Some(MarkdownNode::new("deflist", DlData { rows }).text(source.to_string()))
}

/// 独自ブロックを見つける
fn parse_block(node: &mdast::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
    match node {
        mdast::Node::Math(math) => Some(MarkdownNode::new("math-block", MathData { tex: math.value.clone() }).text(math.value.clone())),
        mdast::Node::Code(code) if code.lang.as_deref() == Some("mermaid") => {
            Some(MarkdownNode::new("mermaid", MermaidData { source: code.value.clone() }).text(code.value.clone()))
        }
        mdast::Node::Paragraph(_) => {
            let source = cx.node_source(node)?.trim();
            if source == "[TOC]" || source == "[toc]" {
                let entries = crate::markdown::heading_positions(cx.source());
                if entries.is_empty() {
                    return None;
                }
                return Some(MarkdownNode::new("toc", TocData { entries }).text(String::new()));
            }
            parse_deflist(node, cx)
        }
        _ => None,
    }
}

/// インライン数式
struct InlineMathPlugin {
    color: Hsla,
}

impl MarkdownPlugin for InlineMathPlugin {
    fn name(&self) -> &str {
        "math-inline"
    }

    fn parse(&self, node: &mdast::Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let mdast::Node::InlineMath(math) = node else { return None };
        Some(MarkdownNode::new("math-inline", MathData { tex: math.value.clone() }).text(math.value.clone()))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<InlineElement> {
        let data = node.data::<MathData>()?;
        // KaTeXは本文の1.21倍の文字サイズで組む
        let em = f32::from(context.font_size()) * 1.21;
        let rendered = math_svg(&data.tex, false, self.color)?;
        Some(
            InlineElement::new(img(rendered.image.clone()).w(px(rendered.width * em)).h(px(rendered.height * em)))
                .with_baseline(px(rendered.baseline * em)),
        )
    }
}

/// 上付き・下付き
struct ScriptPlugin;

impl MarkdownPlugin for ScriptPlugin {
    fn name(&self) -> &str {
        "script"
    }

    fn parse(&self, node: &mdast::Node, _cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let mdast::Node::InlineCode(code) = node else { return None };
        let mut chars = code.value.chars();
        let sup = match chars.next()? {
            SUP_MARK => true,
            SUB_MARK => false,
            _ => return None,
        };
        let text: String = chars.collect();
        Some(MarkdownNode::new("script", sup).text(text))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<InlineElement> {
        let sup = *node.data::<bool>()?;
        let size = f32::from(context.font_size());
        let small = size * 0.75;
        let element = div().text_size(px(small)).line_height(px(small)).child(node.as_text().to_string());
        // 上付きはベースラインより上、下付きは下に出す
        let baseline = if sup { small + size * 0.33 } else { small - size * 0.2 };
        Some(InlineElement::new(element).with_baseline(px(baseline)))
    }
}

// --- コピー済み表示 ---

static COPIED: LazyLock<Mutex<Option<(String, Instant)>>> = LazyLock::new(|| Mutex::new(None));

fn is_copied(code: &str) -> bool {
    COPIED
        .lock()
        .unwrap()
        .as_ref()
        .map_or(false, |(c, at)| c == code && at.elapsed() < Duration::from_millis(1500))
}

// --- TextViewの組み立て ---

fn refinement(d: Div) -> StyleRefinement {
    let mut d = d;
    d.style().clone()
}

/// 旧版のmarkdown.cssに合わせたスタイル
fn text_style(p: &Palette, base: f32) -> TextViewStyle {
    let border = p.border;
    TextViewStyle::default()
        .with_dark(p.dark)
        .with_foreground(p.text)
        .with_muted_foreground(p.text2)
        .with_link(p.link)
        .with_selection(p.link_tint(0.3))
        .with_code_background(p.code_bg)
        .with_border(p.border)
        .with_paragraph_gap(rems(1.0))
        .with_heading(move |level| {
            let size = match level {
                1 => 2.0,
                2 => 1.5,
                3 => 1.25,
                4 => 1.0,
                5 => 0.83,
                _ => 0.67,
            };
            let d = div()
                .text_size(px(base * size))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(relative(1.25))
                .mt(px(8.));
            if level <= 2 {
                refinement(d.pb(px(base * size * 0.3)).border_b_1().border_color(border))
            } else {
                refinement(d)
            }
        })
        .with_code_block(refinement(
            div()
                .p(px(16.))
                .rounded(px(6.))
                .text_size(px(base * 0.85))
                .line_height(relative(1.45))
                .font_family(Palette::mono()),
        ))
        .with_inline_code(HighlightStyle {
            background_color: Some(p.code_bg),
            ..Default::default()
        })
        .with_inline_code_style(refinement(
            div()
                .font_family(Palette::mono())
                .text_size(px(base * 0.85))
                .px(px(base * 0.85 * 0.4))
                .rounded(px(3.)),
        ))
        .with_blockquote_style(refinement(div().border_l_3().border_color(border).pl(px(base)).text_color(p.text2)))
        .with_table_head(refinement(div().bg(p.bg2).font_weight(FontWeight::SEMIBOLD)))
        .with_table_cell(refinement(div().px(px(13.)).py(px(6.))))
}

fn radio_mark(checked: bool, p: &Palette) -> Div {
    div()
        .size(px(13.))
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .border_color(if checked { p.link } else { p.text2 })
        .flex()
        .items_center()
        .justify_center()
        .when(checked, |d| d.child(div().size(px(7.)).rounded_full().bg(p.link)))
}

fn check_mark(checked: bool, p: &Palette) -> Div {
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
        .when(checked, |d| d.child(icon("check", 11., crate::theme::white())))
}

fn render_deflist(node: &MarkdownNode, doc: &WeakEntity<DocumentView>, key: usize, cx: &mut App) -> AnyElement {
    let p = pal(cx);
    let Some(data) = node.data::<DlData>() else {
        return div().into_any_element();
    };
    let inputs = doc.upgrade().map(|d| d.read(cx).form_inputs().to_vec()).unwrap_or_default();
    // 同じ文書に定義リストが複数あっても要素IDが重ならないよう、ブロックの位置を混ぜる
    let block = node.source_range().map_or(0, |r| r.start);
    let key = key * 1_000_000 + block;
    let text_input = |index: usize, placeholder: &str| -> AnyElement {
        match inputs.get(index) {
            Some(state) => div()
                .id(("dl-input", key * 4096 + index))
                .min_w(px(200.))
                .px(px(8.))
                .py(px(2.))
                .border_1()
                .border_color(p.border)
                .rounded(px(4.))
                .when(cfg!(target_os = "windows"), |d| {
                    d.on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                })
                .child(Input::new(state).appearance(false))
                .into_any_element(),
            None => div().child(placeholder.to_string()).into_any_element(),
        }
    };
    let inline = |id: usize, text: &str| TextView::markdown(("dl-text", key * 4096 + id), text.to_string()).selectable(true);
    let mut list = div().flex().flex_col().mb(px(0.));
    for (i, row) in data.rows.iter().enumerate() {
        let base = div().ml(px(32.)).mb(px(4.)).flex().items_center().gap(px(8.));
        let el = match row {
            DlRow::Term(text) => div().mt(px(12.)).font_weight(FontWeight::SEMIBOLD).child(inline(i, text)).into_any_element(),
            DlRow::Text(text) => div().ml(px(32.)).mb(px(4.)).child(inline(i, text)).into_any_element(),
            DlRow::Check { index, checked, label } => {
                let (doc, index) = (doc.clone(), *index);
                base.id(("dl-check", key * 4096 + i))
                    .cursor_pointer()
                    .child(check_mark(*checked, &p))
                    .child(label.clone())
                    .on_click(move |_, window, cx| {
                        if let Some(doc) = doc.upgrade() {
                            doc.update(cx, |d, cx| d.toggle_checkbox(index, window, cx));
                        }
                    })
                    .into_any_element()
            }
            DlRow::Radio { index, group, checked, label } => {
                let (doc, index, group) = (doc.clone(), *index, group.clone());
                base.id(("dl-radio", key * 4096 + i))
                    .cursor_pointer()
                    .child(radio_mark(*checked, &p))
                    .child(label.clone())
                    .on_click(move |_, window, cx| {
                        if let Some(doc) = doc.upgrade() {
                            doc.update(cx, |d, cx| d.select_radio(index, &group, window, cx));
                        }
                    })
                    .into_any_element()
            }
            DlRow::Input { index, placeholder } => base.child(text_input(*index, placeholder)).into_any_element(),
            DlRow::RadioInput { radio, group, checked, input, placeholder } => {
                let (doc, index, group) = (doc.clone(), *radio, group.clone());
                base.child(
                    div()
                        .id(("dl-radio", key * 4096 + i))
                        .cursor_pointer()
                        .child(radio_mark(*checked, &p))
                        .on_click(move |_, window, cx| {
                            if let Some(doc) = doc.upgrade() {
                                doc.update(cx, |d, cx| d.select_radio(index, &group, window, cx));
                            }
                        }),
                )
                .child(text_input(*input, placeholder))
                .into_any_element()
            }
        };
        list = list.child(el);
    }
    list.into_any_element()
}

fn render_toc(node: &MarkdownNode, doc: &WeakEntity<DocumentView>, key: usize, cx: &mut App) -> AnyElement {
    let p = pal(cx);
    let Some(data) = node.data::<TocData>() else {
        return div().into_any_element();
    };
    let min = data.entries.iter().map(|(l, _, _)| *l).min().unwrap_or(1);
    let block = node.source_range().map_or(0, |r| r.start);
    let key = key * 1_000_000 + block;
    div()
        .flex()
        .child(
            div()
                .flex()
                .flex_col()
                .bg(p.bg2)
                .border_1()
                .border_color(p.border)
                .rounded(px(6.))
                .px(px(24.))
                .py(px(12.))
                .children(data.entries.iter().enumerate().map(|(i, (level, text, range))| {
                    let (doc, range) = (doc.clone(), range.clone());
                    div()
                        .id(("toc", key * 4096 + i))
                        .pl(px(24. * (*level - min) as f32))
                        .mb(px(2.))
                        .cursor_pointer()
                        .text_color(p.text)
                        .hover(|s| s.text_color(p.link).underline())
                        .child(text.clone())
                        .on_click(move |_, _, cx| {
                            if let Some(doc) = doc.upgrade() {
                                doc.update(cx, |d, cx| d.reveal_source(range.clone(), cx));
                            }
                        })
                })),
        )
        .into_any_element()
}

/// プレビュー用のTextViewを組み立てる
pub fn text_view(state: &Entity<TextViewState>, doc: WeakEntity<DocumentView>, key: usize, base: f32, cx: &App) -> TextView {
    let p = pal(cx);
    let text_color = p.text;
    let (doc_toc, doc_dl, doc_link, doc_task) = (doc.clone(), doc.clone(), doc.clone(), doc.clone());
    let extensions = MarkdownExtensions::default()
        .parser_revision(1)
        .block_parser(parse_block)
        .block_renderer("math-block", move |node, _, _| {
            let em = base * 1.21;
            let rendered = node.data::<MathData>().and_then(|d| math_svg(&d.tex, true, text_color));
            match rendered {
                Some(r) => div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .py(px(2.))
                    .child(img(r.image.clone()).w(px(r.width * em)).h(px(r.height * em)))
                    .into_any_element(),
                None => div().child(node.as_text().to_string()).into_any_element(),
            }
        })
        .block_renderer("mermaid", move |node, _, cx| {
            let p = pal(cx);
            let source = node.data::<MermaidData>().map(|d| d.source.clone()).unwrap_or_default();
            match mermaid_svg(&source) {
                Some(r) => div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(img(r.image.clone()).max_w_full().w(px(r.width)).h(px(r.height)))
                    .into_any_element(),
                None => div()
                    .w_full()
                    .p(px(16.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.danger)
                    .bg(p.code_bg)
                    .text_color(p.danger)
                    .font_family(Palette::mono())
                    .text_size(px(base * 0.85))
                    .child(source)
                    .into_any_element(),
            }
        })
        .block_renderer("toc", move |node, _, cx| render_toc(node, &doc_toc, key, cx))
        .block_renderer("deflist", move |node, _, cx| render_deflist(node, &doc_dl, key, cx))
        .plugin(InlineMathPlugin { color: text_color })
        .plugin(ScriptPlugin);

    TextView::new(state)
        .style(text_style(&p, base))
        .selectable(true)
        .markdown_extensions(extensions)
        .code_block_actions(move |code_block, _, cx| {
            let p = pal(cx);
            let code = code_block.code().to_string();
            let copied = is_copied(&code);
            div()
                .id("copy")
                .p(px(4.))
                .rounded(px(4.))
                .cursor_pointer()
                .opacity(if copied { 1. } else { 0. })
                .hover(|s| s.opacity(1.))
                .child(icon(if copied { "check" } else { "copy" }, 16., p.text2))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                    *COPIED.lock().unwrap() = Some((code.clone(), Instant::now()));
                    cx.refresh_windows();
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(Duration::from_millis(1500)).await;
                        cx.update(|cx| cx.refresh_windows());
                    })
                    .detach();
                })
        })
        .on_link_click(move |url, _, _, cx| {
            let url = url.to_string();
            if let Some(anchor) = url.strip_prefix('#') {
                if let Some(doc) = doc_link.upgrade() {
                    let anchor = anchor.to_string();
                    doc.update(cx, |d, cx| d.reveal_anchor(&anchor, cx));
                }
                return;
            }
            // file:やOS独自スキームは既定ハンドラに渡さない
            if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") || url.starts_with("tel:") {
                cx.open_url(&url);
            }
        })
        .on_task_toggle(move |event, window, cx| {
            let start = event.marker_range().start;
            if let Some(doc) = doc_task.upgrade() {
                doc.update(cx, |d, cx| d.toggle_task_at(start, window, cx));
            }
        })
}
