use super::{Hunk, HunkPatch};
use crate::i18n::tr;
use anyhow::{Context, Result, bail, ensure};
use std::{collections::HashSet, fmt::Write as _};

#[derive(Clone, Debug)]
pub struct HunkLines {
    pub index: usize,
    pub offsets: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Line<'a> {
    text: &'a str,
    newline: bool,
}

struct Row<'a> {
    offset: usize,
    sign: u8,
    line: Line<'a>,
}

impl HunkPatch {
    pub fn can_stage_line(&self) -> bool {
        let Some(first) = self.hunks.first() else {
            return false;
        };
        !self.patch[..first.start].lines().any(|line| {
            [
                "index ",
                "new file mode ",
                "deleted file mode ",
                "old mode ",
                "new mode ",
            ]
            .iter()
            .any(|prefix| line.starts_with(prefix))
                && matches!(line.rsplit_once(' '), Some((_, "120000" | "160000")))
        })
    }

    pub(super) fn selected_line(
        &self,
        index: usize,
        offset: usize,
        reverse: bool,
    ) -> Result<String> {
        self.selected_lines(
            &[HunkLines {
                index,
                offsets: vec![offset],
            }],
            reverse,
        )
    }

    pub(super) fn selected_lines(&self, selections: &[HunkLines], reverse: bool) -> Result<String> {
        ensure!(
            self.can_stage_line(),
            tr!(
                "Individual lines cannot be changed in this diff",
                "この差分は行単位で操作できません"
            )
        );
        ensure!(
            selections
                .windows(2)
                .all(|pair| pair[0].index < pair[1].index),
            tr!(
                "The selected hunks are out of order",
                "選択したハンクの順序が無効です"
            )
        );
        let metadata = &self.patch[..self.hunks[0].start];
        let (old_path, new_path) = (field(metadata, "--- ")?, field(metadata, "+++ ")?);
        let (source_path, destination_path) = if reverse {
            (new_path, old_path)
        } else {
            (old_path, new_path)
        };
        let mut body = String::new();
        let mut line_delta = 0isize;
        let mut deletes_file = false;
        for selection in selections {
            let hunk = self
                .hunks
                .get(selection.index)
                .context(tr!("Hunk not found", "ハンクが見つかりません"))?;
            let edit = self.project_lines(hunk, &selection.offsets, reverse)?;
            if edit.source == edit.target {
                continue;
            }
            // Git numbers nonempty ranges from one and empty ranges from zero.
            let source_offset = edit.start - usize::from(!edit.source.is_empty());
            let target_start = source_offset.checked_add_signed(line_delta).context(tr!(
                "Invalid line number in the hunk",
                "ハンクの行番号が無効です"
            ))? + usize::from(!edit.target.is_empty());
            edit.write(&mut body, target_start)?;
            line_delta += edit.target.len() as isize - edit.source.len() as isize;
            deletes_file |= destination_path == "/dev/null" && edit.target.is_empty();
        }
        ensure!(
            !body.is_empty(),
            tr!(
                "There are no changes to apply on the selected lines",
                "選択した行に反映できる変更がありません"
            )
        );

        let path = if source_path == "/dev/null" {
            destination_path
        } else {
            source_path
        };
        let mut patch = String::new();
        writeln!(patch, "diff --git {}", field(metadata, "diff --git ")?)?;
        if source_path == "/dev/null" {
            let mode = field(
                metadata,
                if reverse {
                    "deleted file mode "
                } else {
                    "new file mode "
                },
            )?;
            writeln!(patch, "new file mode {mode}\n--- /dev/null\n+++ {path}")?;
        } else if deletes_file {
            let mode = field(
                metadata,
                if reverse {
                    "new file mode "
                } else {
                    "deleted file mode "
                },
            )?;
            writeln!(patch, "deleted file mode {mode}\n--- {path}\n+++ /dev/null")?;
        } else {
            writeln!(patch, "--- {path}\n+++ {path}")?;
        }
        patch.push_str(&body);
        Ok(patch)
    }

