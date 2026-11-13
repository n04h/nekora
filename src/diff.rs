use crate::git::DiffLine;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Hunk,
    Inline,
    Split,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Hunk => "Hunk",
            Self::Inline => "Inline",
            Self::Split => "Split",
        }
    }
    pub fn context(self) -> usize {
        match self {
            Self::Hunk => 5,
            Self::Inline | Self::Split => 1_000_000,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SplitRow {
    Pair(Option<usize>, Option<usize>),
    Meta(usize),
}

pub fn widest_line(lines: &[DiffLine]) -> Option<usize> {
    lines
        .iter()
        .enumerate()
        .max_by_key(|(_, l)| {
            l.text
                .chars()
                .map(|c| {
                    if c == '\t' {
                        4
                    } else if c.is_ascii() {
                        1
                    } else {
                        2
                    }
                })
                .sum::<usize>()
        })
        .map(|(i, _)| i)
}

/// Align replacement runs, leaving blank cells for unequal additions/deletions.
/// Indices borrow the original lines instead of duplicating the file contents.
pub fn split_rows(lines: &[DiffLine]) -> Vec<SplitRow> {
    let mut rows = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        match lines[i].kind {
            '+' | '-' => {
                let (mut old, mut new, mut notes) = (Vec::new(), Vec::new(), Vec::new());
                while i < lines.len() && matches!(lines[i].kind, '+' | '-' | '\\') {
                    match lines[i].kind {
                        '-' => old.push(i),
                        '+' => new.push(i),
                        _ => notes.push(i),
                    }
                    i += 1;
                }
                for n in 0..old.len().max(new.len()) {
                    rows.push(SplitRow::Pair(old.get(n).copied(), new.get(n).copied()));
                }
                rows.extend(notes.into_iter().map(SplitRow::Meta));
            }
            ' ' => {
                rows.push(SplitRow::Pair(Some(i), Some(i)));
                i += 1;
            }
            _ => {
                rows.push(SplitRow::Meta(i));
                i += 1;
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::diff_lines;
    #[test]
    fn split_aligns_unequal_replacements_and_keeps_hunk_boundaries() {
        let lines =
            diff_lines("@@ -1,3 +1,2 @@\n same\n-old\n-extra\n+new\n@@ -20,0 +20,1 @@\n+added\n");
        assert_eq!(
            split_rows(&lines),
            vec![
                SplitRow::Meta(0),
                SplitRow::Pair(Some(1), Some(1)),
                SplitRow::Pair(Some(2), Some(4)),
                SplitRow::Pair(Some(3), None),
                SplitRow::Meta(5),
                SplitRow::Pair(None, Some(6)),
            ]
        );
    }
    #[test]
    fn split_keeps_no_newline_and_binary_messages() {
        let lines = diff_lines(
            "@@ -1 +1 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n",
        );
        assert_eq!(
            split_rows(&lines),
            vec![
                SplitRow::Meta(0),
                SplitRow::Pair(Some(1), Some(3)),
                SplitRow::Meta(2),
                SplitRow::Meta(4)
            ]
        );
        assert_eq!(
            split_rows(&diff_lines("Binary files a and b differ")),
            vec![SplitRow::Meta(0)]
        );
        assert!(split_rows(&[]).is_empty());
    }
}
