//! Ruby string/regex semantics that mdless relies on.
//!
//! Patterns are written in Ruby syntax and translated by `compile`:
//! `^`/`$` are always line anchors (Ruby default), and `\s \S \w \W \d \D`
//! are ASCII-only like Onigmo (so U+00A0 padding is *not* whitespace).
//! Ruby's `/m` (dot matches newline) must be written as `(?s)`.

use fancy_regex::{Captures, Regex, RegexBuilder};

const WS: &str = r" \t\n\x0B\x0C\r";

/// Translate Ruby-flavoured escapes and compile with Ruby line anchors.
pub fn compile(p: &str) -> Regex {
    let mut out = String::from("(?m)");
    let mut in_class = false;
    let mut chars = p.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                let n = chars.next().unwrap_or('\\');
                let rep: Option<String> = match (n, in_class) {
                    ('s', false) => Some(format!("[{WS}]")),
                    ('S', false) => Some(format!("[^{WS}]")),
                    ('w', false) => Some("[0-9A-Za-z_]".into()),
                    ('W', false) => Some("[^0-9A-Za-z_]".into()),
                    ('d', false) => Some("[0-9]".into()),
                    ('D', false) => Some("[^0-9]".into()),
                    ('s', true) => Some(WS.into()),
                    ('w', true) => Some("0-9A-Za-z_".into()),
                    ('d', true) => Some("0-9".into()),
                    _ => None,
                };
                match rep {
                    Some(r) => out.push_str(&r),
                    None => {
                        out.push('\\');
                        out.push(n);
                    }
                }
            }
            '[' if !in_class => {
                in_class = true;
                out.push('[');
                // a leading `^` and/or `]` belong to the class
                if chars.peek() == Some(&'^') {
                    out.push(chars.next().unwrap());
                }
                if chars.peek() == Some(&']') {
                    out.push_str("\\]");
                    chars.next();
                }
            }
            ']' if in_class => {
                in_class = false;
                out.push(']');
            }
            '[' if in_class => out.push_str("\\["),
            _ => out.push(ch),
        }
    }
    RegexBuilder::new(&out)
        .backtrack_limit(1 << 34)
        .build()
        .unwrap_or_else(|e| panic!("bad regex {p:?}: {e}"))
}

/// Static, lazily compiled regex.
#[macro_export]
macro_rules! re {
    ($p:expr) => {{
        static R: std::sync::OnceLock<fancy_regex::Regex> = std::sync::OnceLock::new();
        R.get_or_init(|| $crate::rb::compile($p))
    }};
}

/// Escape a literal for use inside a pattern (Regexp.escape).
pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for ch in s.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(ch) {
            o.push('\\');
        }
        match ch {
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            ' ' => o.push(' '),
            _ => o.push(ch),
        }
    }
    o
}

pub fn is_match(r: &Regex, s: &str) -> bool {
    r.is_match(s).unwrap_or(false)
}

pub fn caps<'t>(r: &Regex, s: &'t str) -> Option<Captures<'t>> {
    r.captures(s).ok().flatten()
}

/// Group text or "" (Ruby nil interpolates as "").
pub fn g<'t>(c: &Captures<'t>, name: &str) -> &'t str {
    c.name(name).map_or("", |m| m.as_str())
}

pub fn gi<'t>(c: &Captures<'t>, i: usize) -> &'t str {
    c.get(i).map_or("", |m| m.as_str())
}

pub fn gsub<F: FnMut(&Captures) -> String>(r: &Regex, s: &str, mut f: F) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last = 0;
    for c in r.captures_iter(s) {
        let c = c.expect("regex execution");
        let m = c.get(0).unwrap();
        out.push_str(&s[last..m.start()]);
        out.push_str(&f(&c));
        last = m.end();
    }
    out.push_str(&s[last..]);
    out
}

