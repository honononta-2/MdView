use std::ops::Range;
use std::sync::LazyLock;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use regex::Regex;

/// 見出しテキストから旧版と同じ規則でslugを作る
pub fn slugify(text: &str) -> String {
    text.trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join("-")
}

pub(crate) fn parser_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_DEFINITION_LIST
        | Options::ENABLE_SUPERSCRIPT
        | Options::ENABLE_SUBSCRIPT
        | Options::ENABLE_SMART_PUNCTUATION
        | Options::ENABLE_MATH
}

/// 先頭のfront-matterを本文と分ける
pub fn split_front_matter(source: &str) -> (Option<&str>, &str) {
    let rest = match source.strip_prefix("---\n").or_else(|| source.strip_prefix("---\r\n")) {
        Some(r) => r,
        None => return (None, source),
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if trimmed == "---" || trimmed == "..." {
            let fm = &rest[..offset];
            let body = &rest[offset + line.len()..];
            return (Some(fm), body);
        }
        offset += line.len();
    }
    (None, source)
}

fn heading_level(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// 見出しをレベル・テキスト・原文内の位置で列挙する
pub fn heading_positions(source: &str) -> Vec<(usize, String, Range<usize>)> {
    let mut headings = Vec::new();
    let mut current: Option<(usize, String, Range<usize>)> = None;
    let options = parser_options() - Options::ENABLE_SMART_PUNCTUATION;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                current = Some((heading_level(level), String::new(), range));
            }
            Event::Text(t) | Event::Code(t) => {
                if let Some((_, ref mut s, _)) = current {
                    s.push_str(&t);
                }
            }
            Event::SoftBreak => {
                if let Some((_, ref mut s, _)) = current {
                    s.push(' ');
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(h) = current.take() {
                    headings.push(h);
                }
            }
            _ => {}
        }
    }
    headings
}

/// 見出しを重複のないslug付きで列挙する
pub fn heading_slugs(source: &str) -> Vec<(usize, String, String, Range<usize>)> {
    let mut used = std::collections::HashSet::new();
    heading_positions(source)
        .into_iter()
        .map(|(level, text, range)| {
            let slug = slugify(&text);
            let mut uniq = slug.clone();
            let mut n = 1;
            while used.contains(&uniq) {
                uniq = format!("{}-{}", slug, n);
                n += 1;
            }
            used.insert(uniq.clone());
            (level, text, uniq, range)
        })
        .collect()
}

pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// 旧版と同じ入れ子の目次HTMLを作る
fn toc_html(headings: &[(usize, String, String, Range<usize>)]) -> String {
    let min = headings.iter().map(|h| h.0).min().unwrap_or(1);
    let mut html = String::from("<nav class=\"toc\">\n");
    let mut prev = min - 1;
    for (level, text, slug, _) in headings {
        let level = *level;
        if level > prev {
            for _ in prev..level {
                html.push_str("<ul>");
            }
        } else if level < prev {
            html.push_str("</li>");
            for _ in level..prev {
                html.push_str("</ul></li>");
            }
        } else if prev >= min {
            html.push_str("</li>");
        }
        html.push_str(&format!("<li><a href=\"#{}\">{}</a>", escape_html(slug), escape_html(text)));
        prev = level;
    }
    html.push_str("</li>");
    for _ in min..prev {
        html.push_str("</ul></li>");
    }
    html.push_str("</ul>\n</nav>\n");
    html
}

