use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Parser, Tag, TagEnd};
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime, Duration};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst::{Library, LibraryExt, World};
use typst_kit::fonts::FontStore;
use typst_pdf::PdfOptions;

use crate::commands::validate_path;
use crate::markdown::{self, FormPrefix};

static FONT_STORE: OnceLock<FontStore> = OnceLock::new();

fn font_store() -> &'static FontStore {
    FONT_STORE.get_or_init(|| {
        let mut store = FontStore::new();
        store.extend(typst_kit::fonts::system());
        store.extend(typst_kit::fonts::embedded());
        store
    })
}

/// メモリ上の仮想アセットのみを参照するTypst World実装
struct PdfWorld {
    library: LazyHash<Library>,
    main_id: FileId,
    source: Source,
    virtual_files: HashMap<String, Bytes>,
}

impl PdfWorld {
    fn new(markup: String, virtual_files: HashMap<String, Bytes>) -> Self {
        let main_id = FileId::new(RootedPath::new(
            VirtualRoot::Project,
            VirtualPath::new("main.typ").expect("valid virtual path"),
        ));
        let source = Source::new(main_id, markup);
        Self {
            library: LazyHash::new(Library::builder().build()),
            main_id,
            source,
            virtual_files,
        }
    }
}

impl World for PdfWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        font_store().book()
    }

    fn main(&self) -> FileId {
        self.main_id
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main_id {
            Ok(self.source.clone())
        } else {
            Err(FileError::NotFound(PathBuf::from(id.vpath().get_with_slash())))
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        let key = id.vpath().get_without_slash().replace('\\', "/");
        self.virtual_files
            .get(&key)
            .cloned()
            .ok_or_else(|| FileError::NotFound(PathBuf::from(id.vpath().get_with_slash())))
    }

    fn font(&self, index: usize) -> Option<Font> {
        font_store().font(index)
    }

    fn today(&self, _offset: Option<Duration>) -> Option<Datetime> {
        None
    }
}

/// Typstマークアップの制御文字をエスケープする
fn escape_typst(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' | '#' | '$' | '*' | '_' | '`' | '<' | '>' | '@' | '[' | ']' | '~' | '=' | '/' | '-' | '+' | '"' | '\'' => {
                out.push('\\');
                out.push(c);
            }
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

/// Typst文字列リテラル内の文字をエスケープする
fn escape_typst_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

/// 素のURLと==mark==を処理しながらTypstマークアップへ書き出す
fn push_text_typst(out: &mut String, text: &str) {
    let mut rest = text;
    while let Some(open) = rest.find("==") {
        let after = &rest[open + 2..];
        match after.find("==") {
            Some(close) if close > 0 => {
                push_linkified_typst(out, &rest[..open]);
                out.push_str("#highlight(fill: rgb(\"#ffeb3b66\"))[");
                push_linkified_typst(out, &after[..close]);
                out.push(']');
                rest = &after[close + 2..];
            }
            _ => break,
        }
    }
    push_linkified_typst(out, rest);
}

fn push_linkified_typst(out: &mut String, text: &str) {
    let mut last = 0;
    for m in markdown::URL_RE.find_iter(text) {
        out.push_str(&escape_typst(&text[last..m.start()]));
        let url = m.as_str();
        out.push_str(&format!(
            "#link(\"{}\")[{}]",
            escape_typst_string(url),
            escape_typst(url)
        ));
        last = m.end();
    }
    out.push_str(&escape_typst(&text[last..]));
}

