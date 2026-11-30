use super::HunkPatch;
use anyhow::{Context, Result, bail, ensure};
use std::fmt::Write as _;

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
        ensure!(self.can_stage_line(), "この差分は行単位で操作できません");
        let hunk = self.hunks.get(index).context("Hunkが見つかりません")?;
        let metadata = &self.patch[..self.hunks[0].start];
        let mut body = self.patch[hunk.start..hunk.end].split_terminator('\n');
        let header = body.next().context("Hunkが見つかりません")?;
        let (old_path, new_path) = (field(metadata, "--- ")?, field(metadata, "+++ ")?);
        let (source_path, destination_path, source_sign, destination_sign, range) = if reverse {
            (new_path, old_path, b'+', b'-', update_range(header, '+')?)
        } else {
            (old_path, new_path, b'-', b'+', update_range(header, '-')?)
        };

        let mut rows: Vec<Row<'_>> = Vec::new();
        for (i, raw) in body.enumerate() {
            match raw.as_bytes().first().copied() {
                Some(sign @ (b' ' | b'-' | b'+')) => rows.push(Row {
                    offset: i + 1,
                    sign,
                    line: Line {
                        text: &raw[1..],
                        newline: true,
                    },
                }),
                Some(b'\\') => {
                    rows.last_mut()
                        .context("差分の改行情報が無効です")?
                        .line
                        .newline = false
                }
                _ => bail!("差分の行を読み込めませんでした"),
            }
        }
        let selected = rows
            .iter()
            .position(|row| row.offset == offset && row.sign != b' ')
            .context("変更行が見つかりません")?;
        let start = rows[..selected]
            .iter()
            .rposition(|row| row.sign == b' ')
            .map_or(0, |i| i + 1);
        let end = rows[selected..]
            .iter()
            .position(|row| row.sign == b' ')
            .map_or(rows.len(), |i| selected + i);

        // Use the same pairing as Split: the nth removal and addition in each
        // contiguous change become one replacement, with any excess left unpaired.
        let ordinal = rows[start..selected]
            .iter()
            .filter(|row| row.sign == rows[selected].sign)
            .count();
        let source_count = rows[start..end]
            .iter()
            .filter(|row| row.sign == source_sign)
            .count();
        let before_run = rows[..start]
            .iter()
            .filter(|row| row.sign != destination_sign)
            .count();
        let insertion = rows[start..end]
            .iter()
            .filter(|row| row.sign == destination_sign)
            .nth(ordinal)
            .map(|row| row.line);
        let source: Vec<_> = rows
            .iter()
            .filter(|row| row.sign != destination_sign)
            .map(|row| row.line)
            .collect();
        let position = before_run + ordinal.min(source_count);
        let mut target = source.clone();
        target.splice(
            position..position + usize::from(ordinal < source_count),
            insertion,
        );
        // An existing unterminated EOF line needs a separator if an insertion follows it.
        if let Some((_, prefix)) = target.split_last_mut() {
            for line in prefix {
                line.newline = true;
            }
        }
        ensure!(source != target, "選択した行に反映できる変更がありません");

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
        } else if destination_path == "/dev/null" && target.is_empty() {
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

        let target_start = match (source.is_empty(), target.is_empty()) {
            (true, false) => range + 1,
            (false, true) => range.saturating_sub(1),
            _ => range,
        };
        writeln!(
            patch,
            "@@ -{range},{} +{target_start},{} @@",
            source.len(),
            target.len()
        )?;
        let prefix = source
            .iter()
            .zip(&target)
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
        Ok(patch)
    }
}

fn field<'a>(header: &'a str, prefix: &str) -> Result<&'a str> {
    header
        .lines()
        .find_map(|line| line.strip_prefix(prefix))
        .context("差分のファイル情報が見つかりません")
}

fn update_range(header: &str, sign: char) -> Result<usize> {
    header
        .split_whitespace()
        .take(3)
        .find_map(|field| field.strip_prefix(sign))
        .and_then(|field| field.split(',').next()?.parse().ok())
        .context("Hunkの行番号が無効です")
}