pub(crate) static URL_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"https?://[^\s<>"]+[^\s<>".,;:!?)]"#).unwrap());

/// 地の文を、==mark==と素のURLをタグにしながらHTMLへ書き出す
fn push_text_html(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(open) = rest.find("==") {
        let after = &rest[open + 2..];
        match after.find("==") {
            Some(close) if close > 0 => {
                push_linkified(out, &rest[..open]);
                out.push_str("<mark>");
                push_linkified(out, &after[..close]);
                out.push_str("</mark>");
                rest = &after[close + 2..];
            }
            _ => break,
        }
    }
    push_linkified(out, rest);
}

fn push_linkified(out: &mut String, text: &str) {
    let mut last = 0;
    for m in URL_RE.find_iter(text) {
        out.push_str(&escape_html(&text[last..m.start()]));
        let url = escape_html(m.as_str());
        out.push_str(&format!("<a href=\"{}\">{}</a>", url, url));
        last = m.end();
    }
    out.push_str(&escape_html(&text[last..]));
}

/// 定義リスト先頭のフォーム記法の解析結果
pub(crate) enum FormPrefix<'a> {
    Checkbox { checked: bool, rest: &'a str },
    Radio { checked: bool, rest: &'a str },
    TextInput { value: String, label: &'a str },
    RadioTextInput { checked: bool, value: String, label: &'a str },
}

/// 定義リスト先頭のフォーム記法を解析する
pub(crate) fn parse_form_prefix(text: &str) -> Option<FormPrefix<'_>> {
    let radio = |rest: &str| -> Option<(bool, usize)> {
        if rest.starts_with("[R:\"\"]") {
            Some((false, 6))
        } else if rest.starts_with("[R:\"x\"]") {
            Some((true, 7))
        } else {
            None
        }
    };
    let input = |rest: &str| -> Option<(String, usize)> {
        let body = rest.strip_prefix("[T:\"")?;
        let q = body.find('"')?;
        body[q + 1..].starts_with(']').then(|| (body[..q].to_string(), 4 + q + 2))
    };
    if let Some((checked, len)) = radio(text) {
        let rest = &text[len..];
        if let Some((value, _)) = input(rest) {
            let label = rest[rest.find(']').map_or(rest.len(), |i| i + 1)..].trim();
            return Some(FormPrefix::RadioTextInput { checked, value, label });
        }
        return Some(FormPrefix::Radio { checked, rest: rest.trim_start() });
    }
    if let Some((value, len)) = input(text) {
        return Some(FormPrefix::TextInput { value, label: text[len..].trim() });
    }
    let bytes = text.as_bytes();
    if bytes.len() >= 3 && bytes[0] == b'[' && matches!(bytes[1], b' ' | b'x' | b'X') && bytes[2] == b']' {
        return Some(FormPrefix::Checkbox {
            checked: bytes[1] != b' ',
            rest: text[3..].trim_start(),
        });
    }
    None
}

/// 定義の先頭にあるフォーム記法を入力要素のHTMLにする
fn form_prefix_html(text: &str, radio_group: usize) -> Option<(String, &str, bool)> {
    let text_html = |value: &str, label: &str| {
        let placeholder = if label.is_empty() { String::new() } else { format!(" placeholder=\"{}\"", escape_html(label)) };
        format!("<input type=\"text\" value=\"{}\" class=\"deflist-text-input\"{}> ", escape_html(value), placeholder)
    };
    match parse_form_prefix(text)? {
        FormPrefix::RadioTextInput { checked, value, label } => {
            let radio_html = format!(
                "<input type=\"radio\" name=\"deflist-radio-{}\"{}> ",
                radio_group,
                if checked { " checked" } else { "" }
            );
            Some((format!("{}{}", radio_html, text_html(&value, label)), "", true))
        }
        FormPrefix::Radio { checked, rest } => {
            let radio_html = format!(
                "<input type=\"radio\" name=\"deflist-radio-{}\"{}> ",
                radio_group,
                if checked { " checked" } else { "" }
            );
            Some((radio_html, rest, true))
        }
        FormPrefix::TextInput { value, label } => Some((text_html(&value, label), "", true)),
        FormPrefix::Checkbox { checked, rest } => Some((
            format!("<input type=\"checkbox\"{}> ", if checked { " checked" } else { "" }),
            rest,
            false,
        )),
    }
}

/// Markdownを旧版と同じ構造のHTML断片に変換する
pub fn to_html(source: &str) -> String {
    let (fm, body) = split_front_matter(source);
    let headings = heading_slugs(body);
    let mut heading_index = 0;
    let mut html = String::new();
    if let Some(fm) = fm {
        html.push_str("<pre class=\"hljs\"><code>");
        html.push_str(&escape_html(fm));
        html.push_str("</code></pre>");
    }

    let events: Vec<Event> = Parser::new_ext(body, parser_options()).collect();
    let mut code: Option<(String, String)> = None;
    let mut radio_group = 0;
    let mut dd_start = false;
    let mut in_table_head = false;
    let mut table_aligns: Vec<pulldown_cmark::Alignment> = Vec::new();
    let mut cell_index = 0;
    let mut image_alt: Option<String> = None;
    let mut i = 0;
    while i < events.len() {
        let event = &events[i];
        i += 1;
        if let Some((_, ref mut buf)) = code {
            match event {
                Event::Text(t) => {
                    buf.push_str(t);
                    continue;
                }
                Event::End(TagEnd::CodeBlock) => {
                    let (lang, text) = code.take().unwrap();
                    if lang == "mermaid" {
                        match crate::preview::mermaid_svg_string(&text) {
                            Some(svg) => html.push_str(&format!("<div class=\"mermaid-container\">{}</div>\n", svg)),
                            None => html.push_str(&format!(
                                "<div class=\"mermaid-container\"><pre class=\"mermaid-error\"><code>{}</code></pre></div>\n",
                                escape_html(&text)
                            )),
                        }
                    } else {
                        html.push_str(&format!("<pre class=\"hljs\"><code>{}</code></pre>\n", escape_html(&text)));
                    }
                    continue;
                }
                _ => continue,
            }
        }
        if let Some(ref mut alt) = image_alt {
            match event {
                Event::Text(t) | Event::Code(t) => alt.push_str(t),
                Event::End(TagEnd::Image) => {
                    html.push_str(&escape_html(alt));
                    html.push_str("\">");
                    image_alt = None;
                }
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    // 段落が[TOC]だけなら目次に置き換える
                    if let (Some(Event::Text(t)), Some(Event::End(TagEnd::Paragraph))) = (events.get(i), events.get(i + 1)) {
                        let t = t.trim();
                        if (t == "[TOC]" || t == "[toc]") && !headings.is_empty() {
                            html.push_str(&toc_html(&headings));
                            i += 2;
                            continue;
                        }
                    }
                    html.push_str("<p>");
                }
                Tag::Heading { level, .. } => {
                    let slug = headings.get(heading_index).map(|h| h.2.clone()).unwrap_or_default();
                    heading_index += 1;
                    html.push_str(&format!("<h{} id=\"{}\">", heading_level(*level), escape_html(&slug)));
                }
                Tag::BlockQuote(_) => html.push_str("<blockquote>\n"),
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    code = Some((lang, String::new()));
                }
                Tag::List(Some(1)) => html.push_str("<ol>\n"),
                Tag::List(Some(start)) => html.push_str(&format!("<ol start=\"{}\">\n", start)),
                Tag::List(None) => html.push_str("<ul>\n"),
                Tag::Item => {
                    if matches!(events.get(i), Some(Event::TaskListMarker(_)))
                        || matches!((events.get(i), events.get(i + 1)), (Some(Event::Start(Tag::Paragraph)), Some(Event::TaskListMarker(_))))
                    {
                        html.push_str("<li class=\"task-list-item\">");
                    } else {
                        html.push_str("<li>");
                    }
                }
                Tag::FootnoteDefinition(name) => {
                    html.push_str(&format!("<div class=\"footnote-item\" id=\"fn-{}\"><sup>{}</sup> ", escape_html(name), escape_html(name)));
                }
                Tag::DefinitionList => html.push_str("<dl>\n"),
                Tag::DefinitionListTitle => {
                    radio_group += 1;
                    html.push_str("<dt>");
                }
                Tag::DefinitionListDefinition => {
                    // フォーム記法かどうかは最初のテキストで決まる
                    let first = events[i..].iter().find_map(|e| match e {
                        Event::Text(t) => Some(t.to_string()),
                        Event::End(TagEnd::DefinitionListDefinition) => Some(String::new()),
                        _ => None,
                    });
                    match first.as_deref().and_then(|t| form_prefix_html(t, radio_group)) {
                        Some((_, _, true)) => html.push_str("<dd class=\"deflist-task-item deflist-form-item\">"),
                        Some((_, _, false)) => html.push_str("<dd class=\"deflist-task-item\">"),
                        None => html.push_str("<dd>"),
                    }
                    dd_start = true;
                }
                Tag::Table(aligns) => {
                    table_aligns = aligns.clone();
                    html.push_str("<table>\n");
                }
                Tag::TableHead => {
                    in_table_head = true;
                    cell_index = 0;
                    html.push_str("<thead>\n<tr>\n");
                }
                Tag::TableRow => {
                    cell_index = 0;
                    html.push_str("<tr>\n");
                }
                Tag::TableCell => {
                    let align = match table_aligns.get(cell_index) {
                        Some(pulldown_cmark::Alignment::Left) => " style=\"text-align:left\"",
                        Some(pulldown_cmark::Alignment::Center) => " style=\"text-align:center\"",
                        Some(pulldown_cmark::Alignment::Right) => " style=\"text-align:right\"",
                        _ => "",
                    };
                    html.push_str(&format!("<{}{}>", if in_table_head { "th" } else { "td" }, align));
                }
                Tag::Emphasis => html.push_str("<em>"),
                Tag::Strong => html.push_str("<strong>"),
                Tag::Strikethrough => html.push_str("<s>"),
                Tag::Superscript => html.push_str("<sup>"),
                Tag::Subscript => html.push_str("<sub>"),
                Tag::Link { dest_url, title, .. } => {
                    let title = if title.is_empty() { String::new() } else { format!(" title=\"{}\"", escape_html(title)) };
                    html.push_str(&format!("<a href=\"{}\"{}>", escape_html(dest_url), title));
                }
                Tag::Image { dest_url, .. } => {
                    html.push_str(&format!("<img src=\"{}\" alt=\"", escape_html(dest_url)));
                    image_alt = Some(String::new());
                }
                Tag::HtmlBlock | Tag::MetadataBlock(_) => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => html.push_str("</p>\n"),
                TagEnd::Heading(level) => html.push_str(&format!("</h{}>\n", heading_level(*level))),
                TagEnd::BlockQuote(_) => html.push_str("</blockquote>\n"),
                TagEnd::CodeBlock => {}
                TagEnd::List(true) => html.push_str("</ol>\n"),
                TagEnd::List(false) => html.push_str("</ul>\n"),
                TagEnd::Item => html.push_str("</li>\n"),
                TagEnd::FootnoteDefinition => html.push_str("</div>\n"),
                TagEnd::DefinitionList => html.push_str("</dl>\n"),
                TagEnd::DefinitionListTitle => html.push_str("</dt>\n"),
                TagEnd::DefinitionListDefinition => {
                    dd_start = false;
                    html.push_str("</dd>\n");
                }
                TagEnd::Table => html.push_str("</tbody>\n</table>\n"),
                TagEnd::TableHead => {
                    in_table_head = false;
                    html.push_str("</tr>\n</thead>\n<tbody>\n");
                }
                TagEnd::TableRow => html.push_str("</tr>\n"),
                TagEnd::TableCell => {
                    cell_index += 1;
                    html.push_str(if in_table_head { "</th>\n" } else { "</td>\n" });
                }
                TagEnd::Emphasis => html.push_str("</em>"),
                TagEnd::Strong => html.push_str("</strong>"),
                TagEnd::Strikethrough => html.push_str("</s>"),
                TagEnd::Superscript => html.push_str("</sup>"),
                TagEnd::Subscript => html.push_str("</sub>"),
                TagEnd::Link => html.push_str("</a>"),
                TagEnd::Image | TagEnd::HtmlBlock | TagEnd::MetadataBlock(_) => {}
            },
            Event::Text(t) => {
                if dd_start {
                    dd_start = false;
                    if let Some((prefix, rest, _)) = form_prefix_html(t, radio_group) {
                        html.push_str(&prefix);
                        if !rest.is_empty() {
                            html.push_str("<label>");
                            push_text_html(&mut html, rest);
                            html.push_str("</label>");
                        }
                        continue;
                    }
                }
                push_text_html(&mut html, t);
            }
            Event::Code(t) => html.push_str(&format!("<code>{}</code>", escape_html(t))),
            // 旧版はhtml:falseのため生HTMLはエスケープして表示する
            Event::Html(t) | Event::InlineHtml(t) => html.push_str(&escape_html(t)),
            Event::InlineMath(t) => match crate::preview::math_svg_string(t, false) {
                Some(svg) => html.push_str(&format!("<span class=\"katex\">{}</span>", svg)),
                None => html.push_str(&escape_html(t)),
            },
            Event::DisplayMath(t) => match crate::preview::math_svg_string(t, true) {
                Some(svg) => html.push_str(&format!("<span class=\"katex-display\"><span class=\"katex\">{}</span></span>", svg)),
                None => html.push_str(&escape_html(t)),
            },
            Event::FootnoteReference(name) => {
                html.push_str(&format!("<sup class=\"footnote-ref\"><a href=\"#fn-{}\">[{}]</a></sup>", escape_html(name), escape_html(name)));
            }
            // 旧版のbreaks:trueに合わせ、段落内の改行は強制改行にする
            Event::SoftBreak | Event::HardBreak => html.push_str("<br>\n"),
            Event::Rule => html.push_str("<hr>\n"),
            Event::TaskListMarker(checked) => {
                html.push_str(&format!(
                    "<input class=\"task-list-item-checkbox\" type=\"checkbox\"{}> ",
                    if *checked { " checked" } else { "" }
                ));
            }
        }
    }
    html
}

static RE_FRONT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\A---[\s\S]*?---\n?").unwrap());
static RE_HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^#{1,6}\s+").unwrap());
static RE_IMAGE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"!\[[^\]]*\]\([^)]*\)").unwrap());
static RE_LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]*)\]\([^)]*\)").unwrap());
static RE_INLINE_CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"`[^`]+`").unwrap());
static RE_EMPHASIS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[*_~]{1,3}").unwrap());
static RE_UL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*[-*+]\s+").unwrap());
static RE_OL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*\d+\.\s+").unwrap());
static RE_QUOTE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*>\s+").unwrap());
static RE_TABLE_SEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^[-:| ]+$").unwrap());
static RE_BLANK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{2,}").unwrap());

