//! TaskPaper support (lib/mdless/taskpaper.rb).

use crate::rb::{self, g, gsub, is_match};
use crate::App;
use fancy_regex::Regex;

fn task_rx() -> &'static Regex {
    re!(r"^(?<indent>(?:    |\t)*?)(?<marker>-)(?<task>\s+\S.*?)$")
}
fn project_rx() -> &'static Regex {
    re!(r"^(?<indent>(?:    |\t)*?)(?<project>[^- \t].*?:)(?<tags> +@\S+)*$")
}
fn note_rx() -> &'static Regex {
    re!(r"^(?<indent>(?:    |\t)+)(?<note>(?<!- ).*?(?!:))$")
}

/// Ordered hash of project => content.
type Sections = Vec<(String, String)>;

fn indent(input: &str, idnt: &str) -> String {
    let r = rb::compile(&format!("^{}", rb::escape(idnt)));
    rb::lines(input).iter().map(|l| rb::sub_str(&r, l, "")).collect::<Vec<_>>().join("\n")
}

fn sections(input: &str) -> Sections {
    // The Ruby pattern is /x, so the literal spaces in `(?:    |\t)` are ignored: indent is tabs only.
    let r = re!(r"(?s)(?<![^\n])(?<indent>\t*?)(?<project>[^- \t\n].*?:)\s*(?=\n)(?<content>.*?)(?=\n\k<indent>\S.*?:|\n?\z)(?-s:$)");
    let mut h: Sections = vec![];
    let put = |h: &mut Sections, k: String, v: String| match h.iter_mut().find(|(hk, _)| *hk == k) {
        Some(e) => e.1 = v,
        None => h.push((k, v)),
    };
    for c in r.captures_iter(input) {
        let c = c.expect("regex execution");
        put(&mut h, g(&c, "project").to_string(), indent(g(&c, "content"), g(&c, "indent")));
        for (k, v) in sections(g(&c, "content")) {
            put(&mut h, k, v);
        }
    }
    h
}

fn sects_to_s(s: &[(String, String)]) -> String {
    s.iter().map(|(k, v)| format!("{k}{v}")).collect::<Vec<_>>().join("\n")
}

fn section(input: &str, string: &str) -> String {
    let rx = rb::to_rx(string);
    let found: Sections = sections(input).into_iter().filter(|(k, _)| is_match(&rx, &k.to_lowercase())).collect();
    sects_to_s(&found)
}

impl App {
    fn tp_color(&self, key: &str) -> String {
        crate::theme::color(self.theme(), key, ("", ""))
    }

    pub fn is_taskpaper(&self, input: &str) -> bool {
        if self.file.as_deref().is_some_and(|f| f.ends_with(".taskpaper")) {
            return true;
        }
        let projects = sections(input);
        let mut tasks = 0;
        if projects.len() > 1 {
            for (_, content) in &projects {
                tasks += task_rx().find_iter(content).count();
            }
        }
        if tasks >= 6 {
            return true;
        }
        let tst = remove_meta(input);
        let tst = project_rx().replace_all(&tst, "").into_owned();
        let tst = task_rx().replace_all(&tst, "").into_owned();
        let tst = note_rx().replace_all(&tst, "").into_owned();
        let tst = re!(r"^ *\n$").replace_all(&tst, "").into_owned();
        rb::strip(&tst).is_empty()
    }

    pub fn list_projects(&self, input: &str) -> String {
        let (mc, pc) = (self.tp_color("taskpaper marker"), self.tp_color("taskpaper project"));
        let mut out = vec![];
        for c in project_rx().captures_iter(input) {
            let c = c.expect("regex execution");
            let p = g(&c, "project");
            if is_match(re!(r"^[ \n]*$"), p) {
                continue;
            }
            out.push(format!("{mc}{}- {pc}{}", g(&c, "indent"), rb::sub_str(re!(r":$"), p, "")));
        }
        out.join("\n")
    }

    pub fn tp_highlight(&self, input: &str) -> String {
        let (mc, tc, pc, nc) = (
            self.tp_color("taskpaper marker"),
            self.tp_color("taskpaper task"),
            self.tp_color("taskpaper project"),
            self.tp_color("taskpaper note"),
        );
        let mut input = input.to_string();
        if let Some(sects) = &self.opts.section {
            input = sects.iter().map(|s| section(&input, &s.to_string())).collect::<Vec<_>>().join("\n");
        }
        let input = input.replace('\t', "    ");
        let input = gsub(project_rx(), &input, |m| format!("{}{pc}{}{}", g(m, "indent"), g(m, "project"), g(m, "tags")));
        let input = gsub(task_rx(), &input, |m| format!("{}{mc}- {tc}{}", g(m, "indent"), g(m, "task")));
        gsub(note_rx(), &input, |m| format!("{}{nc}{}", g(m, "indent"), g(m, "note")))
    }
}

/// String#remove_meta (YAML header only)
pub fn remove_meta(s: &str) -> String {
    let first = s.split('\n').next().unwrap_or("");
    if s.is_empty() {
        return String::new();
    }
    if is_match(re!(r"(?i)^---[ \t]*?$"), first) {
        rb::sub_str(re!(r"(?is)^---[ \t]*\n([\s\S\n]*?)\n[-.]{3}[ \t]*\n"), s, "")
    } else {
        s.to_string()
    }
}
