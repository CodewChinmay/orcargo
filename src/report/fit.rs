//! Making text fit a terminal of a known width. A column is what a terminal shows as one place:
//! most characters take one, many of East Asia and most emoji take two.

use unicode_width::UnicodeWidthChar as _;

/// The narrowest a name is made before something else has to give way.
const NAME: usize = 12;

/// The width that wrapped text keeps beside the columns before it.
const REST: usize = 24;

fn of(letter: char) -> usize {
    letter.width().unwrap_or(0)
}

/// How many columns a text takes.
pub(crate) fn columns(text: &str) -> usize {
    text.chars().map(of).sum()
}

/// The longest start of a text that takes at most `width` columns.
fn start(text: &str, width: usize) -> &str {
    let mut used = 0;
    let end = text.char_indices().find(|(_, letter)| {
        used += of(*letter);
        used > width
    });
    end.and_then(|(end, _)| text.get(..end)).unwrap_or(text)
}

/// A name in at most `width` columns. A longer one loses its middle, as both ends tell names apart.
pub(crate) fn shorten(text: &str, width: usize) -> String {
    if columns(text) <= width {
        return text.to_owned();
    }
    let kept = width.saturating_sub(1);
    let head = start(text, kept.div_ceil(2));
    let mut used = 0;
    let tail = text.char_indices().rev().take_while(|(_, letter)| {
        used += of(*letter);
        used <= kept / 2
    });
    let tail = tail.last().and_then(|(at, _)| text.get(at..));
    format!("{head}…{}", tail.unwrap_or_default())
}

/// The lines of a text in at most `width` columns. A line that fits stays as it is, so that a drawing
/// under a line of a file keeps its places. A longer one breaks between words and keeps its indent;
/// a word that is longer than a line breaks too, after a `/` where that is near the end.
pub(crate) fn wrap(text: &str, width: usize) -> Vec<String> {
    // Room for at least one character of two columns.
    let width = width.max(2);
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let line = line.trim_end().replace('\t', "    ");
        if columns(&line) <= width {
            lines.push(line);
            continue;
        }
        let spaces = line.chars().take_while(|letter| *letter == ' ').count();
        let indent = " ".repeat(spaces.min(width / 2));
        let room = width.saturating_sub(indent.len()).max(2);
        let mut current = String::new();
        for mut word in line.split_whitespace() {
            if !current.is_empty() && columns(&current) + 1 + columns(word) <= room {
                current.push(' ');
                current.push_str(word);
                continue;
            }
            if !current.is_empty() {
                lines.push(format!("{indent}{current}"));
            }
            while columns(word) > room {
                let fits = start(word, room);
                let slash = fits.rfind('/').map(|at| at + 1);
                let at = slash.filter(|at| *at > fits.len() / 2);
                let Some((piece, rest)) = word.split_at_checked(at.unwrap_or(fits.len())) else {
                    break;
                };
                lines.push(format!("{indent}{piece}"));
                word = rest;
            }
            word.clone_into(&mut current);
        }
        if !current.is_empty() {
            lines.push(format!("{indent}{current}"));
        }
    }
    lines
}

/// Fits written text whose lines may end in a column of their own: what is too long goes on under the
/// start of that column, or else under the start of the line.
pub(crate) fn hang(text: &str, width: usize) -> String {
    let mut fitted = String::new();
    for line in text.lines() {
        if columns(line) <= width {
            fitted.push_str(line);
            fitted.push('\n');
            continue;
        }
        let words = line.trim_start();
        let lead = line.len() - words.len();
        let column = line.trim_end().rfind("  ").map(|at| at + 2);
        let at = column
            .filter(|at| {
                line.get(..*at)
                    .is_some_and(|head| columns(head) <= width / 2)
            })
            .unwrap_or(lead);
        let (head, rest) = line.split_at_checked(at).unwrap_or(("", line));
        let indent = columns(head);
        for (number, part) in wrap(rest, width.saturating_sub(indent)).iter().enumerate() {
            if number == 0 {
                fitted.push_str(head);
            } else {
                fitted.push_str(&" ".repeat(indent));
            }
            fitted.push_str(part);
            fitted.push('\n');
        }
    }
    fitted
}

/// The widths of the columns of a table in a terminal of `width`, where two spaces stand before each
/// column and the last one wraps. Only the columns in `names` are made narrower. Nothing when even
/// that leaves no room, so the table cannot be one.
pub(crate) fn narrow(mut widths: Vec<usize>, names: &[usize], width: usize) -> Option<Vec<usize>> {
    let Some((&last, before)) = widths.split_last() else {
        return Some(widths);
    };
    let taken = |before: &[usize]| 2 + before.iter().map(|column| column + 2).sum::<usize>();
    if taken(before) + last <= width {
        return Some(widths);
    }
    for &name in names {
        if let Some(column) = widths.get_mut(name) {
            *column = (*column).min((width / 3).max(NAME));
        }
    }
    let room = width.checked_sub(last.min(REST))?;
    loop {
        let (_, before) = widths.split_last()?;
        if taken(before) <= room {
            return Some(widths);
        }
        let widest = names
            .iter()
            .filter_map(|name| Some((*widths.get(*name)?, *name)))
            .filter(|(column, _)| *column > NAME)
            .max()?;
        *widths.get_mut(widest.1)? -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_name_loses_its_middle_and_no_more_than_asked() {
        assert_eq!(shorten("shop", 12), "shop");
        assert_eq!(shorten("abcdefghijklmnop", 9), "abcd…mnop");
        // Characters of two columns are counted as two.
        assert!(columns(&shorten("店店店店店店店店", 9)) <= 9);
    }

    #[test]
    fn wrapping_keeps_every_word_and_the_places_of_a_line_that_fits() {
        let text = "one two three four five\n    ^ here";
        assert_eq!(
            wrap(text, 9),
            ["one two", "three", "four five", "    ^", "    here"]
        );
        assert_eq!(wrap(text, 80), ["one two three four five", "    ^ here"]);
        assert_eq!(
            wrap("/srv/stacks/shop/current", 14),
            ["/srv/stacks/", "shop/current"]
        );
        for line in wrap("é 店店店店店店 plain", 5) {
            assert!(columns(&line) <= 5, "{line}");
        }
    }

    #[test]
    fn a_line_goes_on_under_its_last_column() {
        assert_eq!(
            hang("  size  one two three four\n", 20),
            "  size  one two\n        three four\n"
        );
    }
}
