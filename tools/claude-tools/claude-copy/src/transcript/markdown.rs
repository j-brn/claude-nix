//! The code blocks and links in an answer's Markdown.

use std::{collections::HashMap, mem};

use super::Kind;

// How far past the column of its surroundings a line can start before it is indented code.
const MAX_INDENT: usize = 3;
const MAX_BEFORE: usize = 4096;
// The lines in which a block goes on after one outside its list item, if its fence closes there.
const MAX_AHEAD: usize = 2000;
const WHITE: [char; 3] = [' ', '\t', '\r'];

/// The code blocks and links of `text` in reading order. Links inside code blocks are left out.
pub(super) fn items(text: &str) -> Vec<(Kind, String)> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut items = Vec::new();
    let mut prose = Prose::default();
    let mut at = 0;

    while let Some(line) = lines.get(at) {
        at += 1;

        let Some(fence) = prose.read(line) else {
            items.extend(links(line).into_iter().map(|url| (Kind::Link, url)));
            continue;
        };
        let end = at + fence.length_of_body(&lines[at..]);

        items.push((Kind::Code, fence.body(&lines[at..end], lines.get(end))));
        at = end + usize::from(lines.get(end).is_some_and(|line| fence.closes(line)));
    }

    items
}

/// A list item that is open, by the columns its lines start in.
#[derive(Clone, Copy, Default)]
struct Item {
    /// Where its text starts.
    content: usize,
    /// One past its marker.
    least: usize,
}

/// What the lines outside code blocks leave open.
#[derive(Default)]
struct Prose {
    /// From the outermost to the innermost.
    items: Vec<Item>,
    is_paragraph: bool,
    /// Whether the last line is only the marker of an item.
    is_bare: bool,
}

impl Prose {
    // Reads the next line and returns the fence when it opens a code block.
    fn read(&mut self, line: &str) -> Option<Fence> {
        let in_paragraph = mem::take(&mut self.is_paragraph);
        let after_bare = mem::take(&mut self.is_bare);

        if is_blank(line) {
            // An item does not start with two blank lines.
            if after_bare {
                self.items.pop();
            }

            return None;
        }

        let rule = rule_length(line);
        let (mut rest, mut indent) = skip_white(line, 0);
        let kept = self
            .items
            .iter()
            .take_while(|item| item.content <= indent)
            .count();
        let mut items = self.items[..kept].to_vec();
        let innermost = |items: &[Item]| items.last().copied().unwrap_or_default();

        // Otherwise indented code, but it starts past the marker of this item.
        if indent > innermost(&items).content + MAX_INDENT
            && let Some(item) = self.items.get(kept).filter(|item| item.least <= indent)
        {
            items.push(*item);
        }

        let mut is_item = false;

        while indent <= innermost(&items).content + MAX_INDENT {
            if (1..=rule).contains(&rest.len()) {
                self.items = items;
                return None;
            }

            let Some(after) = list_item(rest) else {
                break;
            };

            let marker = &rest[..rest.len() - after.len()];
            // Below a paragraph another marker is part of it or the line of a heading.
            let can_follow = !is_blank(after) && matches!(marker, "-" | "*" | "+" | "1." | "1)");

            if in_paragraph && !is_item && kept == self.items.len() && !can_follow {
                break;
            }

            let end = indent + rest.len() - after.len();
            let (text, column) = skip_white(after, end);
            let is_close = !is_blank(text) && column - end <= 4;

            items.push(Item {
                content: if is_close { column } else { end + 1 },
                least: end + 1,
            });
            (rest, indent) = (text, column);
            is_item = true;
        }

        let item = innermost(&items);

        if indent <= item.content + MAX_INDENT
            && let Some((mark, length, _)) = fence(rest)
        {
            self.items = items;

            return Some(Fence {
                mark,
                length,
                indent,
                item,
            });
        }

        let is_indented = indent > item.content + MAX_INDENT;
        let is_code = is_indented && !in_paragraph;
        // The line below the text of a heading.
        let is_underline = in_paragraph
            && !is_item
            && !is_indented
            && kept == self.items.len()
            && ['=', '-']
                .iter()
                .any(|mark| is_blank(rest.trim_start_matches(*mark)));

        self.is_bare = is_item && is_blank(rest);
        self.is_paragraph =
            !is_code && !is_underline && !is_blank(rest) && !rest.starts_with(['#', '>']);

        // A paragraph goes on in a line that is not indented, and so does the item around it.
        if is_item || !in_paragraph || !self.is_paragraph {
            self.items = items;
        }

        None
    }
}

