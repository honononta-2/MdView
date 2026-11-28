/// 旧版のmain.cssとmarkdown.cssから、エクスポート対象のセレクタに当たる規則を抜き出したもの
const BASE_CSS: &str = r#"
:root[data-theme="light"] { --bg-primary: #ffffff; --bg-secondary: #f6f8fa; --text-primary: #24292f; --text-secondary: #57606a; --border-color: #d0d7de; --link-color: #0969da; --code-bg: #f6f8fa; --titlebar-bg: #f6f8fa; --titlebar-border: #d0d7de; --find-highlight: #fff176; --find-highlight-active: #f9a825; --font-mono: ui-monospace, SFMono-Regular, 'SF Mono', Menlo, Consolas, 'Liberation Mono', monospace; --danger-color: #d1242f; --danger-color-subtle: #d1242f15; }
:root[data-theme="dark"] { --bg-primary: #0d1117; --bg-secondary: #161b22; --text-primary: #e6edf3; --text-secondary: #8b949e; --border-color: #30363d; --link-color: #58a6ff; --code-bg: #161b22; --titlebar-bg: #161b22; --titlebar-border: #30363d; --find-highlight: #564800; --find-highlight-active: #7a6400; --font-mono: ui-monospace, SFMono-Regular, 'SF Mono', Menlo, Consolas, 'Liberation Mono', monospace; --danger-color: #f85149; --danger-color-subtle: #f8514920; }
body { font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', 'Noto Sans', Helvetica, Arial, sans-serif; }
#content mark:not(.find-highlight) { background: rgba(255, 235, 59, 0.4); color: inherit; border-radius: 2px; padding: 0.1em 0.2em; }
:root[data-theme="dark"] #content mark:not(.find-highlight) { background: rgba(255, 235, 59, 0.25); }
#content { padding: 24px 32px; max-width: 900px; margin: 0 auto; width: 100%; }
#content h1, #content h2, #content h3, #content h4, #content h5, #content h6 { margin-top: 24px; margin-bottom: 16px; font-weight: 600; line-height: 1.25; }
#content h1 { font-size: 2em; padding-bottom: 0.3em; border-bottom: 1px solid var(--border-color); }
#content h2 { font-size: 1.5em; padding-bottom: 0.3em; border-bottom: 1px solid var(--border-color); }
#content h3 { font-size: 1.25em; }
#content h4 { font-size: 1em; }
#content p { margin-bottom: 16px; line-height: 1.6; }
#content a { color: var(--link-color); text-decoration: none; }
#content a:hover { text-decoration: underline; }
#content ul, #content ol { margin-bottom: 16px; padding-left: 2em; }
#content li { margin-bottom: 4px; line-height: 1.6; }
#content li + li { margin-top: 4px; }
#content blockquote { margin-bottom: 16px; padding: 0 1em; color: var(--text-secondary); border-left: 3px solid var(--border-color); }
#content pre { margin-bottom: 16px; padding: 16px; overflow-x: auto; font-size: 85%; line-height: 1.45; background: var(--code-bg); border-radius: 6px; border: 1px solid var(--border-color); }
#content pre code { background: none; border: none; padding: 0; font-size: inherit; }
#content code { padding: 0.2em 0.4em; margin: 0; font-size: 85%; background: var(--code-bg); border-radius: 3px; font-family: var(--font-mono); }
#content table { margin-bottom: 16px; border-collapse: collapse; width: 100%; overflow: auto; }
#content table th, #content table td { padding: 6px 13px; border: 1px solid var(--border-color); }
#content table th { font-weight: 600; background: var(--bg-secondary); }
#content table tr:nth-child(2n) { background: var(--bg-secondary); }
#content hr { height: 2px; margin: 24px 0; background: var(--border-color); border: none; }
#content img { max-width: 100%; height: auto; }
#content .task-list-item { list-style: none; margin-left: -1.5em; }
#content .task-list-item input[type='checkbox'] { margin-right: 0.5em; }
#content dl { margin-bottom: 16px; }
#content dt { margin-top: 12px; font-weight: 600; line-height: 1.6; }
#content dd { margin-left: 2em; margin-bottom: 4px; line-height: 1.6; }
#content dd.deflist-task-item { list-style: none; }
#content dd.deflist-task-item input[type='checkbox'] { margin-right: 0.5em; }
#content dd.deflist-form-item input[type='radio'] { margin-right: 0.5em; cursor: pointer; }
#content dd.deflist-form-item .deflist-text-input { font-size: 0.9em; font-family: inherit; padding: 2px 8px; border: 1px solid var(--border-color); border-radius: 4px; background: transparent; color: var(--text-primary); min-width: 200px; max-width: 100%; line-height: 1.4; }
#content dd.deflist-form-item .deflist-text-input:focus { outline: none; border-color: var(--link-color); box-shadow: 0 0 0 1px var(--link-color); }
#content .toc { background: var(--bg-secondary); border: 1px solid var(--border-color); border-radius: 6px; padding: 12px 24px; margin-bottom: 16px; width: fit-content; }
#content .toc ul { list-style: none; padding-left: 0; margin: 0; }
#content .toc ul ul { padding-left: 1.5em; }
#content .toc li { margin-bottom: 2px; line-height: 1.6; }
#content .toc a { color: var(--text-primary); text-decoration: none; }
#content .toc a:hover { color: var(--link-color); text-decoration: underline; }
#content pre.hljs { background: var(--code-bg); }
.code-block-wrapper { position: relative; }
.mermaid-container { margin-bottom: 16px; text-align: center; overflow-x: auto; }
.mermaid-container svg { max-width: 100%; height: auto; }
.mermaid-error { color: var(--danger-color); border-color: var(--danger-color); }
#content .footnotes-sep { margin-top: 24px; }
#content section.footnotes { font-size: 0.875em; color: var(--text-secondary); }
#content section.footnotes ol { padding-left: 2em; }
#content section.footnotes li { margin-bottom: 4px; line-height: 1.6; }
.katex-display { display: block; text-align: center; margin: 16px 0; }
.katex-display > .katex { overflow-x: auto; overflow-y: hidden; padding: 2px 0; }
.katex svg { vertical-align: middle; }
"#;

/// 単一ファイルのHTML文書を作る
pub fn build_html(markdown: &str, title: &str, styled: bool, dark: bool) -> String {
    let body = crate::markdown::to_html(markdown);
    let theme = if dark { "dark" } else { "light" };
    let css = if styled { BASE_CSS } else { "" };
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"{theme}\">\n<head>\n<meta charset=\"UTF-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:;\">\n<title>{title}</title>\n<style>\n{css}\nbody {{ overflow: auto; }}\n</style>\n</head>\n<body>\n<div id=\"content\">\n{body}\n</div>\n</body>\n</html>",
        theme = theme,
        title = crate::markdown::escape_html(title),
        css = css,
        body = body
    )
}
