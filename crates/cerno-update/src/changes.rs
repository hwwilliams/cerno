//! What changed in a version, from the Markdown of its release's notes (D-172). The notes come
//! from the network, so they're cleaned and cut before they're kept or shown.

use crate::Version;

/// The most rows of one version's changes that are kept.
const MOST_ROWS: usize = 250;

/// The last line of changes that were cut.
const CUT: &str = "…";

/// A line of a version's changes. Markdown other than headings and list items is plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Heading(String),
    Item(String),
    Text(String),
}

/// What changed in one version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    pub version: Version,
    /// The changes in Markdown, as `lines` reads them. Empty when the version lists none.
    pub text: String,
}

/// The changes at the top of `notes`, a release's description. They end at the first `## `
/// heading, where the install steps start. Characters that a reader can't see, or that turn the
/// text round, are left out, and long changes are cut.
pub(crate) fn of_release(notes: &str) -> String {
    let mut kept = String::new();
    let mut room = MOST_ROWS;
    let lines = notes.lines().map(clean);
    // Cleaned first, so the text ends at the same heading when it's kept and read again.
    for line in lines.take_while(|line| !line.trim_start().starts_with("## ")) {
        let rows = rows(&line);
        if rows > room {
            kept.push_str(CUT);
            break;
        }
        room -= rows;
        kept.push_str(&line);
        kept.push('\n');
    }
    kept.trim().to_owned()
}

/// The changes that `changelog`, the text of CHANGELOG.md, lists for `version`, cut as those of a
/// release are. Empty when the version has no heading there, such as `## 0.2.0 – 2027-01-10`.
pub fn of_version(changelog: &str, version: Version) -> String {
    let version = version.to_string();
    let is_heading = |line: &str| {
        let words = line.strip_prefix("## ").map(str::split_whitespace);
        words.and_then(|mut words| words.next()) == Some(&version)
    };
    let mut rest = changelog.split_inclusive('\n');
    if rest.any(is_heading) {
        of_release(&rest.collect::<String>())
    } else {
        String::new()
    }
}

/// How long `text` is, in rows of 80 bytes. Each line starts a row, so a flood of short lines
/// counts as well as one line without end.
pub(crate) fn rows(text: &str) -> usize {
    text.split('\n').map(|line| 1 + line.len() / 80).sum()
}

/// `line` with a space for each tab, and without the other characters that a reader can't see or
/// that change the direction of the text.
fn clean(line: &str) -> String {
    line.chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{61C}'
                        | '\u{200B}'
                        | '\u{200E}'
                        | '\u{200F}'
                        | '\u{2028}'..='\u{202E}'
                        | '\u{2060}'..='\u{206F}'
                        | '\u{FEFF}'
                )
        })
        .collect()
}

/// The lines of `changes`, for the window to draw. An item that goes on in the next line is one
/// item.
pub fn lines(changes: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut in_item = false;
    for line in changes.lines().map(str::trim) {
        let item = ["- ", "* ", "+ "]
            .iter()
            .find_map(|mark| line.strip_prefix(mark));
        if line.is_empty() {
            in_item = false;
        } else if let Some(text) = heading(line) {
            lines.push(Line::Heading(text.to_owned()));
            in_item = false;
        } else if let Some(text) = item {
            lines.push(Line::Item(text.trim().to_owned()));
            in_item = true;
        } else if in_item
            && line != CUT
            && let Some(Line::Item(text)) = lines.last_mut()
        {
            text.push(' ');
            text.push_str(line);
        } else {
            lines.push(Line::Text(line.to_owned()));
        }
    }
    lines
}

/// The text of `line` when it's a Markdown heading, such as `### Added`.
fn heading(line: &str) -> Option<&str> {
    let text = line.trim_start_matches('#');
    let marks = line.len() - text.len();
    let text = text.strip_prefix(' ')?.trim();
    ((1..=6).contains(&marks) && !text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(text: &str) -> Line {
        Line::Item(text.into())
    }

    fn text(text: &str) -> Line {
        Line::Text(text.into())
    }

    #[test]
    fn the_changes_end_where_the_install_steps_start() {
        let notes =
            "\n### Added\r\n\r\n- One.\r\n- Two.\r\n\r\n## Install\r\n\r\n- Not a change.\r\n";
        let changes = of_release(notes);
        assert_eq!(changes, "### Added\n\n- One.\n- Two.");
        assert_eq!(
            lines(&changes),
            [Line::Heading("Added".into()), item("One."), item("Two.")]
        );
    }

    #[test]
    fn notes_that_start_with_the_install_steps_list_no_change() {
        for notes in [
            "",
            "\n\n",
            "## Install\n\nDownload it.",
            "\n## Install",
            "  ## Install",
            "##\tInstall",
            "\u{feff}## Install",
        ] {
            assert_eq!(of_release(notes), "", "{notes:?}");
        }
        assert_eq!(lines(""), []);
    }

    #[test]
    fn the_changelog_gives_one_versions_changes() {
        let changelog = "\
# Changelog

## Unreleased

- Not yet.

## 0.10.0 – 2027-03-01

### Added

- Tenth.

## 0.1.0

- First.
";
        let of = |version| of_version(changelog, Version::parse(version).unwrap());
        assert_eq!(of("0.10.0"), "### Added\n\n- Tenth.");
        assert_eq!(of("0.1.0"), "- First.");
        assert_eq!(of("0.2.0"), "");
    }

    #[test]
    fn markdown_other_than_headings_and_items_is_plain_text() {
        let changes = "\
See [the page](https://example.com) and `code`.
1. **First**
<b>Bold</b>
#Not a heading
####### Nor this
#
-Nor an item
* Star
  that goes on
+ Plus

After the list";
        assert_eq!(
            lines(changes),
            [
                text("See [the page](https://example.com) and `code`."),
                text("1. **First**"),
                text("<b>Bold</b>"),
                text("#Not a heading"),
                text("####### Nor this"),
                text("#"),
                text("-Nor an item"),
                item("Star that goes on"),
                item("Plus"),
                text("After the list"),
            ]
        );
    }

    #[test]
    fn characters_that_cant_be_seen_or_turn_the_text_round_are_left_out() {
        let notes =
            "- a\u{0}b\u{1b}[31m\tc\u{202e}d\u{2066}e\u{feff}f\u{200f}g\u{2028}h\u{7f}é – 写真";
        assert_eq!(of_release(notes), "- ab[31m cdefghé – 写真");
    }

    #[test]
    fn long_changes_are_cut_and_say_so() {
        let one_line = "é".repeat(100_000);
        let long_items = format!("- {}\n", "x".repeat(300)).repeat(500);
        let many_items = "- x\n".repeat(MOST_ROWS + 1);
        let empty_lines = format!("- x{}- y", "\n".repeat(1_000_000));
        for notes in [one_line, long_items, many_items, empty_lines] {
            let changes = of_release(&notes);
            assert!(rows(&changes) <= MOST_ROWS + 1, "{}", rows(&changes));
            assert_eq!(lines(&changes).last(), Some(&text(CUT)));
            // What's kept reads back the same.
            assert_eq!(of_release(&changes), changes);
        }
    }

    #[test]
    fn changes_at_the_limit_are_whole() {
        let items = "- x\n".repeat(MOST_ROWS);
        assert_eq!(of_release(&items), items.trim());
    }
}
