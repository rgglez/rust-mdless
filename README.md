# mdless (Rust)

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
![GitHub all releases](https://img.shields.io/github/downloads/rgglez/rust-mdless/total)
![GitHub issues](https://img.shields.io/github/issues/rgglez/rust-mdless)
![GitHub commit activity](https://img.shields.io/github/commit-activity/y/rgglez/rust-mdless)
![GitHub stars](https://img.shields.io/github/stars/rgglez/rust-mdless?style=social)
![GitHub forks](https://img.shields.io/github/forks/rgglez/rust-mdless?style=social)

A pager like `less`, but for Markdown files. It started as a port of Brett Terpstra's [mdless](https://github.com/ttscoff/mdless). It keeps mdless's command-line options, its `~/.config/mdless/config.yml` file and its `*.theme` files. Markdown parsing follows [CommonMark](https://commonmark.org/) and [GFM](https://github.github.com/gfm/) instead of the older Redcarpet dialect. See [CHANGES-FROM-RUBY.md](CHANGES-FROM-RUBY.md) for the differences from Ruby mdless.

Everything is written in Rust:

- Parsing uses [comrak](https://github.com/kivikakk/comrak).
- Syntax highlighting uses [syntect](https://github.com/trishume/syntect).

## Build

    make release                 # target/release/mdless
    make install                 # to ~/.cargo/bin; PREFIX=/usr/local for elsewhere
    make help                    # all targets: test, clippy, fmt, audit, ...

## Usage

    mdless [options] path
    cat path | mdless

With no path, mdless reads from standard input.

## Options

Boolean options written `--[no-]name` take a `no-` prefix to turn them off, for example `--no-color`. Most options can also be set in `~/.config/mdless/config.yml`. Options given on the command line override that file. If `config.yml` does not exist, the first run creates it with the options of that run.

### Output

| Option | Description | Default |
|---|---|---|
| `-c`, `--[no-]color` | Color the output. | on |
| `-p`, `--[no-]pager` | Send the output to a pager (`$PAGER`; otherwise the first of `less`, `more`, `cat`, `pager` found). | on |
| `-P` | Turn off the pager. Same as `--no-pager`. | |
| `-w`, `--width=COLUMNS` | Wrap text at this many columns. `0` uses the terminal width. | `0` |
| `-t`, `--theme=THEME_NAME` | Load `~/.config/mdless/THEME_NAME.theme` instead of the default theme. | `default` |
| `--[no-]syntax` | Highlight the syntax of fenced code blocks. | on |
| `--[no-]nbsp-padding` | Pad code blocks with non-breaking spaces. Turn off to copy code from a terminal multiplexer without stray characters. | on |
| `--[no-]linebreaks` | Keep single line breaks inside paragraphs. When off, they become spaces. | on |

### Content

| Option | Description | Default |
|---|---|---|
| `-l`, `--list` | Print a numbered list of the document's headings, then exit. | |
| `-s`, `--section=NUMBER[,NUMBER]` | Print only the given sections. Use a heading number from `--list` or text that matches a heading. A section runs to the next heading of the same or higher level. | |
| `-i`, `--images=TYPE` | Show images in the terminal: `local`, `remote` (local and remote) or `none`. Needs `imgcat` or `chafa`; remote images also need `curl`. | `none` |
| `-I`, `--all-images` | Show local and remote images. Same as `--images=remote`. | |
| `--links=FORMAT` | How to print links: `inline` after the link text, `reference` as a numbered list at the end, or `paragraph` as a numbered list after each paragraph. | `inline` |
| `--[no-]inline-footnotes` | Print each footnote right after the paragraph that uses it, instead of at the end. | off |
| `--[no-]autolink` | Turn bare URLs and email addresses into links. | on |
| `-@`, `--[no-]at-tags` | Highlight `@tags` and `@tag(values)`. | off |
| `--[no-]wiki-links` | Recognize and highlight `[[wiki links]]`. | off |
| `--taskpaper=OPTION` | Format the input as a TaskPaper list: `true`, `false`, or `auto` to detect it. | `false` |

### Configuration and information

| Option | Description |
|---|---|
| `--config` | Open `config.yml` in `$EDITOR`. |
| `--update-config` | Write the current command-line options, and any missing keys, to `config.yml`. |
| `--edit-theme` | Open the theme in `$EDITOR`, creating it if it does not exist. Put it after `--theme` to edit that theme. |
| `--update-theme` | Add any missing keys to the current theme file. |
| `--changes` | Show the changelog. |
| `-d`, `--debug LEVEL` | Print debug messages. `1` shows the fewest, `4` shows all. |
| `-v`, `--version` | Print the version, then exit. |
| `-h`, `--help` | Print a summary of the options, then exit. |

## Supported Markdown

mdless supports CommonMark and GFM: tables, task lists, strikethrough and autolinks. It also supports these extensions:

| Syntax | Feature |
|---|---|
| `[^1]` and `[^1]: …`, `^[inline]` | Footnotes |
| `Term` then `: definition` | Definition lists |
| `---` YAML block at the top | Front matter |
| `> [!NOTE]`, `> [!WARNING]`, … | GitHub alerts |
| `$x$`, `$$x$$` | Math |
| `==text==` | Highlight |
| `^text^` | Superscript |
| `:smile:` | Emoji shortcodes |
| `[[Page]]`, `[[Page\|title]]` | Wiki links (with `--wiki-links`) |

## Themes

Themes live in `~/.config/mdless/*.theme`. To pick the syntax highlighting theme, set `code_block.syntax_theme` to one of syntect's built-in themes:

- `base16-ocean.dark` (default)
- `base16-eighties.dark`
- `base16-mocha.dark`
- `base16-ocean.light`
- `InspiredGitHub`
- `Solarized (dark)`
- `Solarized (light)`

## Tests

    cargo test

`tests/render.rs` checks two things:

- that the uncolored output of every file in `tests/fixtures` still matches its snapshot in `tests/snapshots`;
- a few CommonMark-specific behaviors.

After an intended change, regenerate the snapshots with `UPDATE_SNAPSHOTS=1 cargo test` and review the diff.

## License

Copyright (c) 2026 Rodolfo González González.

Released under the [MIT License](https://opensource.org/licenses/MIT).
See the [LICENSE](LICENSE) file for details. Based on
[mdless](https://github.com/ttscoff/mdless), Copyright (c) 2021 Brett
Terpstra, also under the MIT License.
