use crate::git::{self, DiffLine, FileChange, HunkPatch, Selection};
use std::{ops::Range, path::Path, sync::Arc};

const MAX_DISPLAY_LINE_BYTES: usize = 8 * 1024;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    Image,
    Markdown,
    #[default]
    Hunk,
    Inline,
    Split,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Image => "画像",
            Self::Markdown => "プレビュー",
            Self::Hunk => "Hunk",
            Self::Inline => "Inline",
            Self::Split => "Split",
        }
    }
    pub fn context(self) -> usize {
        match self {
            Self::Image | Self::Markdown => 0,
            Self::Hunk => git::HUNK_CONTEXT,
            Self::Inline | Self::Split => 1_000_000,
        }
    }

    pub fn is_preview(self) -> bool {
        matches!(self, Self::Image | Self::Markdown)
    }

    pub fn preview_for(path: &str) -> Option<Self> {
        if crate::markdown_preview::supported(path) {
            Some(Self::Markdown)
        } else if crate::image_preview::supported(path) {
            Some(Self::Image)
        } else {
            None
        }
    }
}

/// All derived rows belong to the same Git snapshot. Build them on the worker
/// so the UI only swaps a finished preview when the request is still current.
#[derive(Default)]
pub struct Preview {
    pub image: Option<Result<crate::image_preview::ImagePreview, String>>,
    pub markdown: Option<Result<crate::markdown_preview::MarkdownPreview, String>>,
    pub limit: Option<git::PreviewLimit>,
    pub lines: Vec<DiffLine>,
    pub hunk_actions: Vec<Option<usize>>,
    pub staging: Option<Arc<HunkPatch>>,
    pub split_rows: Vec<SplitRow>,
    pub inline_marks: Arc<ChangeMarks>,
    pub split_marks: Arc<ChangeMarks>,
    pub sections: Vec<TextSection>,
    pub max_line_number: usize,
    pub shortened_lines: bool,
}

impl Preview {
    pub fn list_len(&self) -> usize {
        self.markdown
            .as_ref()
            .and_then(|document| document.as_ref().ok())
            .map_or(self.split_rows.len(), |document| document.blocks.len())
    }

    pub fn hunk_position(&self, line: usize) -> Option<(usize, usize)> {
        let patch = self.staging.as_ref()?;
        let section = self
            .sections
            .partition_point(|section| section.start <= line);
        let header = self.sections.get(section.checked_sub(1)?)?.start;
        let hunk = self.hunk_actions.get(header).copied().flatten()?;
        let offset = line - header;
        (offset < patch.hunks.get(hunk)?.line_count).then_some((hunk, offset))
    }

    pub fn can_stage_line(&self, line: usize) -> bool {
        matches!(self.lines[line].kind, '+' | '-')
            && self
                .staging
                .as_ref()
                .is_some_and(|patch| patch.can_stage_line())
    }

    pub fn load(
        path: &Path,
        selection: &Selection,
        file: &FileChange,
        staged: bool,
        mode: Mode,
    ) -> anyhow::Result<Self> {
        if mode == Mode::Image {
            let image = git::preview_bytes(
                path,
                selection,
                file,
                staged,
                crate::image_preview::MAX_BYTES,
            )
            .and_then(|snapshot| {
                snapshot
                    .map(|(data, deleted)| {
                        crate::image_preview::ImagePreview::decode(&file.path, &data, deleted)
                    })
                    .transpose()
            })
            .map_err(|e| format!("画像を表示できませんでした（{e}）"))
            .transpose();
            return Ok(Self {
                image,
                ..Self::default()
            });
        }
        if mode == Mode::Markdown {
            let markdown = git::preview_bytes(
                path,
                selection,
                file,
                staged,
                crate::markdown_preview::MAX_BYTES,
            )
            .and_then(|snapshot| {
                snapshot
                    .map(|(data, deleted)| {
                        crate::markdown_preview::MarkdownPreview::parse(&data, deleted)
                    })
                    .transpose()
            })
            .map_err(|error| format!("Markdown を表示できませんでした（{error}）"))
            .transpose();
            return Ok(Self {
                markdown,
                ..Self::default()
            });
        }
        match Self::load_text(path, selection, file, staged, mode) {
            Err(error) if error.is::<git::PreviewLimit>() => Ok(Self {
                limit: Some(error.downcast::<git::PreviewLimit>()?),
                ..Self::default()
            }),
            result => result,
        }
    }