    fn project_lines(&self, hunk: &Hunk, offsets: &[usize], reverse: bool) -> Result<HunkEdit<'_>> {
        let mut body = self.patch[hunk.start..hunk.end].split_terminator('\n');
        let header = body
            .next()
            .context(tr!("Hunk not found", "ハンクが見つかりません"))?;
        let (source_sign, target_sign, source_range) = if reverse {
            (b'+', b'-', update_range(header, '+')?)
        } else {
            (b'-', b'+', update_range(header, '-')?)
        };
        let mut rows: Vec<Row<'_>> = Vec::new();
        for (index, raw) in body.enumerate() {
            match raw.as_bytes().first().copied() {
                Some(sign @ (b' ' | b'-' | b'+')) => rows.push(Row {
                    offset: index + 1,
                    sign,
                    line: Line {
                        text: &raw[1..],
                        newline: true,
                    },
                }),
                Some(b'\\') => {
                    rows.last_mut()
                        .context(tr!(
                            "Invalid newline marker in the diff",
                            "差分の改行情報が無効です"
                        ))?
                        .line
                        .newline = false;
                }
                _ => bail!(tr!(
                    "Could not read the diff line",
                    "差分の行を読み込めませんでした"
                )),
            }
        }
        let mut selected: HashSet<_> = offsets.iter().copied().collect();
        let mut source = Vec::new();
        let mut target = Vec::new();
        for run in rows.chunk_by(|a, b| (a.sign == b' ') == (b.sign == b' ')) {
            if run[0].sign == b' ' {
                source.extend(run.iter().map(|row| row.line));
                target.extend(run.iter().map(|row| row.line));
                continue;
            }

            // Pair replacements the same way as Split. Selecting either side applies
            // that pair once, while excess additions and deletions stand on their own.
            let before: Vec<_> = run.iter().filter(|row| row.sign == source_sign).collect();
            let after: Vec<_> = run.iter().filter(|row| row.sign == target_sign).collect();
            crate::diff::align_replacements(
                &before,
                &after,
                |row| {
                    // Match str::lines in the preview without changing the patch bytes.
                    row.line.text.strip_suffix('\r').unwrap_or(row.line.text)
                },
                |old, new| {
                    let old_selected = old.is_some_and(|row| selected.remove(&row.offset));
                    let new_selected = new.is_some_and(|row| selected.remove(&row.offset));
                    source.extend(old.map(|row| row.line));
                    let result = if old_selected || new_selected {
                        new
                    } else {
                        old
                    };
                    target.extend(result.map(|row| row.line));
                },
            );
        }
        ensure!(
            selected.is_empty(),
            tr!(
                "The selected changed lines could not be found",
                "選択した変更行が見つかりません"
            )
        );
        // An existing unterminated EOF line needs a separator if an insertion follows it.
        if let Some((_, prefix)) = target.split_last_mut() {
            for line in prefix {
                line.newline = true;
            }
        }
        ensure!(
            source_range > 0 || source.is_empty(),
            tr!(
                "Invalid line number in the hunk",
                "ハンクの行番号が無効です"
            )
        );
        Ok(HunkEdit {
            start: source_range,
            source,
            target,
        })
    }
}

struct HunkEdit<'a> {
    start: usize,
    source: Vec<Line<'a>>,
    target: Vec<Line<'a>>,
}

impl HunkEdit<'_> {
    fn write(&self, patch: &mut String, target_start: usize) -> Result<()> {
        let (source, target) = (&self.source, &self.target);
        writeln!(
            patch,
            "@@ -{},{} +{target_start},{} @@",
            self.start,
            source.len(),
            target.len()
        )?;
        let prefix = source
            .iter()
            .zip(target)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = source[prefix..]
            .iter()
            .rev()
            .zip(target[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        for (sign, lines) in [
            (' ', &source[..prefix]),
            ('-', &source[prefix..source.len() - suffix]),
            ('+', &target[prefix..target.len() - suffix]),
            (' ', &source[source.len() - suffix..]),
        ] {
            for line in lines {
                writeln!(patch, "{sign}{}", line.text)?;
                if !line.newline {
                    patch.push_str("\\ No newline at end of file\n");
                }
            }
        }
        Ok(())
    }
}

fn field<'a>(header: &'a str, prefix: &str) -> Result<&'a str> {
    header
        .lines()
        .find_map(|line| line.strip_prefix(prefix))
        .context(tr!(
            "File information is missing from the diff",
            "差分のファイル情報が見つかりません"
        ))
}

fn update_range(header: &str, sign: char) -> Result<usize> {
    header
        .split_whitespace()
        .take(3)
        .find_map(|field| field.strip_prefix(sign))
        .and_then(|field| field.split(',').next()?.parse().ok())
        .context(tr!(
            "Invalid line number in the hunk",
            "ハンクの行番号が無効です"
        ))
}