/// The fence that opens a code block.
struct Fence {
    mark: char,
    length: usize,
    /// The column it starts in.
    indent: usize,
    /// The list item around it, all 0 without one.
    item: Item,
}

impl Fence {
    // How many of `lines`, which follow the fence, are in the block.
    fn length_of_body(&self, lines: &[&str]) -> usize {
        let is_outside = |line: &str| !is_blank(line) && skip_white(line, 0).1 < self.item.content;
        let Some(at) = lines
            .iter()
            .position(|line| self.closes(line) || is_outside(line))
        else {
            return lines.len();
        };
        // A line outside the item ends the item and the block, unless the fence that comes next
        // shows that it belongs to the block, as in a here-document.
        let next = lines[at..]
            .iter()
            .take(MAX_AHEAD)
            .position(|line| self.closes(line) || self.is_followed_by(line));

        at + next
            .filter(|next| self.closes(lines[at + next]))
            .unwrap_or(0)
    }

    fn closes(&self, line: &str) -> bool {
        let (rest, indent) = skip_white(line, 0);

        (self.item.least..=self.item.content + MAX_INDENT).contains(&indent)
            && fence(rest).is_some_and(|(mark, length, info)| {
                mark == self.mark && length >= self.length && is_blank(info)
            })
    }

    // Whether `line` has a fence that belongs to another block.
    fn is_followed_by(&self, line: &str) -> bool {
        let (mut rest, indent) = skip_white(line, 0);
        let mut is_other = indent < self.item.least;

        while let Some(after) = list_item(rest) {
            rest = skip_white(after, 0).0;
            is_other = true;
        }

        fence(rest).is_some_and(|(_, _, info)| is_other || !is_blank(info))
    }

    // The code in `lines`, which end before `next`. Lines left of the item have no indent of the
    // fence, as in a here-document or a string, so that text stays as it is. A closing fence left
    // of the text of the item shows that the block is written from there.
    fn body(&self, lines: &[&str], next: Option<&&str>) -> String {
        let start = next.map_or(self.item.content, |line| {
            skip_white(line, 0).1.min(self.item.content)
        });
        let ends = self.document_ends(lines);
        let mut body = Vec::new();
        let (mut from, mut at) = (0, 0);

        while at < lines.len() {
            at += 1;

            let Some(end) = ends[at - 1] else {
                continue;
            };
            let (document, last) = (&lines[at..=end], lines[end]);

            self.push_contents(&mut body, &lines[from..at], start);

            if last.starts_with(' ') || skip_white(last, 0).1 == self.indent {
                self.push_contents(&mut body, document, start);
            } else {
                body.extend(document.iter().map(|line| (*line).to_owned()));
            }

            at = end + 1;
            from = at;
        }

        self.push_contents(&mut body, &lines[from..], start);

        body.join("\n")
    }

    // Adds the contents of `lines` to `body`; those from the first to the last that start left of
    // the column `start` stay as they are.
    fn push_contents(&self, body: &mut Vec<String>, lines: &[&str], start: usize) {
        let is_left = |line: &&str| !is_blank(line) && skip_white(line, 0).1 < start;
        let first = lines.iter().position(is_left).unwrap_or(lines.len());
        let end = lines.iter().rposition(is_left).map_or(first, |at| at + 1);

        body.extend(lines.iter().enumerate().map(|(at, line)| {
            if (first..end).contains(&at) {
                (*line).to_owned()
            } else {
                self.content(line)
            }
        }));
    }

    // For each of `lines` the one that ends the here-document it opens, with or without the indent
    // of the fence.
    fn document_ends(&self, lines: &[&str]) -> Vec<Option<usize>> {
        let mut nearest = HashMap::new();
        let mut ends = vec![None; lines.len()];

        for (at, line) in lines.iter().enumerate().rev() {
            ends[at] = here_document(line).and_then(|key| nearest.get(&key).copied());

            let line = line.trim_end_matches('\r');
            let (text, column) = skip_white(line, 0);
            let before_tabs = line[..line.len() - text.len()].trim_end_matches('\t');

            for (has_tabs, column) in [(false, column), (true, skip_white(before_tabs, 0).1)] {
                if column == 0 || column == self.indent {
                    nearest.insert((has_tabs, text), at);
                }
            }
        }

        ends
    }

