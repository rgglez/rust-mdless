//! Rendering checks. `snapshots` compares the uncolored output for every
//! fixture with tests/snapshots/*.out; after an intended change, regenerate
//! them with `UPDATE_SNAPSHOTS=1 cargo test` and review the diff.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const ARGS: [&str; 2] = ["-P --no-color -w 60", "-P --no-color -w 50 --links=reference --inline-footnotes -@"];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests")
}

/// Run mdless with an empty HOME, on `file` or (if None) on `stdin`.
fn mdless(args: &str, file: Option<&str>, stdin: &str) -> String {
    let home = std::env::temp_dir().join(format!("mdless-test-{}-{}", std::process::id(), file.unwrap_or("stdin")));
    std::fs::create_dir_all(&home).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_mdless"));
    cmd.args(args.split(' ')).current_dir(root().join("fixtures")).env("HOME", &home);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Some(f) = file {
        cmd.arg(f);
    }
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&home);
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn snapshots() {
    let update = std::env::var_os("UPDATE_SNAPSHOTS").is_some();
    let snaps = root().join("snapshots");
    std::fs::create_dir_all(&snaps).unwrap();
    let mut failed = vec![];
    for entry in std::fs::read_dir(root().join("fixtures")).unwrap() {
        let file = entry.unwrap().file_name().into_string().unwrap();
        for (i, args) in ARGS.iter().enumerate() {
            let got = mdless(args, Some(&file), "");
            let snap = snaps.join(format!("{file}.{i}.out"));
            if update {
                std::fs::write(&snap, &got).unwrap();
            } else if std::fs::read_to_string(&snap).ok().as_deref() != Some(got.as_str()) {
                failed.push(format!("{file} [{args}]"));
            }
        }
    }
    assert!(failed.is_empty(), "output differs from snapshot for:\n{}", failed.join("\n"));
}

/// Places where CommonMark/GFM differ from the old Redcarpet dialect.
#[test]
fn commonmark_semantics() {
    let r = |md: &str| mdless("-P --no-color -w 60", None, md);
    // `#` needs a space to start a heading
    assert_eq!(r("#tag\n"), "#tag");
    // a list may interrupt a paragraph
    assert_eq!(r("text\n- item\n"), "text\n\n* item");
    // no emphasis inside words with `_`
    assert_eq!(r("foo_bar_baz\n"), "foo_bar_baz");
    // GFM table with alignment
    assert_eq!(r("|a|b|\n|-:|:-|\n|1|2|\n"), "|   a | b   |\n|----:|:----|\n|   1 | 2   |");
}
