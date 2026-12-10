//! mdless: a pager like less, but for Markdown files.
//! CLI, config and themes follow Brett Terpstra's mdless; Markdown is parsed
//! by comrak (CommonMark + GFM) and rendered in `render`.

#[macro_use]
mod rb;
mod render;
mod taskpaper;
mod theme;

use rb::{c, clen, is_match, lines, strip, uncolor, XC};
use serde_yaml::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{exit, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const CHANGELOG: &str = include_str!("../CHANGELOG.md");

// ------------------------------------------------------------- logger

pub const INFO: u8 = 1;
pub const WARN: u8 = 2;
pub const ERROR: u8 = 3;
static LEVEL: AtomicU8 = AtomicU8::new(WARN);

/// Ruby Logger's default format on $stderr.
pub fn log(sev: u8, msg: &str) {
    if sev < LEVEL.load(Ordering::Relaxed) {
        return;
    }
    let name = ["DEBUG", "INFO", "WARN", "ERROR", "FATAL"][sev as usize];
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = now.as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    eprintln!(
        "{}, [{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06} #{}] {:>5} -- : {msg}",
        &name[..1],
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        now.subsec_micros(),
        std::process::id(),
        name
    );
}

// ------------------------------------------------------------- fs/env helpers

pub fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.is_file() && p.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

/// TTY::Which.which
pub fn which(cmd: &str) -> Option<PathBuf> {
    if cmd.is_empty() {
        return None;
    }
    if cmd.contains('/') {
        let p = PathBuf::from(expand_path(cmd));
        return is_executable(&p).then_some(p);
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(cmd)).find(|p| is_executable(p))
}

/// File.expand_path
pub fn expand_path(p: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let p = if p == "~" {
        home
    } else if let Some(r) = p.strip_prefix("~/") {
        format!("{home}/{r}")
    } else {
        p.to_string()
    };
    let abs = if p.starts_with('/') {
        p
    } else {
        format!("{}/{p}", std::env::current_dir().unwrap_or_default().display())
    };
    let mut parts: Vec<&str> = vec![];
    for seg in abs.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    format!("/{}", parts.join("/"))
}

/// File.dirname
pub fn dirname(p: &str) -> String {
    let t = p.trim_end_matches('/');
    match t.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => t[..i].trim_end_matches('/').to_string(),
        None if p.starts_with('/') => "/".into(),
        None => ".".into(),
    }
}

/// File.join
pub fn file_join(a: &str, b: &str) -> String {
    format!("{}/{}", a.trim_end_matches('/'), b.trim_start_matches('/'))
}

fn basename(p: &str) -> String {
    Path::new(p).file_name().map_or(p.to_string(), |f| f.to_string_lossy().into_owned())
}

fn config_file() -> String {
    format!("{}/config.yml", theme::config_dir())
}

/// TTY::Screen.cols: ioctl on stdout/stdin/stderr, then $COLUMNS, then 80.
fn screen_cols() -> i64 {
    for fd in [1, 0, 2] {
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, &mut ws) } >= 0 && ws.ws_col > 0 {
            return ws.ws_col as i64;
        }
    }
    match std::env::var("COLUMNS") {
        Ok(c) if !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()) && rb::to_i(&c) > 0 => rb::to_i(&c),
        _ => 80,
    }
}

fn run_editor(path: &str) {
    let Ok(editor) = std::env::var("EDITOR") else {
        eprintln!("No $EDITOR defined (RuntimeError)");
        exit(1);
    };
    // ponytail: stdio is inherited so terminal editors work (Ruby captured stdout via backticks)
    let _ = Command::new("sh").arg("-c").arg(format!("{editor} '{path}'")).status();
}

// ------------------------------------------------------------- options

#[derive(Clone, Debug, PartialEq)]
pub enum Sect {
    Num(i64),
    Str(String),
}