pub fn sub<F: FnOnce(&Captures) -> String>(r: &Regex, s: &str, f: F) -> String {
    match caps(r, s) {
        Some(c) => {
            let m = c.get(0).unwrap();
            format!("{}{}{}", &s[..m.start()], f(&c), &s[m.end()..])
        }
        None => s.to_string(),
    }
}

/// gsub with a Ruby replacement string (`\1`, `\k<name>`, `\\`, `\0`, `\&`).
pub fn gsub_str(r: &Regex, s: &str, tpl: &str) -> String {
    gsub(r, s, |c| expand(tpl, c))
}

pub fn sub_str(r: &Regex, s: &str, tpl: &str) -> String {
    sub(r, s, |c| expand(tpl, c))
}

pub fn expand(tpl: &str, c: &Captures) -> String {
    if !tpl.contains('\\') {
        return tpl.to_string();
    }
    let mut out = String::new();
    let mut it = tpl.chars().peekable();
    while let Some(ch) = it.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match it.peek().copied() {
            Some(d @ '0'..='9') => {
                it.next();
                out.push_str(gi(c, d as usize - '0' as usize));
            }
            Some('&') => {
                it.next();
                out.push_str(gi(c, 0));
            }
            Some('\\') => {
                it.next();
                out.push('\\');
            }
            Some('k') => {
                let rest: String = it.clone().collect();
                if let Some(end) = rest.strip_prefix("k<").and_then(|r| r.find('>')) {
                    let name = &rest[2..2 + end];
                    out.push_str(g(c, name));
                    for _ in 0..end + 3 {
                        it.next();
                    }
                } else {
                    out.push('\\');
                }
            }
            _ => out.push('\\'),
        }
    }
    out
}

/// String#split(regex): captures included, trailing empty fields dropped.
pub fn split(r: &Regex, s: &str) -> Vec<String> {
    if s.is_empty() {
        return vec![];
    }
    let mut out = vec![];
    let mut last = 0;
    for c in r.captures_iter(s) {
        let c = c.expect("regex execution");
        let m = c.get(0).unwrap();
        if m.end() == 0 {
            continue;
        }
        out.push(s[last..m.start()].to_string());
        for i in 1..c.len() {
            if let Some(gm) = c.get(i) {
                out.push(gm.as_str().to_string());
            }
        }
        last = m.end();
    }
    out.push(s[last..].to_string());
    while out.last().is_some_and(|x| x.is_empty()) {
        out.pop();
    }
    out
}

/// String#split on a single character, trailing empty fields dropped.
pub fn split_ch(s: &str, ch: char) -> Vec<&str> {
    let mut v: Vec<&str> = if s.is_empty() { vec![] } else { s.split(ch).collect() };
    while v.last().is_some_and(|x| x.is_empty()) {
        v.pop();
    }
    v
}

pub fn lines(s: &str) -> Vec<&str> {
    split_ch(s, '\n')
}

fn ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0B' | '\x0C' | '\r' | '\0')
}

pub fn strip(s: &str) -> &str {
    s.trim_matches(ws)
}

pub fn rstrip(s: &str) -> &str {
    s.trim_end_matches(ws)
}

pub fn clen(s: &str) -> usize {
    s.chars().count()
}

pub fn rep(s: &str, n: i64) -> String {
    s.repeat(n.max(0) as usize)
}

/// Ruby String#to_i (leading integer, 0 if none).
pub fn to_i(s: &str) -> i64 {
    let t = s.trim_start();
    let (neg, digits) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    let n: String = digits.chars().take_while(|c| c.is_ascii_digit() || *c == '_').filter(|c| *c != '_').collect();
    let v = n.parse::<i64>().unwrap_or(0);
    if neg { -v } else { v }
}

/// String#to_rx from mdless (fuzzy match), with literal characters escaped.
pub fn to_rx(s: &str) -> Regex {
    let chars: Vec<String> = s.to_lowercase().chars().map(|c| escape(&c.to_string())).collect();
    compile(&format!("^.*?{}.*?$", chars.join(".{0,2}")))
}