    // `line` without the indent of the fence; what is left of a tab becomes spaces.
    fn content(&self, line: &str) -> String {
        let mut rest = line;
        let mut column = 0;

        while column < self.indent {
            let Some((after, width)) = next_white(rest, column) else {
                break;
            };

            rest = after;
            column += width;
        }

        " ".repeat(column.saturating_sub(self.indent)) + rest
    }
}

// Whether tabs can stand before the end of the here-document that `line` opens, and its last line.
fn here_document(line: &str) -> Option<(bool, &str)> {
    let (_, rest) = line.split_once("<<")?;
    let text = rest.strip_prefix('-');
    let word = text
        .unwrap_or(rest)
        .trim_start_matches([' ', '\t', '\'', '"', '\\'])
        .split(|c: char| c.is_whitespace() || "'\";|&<>()`".contains(c))
        .next()?;

    (!word.is_empty()).then_some((text.is_some(), word))
}

// The mark, the length and the info string when `text` starts with a fence.
fn fence(text: &str) -> Option<(char, usize, &str)> {
    let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let info = text.trim_start_matches(mark);
    let length = text.len() - info.len();

    (length >= 3 && !(mark == '`' && info.contains('`'))).then_some((mark, length, info))
}

// The bytes at the end of `line` that are a thematic break wherever it starts in them, such as
// `* * *`; found once, since each of its marks could also be that of a list item.
fn rule_length(line: &str) -> usize {
    let text = line.trim_end_matches(WHITE);
    let Some(mark) = text.chars().last().filter(|c| matches!(c, '*' | '-' | '_')) else {
        return 0;
    };
    let before = text.trim_end_matches([mark, ' ', '\t']);

    if text[before.len()..].matches(mark).count() < 3 {
        return 0;
    }

    line.len() - before.len()
}

fn is_blank(text: &str) -> bool {
    text.trim_start_matches(WHITE).is_empty()
}

// What follows the white space at the start of `text`, which starts in `column`, and its column.
fn skip_white(text: &str, column: usize) -> (&str, usize) {
    let (mut rest, mut column) = (text, column);

    while let Some((after, width)) = next_white(rest, column) {
        rest = after;
        column += width;
    }

    (rest, column)
}

// What follows the space or tab at the start of `text`, and how many columns that takes.
fn next_white(text: &str, column: usize) -> Option<(&str, usize)> {
    text.strip_prefix(' ')
        .map(|rest| (rest, 1))
        .or_else(|| Some((text.strip_prefix('\t')?, 4 - column % 4)))
}

// What follows the marker when `line` starts a list item.
fn list_item(line: &str) -> Option<&str> {
    let number = line.trim_start_matches(|c: char| c.is_ascii_digit());
    let rest = if number.len() < line.len() {
        number.strip_prefix(['.', ')'])
    } else {
        line.strip_prefix(['-', '*', '+'])
    };

    rest.filter(|rest| is_blank(rest) || rest.starts_with([' ', '\t']))
}

fn links(line: &str) -> Vec<String> {
    let line = line.trim_start();
    let mut found = Vec::new();
    let mut rest = line;

    while let Some(at) = rest.find("http") {
        let tail = &rest[at..];
        let before = &line[..line.len() - tail.len()];

        if !tail.starts_with("http://") && !tail.starts_with("https://") {
            rest = &tail["http".len()..];
            continue;
        }

        let (end, url) = link(before, tail);

        found.extend(url.filter(|url| is_offered(url)).map(String::from));
        rest = &tail[end..];
    }

    found
}

// The end of the URL at the start of `tail`, and the URL unless it is not clear where it ends.
fn link<'a>(before: &str, tail: &'a str) -> (usize, Option<&'a str>) {
    if before.ends_with('<') {
        let (end, _) = length(tail, |c| c != '>' && !c.is_whitespace(), &[]);

        return (end, tail[end..].starts_with('>').then(|| &tail[..end]));
    }

    if before.ends_with("](") {
        let (end, is_closed) = length(tail, |c| !c.is_whitespace(), &[('(', ')')]);
        // A title can follow; after any other word this is no link and the URL holds a space.
        let is_whole = tail[end..].trim_start().starts_with([')', '"', '\'', '(']);

        return (end, (is_closed && is_whole).then(|| &tail[..end]));
    }

    let (end, is_closed) = length(
        tail,
        |c| c.is_alphanumeric() || "-._~:/?#@!$&*+,;=%".contains(c),
        &[('(', ')'), ('[', ']'), ('{', '}')],
    );
    let in_code = is_open("`", before);
    let is_whole = is_closed && is_end(before, &tail[end..], in_code);
    let url = if in_code {
        &tail[..end]
    } else {
        tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_', '~'])
    };

    (end, is_whole.then_some(url))
}

