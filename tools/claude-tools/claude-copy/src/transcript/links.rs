//! The links in a line of an answer's prose.

const MAX_BEFORE: usize = 4096;

/// The URLs in `line`, which is outside a code block, as far as it is clear where they end.
pub(super) fn links(line: &str) -> Vec<String> {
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
    use super::*;

    #[test]
    fn links_finds_urls_in_prose_and_targets() {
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
        ] {
            assert_eq!(links(text), urls, "{text:?}");
        }
    }

    #[test]
    fn links_finds_a_url_only_where_its_end_is_clear() {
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
            assert_eq!(links(text), urls, "{text:?}");
        }
    }
}