// ---------------------------------------------------------------- colors

pub const PAD: char = '\u{00A0}';

fn color_code(name: &str) -> Option<u32> {
    Some(match name {
        "reset" | "x" => 0,
        "bold" | "b" => 1,
        "dark" | "d" => 2,
        "italic" | "i" => 3,
        "underline" | "underscore" | "u" => 4,
        "blink" => 5,
        "rapid_blink" => 6,
        "negative" | "r" => 7,
        "concealed" => 8,
        "strikethrough" => 9,
        "black" => 30,
        "red" => 31,
        "green" => 32,
        "yellow" => 33,
        "blue" => 34,
        "magenta" => 35,
        "cyan" => 36,
        "white" => 37,
        "on_black" => 40,
        "on_red" => 41,
        "on_green" => 42,
        "on_yellow" => 43,
        "on_blue" => 44,
        "on_magenta" => 45,
        "on_cyan" => 46,
        "on_white" => 47,
        "intense_black" => 90,
        "intense_red" => 91,
        "intense_green" => 92,
        "intense_yellow" => 93,
        "intense_blue" => 94,
        "intense_magenta" => 95,
        "intense_cyan" => 96,
        "intense_white" => 97,
        "on_intense_black" => 100,
        "on_intense_red" => 101,
        "on_intense_green" => 102,
        "on_intense_yellow" => 103,
        "on_intense_blue" => 104,
        "on_intense_magenta" => 105,
        "on_intense_cyan" => 106,
        "on_intense_white" => 107,
        _ => return None,
    })
}

fn rgb(hex: &str) -> Vec<String> {
    let is_bg = hex.starts_with("bg") || hex.starts_with("on_");
    // ponytail: "fg" prefix is stripped too (Ruby crashes on it)
    let h = ["bg", "on_", "fg"].iter().find_map(|p| hex.strip_prefix(p)).unwrap_or(hex);
    let h: String = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
    let mut out = vec![if is_bg { "48" } else { "38" }.to_string(), "2".to_string()];
    for i in 0..3 {
        out.push(u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap_or(0).to_string());
    }
    out
}

/// Colors#c: build one SGR escape from color names / hex values.
pub fn c(args: &[&str]) -> String {
    let mut out: Vec<String> = vec![];
    for a in args {
        if is_match(re!(r"(?i)^(?:[bf]g|on_)?(?:[a-f0-9]{3}|[a-f0-9]{6})$"), a) {
            out.extend(rgb(a));
        } else if let Some(n) = color_code(a) {
            out.push(n.to_string());
        }
    }
    if out.is_empty() {
        String::new()
    } else {
        format!("\x1b[{}m", out.join(";"))
    }
}

/// Colors#xc as used by String/Converter (`\e[0m`).
pub const XC: &str = "\x1b[0m";

pub fn unpad(s: &str) -> String {
    s.replace(PAD, " ")
}

pub fn uncolor(s: &str) -> String {
    re!(r"\x1b\[[\d;]+m").replace_all(&unpad(s), "").into_owned()
}

/// Colors#last_color_code as an incremental fold. Ruby scans
/// `/(?<=\[)(?:(?:(?:[349]|10)[0-9]|[0-9])?;?)+(?=m)/`, which matches exactly
/// the `[0-9;]*` runs between a `[` and an `m`; feeding text piecewise lets
/// callers that need the code at every match avoid rescanning the prefix.
#[derive(Default)]
pub struct ColorFold {
    em: Vec<String>,
    fg: Option<i64>,
    bg: Option<i64>,
    rgbf: Option<String>,
    rgbb: Option<String>,
    carry: String,
}