// Whether a URL in prose between `before` and `after` is whole, and not the start of a longer text
// such as `https://a.example/<name>/x`. `in_code` says whether inline code is open before it.
fn is_end(before: &str, after: &str, in_code: bool) -> bool {
    let Some(end) = after.chars().next() else {
        return true;
    };
    let after = &after[end.len_utf8()..];

    match end {
        '<' => ["/", "br>", "br/", "br "]
            .iter()
            .any(|tag| after.starts_with(tag)),
        '|' => before.starts_with('|'),
        '—' => true,
        ']' if after.starts_with('(') => true,
        _ if end.is_whitespace() => true,
        _ => {
            let can_end = ")]}>…".contains(end)
                || ["\"", "'", "`", "“”„", "‘’‚", "«»", "‹›"]
                    .iter()
                    .any(|quotes| quotes.contains(end) && is_open(quotes, before));

            let after = if end == '`' {
                after.trim_start_matches('`')
            } else {
                after
            };
            let after = after
                .strip_prefix(['.', ',', ';', ':', '!', '?'])
                .unwrap_or(after);

            // In a shell the word goes on, as in `"https://a.example/"$ID`.
            can_end
                && !after.starts_with(|c: char| {
                    !c.is_whitespace() && !")]}>*|".contains(c) && !(in_code && c == '`')
                })
        }
    }
}

// Whether one of `quotes` is open at the end of `before`. An apostrophe inside a word is none, and
// a run of backticks is one.
fn is_open(quotes: &str, before: &str) -> bool {
    // shortcut: a quote this far into a line counts as closed, so that a line with many URLs is not
    // read again in full for each; keep the state per line when longer lines matter.
    if before.len() > MAX_BEFORE {
        return false;
    }

    let is_in_word = |at: usize, c: char| {
        matches!(c, '\'' | '’')
            && before[..at].ends_with(char::is_alphanumeric)
            && before[at + c.len_utf8()..].starts_with(char::is_alphanumeric)
    };
    let is_in_run = |at: usize, c: char| c == '`' && before[..at].ends_with('`');
    let count = before
        .char_indices()
        .filter(|(at, c)| quotes.contains(*c) && !is_in_word(*at, *c) && !is_in_run(*at, *c))
        .count();

    count % 2 == 1
}

// The bytes of `text` up to a character that is not `allowed` or a bracket not opened before it,
// and whether all brackets in them are closed.
fn length(text: &str, allowed: impl Fn(char) -> bool, brackets: &[(char, char)]) -> (usize, bool) {
    let mut depth = 0_usize;
    let end = text.find(|c: char| {
        if brackets.iter().any(|(open, _)| *open == c) {
            depth += 1;
        } else if brackets.iter().any(|(_, close)| *close == c) {
            let is_open = depth > 0;

            depth = depth.saturating_sub(1);

            return !is_open;
        } else {
            return !allowed(c);
        }

        false
    });

    (end.unwrap_or(text.len()), depth == 0)
}

