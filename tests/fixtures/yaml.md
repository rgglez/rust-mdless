---
title: My Doc
Author:    Someone Special
tags: [a, b]
count: 5
---

# Title [%title] and [%author] [%tags] [%count] [%missing]

Para with @tag(value) and @other and a footnote[^1] and second[^note].
Line two of para  
hard break above. Math $x^2$ and \\[y\\] and $$z$$.

Term
: Definition one
: Definition two

~~deleted at start~~ and ==highlighted== and super^script and ~~strike~~.

:smile: :nonexistent_emoji: text :+1:

<div class="x">block html</div>

Inline <span>html</span> here.<br>after br

[[Wiki Link]] and http://example.com/auto and <me@example.com>

> A long blockquote line that should be wrapped because it is definitely longer than forty columns wide.
> Second line *emph* **bold** ***both*** `code`.

1. one
2. two
   1. nested a
   2. nested b
3. three
    * deep bullet
    * another

- item with [link](http://x.com "Title") and ![img](pic.png "Pic")
- item two

Setext H1
=========

Setext H2
---------

### H3 with ids {#custom}
#### H4 ####
##### H5
###### H6

***

```ruby
def foo
  puts "\n\t\\d"
end
```

    indented code
    block

| Left | Center | Right | None |
|:-----|:------:|------:|------|
| a | [b](http://b.com) | c | d |
| longer cell | x | yy | `z` |

[^1]: The first footnote.
[^note]: Named footnote *with emphasis*.

[ref]: http://ref.com "Ref Title"
Ref link [text][ref] and escaped \*stars\* and \_under\_.

{{yaml-inc.md}}