impl fmt::Display for Sect {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Sect::Num(n) => write!(f, "{n}"),
            Sect::Str(s) => write!(f, "{s}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Links {
    Inline,
    Reference,
    Paragraph,
    Other(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tp {
    False,
    True,
    Auto,
}

impl Tp {
    pub fn truthy(self) -> bool {
        self != Tp::False
    }
    fn parse(s: &str) -> Tp {
        if is_match(re!(r"^[ty1]"), s) {
            Tp::True
        } else if s.starts_with('a') {
            Tp::Auto
        } else {
            Tp::False
        }
    }
}

/// MDLess.options
pub struct Opts {
    pub color: bool,
    pub local_images: bool,
    pub remote_images: bool,
    pub list: bool,
    pub pager: bool,
    pub section: Option<Vec<Sect>>,
    pub theme: String,
    pub at_tags: bool,
    pub width: i64,
    pub autolink: bool,
    pub inline_footnotes: bool,
    pub links: Links,
    pub preserve_linebreaks: bool,
    pub nbsp_padding: bool,
    pub syntax_higlight: bool,
    pub taskpaper: Tp,
    pub update_config: bool,
    pub update_theme: bool,
    pub wiki_links: bool,
    /// keys from config.yml not handled above, kept when the file is rewritten
    pub extra: BTreeMap<String, Value>,
}

impl Opts {
    /// Config values (symbol keys) with Converter#default applied.
    fn load(cfg: BTreeMap<String, Value>) -> Opts {
        let mut cfg = cfg;
        let mut b = |k: &str, d: bool| match cfg.remove(k) {
            None | Some(Value::Null) => d,
            Some(Value::Bool(v)) => v,
            Some(_) => true,
        };
        let mut o = Opts {
            color: b("color", true),
            local_images: b("local_images", false),
            remote_images: b("remote_images", false),
            list: b("list", false),
            pager: b("pager", true),
            at_tags: b("at_tags", false),
            autolink: b("autolink", true),
            inline_footnotes: b("inline_footnotes", false),
            preserve_linebreaks: b("preserve_linebreaks", true),
            nbsp_padding: b("nbsp_padding", true),
            syntax_higlight: b("syntax_higlight", true),
            update_config: b("update_config", false),
            update_theme: b("update_theme", false),
            wiki_links: b("wiki_links", false),
            section: None,
            theme: String::new(),
            width: 0,
            links: Links::Inline,
            taskpaper: Tp::False,
            extra: BTreeMap::new(),
        };
        cfg.remove("section");
        o.theme = match cfg.remove("theme") {
            None | Some(Value::Null) => "default".into(),
            Some(v) => theme::to_s(Some(&v)),
        };
        o.width = cfg.remove("width").and_then(|v| v.as_i64()).unwrap_or(0);
        o.links = match cfg.remove("links").map(|v| theme::to_s(Some(&v))) {
            None => Links::Inline,
            Some(s) => match s.as_str() {
                ":inline" => Links::Inline,
                ":reference" => Links::Reference,
                ":paragraph" => Links::Paragraph,
                _ => Links::Other(s),
            },
        };
        o.taskpaper = match cfg.remove("taskpaper") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => Tp::False,
            Some(v) => Tp::parse(theme::to_s(Some(&v)).trim_start_matches(':')),
        };
        o.extra = cfg;
        o
    }

    /// YAML.dump of the options hash, as written to config.yml.
    fn dump(&self) -> String {
        let mut m: BTreeMap<String, String> = BTreeMap::new();
        let bools = [
            ("at_tags", self.at_tags),
            ("autolink", self.autolink),
            ("color", self.color),
            ("inline_footnotes", self.inline_footnotes),
            ("local_images", self.local_images),
            ("nbsp_padding", self.nbsp_padding),
            ("pager", self.pager),
            ("preserve_linebreaks", self.preserve_linebreaks),
            ("remote_images", self.remote_images),
            ("syntax_higlight", self.syntax_higlight),
            ("wiki_links", self.wiki_links),
        ];
        for (k, v) in bools {
            m.insert(k.into(), v.to_string());
        }
        let scalar = theme::scalar;
        m.insert(
            "links".into(),
            match &self.links {
                Links::Inline => ":inline".into(),
                Links::Reference => ":reference".into(),
                Links::Paragraph => ":paragraph".into(),
                Links::Other(s) => scalar(&Value::String(s.clone())),
            },
        );
        m.insert(
            "taskpaper".into(),
            match self.taskpaper {
                Tp::False => "false".into(),
                Tp::True => "true".into(),
                Tp::Auto => ":auto".into(),
            },
        );
        m.insert("theme".into(), scalar(&Value::String(self.theme.clone())));
        m.insert("width".into(), "0".into());
        for (k, v) in &self.extra {
            let s = match v {
                Value::Mapping(_) | Value::Sequence(_) => theme::dump(v).trim_start_matches("---").trim_end().to_string(),
                _ => scalar(v),
            };
            m.insert(k.clone(), s);
        }
        let mut out = String::from("---\n");
        for (k, v) in m {
            if v.starts_with('\n') || v.is_empty() {
                out += &format!(":{k}:{v}\n");
            } else {
                out += &format!(":{k}: {v}\n");
            }
        }
        out
    }
}

fn read_config(path: &str) -> BTreeMap<String, Value> {
    let Ok(text) = std::fs::read_to_string(path) else { return BTreeMap::new() };
    match serde_yaml::from_str::<Value>(&text) {
        Ok(Value::Mapping(m)) => m
            .into_iter()
            .map(|(k, v)| (theme::to_s(Some(&k)).trim_start_matches(':').to_string(), v))
            .collect(),
        _ => BTreeMap::new(),
    }
}

// ------------------------------------------------------------- app state

/// The MDLess module state plus the Console renderer's state.
pub struct App {
    pub opts: Opts,
    pub cols: i64,
    pub file: Option<String>,
    theme: std::cell::OnceCell<Value>,
}

impl App {
    pub fn theme(&self) -> &Value {
        self.theme.get_or_init(|| theme::load_theme(&self.opts.theme))
    }

    /// String#color (string.rb)
    fn s_color(&self, key: &str) -> String {
        theme::color(self.theme(), key, ("!", "@"))
    }

    /// Converter#list_headers
    fn list_headers(&self, headers: &[(String, String)]) -> String {
        let mut last_level = 0i64;
        let len = (headers.len() + 1).to_string().len();
        headers
            .iter()
            .enumerate()
            .map(|(idx, h)| {
                let mut level = h.0.len() as i64 - 1;
                if level - 1 > last_level {
                    level = last_level + 1;
                }
                last_level = level;
                let subdoc = match level {
                    0 => "",
                    1 => "- ",
                    2 => "+ ",
                    3 => "* ",
                    _ => "  ",
                };
                format!(
                    "{}{:>len$}: {}{}{}{subdoc}{}{XC}",
                    c(&["magenta"]),
                    idx + 1,
                    c(&["x", "black"]),
                    ".".repeat(level.max(0) as usize),
                    c(&["x", "yellow"]),
                    strip(&h.1),
                )
            })
            .collect::<Vec<_>>()
            .join(&format!("\n{XC}"))
    }

    /// YAML header of TaskPaper input, boxed in the metadata colors.
    fn tp_color_meta(&self, text: &str) -> String {
        let input = re!(r"^[ \t]+$").replace_all(text, "").into_owned();
        let pad = if self.opts.nbsp_padding { rb::PAD.to_string() } else { " ".into() };
        let first_line = input.split('\n').next().unwrap_or("");
        if !is_match(re!(r"(?i)^---[ \t]*?$"), first_line) {
            return input;
        }
        let Some(m) = rb::caps(re!(r"(?i)^---[ \t]*\n(?<content>[\s\S]*?)\n[-.]{3}[ \t]*\n"), &input) else { return input };
        log(INFO, "Processing YAML Header");
        let ls = lines(rb::g(&m, "content"));
        let long = ls.iter().map(|l| clen(l)).max().unwrap_or(0) as i64;
        let long = if long < self.cols { long + 1 } else { self.cols };
        let (mk, mc) = (self.s_color("metadata marker"), self.s_color("metadata color"));
        let body = ls
            .iter()
            .map(|line| {
                let mut l = format!("{mk}%{mc}{}{XC}", rb::sub_str(re!(r"^(.*?:)[ \t]+(\S)"), line, r"\1 \2"));
                let n = long - clen(strip(&uncolor(&l))) as i64;
                if n > 0 {
                    l += &rb::rep(&pad, n);
                }
                l + XC
            })
            .collect::<Vec<_>>()
            .join("\n");
        let r = m.get(0).unwrap();
        format!("{}{body}{XC}\n{}", &input[..r.start()], &input[r.end()..])
    }

    /// String#highlight_tags (string.rb)
    fn s_highlight_tags(&self, input: &str) -> String {
        let (tag, value) = (self.s_color("at_tags tag"), self.s_color("at_tags value"));
        rb::gsub_lcc(
            re!(r#"(?<pre>\s|m)(?<tag>@[^ \]:;.?!,("'\n]+)(?:(?<lparen>\()(?<value>.*?)(?<rparen>\)))?(?=[ ;!,.?]|$)"#),
            input,
            |m, last| {
                format!(
                    "{}{tag}{}{}{value}{}{tag}{}{XC}{last}",
                    rb::g(m, "pre"),
                    rb::g(m, "tag"),
                    rb::g(m, "lparen"),
                    rb::g(m, "value"),
                    rb::g(m, "rparen")
                )
            },
        )
    }

    fn detect_taskpaper(&mut self, input: &str) {
        if self.opts.taskpaper == Tp::Auto {
            self.opts.taskpaper = if self.is_taskpaper(input) {
                log(INFO, "TaskPaper detected");
                Tp::True
            } else {
                Tp::False
            };
        }
    }

    /// Body of the per-file / stdin processing in Converter#initialize.
    fn process(&mut self, input: &str) -> String {
        if self.opts.list {
            if self.opts.taskpaper.truthy() {
                self.list_projects(input)
            } else {
                self.list_headers(&render::headers(self, input))
            }
        } else if self.opts.taskpaper.truthy() {
            let input = self.tp_color_meta(input);
            let input = self.tp_highlight(&input);
            clean_markers(&self.s_highlight_tags(&input))
        } else {
            self.render_markdown(input)
        }
    }
}

// ------------------------------------------------------------- CLI

const HELP: &str = r#"mdless VERSION (CommonMark/GFM; after Brett Terpstra's mdless)

> Usage: mdless [options] [path]

    -c, --[no-]color                 Colorize output (default on)
    -d, --debug LEVEL                Level of debug messages to output (1-4, 4 to see all messages)
    -h, --help                       Display this screen
    -i, --images=TYPE                Include [local|remote (both)|none] images in output (requires chafa or imgcat, default none).
    -I, --all-images                 Include local and remote images in output (requires imgcat or chafa)
    -l, --list                       List headers in document and exit
    -p, --[no-]pager                 Formatted output to pager (default on)
    -P                               Disable pager (same as --no-pager)
    -s, --section=NUMBER[,NUMBER]    Output only a headline-based section of the input (numeric from --list or text match)
    -t, --theme=THEME_NAME           Specify an alternate color theme to load
    -@, --[no-]at-tags               Highlight @tags and values in the document
    -v, --version                    Display version number
    -w, --width=COLUMNS              Column width to format for (default: 0 -> terminal width)
        --[no-]autolink              Convert bare URLs and emails to <links>
        --config                     Open the config file in default editor
        --changes                    Open the changelog to see recent updates
        --edit-theme                 Open the default/specified theme in default editor, populating a new theme if needed. Use after --theme in the command.
        --[no-]inline-footnotes      Display footnotes immediately after the paragraph that references them
        --links=FORMAT               Link style ([*inline, reference, paragraph], "paragraph" will position reference links after each paragraph)
        --[no-]linebreaks            Preserve line breaks
        --[no-]nbsp-padding          Pad code blocks and metadata headers with non-breaking spaces (default true; disable for clipboard-safe yank+paste in terminal multiplexers)
        --[no-]syntax                Syntax highlight code blocks (default on)
        --taskpaper=OPTION           Highlight TaskPaper format (true|false|auto)
        --update-config, --update_config
                                     Update the configuration file with new keys and current command line options
        --update-theme               Update the current theme file with all available keys
        --[no-]wiki-links            Highlight [[wiki links]]
"#;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Flag,
    Bool,
    Arg,
}

/// (short, long names, kind); index is the switch id.
const SWITCHES: &[(Option<char>, &[&str], Kind)] = &[
    (Some('c'), &["color"], Kind::Bool),
    (Some('d'), &["debug"], Kind::Arg),
    (Some('h'), &["help"], Kind::Flag),
    (Some('i'), &["images"], Kind::Arg),
    (Some('I'), &["all-images"], Kind::Flag),
    (Some('l'), &["list"], Kind::Flag),
    (Some('p'), &["pager"], Kind::Bool),
    (Some('P'), &[], Kind::Flag),
    (Some('s'), &["section"], Kind::Arg),
    (Some('t'), &["theme"], Kind::Arg),
    (Some('@'), &["at-tags"], Kind::Bool),
    (Some('v'), &["version"], Kind::Flag),
    (Some('w'), &["width"], Kind::Arg),
    (None, &["autolink"], Kind::Bool),
    (None, &["config"], Kind::Flag),
    (None, &["changes"], Kind::Flag),
    (None, &["edit-theme"], Kind::Flag),
    (None, &["inline-footnotes"], Kind::Bool),
    (None, &["links"], Kind::Arg),
    (None, &["linebreaks"], Kind::Bool),
    (None, &["nbsp-padding"], Kind::Bool),
    (None, &["syntax"], Kind::Bool),
    (None, &["taskpaper"], Kind::Arg),
    (None, &["update-config", "update_config"], Kind::Flag),
    (None, &["update-theme"], Kind::Flag),
    (None, &["wiki-links"], Kind::Bool),
];

fn opt_error(msg: &str) -> ! {
    eprintln!("error: {msg}");
    exit(1)
}

/// Resolve a long option (OptionParser: exact name, else unique prefix).
fn resolve_long(name: &str, shown: &str) -> (usize, bool) {
    let mut cands: Vec<(String, usize, bool)> = vec![];
    for (i, (_, longs, kind)) in SWITCHES.iter().enumerate() {
        for l in *longs {
            cands.push((l.to_string(), i, true));
            if *kind == Kind::Bool {
                cands.push((format!("no-{l}"), i, false));
            }
        }
    }
    if let Some((_, i, v)) = cands.iter().find(|(n, _, _)| n == name) {
        return (*i, *v);
    }
    let mut hits: Vec<(usize, bool)> = cands.iter().filter(|(n, _, _)| n.starts_with(name)).map(|(_, i, v)| (*i, *v)).collect();
    hits.dedup();
    match hits.len() {
        1 => hits[0],
        0 => opt_error(&format!("invalid option: {shown}")),
        _ => opt_error(&format!("ambiguous option: {shown}")),
    }
}

fn images_available() -> bool {
    which("imgcat").is_some() || which("chafa").is_some()
}

/// Run one switch handler, in command-line order like OptionParser.
fn handle(app: &mut App, id: usize, on: bool, val: Option<String>) {
    let o = &mut app.opts;
    let val = val.unwrap_or_default();
    match SWITCHES[id].1.first().copied().unwrap_or("P") {
        "color" => o.color = on,
        "debug" => {
            let l = rb::to_i(&val);
            if l > 0 && l < 5 {
                LEVEL.store((5 - l) as u8, Ordering::Relaxed);
            } else {
                println!("Error: Debug level out of range (1-4)");
                exit(1);
            }
        }
        "help" => {
            print!("{}", HELP.replace("VERSION", VERSION));
            exit(0);
        }
        "images" => {
            if images_available() {
                if is_match(re!(r"(?i)^(r|b|a)"), &val) {
                    o.local_images = true;
                    o.remote_images = true;
                } else if is_match(re!(r"(?i)^l"), &val) {
                    o.local_images = true;
                } else if val.starts_with('n') {
                    o.local_images = false;
                    o.remote_images = false;
                }
            } else {
                log(WARN, "images turned on but imgcat/chafa not found");
            }
        }
        "all-images" => {
            if images_available() {
                o.local_images = true;
                o.remote_images = true;
            } else {
                log(WARN, "images turned on but imgcat/chafa not found");
            }
        }
        "list" => o.list = true,
        "pager" => o.pager = on,
        "P" => o.pager = false,
        "section" => {
            o.section = Some(
                rb::split(re!(r" *, *"), &val)
                    .iter()
                    .map(|s| {
                        let s = strip(s);
                        if is_match(re!(r"^\d+$"), s) {
                            Sect::Num(rb::to_i(s))
                        } else {
                            Sect::Str(s.to_string())
                        }
                    })
                    .collect(),
            )
        }
        "theme" => o.theme = val,
        "at-tags" => o.at_tags = on,
        "version" => {
            println!("mdless {VERSION}");
            exit(0);
        }
        "width" => {
            let columns = rb::to_i(&val);
            let cols = screen_cols();
            app.cols = if columns > 2 { columns - 2 } else { cols };
            app.opts.width = if columns > cols { cols - 2 } else { columns - 2 };
        }
        "autolink" => o.autolink = on,
        "config" => run_editor(&expand_path("~/.config/mdless/config.yml")),
        "changes" => {
            let tmp = std::env::temp_dir().join(format!("mdless-CHANGELOG-{}.md", std::process::id()));
            let _ = std::fs::write(&tmp, CHANGELOG);
            let exe = std::env::current_exe().unwrap_or_else(|_| "mdless".into());
            let _ = Command::new(exe).arg("--linebreaks").arg(&tmp).status();
            let _ = std::fs::remove_file(&tmp);
            exit(0);
        }
        "edit-theme" => {
            if std::env::var_os("EDITOR").is_none() {
                eprintln!("No $EDITOR defined (RuntimeError)");
                exit(1);
            }
            let name = if o.theme.contains("default") { "mdless".to_string() } else { o.theme.clone() };
            let path = expand_path(&format!("~/.config/mdless/{name}.theme"));
            if !Path::new(&path).exists() {
                let dump = theme::dump(app.theme());
                let _ = std::fs::write(&path, dump);
            }
            run_editor(&path);
            exit(0);
        }
        "inline-footnotes" => o.inline_footnotes = on,
        "links" => {
            o.links = if is_match(re!(r"(?i)^:?r"), &val) {
                Links::Reference
            } else if is_match(re!(r"(?i)^:?p"), &val) {
                Links::Paragraph
            } else {
                Links::Inline
            }
        }
        "linebreaks" => o.preserve_linebreaks = on,
        "nbsp-padding" => o.nbsp_padding = on,
        "syntax" => o.syntax_higlight = on,
        "taskpaper" => o.taskpaper = Tp::parse(&val),
        "update-config" => o.update_config = true,
        "update-theme" => o.update_theme = true,
        "wiki-links" => o.wiki_links = on,
        _ => {}
    }
}

/// OptionParser#parse!: runs handlers, returns the non-option arguments.
fn parse_args(app: &mut App, argv: Vec<String>) -> Vec<String> {
    let mut rest = vec![];
    let mut it = argv.into_iter();
    while let Some(arg) = it.next() {
        if arg == "--" {
            rest.extend(it.by_ref());
            break;
        }
        if let Some(body) = arg.strip_prefix("--") {
            let (name, inline) = match body.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v.to_string())),
                None => (body.to_string(), None),
            };
            let (id, on) = resolve_long(&name, &format!("--{name}"));
            let val = match (SWITCHES[id].2, inline) {
                (Kind::Arg, Some(v)) => Some(v),
                (Kind::Arg, None) => Some(it.next().unwrap_or_else(|| opt_error(&format!("missing argument: --{name}")))),
                (_, Some(_)) => opt_error(&format!("needless argument: {arg}")),
                (_, None) => None,
            };
            handle(app, id, on, val);
        } else if arg.len() > 1 && arg.starts_with('-') {
            let chars: Vec<char> = arg[1..].chars().collect();
            let mut i = 0;
            while i < chars.len() {
                let ch = chars[i];
                let Some(id) = SWITCHES.iter().position(|s| s.0 == Some(ch)) else {
                    opt_error(&format!("invalid option: -{}", chars[i..].iter().collect::<String>()))
                };
                if SWITCHES[id].2 == Kind::Arg {
                    let attached: String = chars[i + 1..].iter().collect();
                    let val = if attached.is_empty() {
                        it.next().unwrap_or_else(|| opt_error(&format!("missing argument: -{ch}")))
                    } else {
                        attached
                    };
                    handle(app, id, true, Some(val));
                    break;
                }
                handle(app, id, true, None);
                i += 1;
            }
        } else {
            rest.push(arg);
        }
    }
    rest
}

