//! Markdown to ANSI. comrak parses the input (CommonMark + GFM and the
//! extensions enabled in `options`); this module walks the resulting AST and
//! paints each node with the theme colors.

use crate::rb::{self, c, uncolor, PAD, XC};
use crate::{expand_path, file_join, log, which, App, Links, Sect, ERROR, INFO};
use comrak::nodes::{AstNode, ListDelimType, ListType, NodeValue, TableAlignment};
use comrak::{parse_document, Arena, Options};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::ThemeSet;
use syntect::parsing::SyntaxSet;
use syntect::util::{as_24_bit_terminal_escaped, LinesWithEndings};
use unicode_width::UnicodeWidthStr;

type Node<'a> = &'a AstNode<'a>;

const DEFAULT_SYNTAX_THEME: &str = "base16-ocean.dark";

/// Parser options: CommonMark, GFM and the extensions mdless renders.
pub fn options(app: &App) -> Options<'static> {
    let mut o = Options::default();
    let e = &mut o.extension;
    e.strikethrough = true;
    e.table = true;
    e.autolink = app.opts.autolink;
    e.tasklist = true;
    e.footnotes = true;
    e.inline_footnotes = true;
    e.superscript = true;
    e.highlight = true;
    e.description_lists = true;
    e.front_matter_delimiter = Some("---".into());
    e.alerts = true;
    e.math_dollars = true;
    e.shortcodes = true;
    e.wikilinks_title_after_pipe = app.opts.wiki_links;
    o
}

/// Display width, ignoring ANSI escapes.
pub fn vis(s: &str) -> usize {
    uncolor(s).width()
}

/// Word-wrap ANSI text to `width` columns. Every output line starts with the
/// escape in effect where it begins and ends with a reset, so callers can
/// prefix lines (quote markers, list indents) without bleeding colors.
pub fn wrap(s: &str, width: usize) -> String {
    let esc = re!(r"\x1b\[[\d;]*m");
    let mut out = vec![];
    let mut active = String::new();
    for hard in s.split('\n') {
        let mut line = active.clone();
        let mut w = 0;
        for (i, word) in hard.split(' ').enumerate() {
            let ww = vis(word);
            if i > 0 {
                if w > 0 && w + 1 + ww > width {
                    out.push(format!("{}{XC}", line.trim_end_matches(' ')));
                    line = active.clone();
                    w = 0;
                } else {
                    line.push(' ');
                    w += 1;
                }
            }
            line += word;
            w += ww;
            if let Some(m) = esc.find_iter(word).flatten().last() {
                active = m.as_str().to_string();
            }
        }
        out.push(format!("{}{XC}", line.trim_end_matches(' ')));
    }
    out.join("\n")
}

/// Text content of a node, without markup.
fn plain(n: Node) -> String {
    let mut s = String::new();
    for d in n.descendants() {
        match &d.data().value {
            NodeValue::Text(t) => s += t,
            NodeValue::Code(c) => s += &c.literal,
            NodeValue::Math(m) => s += &m.literal,
            NodeValue::ShortCode(sc) => s += &sc.emoji,
            NodeValue::SoftBreak | NodeValue::LineBreak => s.push(' '),
            _ => {}
        }
    }
    s
}

fn heading_level(n: Node) -> Option<u8> {
    match &n.data().value {
        NodeValue::Heading(h) => Some(h.level),
        _ => None,
    }
}

/// (`#` * level, title) for every heading, in document order.
pub fn headers(app: &App, input: &str) -> Vec<(String, String)> {
    let arena = Arena::new();
    let root = parse_document(&arena, input, &options(app));
    root.descendants().filter_map(|n| heading_level(n).map(|l| ("#".repeat(l as usize), plain(n)))).collect()
}

