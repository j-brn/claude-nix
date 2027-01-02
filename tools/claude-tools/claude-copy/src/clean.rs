//! The one form of a text that is both shown and copied.

/// A text without control and format characters and without newlines at its end.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Clean {
    text: String,
    removed: usize,
}

impl Clean {
    pub(crate) fn new(raw: &str) -> Self {
        let mut removed = 0;
        let mut text = raw.replace("\r\n", "\n");

        text.retain(|c| {
            let kept = matches!(c, '\n' | '\t') || !(c.is_control() || is_format(c));

            removed += usize::from(!kept);
            kept
        });
        text.truncate(text.trim_end_matches('\n').len());

        Self { text, removed }
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// How many control and format characters were removed.
    pub(crate) fn removed(&self) -> usize {
        self.removed
    }
}

// Unicode's general category Cf.
fn is_format(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{600}'..='\u{605}'
            | '\u{61c}'
            | '\u{6dd}'
            | '\u{70f}'
            | '\u{890}'..='\u{891}'
            | '\u{8e2}'
            | '\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{110bd}'
            | '\u{110cd}'
            | '\u{13430}'..='\u{1343f}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0001}'
            | '\u{e0020}'..='\u{e007f}'
    )
}

/// Whether a terminal shows `c` as a visible character in cells of its own, in reading order from
/// left to right. Of the others some are blank, and tmux merges some into the cell before, from
/// which it drops what is too much.
pub(crate) fn is_plain(c: char) -> bool {
    let listed = matches!(
        c,
        '\u{a1}'..='\u{2ff}'
            | '\u{370}'..='\u{52f}'
            | '\u{10a0}'..='\u{10ff}'
            | '\u{1e00}'..='\u{1fff}'
            | '\u{2010}'..='\u{27ff}'
            | '\u{2801}'..='\u{2bff}'
            | '\u{3001}'..='\u{3029}'
            | '\u{3030}'..='\u{303e}'
            | '\u{3041}'..='\u{3163}'
            | '\u{3165}'..='\u{9fff}'
            | '\u{a720}'..='\u{a7ff}'
            | '\u{ac00}'..='\u{d7a3}'
            | '\u{f900}'..='\u{faff}'
            | '\u{ff01}'..='\u{ff9f}'
            | '\u{ffe0}'..='\u{ffe6}'
            | '\u{1d400}'..='\u{1d7ff}'
            | '\u{1f000}'..='\u{1f1e5}'
            | '\u{1f200}'..='\u{1f3fa}'
            | '\u{1f400}'..='\u{1faff}'
            | '\u{20000}'..='\u{323af}'
    );

    // The standard library escapes what is unassigned, blank or extends the character before it.
    matches!(c, ' '..='~') || listed && c.escape_debug().len() == 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_removes_and_counts_hidden_characters() {
        for (raw, text, removed) in [
            ("a\r\nb\r\n\r\n", "a\nb", 0),
            ("a\rb", "ab", 1),
            ("\x1b[31mred\x07\x7f\u{9b}2J", "[31mred2J", 4),
            ("rm \u{202e}fr-\u{202c} x", "rm fr- x", 2),
            ("a\u{200b}b\u{200d}c\u{feff}\u{ad}\u{e0041}", "abc", 5),
            ("a\tb  \n", "a\tb  ", 0),
            ("a\n\u{200b}\n", "a", 1),
            ("\r\u{200b}\n", "", 2),
            ("x\u{a0}y\u{fe0f}\u{2028}z", "x\u{a0}y\u{fe0f}\u{2028}z", 0),
        ] {
            let clean = Clean::new(raw);

            assert_eq!((clean.text(), clean.removed()), (text, removed), "{raw:?}");
            assert_eq!(Clean::new(clean.text()).text(), text, "{raw:?}");
        }
    }

    #[test]
    fn clean_keeps_only_newline_and_tab_of_the_control_characters() {
        let kept: String = (0..0xa0)
            .filter_map(char::from_u32)
            .filter(|c| c.is_control())
            .collect();

        assert_eq!(Clean::new(&format!("{kept}.")).text(), "\t\n.");
    }

    #[test]
    fn every_format_character_is_one_the_standard_library_escapes() {
        for c in (0..=0x10_ffff)
            .filter_map(char::from_u32)
            .filter(|c| is_format(*c))
        {
            assert!(c.escape_debug().len() > 1, "{:x}", u32::from(c));
        }
    }

    #[test]
    fn is_plain_holds_only_for_what_a_terminal_shows() {
        for c in "a~ä€ßλЖ好한カ→│😀".chars() {
            assert!(is_plain(c), "{c}");
        }
        for c in [
            '\n',
            '\t',
            '\u{a0}',
            '\u{301}',
            '\u{34f}',
            '\u{5d0}',
            '\u{627}',
            '\u{903}',
            '\u{115f}',
            '\u{1160}',
            '\u{1161}',
            '\u{2003}',
            '\u{2028}',
            '\u{2029}',
            '\u{2800}',
            '\u{3000}',
            '\u{3099}',
            '\u{3164}',
            '\u{e000}',
            '\u{fe0f}',
            '\u{ffa0}',
            '\u{1d159}',
            '\u{1f1e9}',
            '\u{1f3fb}',
            '\u{e0100}',
            '\u{10ffff}',
        ] {
            assert!(!is_plain(c), "{:x}", u32::from(c));
        }
    }
}