impl ColorFold {
    fn apply(&mut self, cc: &str) {
        if cc == "0" {
            self.em = vec!["0".into()];
            (self.fg, self.bg, self.rgbf, self.rgbb) = (None, None, None, None);
        } else if cc.contains(";38;") {
            self.fg = None;
            self.rgbf = Some(cc.to_string());
        } else if cc.contains(";48;") {
            self.bg = None;
            self.rgbb = Some(cc.to_string());
        } else {
            self.em = vec![];
            for i in split_ch(cc, ';') {
                let x = to_i(i);
                if x <= 9 {
                    self.em.push(x.to_string());
                } else if (30..=39).contains(&x) || (90..=97).contains(&x) {
                    self.rgbf = None;
                    self.fg = Some(x);
                } else if (40..=49).contains(&x) || (100..=107).contains(&x) {
                    self.rgbb = None;
                    self.bg = Some(x);
                }
            }
        }
    }

    pub fn feed(&mut self, s: &str) {
        let text = std::mem::take(&mut self.carry) + s;
        let b = text.as_bytes();
        let mut i = 0;
        while let Some(off) = text[i..].find('[') {
            let p = i + off;
            let mut j = p + 1;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b';') {
                j += 1;
            }
            if j == b.len() {
                self.carry = text[p..].to_string();
                return;
            }
            if b[j] == b'm' {
                self.apply(&text[p + 1..j]);
                i = j + 1;
            } else {
                i = p + 1;
            }
        }
    }

    pub fn code(&self) -> String {
        let mut esc = String::new();
        if !self.em.is_empty() {
            esc += &format!("\x1b[{}m", self.em.join(";"));
        }
        if let Some(b) = &self.rgbb {
            esc += &format!("\x1b[{b}m");
        }
        if let Some(f) = &self.rgbf {
            esc += &format!("\x1b[{f}m");
        }
        let fg_bg: Vec<String> = [self.fg, self.bg].iter().flatten().map(|v| v.to_string()).collect();
        if !fg_bg.is_empty() {
            esc += &format!("\x1b[{}m", fg_bg.join(";"));
        }
        esc
    }
}

/// gsub whose callback also gets last_color_code of the text before the match.
pub fn gsub_lcc<F: FnMut(&Captures, &str) -> String>(r: &Regex, s: &str, mut f: F) -> String {
    let mut fold = ColorFold::default();
    let mut fed = 0;
    gsub(r, s, |c| {
        let start = c.get(0).unwrap().start();
        fold.feed(&s[fed..start]);
        fed = start;
        f(c, &fold.code())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruby_semantics() {
        assert_eq!(split(re!(r"\n"), "a\n\nb\n\n"), vec!["a", "", "b"]);
        assert_eq!(strip("\u{a0} x \n"), "\u{a0} x");
        assert_eq!(c(&["x", "b", "on_fff"]), "\x1b[0;1;48;2;255;255;255m");
        assert_eq!(uncolor("\x1b[1ma\u{a0}b"), "a b");
        for t in ["\x1b[0;1;38;2;1;2;3mx\x1b[m[[1m", "[1;;2m\x1b[48;5;3m", "a[12", "\x1b[0;97m\x1b[0;4;3m_x\x1b[0m"] {
            let mut f = ColorFold::default();
            for ch in t.chars() {
                f.feed(&ch.to_string());
            }
            let mut whole = ColorFold::default();
            whole.feed(t);
            assert_eq!(f.code(), whole.code());
            let rx: Vec<_> = re!(r"(?<=\[)(?:(?:(?:[349]|10)[0-9]|[0-9])?;?)+(?=m)").find_iter(t).flatten().map(|m| m.as_str().to_string()).collect();
            let mut g = ColorFold::default();
            rx.iter().for_each(|m| g.apply(m));
            assert_eq!(g.code(), whole.code());
        }
        let r = compile(r"(?<n>\w+)-\k<n>");
        assert_eq!(gsub_str(&r, "ab-ab x", r"[\k<n>]\\"), "[ab]\\ x");
        assert!(!is_match(re!(r"\s"), "\u{a0}"));
    }
}