/// 同じ長さのバッククォート列で囲まれたコードブロックを取り除く
fn strip_fenced(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`' {
            let mut run = 0;
            while i + run < chars.len() && chars[i + run] == '`' {
                run += 1;
            }
            if run >= 3 {
                let fence: Vec<char> = std::iter::repeat('`').take(run).collect();
                let mut j = i + run;
                let mut close = None;
                while j + run <= chars.len() {
                    if chars[j..j + run] == fence[..] {
                        close = Some(j);
                        break;
                    }
                    j += 1;
                }
                if let Some(j) = close {
                    i = j + run;
                    continue;
                }
            }
            out.extend(chars[i..i + run].iter());
            i += run;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// 旧版のステータスバーと同じ手順でMarkdown記法を取り除く
fn strip_markdown(md: &str) -> String {
    let s = RE_FRONT.replace(md, "");
    let s = RE_HEADING.replace_all(&s, "");
    let s = RE_IMAGE.replace_all(&s, "");
    let s = RE_LINK.replace_all(&s, "$1");
    let s = strip_fenced(&s);
    let s = RE_INLINE_CODE.replace_all(&s, "");
    let s = RE_EMPHASIS.replace_all(&s, "");
    let s = RE_UL.replace_all(&s, "");
    let s = RE_OL.replace_all(&s, "");
    let s = RE_QUOTE.replace_all(&s, "");
    let s = s.replace('|', " ");
    let s = RE_TABLE_SEP.replace_all(&s, "");
    let s = RE_BLANK.replace_all(&s, "\n");
    s.trim().to_string()
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x3000..=0x9FFF | 0xF900..=0xFAFF | 0xFF66..=0xFF9F)
}

/// 旧版のステータスバーと同じ規則で文字数・単語数・読了分数を数える
pub fn stats(source: &str) -> (usize, usize, f64) {
    let text = strip_markdown(source);
    let chars = text.encode_utf16().count();
    let cjk = text.chars().filter(|c| is_cjk(*c)).count();
    let without_cjk: String = text.chars().map(|c| if is_cjk(c) { ' ' } else { c }).collect();
    let latin = without_cjk.split_whitespace().count();
    let words = latin + cjk;
    let minutes = if words == 0 { 0.0 } else { latin as f64 / 230.0 + cjk as f64 / 500.0 };
    (chars, words, minutes)
}

/// 数値に3桁ごとの区切りを入れる
pub fn group_digits(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