/// Top-level blocks to render: all of them, or only the requested sections
/// (a heading plus everything up to the next heading of the same or higher level).
fn select<'a>(app: &App, root: Node<'a>) -> Vec<Node<'a>> {
    let all: Vec<Node> = root.children().collect();
    let Some(sects) = &app.opts.section else { return all };
    let heads: Vec<Node<'a>> = root.descendants().filter(|n| heading_level(n).is_some()).collect();
    let mut out = vec![];
    for sect in sects {
        let hit = |b: Node<'a>| match sect {
            Sect::Num(n) => {
                let i = if *n >= 1 { Some((*n - 1) as usize) } else { heads.len().checked_sub((1 - *n) as usize) };
                i.and_then(|i| heads.get(i)).is_some_and(|h| std::ptr::eq(*h, b))
            }
            Sect::Str(s) => rb::is_match(&rb::to_rx(s), &plain(b).to_lowercase()),
        };
        let mut level = None;
        for &b in &all {
            if let Some(l) = heading_level(b) {
                match level {
                    Some(top) if l <= top => break,
                    None if hit(b) => level = Some(l),
                    _ => {}
                }
            }
            if level.is_some() {
                out.push(b);
            }
        }
    }
    out
}

fn syntaxes() -> &'static SyntaxSet {
    static S: OnceLock<SyntaxSet> = OnceLock::new();
    S.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn themes() -> &'static ThemeSet {
    static T: OnceLock<ThemeSet> = OnceLock::new();
    T.get_or_init(ThemeSet::load_defaults)
}