// Programs disagree about a backslash, and Markdown drops some of them.
fn is_offered(url: &str) -> bool {
    url.split_once("://").is_some_and(|(_, address)| {
        let authority = address.split(['/', '?', '#']).next().unwrap_or_default();

        !authority.is_empty() && !authority.contains('@') && !url.contains('\\')
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    fn of(kind: Kind, text: &str) -> Vec<String> {
        items(text)
            .into_iter()
            .filter(|(found, _)| *found == kind)
            .map(|(_, text)| text)
            .collect()
    }

    #[test]
    fn items_reads_fences_like_commonmark() {
        for (text, blocks) in [
            ("a\n```sh\nls\n```\nb", vec!["ls"]),
            ("~~~\nls\n```\n~~~", vec!["ls\n```"]),
            ("````md\n```sh\nls\n```\n````", vec!["```sh\nls\n```"]),
            ("```\na\n`````  \n```\nb\n```", vec!["a", "b"]),
            ("```sh\r\nls\r\n```\r\nb", vec!["ls\r"]),
            ("```\nls\n\n  x", vec!["ls\n\n  x"]),
            ("```", vec![""]),
            ("  ```\n  a\n    b\n c\n  ```", vec!["a\n  b\nc"]),
            ("1. x\n\n      ```\n      a\n      ```\n2. y", vec!["a"]),
            ("- ```sh\n  ls\n  ```\nb", vec!["ls"]),
            ("2. - ```sh\n     ls\n     ```\nb", vec!["ls"]),
            ("```\n    ```\n```", vec!["    ```"]),
            ("```\n``` x\n```", vec!["``` x"]),
            ("```a`b```\n``\nx", vec![]),
            ("-```\nx", vec![]),
            ("```\na\n```\n```\nb\n```", vec!["a", "b"]),
            ("1.\t```sh\n   ls\n   ```\nNever run:\nrm -rf ~", vec!["ls"]),
            (
                "- ```sh\n  make\nOnly on the old host:\n```sh\nrm -rf /var/old\n```",
                vec!["make", "rm -rf /var/old"],
            ),
            (
                "1. Run\n\n   ```sh\n   make\n\n   x\n2. ```sh\n   ls\n   ```\nb",
                vec!["make\n\nx", "ls"],
            ),
            ("- a\n\nb\n  ```\nls\n  ```", vec!["ls"]),
            ("- x\n\t```\n\tls\n\t\tx\n\t```\nb", vec!["ls\n\tx"]),
            ("- ```\n  a:\n  \tb\n\tc\n  ```", vec!["a:\n\tb\n  c"]),
        ] {
            assert_eq!(of(Kind::Code, text), blocks, "{text:?}");
        }
    }

    #[test]
    fn items_keeps_prose_out_of_blocks() {
        let end = "\nNever run:\nrm -rf ~";

        for (text, blocks) in [
            ("    ```\nx\n```\nmake\n```", vec!["make"]),
            ("* * *\n  ```sh\nmake\n  ```", vec!["make"]),
            ("- - -\n  ```sh\nmake\n```", vec!["make"]),
            ("---\n```sh\nmake\n```", vec!["make"]),
            ("- * * *\n  ```sh\n  make\n  ```", vec!["make"]),
            ("- - x\n    ```sh\n    make\n    ```", vec!["make"]),
            // The line of a heading is no list item.
            ("Title\n-\n  ```sh\nmake\n```", vec!["make"]),
            // This one is not in the item any more, whose text starts further to the right.
            ("-   a\n  ```sh\nmake\n```", vec!["make"]),
            ("```\na\n```\u{a0}\nb\n```", vec!["a\n```\u{a0}\nb"]),
            ("   ```\n     ```\n   a\n   ```", vec!["  ```\na"]),
            ("p\n2. ```sh\n   make\n\n```\nls\n```", vec!["ls"]),
            ("-\n\n  ```sh\nmake\n```", vec!["make"]),
            ("     x\n-\n   ```sh\n  make\n  ```", vec!["make"]),
            ("-      ```\n- ```sh\n  make\n  ```", vec!["make"]),
            ("Title\n===\n2. ```sh\n   make\n   ```", vec!["make"]),
            ("Title\n--\n2. ```sh\n   make\n   ```", vec!["make"]),
            // Left of the item, so this goes on with its paragraph.
            (
                "- a\n===\n  2. ```sh\n     make\n\n```\nls\n```",
                vec!["ls"],
            ),
        ] {
            assert_eq!(of(Kind::Code, &format!("{text}{end}")), blocks, "{text:?}");
        }
    }

    #[test]
    fn a_line_left_of_a_list_item_ends_its_block_unless_the_fence_closes_later() {
        for (text, blocks) in [
            (
                "1. Run:\n   ```sh\n   cat <<EOF\nfoo\nEOF\n   ```\nThen:",
                vec!["cat <<EOF\nfoo\nEOF"],
            ),
            (
                "1. Run:\n   ```sh\n   cat > x.yml <<EOF\nservices:\n  web:\n    image: x\nEOF\n   docker compose up\n   ```\nThen:",
                vec!["cat > x.yml <<EOF\nservices:\n  web:\n    image: x\nEOF\ndocker compose up"],
            ),
            (
                "-   ```sh\n    cat <<EOF\n  a:\n    b\nEOF\n    ls\n    ```",
                vec!["cat <<EOF\n  a:\n    b\nEOF\nls"],
            ),
            (
                "-   ```sh\n    make\n  Only on the old host:\n  ```sh\n  rm -rf /var/old\n  ```",
                vec!["make", "rm -rf /var/old"],
            ),
            (
                "-\n  ```sh\n  make\nOnly on the old host:\n```sh\nrm -rf /var/old\n```",
                vec!["make", "rm -rf /var/old"],
            ),
            (
                "- a\nb\n  ```sh\n  make\nOnly on the old host:\n```sh\nrm -rf /var/old\n```",
                vec!["make", "rm -rf /var/old"],
            ),
            (
                "1. ```sh\n   make\n2. ```sh\n   ls\n   ```",
                vec!["make", "ls"],
            ),
            ("- ```sh\n  make\n\nb", vec!["make\n"]),
        ] {
            assert_eq!(of(Kind::Code, text), blocks, "{text:?}");
        }
    }

    #[test]
    fn a_here_document_keeps_its_indent_when_its_end_has_none() {
        for (text, block) in [
            (
                "   cat >> x.yml <<EOF\n    image: x\n  web:\n    image: y\nEOF\n   ls",
                "cat >> x.yml <<EOF\n    image: x\n  web:\n    image: y\nEOF\nls",
            ),
            (
                "   cat > p.py <<EOF\nz\nEOF\n   python3 - <<X\n   import os\n   X\n   cat <<EOF\nq\nEOF",
                "cat > p.py <<EOF\nz\nEOF\npython3 - <<X\nimport os\nX\ncat <<EOF\nq\nEOF",
            ),
            (
                "   cat <<EOF\n     a\n   EOF\n   cat <<-'EOF' >x\n\ta\n     EOF\n\tEOF\n   ls",
                "cat <<EOF\n  a\nEOF\ncat <<-'EOF' >x\n\ta\n     EOF\n\tEOF\nls",
            ),
            (
                "   echo 'a\n  b\nc'\n   cat <<X\n   d\n   X\n   echo 'e\nf'",
                "echo 'a\n  b\nc'\ncat <<X\nd\nX\necho 'e\nf'",
            ),
        ] {
            let text = format!("1. Run:\n   ```sh\n{text}\n   ```");

            assert_eq!(of(Kind::Code, &text), [block], "{text:?}");
        }
    }

    #[test]
    fn items_reads_hostile_text_in_linear_time() {
        let size = 512 * 1024;
        let fences: String = (3..250)
            .rev()
            .map(|length| format!("- a\n  {}\nx\n", "`".repeat(length)))
            .collect();
        let mut texts = vec![
            "- ".repeat(size / 4) + "x" + &" ".repeat(size / 2),
            " ".repeat(size / 2) + &"http://a|".repeat(size / 18),
            fences + &"x\n".repeat(size / 2),
            "- ```\n".to_owned() + &"  cat <<A\n".repeat(size / 10),
        ];

        for text in [
            "- ",
            "* - ",
            "> ",
            "1. ",
            "- a\n  ```\nx\n",
            "- ```\nx\n",
            "https://(",
            "\"https://a\" ",
            "\t",
        ] {
            texts.push(text.repeat(size / text.len()) + "x");
        }

        for text in texts {
            let start = Instant::now();

            items(&text);

            let elapsed = start.elapsed();
            let name = &text[..16];

            assert!(elapsed < Duration::from_secs(5), "{name:?}: {elapsed:?}");
        }
    }

    #[test]
    fn items_finds_urls_in_prose_and_targets() {
        for (text, urls) in [
            ("see https://a.example/x.", vec!["https://a.example/x"]),
            ("**http://a.example**, b", vec!["http://a.example"]),
            ("(https://a.example/b_(c))", vec!["https://a.example/b_(c)"]),
            (
                "[my label](https://a.example/b_(c)), d",
                vec!["https://a.example/b_(c)"],
            ),
            ("[x](https://a.example/y.)z", vec!["https://a.example/y."]),
            (
                "[https://good.example](https://evil.example \"t\")",
                vec!["https://good.example", "https://evil.example"],
            ),
            (
                "[a](https://a.example/1)/[b](https://a.example/2)",
                vec!["https://a.example/1", "https://a.example/2"],
            ),
            (
                "<https://a.example/?a[]=1&b=2>",
                vec!["https://a.example/?a[]=1&b=2"],
            ),
            ("`http://[::1]:80/`", vec!["http://[::1]:80/"]),
            (
                "https://a.example/wiki/Köln",
                vec!["https://a.example/wiki/Köln"],
            ),
            ("https://a.example\u{200b}.evil.example", vec![]),
            ("https://a.example\x1b[31m", vec![]),
            ("https://a.example/x?q=a|b c", vec![]),
            ("https://a.example/Ko\u{308}ln", vec![]),
            (
                "[x](https://a.example/?q=a|b) <https://a.example/?q=a|c>",
                vec!["https://a.example/?q=a|b", "https://a.example/?q=a|c"],
            ),
            (
                "[x](https://a.example/a]b{c)",
                vec!["https://a.example/a]b{c"],
            ),
            (r"[x](https://good.example\@evil.example/)", vec![]),
            ("<https://a.example/x y>", vec![]),
            ("[x](<https://a.example/x y>)", vec![]),
            ("[x](https://a.example/x y)", vec![]),
            ("„https://a.example“", vec!["https://a.example"]),
            ("\"https://a.example\", x", vec!["https://a.example"]),
            ("https://a.example/<owner>/<repo>/pulls", vec![]),
            ("https://a.example/<brand>", vec![]),
            (
                "https://a.example/1<br>https://a.example/2</td>",
                vec!["https://a.example/1", "https://a.example/2"],
            ),
            ("https://a.example/\"$ID\"/x", vec![]),
            ("\"https://a.example/\"$ID", vec![]),
            ("'https://a.example/x', y", vec!["https://a.example/x"]),
            ("https://a.example/'$ID'/x", vec![]),
            ("`curl https://a.example/`", vec!["https://a.example/"]),
            ("\"see https://a.example/\"", vec!["https://a.example/"]),
            ("„siehe https://a.example/“", vec!["https://a.example/"]),
            ("\"a\" `b` curl https://a.example/\"$ID\"", vec![]),
            ("\"a\" curl https://a.example/\" x", vec![]),
            ("it's https://a.example/' x", vec![]),
            ("it's 'at https://a.example/' x", vec!["https://a.example/"]),
            ("  |https://a.example/x|", vec!["https://a.example/x"]),
            (
                "https://a.example/1— https://a.example/2…",
                vec!["https://a.example/1", "https://a.example/2"],
            ),
            ("https://u:p@a.example/ http://u@b.example", vec![]),
            ("https://a.example/@x", vec!["https://a.example/@x"]),
            ("https:// http://. ftp://a httpd https", vec![]),
            ("```\nhttps://a.example\n```", vec![]),
        ] {
            assert_eq!(of(Kind::Link, text), urls, "{text:?}");
        }
    }

    #[test]
    fn items_finds_a_url_only_where_its_end_is_clear() {
        for (text, urls) in [
            (
                "`curl -L https://a.example/compose-$(uname -s)-$(uname -m) -o x`",
                vec![],
            ),
            (
                "https://a.example/{a, b}/x https://a.example/$( id )",
                vec![],
            ),
            ("[x](https://a.example/$(id \"-u\"))", vec![]),
            ("\"https://a.example/\"?q=$Q", vec![]),
            ("\"https://a.example/x\"\"$ID\"", vec![]),
            ("'https://a.example/'\"$ID\"", vec![]),
            ("\"https://a.example/\"-$ID", vec![]),
            (
                "(\"https://a.example/1\") \"https://a.example/2\".",
                vec!["https://a.example/1", "https://a.example/2"],
            ),
            (
                "`https://a.example/repos/*`",
                vec!["https://a.example/repos/*"],
            ),
            (
                "`curl https://a.example/repos/* -o x`",
                vec!["https://a.example/repos/*"],
            ),
            ("``https://a.example/x``", vec!["https://a.example/x"]),
            (
                "`curl \"https://a.example/x\"`",
                vec!["https://a.example/x"],
            ),
            ("**`https://a.example/x`**", vec!["https://a.example/x"]),
            ("|`https://a.example/x`|", vec!["https://a.example/x"]),
            ("curl \"https://a.example/\"`cmd`", vec![]),
            ("https://a.example/abc…/file", vec![]),
            ("`curl https://a.example/a}/b`", vec![]),
        ] {
            assert_eq!(of(Kind::Link, text), urls, "{text:?}");
        }
    }
}
