# Changes from Ruby mdless

This Rust version keeps the command-line options, `config.yml` and `*.theme` files of [Ruby mdless](https://github.com/ttscoff/mdless). These are the differences:

- Output follows CommonMark, not Redcarpet. For example:
  - `#tag` is not a heading.
  - A list can start right after a paragraph.
  - `_` does not create emphasis inside words.
- Removed MultiMarkdown extras:
  - the metadata header without `---`;
  - `{{file}}` transclusion;
  - `[%key]` replacement.

  Because of this, the `--[no-]metadata` and `--[no-]transclude` options are gone.
- Removed `--[no-]intra-emphasis` and `--[no-]lax-spacing`, because CommonMark defines that behavior.
- Syntax highlighting is built in and on by default. Turn it off with `--no-syntax`. `pygmentize` is no longer used. The theme key `code_block.pygments_theme` is replaced by `code_block.syntax_theme`.
- Paragraphs, lists and block quotes are wrapped to the terminal width (or `-w`).
- `imgcat` or `chafa` are still optional for `-i`/`-I`, with `curl` for remote images.