    fn load_text(
        path: &Path,
        selection: &Selection,
        file: &FileChange,
        staged: bool,
        mode: Mode,
    ) -> anyhow::Result<Self> {
        let staging = if *selection == Selection::Working {
            Some(git::hunk_patch(path, file, staged)?).filter(|p| !p.hunks.is_empty())
        } else {
            None
        };
        let (mut lines, hunk_actions) = match (mode, &staging) {
            (_, Some(patch)) if mode == Mode::Hunk || file.status == "??" && !staged => {
                // The canonical patch itself is both the preview and the action target.
                let lines = git::diff_lines(&patch.patch);
                let mut indices = 0..patch.hunks.len();
                let actions = lines
                    .iter()
                    .map(|line| {
                        if line.kind == '@' {
                            indices.next()
                        } else {
                            None
                        }
                    })
                    .collect();
                (lines, actions)
            }
            _ => {
                let text = git::patch_with_context(path, selection, file, staged, mode.context())?;
                match &staging {
                    Some(patch) => staging_lines(&text, &patch.patch),
                    None => (git::diff_lines(&text), Vec::new()),
                }
            }
        };
        // Shorten the display after matching the canonical patch. Git still receives the
        // exact patch, including any text beyond the display limit.
        let shortened_lines = shorten_display_lines(&mut lines);
        let max_line_number = lines
            .iter()
            .flat_map(|line| [line.old, line.new])
            .flatten()
            .max()
            .unwrap_or_default();
        // Inline and Split share a full-context preview and can switch without reloading.
        let (split_rows, inline_marks, split_marks) = if mode == Mode::Hunk {
            Default::default()
        } else {
            let split_rows = split_rows(&lines);
            let inline_marks = ChangeMarks::from_rows(
                lines
                    .iter()
                    .map(|line| (line.kind == '+', line.kind == '-')),
            );
            let split_marks = ChangeMarks::from_rows(split_rows.iter().map(|row| match *row {
                SplitRow::Pair(left, right) => (
                    right.is_some_and(|i| lines[i].kind == '+'),
                    left.is_some_and(|i| lines[i].kind == '-'),
                ),
                SplitRow::Meta(_) => (false, false),
            }));
            (split_rows, Arc::new(inline_marks), Arc::new(split_marks))
        };
        Ok(Self {
            split_rows,
            inline_marks,
            split_marks,
            sections: text_sections(&lines),
            staging: staging.map(Arc::new),
            lines,
            hunk_actions,
            max_line_number,
            shortened_lines,
            ..Self::default()
        })
    }
}

#[derive(Default)]
pub struct ChangeMarks {
    pub added: Vec<Range<usize>>,
    pub deleted: Vec<Range<usize>>,
}

impl ChangeMarks {
    fn from_rows(rows: impl Iterator<Item = (bool, bool)>) -> Self {
        let mut marks = Self::default();
        for (index, (added, deleted)) in rows.enumerate() {
            if added {
                Self::add(&mut marks.added, index);
            }
            if deleted {
                Self::add(&mut marks.deleted, index);
            }
        }
        marks
    }

    fn add(ranges: &mut Vec<Range<usize>>, index: usize) {
        if let Some(last) = ranges.last_mut().filter(|range| range.end == index) {
            last.end += 1;
        } else {
            ranges.push(index..index + 1);
        }
    }
}

fn shorten_display_lines(lines: &mut [DiffLine]) -> bool {
    let mut shortened = false;
    for line in lines {
        // A tab uses four bytes once expanded for display.
        if line.text.len() <= MAX_DISPLAY_LINE_BYTES / 4 {
            continue;
        }
        let mut display_bytes = 0;
        for (index, ch) in line.text.char_indices() {
            display_bytes += if ch == '\t' { 4 } else { ch.len_utf8() };
            if display_bytes > MAX_DISPLAY_LINE_BYTES {
                let mut prefix = line.text[..index].to_owned();
                prefix.push('…');
                line.text = prefix;
                shortened = true;
                break;
            }
        }
    }
    shortened
}

#[derive(Debug, PartialEq, Eq)]
pub enum SplitRow {
    Pair(Option<usize>, Option<usize>),
    Meta(usize),
}

pub struct TextSection {
    pub start: usize,
    pub widest_line: Option<usize>,
}

fn text_sections(lines: &[DiffLine]) -> Vec<TextSection> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut starts = std::iter::once(0)
        .chain((1..lines.len()).filter(|&index| lines[index].kind == '@'))
        .peekable();
    let mut sections = Vec::new();
    while let Some(start) = starts.next() {
        let end = starts.peek().copied().unwrap_or(lines.len());
        sections.push(TextSection {
            start,
            widest_line: widest_line(&lines[start..end]).map(|index| start + index),
        });
    }
    sections
}

fn widest_line(lines: &[DiffLine]) -> Option<usize> {
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.kind != '@')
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