/// data: URIを(拡張子, バイト列)へデコードする
fn decode_data_uri(uri: &str) -> Option<(&'static str, Vec<u8>)> {
    let rest = uri.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let is_base64 = meta.ends_with(";base64");
    let mime = meta.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let ext = match mime.as_str() {
        "image/png" => "png",
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        _ => return None,
    };
    let bytes = if is_base64 {
        decode_base64(payload)?
    } else {
        percent_decode(payload)
    };
    Some((ext, bytes))
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn percent_decode(input: &str) -> Vec<u8> {
    let raw = input.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' && i + 2 < raw.len() {
            if let Ok(hex) = std::str::from_utf8(&raw[i + 1..i + 3]) {
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    out.push(byte);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

fn heading_num(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn is_safe_link(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") || url.starts_with("tel:")
}

struct TableBuilder {
    aligns: Vec<Alignment>,
    header: Vec<String>,
    rows: Vec<Vec<String>>,
    current_row: Vec<String>,
    current_cell: String,
    in_head: bool,
}

impl TableBuilder {
    fn new(aligns: Vec<Alignment>) -> Self {
        Self {
            aligns,
            header: Vec::new(),
            rows: Vec::new(),
            current_row: Vec::new(),
            current_cell: String::new(),
            in_head: false,
        }
    }

    fn finish(self) -> String {
        let cols = self
            .aligns
            .len()
            .max(self.header.len())
            .max(self.rows.iter().map(|r| r.len()).max().unwrap_or(0));
        if cols == 0 {
            return String::new();
        }
        let align_expr = (0..cols)
            .map(|i| match self.aligns.get(i) {
                Some(Alignment::Center) => "center",
                Some(Alignment::Right) => "right",
                _ => "left",
            })
            .collect::<Vec<_>>()
            .join(", ");
        let mut out = format!(
            "\n#block(breakable: true, above: 8pt, below: 10pt)[#table(\n  columns: {},\n  align: ({}),\n  stroke: 0.5pt + luma(208),\n  inset: (x: 8pt, y: 5pt),\n  fill: (_, y) => if y == 0 or calc.rem(y, 2) == 0 {{ luma(246) }},\n",
            cols, align_expr
        );
        if !self.header.is_empty() {
            out.push_str("  table.header(");
            for i in 0..cols {
                let cell = self.header.get(i).map(|s| s.as_str()).unwrap_or("");
                out.push_str(&format!("[#strong[{}]], ", cell));
            }
            out.push_str("),\n");
        }
        for row in &self.rows {
            out.push_str("  ");
            for i in 0..cols {
                let cell = row.get(i).map(|s| s.as_str()).unwrap_or("");
                out.push_str(&format!("[{}], ", cell));
            }
            out.push('\n');
        }
        out.push_str(")]\n\n");
        out
    }
}

struct ListState {
    ordered: bool,
    next_index: u64,
}

const TYPST_PREAMBLE: &str = r##"#set page(paper: "a4", margin: 15mm)
#set text(
  font: (
    "Hiragino Sans",
    "Hiragino Kaku Gothic ProN",
    "Yu Gothic UI",
    "Yu Gothic",
    "Meiryo",
    "Noto Sans CJK JP",
    "Noto Sans JP",
    "Segoe UI",
    "Helvetica Neue",
    "Arial",
    "Libertinus Serif",
  ),
  size: 10pt,
  fill: rgb("#24292f"),
)
#set par(leading: 0.7em, spacing: 0.9em)
#show link: set text(fill: rgb("#0969da"))
#show heading: set block(sticky: true, above: 1.3em, below: 0.6em)
#show heading.where(level: 1): it => block(sticky: true, above: 1.4em, below: 0.7em, width: 100%, stroke: (bottom: 0.75pt + rgb("#d0d7de")), inset: (bottom: 4pt), text(size: 1.75em, weight: "bold", it.body))
#show heading.where(level: 2): it => block(sticky: true, above: 1.3em, below: 0.6em, width: 100%, stroke: (bottom: 0.5pt + rgb("#d0d7de")), inset: (bottom: 3pt), text(size: 1.35em, weight: "bold", it.body))
#show heading.where(level: 3): set text(size: 1.15em, weight: "bold")
#show heading.where(level: 4): set text(size: 1.0em, weight: "bold")
#show raw.where(block: false): it => box(fill: rgb("#f6f8fa"), inset: (x: 3pt, y: 1pt), outset: (y: 1pt), radius: 2pt, text(font: ("SF Mono", "Menlo", "Consolas", "Hiragino Sans", "Yu Gothic UI", "Meiryo", "DejaVu Sans Mono"), size: 0.88em, it))
#show raw.where(block: true): it => block(breakable: false, width: 100%, fill: rgb("#f6f8fa"), stroke: 0.5pt + rgb("#d0d7de"), inset: 9pt, radius: 4pt, text(font: ("SF Mono", "Menlo", "Consolas", "Hiragino Sans", "Yu Gothic UI", "Meiryo", "DejaVu Sans Mono"), size: 0.85em, it))

"##;

/// Markdown本文をTypstマークアップと仮想アセット群へ変換する
fn markdown_to_typst(source: &str) -> (String, HashMap<String, Bytes>) {
    let (fm, body) = markdown::split_front_matter(source);
    let headings = markdown::heading_slugs(body);
    let mut out = String::from(TYPST_PREAMBLE);
    let mut virtual_files: HashMap<String, Bytes> = HashMap::new();
    let mut asset_seq: usize = 0;

    if let Some(fm) = fm {
        out.push_str(&format!("#raw(block: true, \"{}\")\n\n", escape_typst_string(fm)));
    }

    let events: Vec<Event> = Parser::new_ext(body, markdown::parser_options()).collect();
    let mut code: Option<(String, String)> = None;
    let mut image: Option<(String, String)> = None;
    let mut link_stack: Vec<bool> = Vec::new();
    let mut list_stack: Vec<ListState> = Vec::new();
    let mut table: Option<TableBuilder> = None;
    let mut in_table_cell = false;
    let mut dd_start = false;
    let mut i = 0;

    // 現在の出力先バッファを返す
    macro_rules! target {
        () => {
            if in_table_cell {
                &mut table.as_mut().unwrap().current_cell
            } else {
                &mut out
            }
        };
    }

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
                        if let Some(svg) = crate::preview::mermaid_svg_string(&text) {
                            asset_seq += 1;
                            let path = format!("v/mermaid_{}.svg", asset_seq);
                            virtual_files.insert(path.clone(), Bytes::new(svg.into_bytes()));
                            target!().push_str(&format!(
                                "\n#align(center, block(breakable: false, inset: (y: 4pt), image(\"/{}\")))\n\n",
                                path
                            ));
                        } else {
                            target!().push_str(&format!(
                                "\n#raw(block: true, \"{}\")\n\n",
                                escape_typst_string(&text)
                            ));
                        }
                    } else {
                        target!().push_str(&format!(
                            "\n#raw(block: true, \"{}\")\n\n",
                            escape_typst_string(text.trim_end_matches('\n'))
                        ));
                    }
                    continue;
                }
                _ => continue,
            }
        }

        if let Some((_, ref mut alt)) = image {
            match event {
                Event::Text(t) | Event::Code(t) => {
                    alt.push_str(t);
                    continue;
                }
                Event::End(TagEnd::Image) => {
                    let (url, alt) = image.take().unwrap();
                    if let Some((ext, bytes)) = decode_data_uri(&url) {
                        asset_seq += 1;
                        let path = format!("v/img_{}.{}", asset_seq, ext);
                        virtual_files.insert(path.clone(), Bytes::new(bytes));
                        target!().push_str(&format!("#image(\"/{}\")", path));
                    } else if !alt.is_empty() {
                        target!().push_str(&format!("[{}]", escape_typst(&alt)));
                    }
                    continue;
                }
                _ => continue,
            }
        }

        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    if let (Some(Event::Text(t)), Some(Event::End(TagEnd::Paragraph))) = (events.get(i), events.get(i + 1)) {
                        let trimmed = t.trim();
                        if (trimmed == "[TOC]" || trimmed == "[toc]") && !headings.is_empty() {
                            let min = headings.iter().map(|h| h.0).min().unwrap_or(1);
                            out.push_str("\n#block(breakable: false, fill: rgb(\"#f6f8fa\"), stroke: 0.5pt + rgb(\"#d0d7de\"), inset: 10pt, radius: 4pt)[\n");
                            for (level, text, _, _) in &headings {
                                let indent = level.saturating_sub(min) as f32 * 1.2;
                                out.push_str(&format!(
                                    "  #pad(left: {}em, bottom: 2pt)[{}]\n",
                                    indent,
                                    escape_typst(text)
                                ));
                            }
                            out.push_str("]\n\n");
                            i += 2;
                            continue;
                        }
                    }
                }
                Tag::Heading { level, .. } => {
                    out.push_str(&format!("\n#heading(level: {})[", heading_num(*level)));
                }
                Tag::BlockQuote(_) => {
                    out.push_str("\n#block(inset: (left: 10pt, y: 2pt), stroke: (left: 2.5pt + rgb(\"#d0d7de\")), text(fill: rgb(\"#57606a\"))[\n");
                }
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or("").to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    code = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    list_stack.push(ListState {
                        ordered: start.is_some(),
                        next_index: start.unwrap_or(1),
                    });
                }
                Tag::Item => {
                    let depth = list_stack.len().saturating_sub(1);
                    let is_task = matches!(events.get(i), Some(Event::TaskListMarker(_)))
                        || matches!(
                            (events.get(i), events.get(i + 1)),
                            (Some(Event::Start(Tag::Paragraph)), Some(Event::TaskListMarker(_)))
                        );
                    let marker = if is_task {
                        String::new()
                    } else if let Some(state) = list_stack.last_mut() {
                        if state.ordered {
                            let n = state.next_index;
                            state.next_index += 1;
                            format!("{}. ", n)
                        } else {
                            "• ".to_string()
                        }
                    } else {
                        "• ".to_string()
                    };
                    let indent = (depth as f32 + 1.0) * 1.2;
                    out.push_str(&format!("#pad(left: {}em, bottom: 3pt)[{}", indent, marker));
                }
                Tag::FootnoteDefinition(name) => {
                    out.push_str(&format!(
                        "\n#block(above: 4pt, below: 4pt, text(size: 8.5pt, fill: rgb(\"#57606a\"))[#super[{}] ",
                        escape_typst(name)
                    ));
                }
                Tag::DefinitionList => {
                    out.push('\n');
                }
                Tag::DefinitionListTitle => {
                    out.push_str("#block(above: 8pt, below: 2pt, strong[");
                }
                Tag::DefinitionListDefinition => {
                    dd_start = true;
                    out.push_str("#pad(left: 1.6em, bottom: 3pt)[");
                }
                Tag::Table(aligns) => {
                    table = Some(TableBuilder::new(aligns.clone()));
                }
                Tag::TableHead => {
                    if let Some(t) = table.as_mut() {
                        t.in_head = true;
                        t.current_row.clear();
                    }
                }
                Tag::TableRow => {
                    if let Some(t) = table.as_mut() {
                        t.current_row.clear();
                    }
                }
                Tag::TableCell => {
                    if let Some(t) = table.as_mut() {
                        t.current_cell.clear();
                        in_table_cell = true;
                    }
                }
                Tag::Emphasis => target!().push_str("#emph["),
                Tag::Strong => target!().push_str("#strong["),
                Tag::Strikethrough => target!().push_str("#strike["),
                Tag::Superscript => target!().push_str("#super["),
                Tag::Subscript => target!().push_str("#sub["),
                Tag::Link { dest_url, .. } => {
                    if is_safe_link(dest_url) {
                        target!().push_str(&format!("#link(\"{}\")[", escape_typst_string(dest_url)));
                        link_stack.push(true);
                    } else {
                        link_stack.push(false);
                    }
                }
                Tag::Image { dest_url, .. } => {
                    image = Some((dest_url.to_string(), String::new()));
                }
                Tag::HtmlBlock | Tag::MetadataBlock(_) => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph => {
                    if list_stack.is_empty() && !in_table_cell {
                        out.push_str("\n\n");
                    } else {
                        target!().push_str(" \\\n");
                    }
                }
                TagEnd::Heading(_) => out.push_str("]\n\n"),
                TagEnd::BlockQuote(_) => out.push_str("\n])\n\n"),
                TagEnd::CodeBlock => {}
                TagEnd::List(_) => {
                    list_stack.pop();
                    if list_stack.is_empty() {
                        out.push('\n');
                    }
                }
                TagEnd::Item => out.push_str("]\n"),
                TagEnd::FootnoteDefinition => out.push_str("])\n"),
                TagEnd::DefinitionList => out.push('\n'),
                TagEnd::DefinitionListTitle => out.push_str("])\n"),
                TagEnd::DefinitionListDefinition => {
                    dd_start = false;
                    out.push_str("]\n");
                }
                TagEnd::Table => {
                    if let Some(t) = table.take() {
                        out.push_str(&t.finish());
                    }
                }
                TagEnd::TableHead => {
                    if let Some(t) = table.as_mut() {
                        t.header = std::mem::take(&mut t.current_row);
                        t.in_head = false;
                    }
                }
                TagEnd::TableRow => {
                    if let Some(t) = table.as_mut() {
                        let row = std::mem::take(&mut t.current_row);
                        t.rows.push(row);
                    }
                }
                TagEnd::TableCell => {
                    in_table_cell = false;
                    if let Some(t) = table.as_mut() {
                        let cell = std::mem::take(&mut t.current_cell);
                        t.current_row.push(cell);
                    }
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Superscript | TagEnd::Subscript => {
                    target!().push(']');
                }
                TagEnd::Link => {
                    if link_stack.pop().unwrap_or(false) {
                        target!().push(']');
                    }
                }
                TagEnd::Image | TagEnd::HtmlBlock | TagEnd::MetadataBlock(_) => {}
            },
            Event::Text(t) => {
                if dd_start {
                    dd_start = false;
                    if let Some(prefix) = markdown::parse_form_prefix(t) {
                        let dst = target!();
                        let input_box = |value: &str, label: &str| {
                            let content = if value.is_empty() { label } else { value };
                            let fill = if value.is_empty() { "rgb(\"#8b949e\")" } else { "rgb(\"#24292f\")" };
                            format!(
                                "#box(stroke: 0.5pt + rgb(\"#d0d7de\"), inset: (x: 5pt, y: 1.5pt), radius: 2pt, text(fill: {}, [{}]))",
                                fill,
                                escape_typst(content)
                            )
                        };
                        match prefix {
                            FormPrefix::Checkbox { checked, rest } => {
                                dst.push_str(if checked { "☑ " } else { "☐ " });
                                push_text_typst(dst, rest);
                            }
                            FormPrefix::Radio { checked, rest } => {
                                dst.push_str(if checked { "◉ " } else { "○ " });
                                push_text_typst(dst, rest);
                            }
                            FormPrefix::TextInput { value, label } => {
                                dst.push_str(&input_box(&value, label));
                            }
                            FormPrefix::RadioTextInput { checked, value, label } => {
                                dst.push_str(if checked { "◉ " } else { "○ " });
                                dst.push_str(&input_box(&value, label));
                            }
                        }
                        continue;
                    }
                }
                push_text_typst(target!(), t);
            }
            Event::Code(t) => {
                target!().push_str(&format!("#raw(\"{}\")", escape_typst_string(t)));
            }
            Event::Html(t) | Event::InlineHtml(t) => {
                target!().push_str(&escape_typst(t));
            }
            Event::InlineMath(t) => {
                if let Some(svg) = crate::preview::math_svg_string(t, false) {
                    asset_seq += 1;
                    let path = format!("v/math_{}.svg", asset_seq);
                    virtual_files.insert(path.clone(), Bytes::new(svg.into_bytes()));
                    target!().push_str(&format!("#box(baseline: 20%, image(\"/{}\", height: 1.15em))", path));
                } else {
                    target!().push_str(&escape_typst(t));
                }
            }
            Event::DisplayMath(t) => {
                if let Some(svg) = crate::preview::math_svg_string(t, true) {
                    asset_seq += 1;
                    let path = format!("v/math_{}.svg", asset_seq);
                    virtual_files.insert(path.clone(), Bytes::new(svg.into_bytes()));
                    target!().push_str(&format!(
                        "\n#align(center, block(breakable: false, inset: (y: 4pt), image(\"/{}\")))\n\n",
                        path
                    ));
                } else {
                    target!().push_str(&escape_typst(t));
                }
            }
            Event::FootnoteReference(name) => {
                target!().push_str(&format!("#super[\\[{}\\]]", escape_typst(name)));
            }
            Event::SoftBreak | Event::HardBreak => {
                target!().push_str(" \\\n");
            }
            Event::Rule => {
                out.push_str("\n#line(length: 100%, stroke: 1pt + rgb(\"#d0d7de\"))\n\n");
            }
            Event::TaskListMarker(checked) => {
                target!().push_str(if *checked { "☑ " } else { "☐ " });
            }
        }
    }

    (out, virtual_files)
}

/// MarkdownをTypstでPDFに変換して書き出す
pub fn export_pdf(markdown: &str, output_path: &str) -> Result<(), String> {
    let output = validate_path(output_path)?;
    let (markup, virtual_files) = markdown_to_typst(markdown);
    let world = PdfWorld::new(markup, virtual_files);
    let document = typst::compile(&world).output.map_err(|errs| {
        errs.into_iter()
            .map(|e| e.message.to_string())
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    let bytes = typst_pdf::pdf(&document, &PdfOptions::default()).map_err(|errs| {
        errs.into_iter()
            .map(|e| e.message.to_string())
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    std::fs::write(&output, bytes).map_err(|e| format!("Failed to write PDF: {}", e))
}