// ------------------------------------------------------------- output

/// TTY::Spinner (format dots_3, clear: true) on $stderr while `f` runs.
fn spin<T>(msg: &str, f: impl FnOnce() -> T) -> T {
    if !std::io::stderr().is_terminal() {
        return f();
    }
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠚", "⠞", "⠖", "⠦", "⠴", "⠲", "⠳", "⠓"];
    let done = Arc::new(AtomicBool::new(false));
    let d = done.clone();
    let msg = msg.to_string();
    let th = std::thread::spawn(move || {
        let mut i = 0;
        while !d.load(Ordering::Relaxed) {
            eprint!("\x1b[1G[{}] {msg}", FRAMES[i % FRAMES.len()]);
            i += 1;
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    });
    let r = f();
    done.store(true, Ordering::Relaxed);
    let _ = th.join();
    eprint!("\x1b[0m\x1b[2K\x1b[1G");
    r
}

fn clean_markers(input: &str) -> String {
    rb::gsub_str(re!(r"^(\x1b\[[\d;]+m)?[%~] ?"), input, r"\1")
}

fn which_pager() -> String {
    let mut pagers: Vec<String> = std::env::var("PAGER").into_iter().collect();
    pagers.extend(["less", "more", "cat", "pager"].map(String::from));
    pagers.retain(|p| which(p.split_whitespace().next().unwrap_or("")).is_some());
    pagers.retain(|p| {
        if p.split(' ').next() == Some("most") {
            log(WARN, "most not allowed as pager");
            false
        } else {
            true
        }
    });
    match pagers.first() {
        Some(pg) => format!("{pg} {}", if pg == "less" { "-FXr" } else { "" }),
        None => " ".into(),
    }
}

fn page(text: &str) -> bool {
    let pager = which_pager();
    log(INFO, &format!("Using `{pager}` as pager"));
    let mut child = match Command::new("sh").arg("-c").arg(&pager).stdin(Stdio::piped()).spawn() {
        Ok(c) => c,
        Err(e) => {
            log(ERROR, &e.to_string());
            return false;
        }
    };
    // Ruby exits 1 only when writing to the pager fails (e.g. it quit early)
    let wrote = child.stdin.take().map(|mut s| s.write_all(text.as_bytes()).is_ok()).unwrap_or(false);
    let _ = child.wait();
    wrote
}

fn printout(app: &App, out: &str) {
    if out.is_empty() {
        log(WARN, "No results");
        exit(0);
    }
    let mut out = format!("{}{XC}", re!(r"\n{2,}").replace_all(out, "\n\n"));
    if !app.opts.color {
        out = uncolor(&out);
    }
    let mut stdout = std::io::stdout();
    if app.opts.pager {
        let ok = page(&out);
        if app.opts.color {
            let _ = stdout.write_all(b"\x1b[0m");
        }
        if !ok {
            let _ = stdout.flush();
            exit(1);
        }
    } else {
        let _ = stdout.write_all(rb::rstrip(&out).as_bytes());
    }
    let _ = stdout.flush();
}

// ------------------------------------------------------------- main

fn main() {
    let config = config_file();
    let opts = Opts::load(read_config(&config));
    let mut app = App {
        cols: 0,
        opts,
        file: None,
        theme: std::cell::OnceCell::new(),
    };
    app.cols = app.opts.width;
    if app.cols == 0 {
        app.cols = screen_cols() - 2;
    }

    let args = parse_args(&mut app, std::env::args().skip(1).collect());

    let dir = theme::config_dir();
    if app.opts.update_theme {
        let _ = std::fs::create_dir_all(&dir);
        let name = if app.opts.theme.contains("default") { "mdless".to_string() } else { app.opts.theme.clone() };
        let _ = std::fs::write(format!("{dir}/{name}.theme"), theme::dump(app.theme()));
        exit(0);
    }
    if !Path::new(&config).exists() || app.opts.update_config {
        let _ = std::fs::create_dir_all(&dir);
        if std::fs::write(&config, app.opts.dump()).is_ok() {
            eprintln!("Config file saved to {config}");
        }
    }

    let mut output = String::new();
    if !args.is_empty() {
        let files: Vec<String> = args.into_iter().filter(|f| Path::new(f).exists()).collect();
        let multifile = files.len() > 1;
        for file in files {
            spin(&format!("Processing {}...", basename(&file)), || {
                log(INFO, &format!("Processing \"{file}\""));
                if multifile {
                    output += &format!("{}[{}{file}{}]{XC}\n\n", c(&["b", "green"]), c(&["b", "white"]), c(&["b", "green"]));
                }
                app.file = Some(file.clone());
                let bytes = match std::fs::read(&file) {
                    Ok(b) => b,
                    Err(e) => {
                        eprintln!("{e} @ rb_sysopen - {file} (Errno)");
                        exit(1);
                    }
                };
                let input = String::from_utf8_lossy(&bytes);
                let input = re!(r"\r?\n").replace_all(&input, "\n").into_owned();
                app.detect_taskpaper(&input);
                output += &app.process(&input);
                output += "\n\n";
            });
        }
        printout(&app, &output);
    } else if !std::io::stdin().is_terminal() {
        log(INFO, "Processing STDIN");
        let listed = spin("Processing ...", || {
            app.file = None;
            let mut bytes = vec![];
            let _ = std::io::stdin().read_to_end(&mut bytes);
            let input = String::from_utf8_lossy(&bytes);
            let input = re!(r"\r?\n").replace_all(&input, "\n").into_owned();
            app.detect_taskpaper(&input);
            output = app.process(&input);
            if app.opts.list {
                println!("{output}");
            }
            app.opts.list
        });
        if listed {
            exit(0);
        }
        printout(&app, &output);
    } else {
        eprintln!("No input");
        exit(1);
    }
}