/// Put each selectable five-context hunk at its actual location, even when the
/// full-file preview merges several hunks into one. Never attach an operation
/// to a preview that no longer contains the exact canonical changes.
pub fn staging_lines(preview: &str, canonical: &str) -> (Vec<DiffLine>, Vec<Option<usize>>) {
    let lines = crate::git::diff_lines(preview);
    let canonical = crate::git::diff_lines(canonical);
    let headers: Vec<_> = canonical
        .iter()
        .enumerate()
        .filter_map(|(i, line)| (line.kind == '@').then_some(i))
        .collect();
    let mut anchors = Vec::new();
    let mut cursor = 0;
    for (hunk, &header) in headers.iter().enumerate() {
        let end = headers.get(hunk + 1).copied().unwrap_or(canonical.len());
        let body = &canonical[header + 1..end];
        let Some(start) = (!body.is_empty())
            .then(|| {
                lines[cursor..]
                    .windows(body.len())
                    .position(|part| part == body)
            })
            .flatten()
        else {
            let actions = vec![None; lines.len()];
            return (lines, actions);
        };
        let start = cursor + start;
        anchors.push((start, header, hunk));
        cursor = start + body.len();
    }
    if anchors.is_empty() {
        let actions = vec![None; lines.len()];
        return (lines, actions);
    }
    let mut result = Vec::with_capacity(lines.len() + anchors.len());
    let mut actions = Vec::with_capacity(result.capacity());
    let mut anchors = anchors.into_iter().peekable();
    for (i, line) in lines.into_iter().enumerate() {
        if anchors.peek().is_some_and(|&(start, _, _)| start == i) {
            let (_, header, hunk) = anchors.next().unwrap();
            result.push(canonical[header].clone());
            actions.push(Some(hunk));
        }
        if line.kind != '@' {
            result.push(line);
            actions.push(None);
        }
    }
    (result, actions)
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
    fn fixed_hunk_headers_do_not_determine_horizontal_code_width() {
        let lines = diff_lines("@@ -1 +1 @@ a very long function name\n-short\n+longer code\n");
        assert_eq!(widest_line(&lines), Some(2));
    }
    #[test]
    fn full_file_preview_keeps_separate_stageable_hunks_at_their_actual_lines() {
        let canonical = "@@ -2,2 +2,3 @@ first\n same\n-old\n+new\n+extra\n@@ -20 +21 @@ last\n-before\n+after\n";
        let preview = "@@ -1,21 +1,22 @@\n prefix\n same\n-old\n+new\n+extra\n unchanged\n-before\n+after\n suffix\n";
        // The second hunk must match the real line numbers, too.
        let preview = preview.replace(
            " unchanged\n",
            &(4..20).map(|_| " unchanged\n").collect::<String>(),
        );
        let (lines, actions) = staging_lines(&preview, canonical);
        let anchors: Vec<_> = actions
            .iter()
            .enumerate()
            .filter_map(|(i, h)| h.map(|h| (i, h)))
            .collect();
        assert_eq!(anchors.len(), 2);
        for (line, hunk) in anchors {
            assert_eq!(lines[line].kind, '@');
            assert_eq!(lines[line + 1].old, Some(if hunk == 0 { 2 } else { 20 }));
        }
        assert_eq!(lines.iter().filter(|l| l.kind == '@').count(), 2);
        assert_eq!(lines[0].text, "prefix");
        assert_eq!(lines.last().unwrap().text, "suffix");
        // Split uses the same actionable headers rather than merging them.
        for row in split_rows(&lines) {
            if let SplitRow::Meta(i) = row
                && lines[i].kind == '@'
            {
                assert!(actions[i].is_some());
            }
        }
    }
    #[test]
    fn hunk_preview_preserves_exact_patch_and_action_order() {
        let patch = "@@ -0,0 +1 @@\n+new\n\\ No newline at end of file\n";
        let (lines, actions) = staging_lines(patch, patch);
        assert_eq!(lines, diff_lines(patch));
        assert_eq!(actions, vec![Some(0), None, None]);
        let deletion = "@@ -1 +0,0 @@\n-old\n";
        assert_eq!(staging_lines(deletion, deletion).1, vec![Some(0), None]);
    }
    #[test]
    fn mismatched_preview_never_gets_a_staging_action() {
        let patch = "@@ -1 +1 @@\n-old\n+new\n";
        for preview in [
            "@@ -1 +1 @@\n-old\n+changed\n",
            "@@ -2 +2 @@\n-old\n+new\n",
            "",
        ] {
            let (lines, actions) = staging_lines(preview, patch);
            assert_eq!(lines, diff_lines(preview));
            assert!(actions.iter().all(Option::is_none));
        }
        let (lines, actions) = staging_lines("Binary files a and b differ", "");
        assert_eq!(lines.len(), 1);
        assert_eq!(actions, vec![None]);
    }
    #[test]
    fn full_context_insertion_and_deletion_use_independent_hunk_indices() {
        let canonical = "@@ -1,0 +2 @@\n+insert\n@@ -4 +4,0 @@\n-delete\n";
        let preview = "@@ -1,5 +1,5 @@\n a\n+insert\n b\n c\n-delete\n e\n";
        let (lines, actions) = staging_lines(preview, canonical);
        let headers: Vec<_> = actions
            .iter()
            .enumerate()
            .filter_map(|(i, h)| h.map(|h| (i, h)))
            .collect();
        assert_eq!(headers, vec![(1, 0), (5, 1)]);
        assert_eq!(lines[2].text, "insert");
        assert_eq!(lines[6].text, "delete");
    }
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
