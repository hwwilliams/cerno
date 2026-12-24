//! What changed in a version, from the Markdown of its release's notes (D-172). The notes come
//! from the network, so they're cleaned and cut before they're kept or shown.

/// The most bytes of one version's changes that are kept.
const MOST_BYTES: usize = 16 * 1024;

/// The most lines of one version's changes that are kept.
const MOST_LINES: usize = 200;

/// The last line of changes that were cut.
const CUT: &str = "…";

/// A line of a version's changes. Markdown other than headings and list items is plain text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Heading(String),
    Item(String),
    Text(String),
}

/// The changes at the top of `notes`, a release's description. They end at the first `## `
/// heading, where the install steps start. Characters that a reader can't see, or that turn the
/// text round, are left out, and long changes are cut.
pub(crate) fn of_release(notes: &str) -> String {
    let mut kept = String::new();
    // Every line is counted, so a flood of empty ones ends too.
    for (i, line) in notes.lines().enumerate() {
        if line.starts_with("## ") {
            break;
        }
        let line = clean(line);
        // Room for the line's end, and for the mark that says the rest is cut.
        let room = (MOST_BYTES - kept.len()).saturating_sub(CUT.len() + 1);
        if i == MOST_LINES || line.len() > room {
            let part = &line[..line.floor_char_boundary(room)];
            if i < MOST_LINES && !part.is_empty() {
                kept.push_str(part);
                kept.push('\n');
            }
            kept.push_str(CUT);
            break;
        }
        kept.push_str(&line);
        kept.push('\n');
    }
    kept.trim().to_owned()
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
        for notes in ["", "\n\n", "## Install\n\nDownload it.", "\n## Install"] {
            assert_eq!(of_release(notes), "", "{notes:?}");
        }
        assert_eq!(lines(""), []);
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
        let one_line = "é".repeat(MOST_BYTES);
        let long_items = format!("- {}\n", "x".repeat(300)).repeat(500);
        let many_items = "- x\n".repeat(MOST_LINES + 1);
        let empty_lines = format!("- x{}- y", "\n".repeat(1_000_000));
        for notes in [one_line, long_items, many_items, empty_lines] {
            let changes = of_release(&notes);
            assert!(changes.len() <= MOST_BYTES, "{}", changes.len());
            assert!(changes.lines().count() <= MOST_LINES + 1);
            assert_eq!(lines(&changes).last(), Some(&text(CUT)));
            // What's kept reads back the same.
            assert_eq!(of_release(&changes), changes);
        }
    }

    #[test]
    fn changes_at_the_limit_are_whole() {
        let items = "- x\n".repeat(MOST_LINES);
        assert_eq!(of_release(&items), items.trim());
    }
}