/// Prefix the first line with `first` and the others with `rest`.
fn indent(body: &str, first: &str, rest: &str) -> String {
    body.split('\n')
        .enumerate()
        .map(|(i, l)| match (i, l.is_empty()) {
            (0, _) => format!("{first}{l}"),
            (_, true) => String::new(),
            _ => format!("{rest}{l}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl App {
    pub fn color(&self, key: &str) -> String {
        crate::theme::color(self.theme(), key, ("", ""))
    }

    fn tstr(&self, path: &[&str]) -> String {
        crate::theme::to_s(crate::theme::get(self.theme(), path))
    }

    fn pad_char(&self) -> char {
        if self.opts.nbsp_padding { PAD } else { ' ' }
    }

    pub fn render_markdown(&self, input: &str) -> String {
        let arena = Arena::new();
        let root = parse_document(&arena, input, &options(self));
        let mut r = R {
            app: self,
            width: self.cols.max(10) as usize,
            base: self.color("text"),
            stack: vec![],
            refs: vec![],
            nlinks: 0,
            notes: root
                .children()
                .filter_map(|n| match &n.data().value {
                    NodeValue::FootnoteDefinition(d) => Some((d.name.clone(), plain(n).trim().to_string())),
                    _ => None,
                })
                .collect(),
        };
        let mut out = vec![];
        for b in select(self, root) {
            let mut s = r.block(b);
            if self.opts.links == Links::Paragraph && !r.refs.is_empty() {
                s += &format!("\n\n{}", r.refs.join("\n"));
                r.refs.clear();
            }
            if !s.is_empty() {
                out.push(s);
            }
        }
        if !self.opts.inline_footnotes {
            let mut seen = vec![];
            for n in root.descendants() {
                if let NodeValue::FootnoteReference(f) = &n.data().value {
                    if !seen.iter().any(|(ix, _)| *ix == f.ix) {
                        seen.push((f.ix, f.name.clone()));
                    }
                }
            }
            seen.sort();
            if !seen.is_empty() {
                out.push(seen.iter().map(|(ix, name)| r.note(*ix, name)).collect::<Vec<_>>().join("\n"));
            }
        }
        if !r.refs.is_empty() {
            out.push(r.refs.join("\n"));
        }
        out.join("\n\n")
    }

    /// console.rb exec_available: a path relative to cwd, or on $PATH.
    fn exec_available(&self, cli: &str) -> bool {
        let p = expand_path(cli);
        if Path::new(&p).exists() {
            crate::is_executable(Path::new(&p))
        } else {
            which(cli).is_some()
        }
    }

    fn chafa_format(&self) -> [&'static str; 2] {
        let term = std::env::var("TERM").unwrap_or_default();
        let program =
            format!("{} {}", std::env::var("TERM_PROGRAM").unwrap_or_default(), std::env::var("TERMINAL_PROGRAM").unwrap_or_default())
                .to_lowercase();
        if std::env::var_os("KITTY_PID").is_some() || term.contains("kitty") || program.contains("kitty") {
            ["-f", "kitty"]
        } else if program.contains("iterm") {
            ["-f", "iterm"]
        } else {
            ["-f", "sixels"]
        }
    }

    /// Draw an image with imgcat/chafa (`-i`/`-I`); None if it can't be shown.
    fn render_image(&self, link: &str, title: &str, alt: &str) -> Option<String> {
        let (imgcat, chafa) = (self.exec_available("imgcat"), self.exec_available("chafa"));
        if !(imgcat || chafa) || !self.opts.local_images {
            return None;
        }
        log(INFO, if imgcat { "Using imgcat for image rendering" } else { "Using chafa for image rendering" });
        let pre = if alt.is_empty() { String::new() } else { format!("    {}[{}]\n", c(&["d", "blue"]), alt.trim()) };
        let post = if title.is_empty() { String::new() } else { format!("\n    {}-- {title} --", c(&["b", "blue"])) };
        let img = if link.starts_with("http") {
            if !self.opts.remote_images {
                return None;
            }
            if imgcat { remote_imgcat(link)? } else { remote_chafa(link, self.chafa_format()) }
        } else {
            let path = if rb::is_match(re!(r"^[~/]"), link) {
                expand_path(link)
            } else if let Some(f) = &self.file {
                file_join(&expand_path(&crate::dirname(f)), link)
            } else {
                link.to_string()
            };
            if !Path::new(&path).exists() {
                return None;
            }
            if imgcat {
                output(Command::new("imgcat").arg(&path))
            } else {
                output(Command::new("chafa").args(self.chafa_format()).arg(&path))
            }
        };
        Some(format!("{pre}{img}{post}"))
    }
}

/// Rendering state for one document.
struct R<'a> {
    app: &'a App,
    width: usize,
    /// style of running text in the current block
    base: String,
    /// active inline styles, innermost last
    stack: Vec<String>,
    /// reference-style link definitions not printed yet
    refs: Vec<String>,
    nlinks: usize,
    /// footnote name => text
    notes: Vec<(String, String)>,
}

impl<'a> R<'a> {
    fn col(&self, key: &str) -> String {
        self.app.color(key)
    }

    /// Reset, then return to the enclosing style.
    fn restore(&self) -> String {
        format!("{XC}{}", self.stack.last().unwrap_or(&self.base))
    }

    // ------------------------------------------------------------ inlines

    fn inlines(&mut self, n: Node) -> String {
        n.children().map(|c| self.inline(c)).collect()
    }

    /// Children of `n` in `style`, between `pre` and `post`.
    fn span(&mut self, style: String, n: Node, pre: &str, post: &str) -> String {
        self.stack.push(style.clone());
        let inner = self.inlines(n);
        self.stack.pop();
        format!("{style}{pre}{inner}{post}{}", self.restore())
    }

    fn inline(&mut self, n: Node) -> String {
        let value = n.data().value.clone();
        let o = &self.app.opts;
        match value {
            NodeValue::Text(t) => self.text(&t),
            NodeValue::SoftBreak => if o.preserve_linebreaks { "\n" } else { " " }.into(),
            NodeValue::LineBreak => "\n".into(),
            NodeValue::Code(code) => {
                let (m, ch) = (self.col("code_span marker"), self.app.tstr(&["code_span", "character"]));
                format!("{m}{ch}{}{}{m}{ch}{}", self.col("code_span color"), code.literal, self.restore())
            }
            NodeValue::Emph(_) => {
                let ch = self.app.tstr(&["emphasis", "italic_character"]);
                self.span(self.col("emphasis italic"), n, &ch, &ch)
            }
            NodeValue::Strong(_) => {
                let ch = self.app.tstr(&["emphasis", "bold_character"]);
                self.span(self.col("emphasis bold"), n, &ch, &ch)
            }
            NodeValue::Strikethrough(_) => self.span(self.col("deletion"), n, "", ""),
            NodeValue::Highlight => self.span(self.col("highlight"), n, "", ""),
            NodeValue::Superscript => self.span(self.col("super"), n, "^", ""),
            NodeValue::Link(l) => self.link(n, &l.url, &l.title),
            NodeValue::Image(l) => self.image(n, &l.url, &l.title),
            NodeValue::WikiLink(_) => {
                let b = self.col("link brackets");
                let t = self.span(self.col("link text"), n, "", "");
                format!("{b}[[{t}{b}]]{}", self.restore())
            }
            NodeValue::FootnoteReference(f) => format!("{}[^{}]{}", self.col("footnote title"), f.ix, self.restore()),
            NodeValue::ShortCode(s) => s.emoji,
            NodeValue::Math(m) => {
                let (open, close) = match (m.display_math, m.dollar_math) {
                    (true, _) => ("$$", "$$"),
                    (_, true) => ("$", "$"),
                    _ => ("$`", "`$"),
                };
                let br = self.col("math brackets");
                format!("{br}{open}{}{}{br}{close}{}", self.col("math equation"), m.literal, self.restore())
            }
            NodeValue::HtmlInline(h) | NodeValue::Raw(h) => format!("{}{h}{}", self.col("html color"), self.restore()),
            _ => self.inlines(n),
        }
    }

    /// Text, with @tags highlighted when asked for.
    fn text(&self, t: &str) -> String {
        let o = &self.app.opts;
        if !(o.at_tags || o.taskpaper.truthy()) {
            return t.to_string();
        }
        let (tc, vc, back) = (self.col("at_tags tag"), self.col("at_tags value"), self.restore());
        rb::gsub(re!(r#"(?<pre>^|\s)(?<tag>@[^ \]:;.?!,("'\n]+)(?:\((?<value>[^)\n]*)\))?"#), t, |m| {
            let value = m.name("value").map_or(String::new(), |v| format!("({vc}{}{tc})", v.as_str()));
            format!("{}{tc}{}{value}{back}", rb::g(m, "pre"), rb::g(m, "tag"))
        })
    }

    fn title(t: &str) -> String {
        if t.is_empty() { String::new() } else { format!(" \"{t}\"") }
    }

    /// Next reference number, recording its definition line.
    fn add_ref(&mut self, url: &str, title: &str, url_color: &str) -> usize {
        self.nlinks += 1;
        let (b, t) = (self.col("link brackets"), self.col("link text"));
        self.refs.push(format!("{b}[{t}{}{b}]:{} {url_color}{url}{}{XC}", self.nlinks, self.col("text"), Self::title(title)));
        self.nlinks
    }

    fn by_reference(&self) -> bool {
        matches!(self.app.opts.links, Links::Reference | Links::Paragraph)
    }

    fn link(&mut self, n: Node, url: &str, title: &str) -> String {
        let (b, u) = (self.col("link brackets"), self.col("link url"));
        let text = plain(n);
        if url == text || url.strip_prefix("mailto:") == Some(&text) {
            return format!("{b}<{u}{text}{b}>{}", self.restore());
        }
        let inner = self.span(self.col("link text"), n, "", "");
        if self.by_reference() {
            let i = self.add_ref(url, title, &u);
            format!("{b}[{inner}{b}][{u}{i}{b}]{}", self.restore())
        } else {
            format!("{b}[{inner}{b}]({u}{url}{}{b}){}", Self::title(title), self.restore())
        }
    }

    fn image(&mut self, n: Node, url: &str, title: &str) -> String {
        let alt = plain(n);
        if let Some(img) = self.app.render_image(url, title, &alt) {
            return format!("{img}{}", self.restore());
        }
        let (bang, b, t, u) = (self.col("image bang"), self.col("image brackets"), self.col("image title"), self.col("image url"));
        if self.by_reference() {
            let i = self.add_ref(url, title, &u);
            format!("{bang}!{b}[{t}{alt}{b}][{}{i}{b}]{}", self.col("link url"), self.restore())
        } else {
            format!("{bang}!{b}[{t}{alt}{b}]({u}{url}{}{b}){}", Self::title(title), self.restore())
        }
    }

    fn note(&self, ix: u32, name: &str) -> String {
        let text = self.notes.iter().find(|(n, _)| n == name).map_or("", |(_, t)| t.as_str());
        format!(
            "{b}[{}^{}{ix}{b}]:{} {text}{XC}",
            self.col("footnote caret"),
            self.col("footnote title"),
            self.col("footnote note"),
            b = self.col("footnote brackets"),
        )
    }

    // ------------------------------------------------------------- blocks

    fn blocks(&mut self, n: Node, sep: &str) -> String {
        n.children().map(|c| self.block(c)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(sep)
    }

    /// Render children with a narrower width and another text style.
    fn nested(&mut self, n: Node, less: usize, base: String, sep: &str) -> String {
        let (w, b) = (self.width, std::mem::replace(&mut self.base, base));
        self.width = w.saturating_sub(less).max(10);
        let out = self.blocks(n, sep);
        (self.width, self.base) = (w, b);
        out
    }

    fn block(&mut self, n: Node) -> String {
        let value = n.data().value.clone();
        match value {
            NodeValue::FrontMatter(raw) => self.front_matter(&raw),
            NodeValue::Paragraph => self.paragraph(n),
            NodeValue::Heading(h) => self.heading(n, h.level),
            NodeValue::BlockQuote | NodeValue::MultilineBlockQuote(_) => self.quote(n, None),
            NodeValue::Alert(a) => self.quote(n, Some(a.title.clone().unwrap_or_else(|| a.alert_type.default_title().to_string()))),
            NodeValue::List(l) => self.list(n, l.list_type, l.start, l.delimiter, l.tight),
            NodeValue::CodeBlock(cb) => self.code_block(&cb.literal, cb.info.split_whitespace().next().unwrap_or("")),
            NodeValue::MathBlock(m) => {
                let (br, eq) = (self.col("math brackets"), self.col("math equation"));
                let body: Vec<String> = m.literal.trim_end().lines().map(|l| format!("{eq}{l}{XC}")).collect();
                format!("{br}$${XC}\n{}\n{br}$${XC}", body.join("\n"))
            }
            NodeValue::HtmlBlock(h) => {
                let hc = self.col("html color");
                h.literal.trim_end().lines().map(|l| format!("{hc}{l}{XC}")).collect::<Vec<_>>().join("\n")
            }
            NodeValue::ThematicBreak(_) => format!("{}{}{XC}", self.col("hr color"), "_".repeat(self.width)),
            NodeValue::Table(t) => self.table(n, &t.alignments),
            NodeValue::DescriptionList => self.description_list(n),
            NodeValue::FootnoteDefinition(_) | NodeValue::LinkReferenceDefinition(_) => String::new(),
            _ => self.blocks(n, "\n\n"),
        }
    }

    fn paragraph(&mut self, n: Node) -> String {
        self.stack.clear();
        let body = self.inlines(n);
        let mut out = wrap(&format!("{}{body}", self.base), self.width);
        if self.app.opts.inline_footnotes {
            for d in n.descendants() {
                if let NodeValue::FootnoteReference(f) = &d.data().value {
                    out += &format!("\n\n{}", self.note(f.ix, &f.name));
                }
            }
        }
        out
    }

    fn heading(&mut self, n: Node, level: u8) -> String {
        let h = format!("h{level}");
        let hc = self.col(&format!("{h} color"));
        self.stack = vec![hc.clone()];
        let text = self.inlines(n);
        self.stack.clear();
        let mut pad = String::new();
        if level <= 2 {
            let ch = match crate::theme::get(self.app.theme(), &[&h, "pad_char"]) {
                Some(v @ serde_yaml::Value::String(_)) => crate::theme::to_s(Some(v)),
                _ => if level == 1 { "=" } else { "-" }.to_string(),
            };
            let len = vis(&text) + 1;
            if len < self.width {
                pad = format!("{}{}", self.col(&format!("{h} pad")), ch.repeat(self.width - len));
            }
        }
        format!("{hc}{text} {pad}{XC}")
    }

    fn quote(&mut self, n: Node, title: Option<String>) -> String {
        let (mc, ch) = (self.col("blockquote marker color"), self.app.tstr(&["blockquote", "marker", "character"]));
        let mut body = self.nested(n, 2, self.col("blockquote color"), "\n\n");
        if let Some(t) = title {
            body = format!("{mc}{}{t}{XC}\n{body}", c(&["b"]));
        }
        body.split('\n').map(|l| format!("{mc}{ch}{XC}{}{l}", if l.is_empty() { "" } else { " " })).collect::<Vec<_>>().join("\n")
    }

    fn list(&mut self, n: Node, kind: ListType, start: usize, delim: ListDelimType, tight: bool) -> String {
        let sep = if tight { "\n" } else { "\n\n" };
        let mut items = vec![];
        for (i, item) in n.children().enumerate() {
            let (mut marker, mut w) = match kind {
                ListType::Bullet => {
                    let ch = self.app.tstr(&["list", "ul_char"]).trim().to_string();
                    (format!("{}{ch}", self.col("list bullet")), ch.width())
                }
                ListType::Ordered => {
                    let num = format!("{}{}", start + i, if delim == ListDelimType::Paren { ')' } else { '.' });
                    (format!("{}{num}", self.col("list number")), num.len())
                }
            };
            if let NodeValue::TaskItem(t) = &item.data().value {
                marker += &format!(" {}[{}]", self.col("list bullet"), if t.symbol.is_some() { 'x' } else { ' ' });
                w += 4;
            }
            let body = self.nested(item, w + 1, self.col("list color"), sep);
            items.push(indent(&body, &format!("{marker}{XC} "), &" ".repeat(w + 1)));
        }
        items.join(sep)
    }

    fn highlight(&self, code: &str, lang: &str) -> Option<Vec<String>> {
        let ss = syntaxes();
        let syntax = if lang.is_empty() { ss.find_syntax_by_first_line(code)? } else { ss.find_syntax_by_token(lang)? };
        let name = self.app.tstr(&["code_block", "syntax_theme"]);
        let ts = themes();
        let theme = ts.themes.get(&name).or_else(|| {
            log(ERROR, &format!("Invalid syntax theme {name}, defaulting to {DEFAULT_SYNTAX_THEME}"));
            ts.themes.get(DEFAULT_SYNTAX_THEME)
        })?;
        let mut h = HighlightLines::new(syntax, theme);
        LinesWithEndings::from(code)
            .map(|l| h.highlight_line(l, ss).ok().map(|r| as_24_bit_terminal_escaped(&r, false).replace('\n', "")))
            .collect()
    }

    fn code_block(&mut self, code: &str, lang: &str) -> String {
        let code = code.replace('\t', "    ");
        let code = code.strip_suffix('\n').unwrap_or(&code);
        let lines: Vec<&str> = code.split('\n').collect();
        let longest = (lines.iter().map(|l| l.width()).max().unwrap_or(0) + 4).min(self.width);
        let hl = if self.app.opts.syntax_higlight { self.highlight(code, lang) } else { None };
        let (marker, ch, color, border) = (
            self.col("code_block marker"),
            self.app.tstr(&["code_block", "character"]),
            self.col("code_block color"),
            self.col("code_block border"),
        );
        let pad = self.app.pad_char().to_string();
        let body: Vec<String> = lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let text = hl.as_ref().and_then(|h| h.get(i)).map_or(l.to_string(), |h| format!("{h}{color}"));
                let s = format!("{marker}{ch}{color}{text}");
                format!("{s}{}{XC}", pad.repeat(longest.saturating_sub(vis(&s))))
            })
            .collect();
        let top = if lang.is_empty() {
            "-".repeat(longest)
        } else {
            format!("--[ {lang} ]{}", "-".repeat(longest.saturating_sub(6 + lang.width())))
        };
        format!("{border}{top}{XC}\n{}\n{border}{}{XC}", body.join("\n"), "-".repeat(longest))
    }

    fn table(&mut self, n: Node, aligns: &[TableAlignment]) -> String {
        let (border, header, color, divider) =
            (self.col("table border"), self.col("table header"), self.col("table color"), self.col("table divider"));
        let mut rows: Vec<(bool, Vec<String>)> = vec![];
        for row in n.children() {
            let head = matches!(&row.data().value, NodeValue::TableRow(r) if r.header);
            let base = if head { &header } else { &color };
            self.stack = vec![base.clone()];
            let cells = row.children().map(|cell| format!("{base}{}", self.inlines(cell))).collect();
            rows.push((head, cells));
        }
        self.stack.clear();
        let mut widths = vec![3; aligns.len()];
        for (_, cells) in &rows {
            for (j, cell) in cells.iter().enumerate().take(widths.len()) {
                widths[j] = widths[j].max(vis(cell));
            }
        }
        let bar = format!("{border}|");
        let render_row = |cells: &[String]| {
            let mut s = bar.clone();
            for (j, w) in widths.iter().enumerate() {
                let cell = cells.get(j).map_or("", String::as_str);
                let p = w - vis(cell);
                let (l, r) = match aligns[j] {
                    TableAlignment::Right => (p, 0),
                    TableAlignment::Center => (p / 2, p - p / 2),
                    _ => (0, p),
                };
                s += &format!(" {}{cell}{}{XC} {bar}", " ".repeat(l), " ".repeat(r));
            }
            s + XC
        };
        let mut rule = bar.clone();
        for (j, w) in widths.iter().enumerate() {
            let (l, r) = match aligns[j] {
                TableAlignment::Left => (':', '-'),
                TableAlignment::Right => ('-', ':'),
                TableAlignment::Center => (':', ':'),
                TableAlignment::None => ('-', '-'),
            };
            rule += &format!("{divider}{l}{}{r}{bar}", "-".repeat(*w));
        }
        rule += XC;
        let mut out = vec![];
        for (i, (head, cells)) in rows.iter().enumerate() {
            out.push(render_row(cells));
            if *head && !rows.get(i + 1).is_some_and(|r| r.0) {
                out.push(rule.clone());
            }
        }
        out.join("\n")
    }

    fn description_list(&mut self, n: Node) -> String {
        let mut out = vec![];
        for item in n.children() {
            for part in item.children() {
                let v = part.data().value.clone();
                match v {
                    NodeValue::DescriptionTerm => out.push(self.nested(part, 0, self.col("dd term"), "\n")),
                    NodeValue::DescriptionDetails => {
                        let body = self.nested(part, 2, self.col("dd color"), "\n\n");
                        out.push(indent(&body, &format!("{}:{XC} ", self.col("dd marker")), "  "));
                    }
                    _ => {}
                }
            }
        }
        out.join("\n")
    }

    /// YAML front matter, boxed in the metadata colors.
    fn front_matter(&self, raw: &str) -> String {
        let (mk, mc) = (self.col("metadata marker"), self.col("metadata color"));
        let pad = self.app.pad_char().to_string();
        let lines: Vec<&str> = raw.trim().lines().filter(|l| !rb::is_match(re!(r"^[-.]{3}\s*$"), l)).collect();
        let long = lines.iter().map(|l| l.width()).max().unwrap_or(0).min(self.width.saturating_sub(3));
        let rule = format!("{mk}{}{XC}", "%".repeat(long + 3));
        let body = lines.iter().map(|l| format!("{mk}%{mc} {l}{} {XC}", pad.repeat(long.saturating_sub(l.width()))));
        std::iter::once(rule.clone()).chain(body).chain(std::iter::once(rule)).collect::<Vec<_>>().join("\n")
    }
}

fn output(cmd: &mut Command) -> String {
    cmd.stdin(Stdio::null())
        .stderr(Stdio::inherit())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn remote_imgcat(url: &str) -> Option<String> {
    let curl = Command::new("curl").args(["-sS", url]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let out = Command::new("imgcat").stdin(curl.stdout?).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn remote_chafa(url: &str, fmt: [&str; 2]) -> String {
    let dir = Path::new(".mdless_tmp");
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::create_dir(dir);
    let _ = Command::new("curl").args(["-SsO", url]).current_dir(dir).stderr(Stdio::null()).status();
    let name = url.rsplit('/').next().unwrap_or(url);
    let img = output(Command::new("chafa").args(fmt).arg(name).current_dir(dir));
    let _ = std::fs::remove_dir_all(dir);
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_keeps_colors_per_line() {
        let s = "\x1b[0;37maaa bbb \x1b[0;1mccc ddd\x1b[0m\x1b[0;37m eee";
        let w = wrap(s, 7);
        let lines: Vec<&str> = w.split('\n').collect();
        assert_eq!(lines.iter().map(|l| uncolor(l)).collect::<Vec<_>>(), ["aaa bbb", "ccc ddd", "eee"]);
        assert!(lines[2].starts_with("\x1b[0;37m"), "{:?}", lines[2]);
        assert!(lines.iter().all(|l| l.ends_with(XC)));
    }
}
