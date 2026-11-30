use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

const MAX_EDIT_DISTANCE: usize = 40;
const DIAGONAL_ORIGIN: usize = MAX_EDIT_DISTANCE + 1;
const MAX_MIDDLE_BYTES: usize = 32 * 1024;
type Frontier = [isize; 2 * DIAGONAL_ORIGIN + 1];

pub(super) type Spans = Vec<Range<usize>>;

pub(super) fn changed_spans(old: &str, new: &str, budget: &mut usize) -> (Spans, Spans) {
    if old.is_empty() || new.is_empty() || old == new {
        return Default::default();
    }
    let prefix = common_bytes(old.graphemes(true), new.graphemes(true));
    let suffix = common_bytes(
        old[prefix..].graphemes(true).rev(),
        new[prefix..].graphemes(true).rev(),
    );
    let old_middle = &old[prefix..old.len() - suffix];
    let new_middle = &new[prefix..new.len() - suffix];

    let (deleted, added) = if old_middle.is_empty()
        || new_middle.is_empty()
        || old_middle.len().max(new_middle.len()) > MAX_MIDDLE_BYTES
        || *budget == 0
    {
        None
    } else {
        let old_tokens: Vec<_> = old_middle.grapheme_indices(true).collect();
        let new_tokens: Vec<_> = new_middle.grapheme_indices(true).collect();
        shortest_edits(&old_tokens, &new_tokens, budget).map(|(deleted, added)| {
            (
                byte_spans(deleted, &old_tokens, prefix),
                byte_spans(added, &new_tokens, prefix),
            )
        })
    }
    .unwrap_or_else(|| {
        // For large rewrites, retain common edges without searching the entire middle.
        let middle = |text: &str| {
            (!text.is_empty())
                .then_some(prefix..prefix + text.len())
                .into_iter()
                .collect()
        };
        (middle(old_middle), middle(new_middle))
    });

    let shared_bytes = old.len() - deleted.iter().map(Range::len).sum::<usize>();
    if shared_bytes * 2 < old.len().min(new.len()) {
        // A mostly rewritten line already has a full-row change color.
        return Default::default();
    }
    (deleted, added)
}

fn common_bytes<'a>(
    left: impl Iterator<Item = &'a str>,
    right: impl Iterator<Item = &'a str>,
) -> usize {
    left.zip(right)
        .take_while(|(left, right)| left == right)
        .map(|(text, _)| text.len())
        .sum()
}

/// Myers' shortest edit path, bounded by both edit distance and total preview work.
/// The frontier records the furthest old-token index reached on each diagonal.
fn shortest_edits(
    old: &[(usize, &str)],
    new: &[(usize, &str)],
    budget: &mut usize,
) -> Option<(Vec<usize>, Vec<usize>)> {
    if old.len().abs_diff(new.len()) > MAX_EDIT_DISTANCE {
        return None;
    }
    let mut frontier = [0; 2 * DIAGONAL_ORIGIN + 1];
    let mut trace = Vec::new();
    for edits in 0..=MAX_EDIT_DISTANCE {
        trace.push(frontier);
        for diagonal in (DIAGONAL_ORIGIN - edits..=DIAGONAL_ORIGIN + edits).step_by(2) {
            *budget = budget.checked_sub(1)?;
            let previous = previous_diagonal(&frontier, edits, diagonal);
            let mut x = frontier[previous] + isize::from(previous < diagonal);
            let mut y = x + DIAGONAL_ORIGIN as isize - diagonal as isize;
            while (x as usize) < old.len()
                && (y as usize) < new.len()
                && old[x as usize].1 == new[y as usize].1
            {
                *budget = budget.checked_sub(1)?;
                x += 1;
                y += 1;
            }
            frontier[diagonal] = x;
            if x == old.len() as isize && y == new.len() as isize {
                return Some(backtrack(&trace, x, y));
            }
        }
    }
    None
}

fn previous_diagonal(frontier: &Frontier, edits: usize, diagonal: usize) -> usize {
    if diagonal == DIAGONAL_ORIGIN - edits
        || (diagonal != DIAGONAL_ORIGIN + edits && frontier[diagonal - 1] < frontier[diagonal + 1])
    {
        diagonal + 1 // insertion
    } else {
        diagonal - 1 // deletion
    }
}

fn backtrack(trace: &[Frontier], mut x: isize, mut y: isize) -> (Vec<usize>, Vec<usize>) {
    let (mut deleted, mut added) = (Vec::new(), Vec::new());
    for (edits, frontier) in trace.iter().enumerate().skip(1).rev() {
        let diagonal = (x - y + DIAGONAL_ORIGIN as isize) as usize;
        let previous = previous_diagonal(frontier, edits, diagonal);
        x = frontier[previous];
        y = x + DIAGONAL_ORIGIN as isize - previous as isize;
        if previous > diagonal {
            added.push(y as usize);
        } else {
            deleted.push(x as usize);
        }
    }
    (deleted, added)
}

fn byte_spans(reversed_indices: Vec<usize>, tokens: &[(usize, &str)], prefix: usize) -> Spans {
    let mut spans: Spans = Vec::new();
    for index in reversed_indices.into_iter().rev() {
        let (start, token) = tokens[index];
        let start = prefix + start;
        let end = start + token.len();
        if let Some(last) = spans.last_mut().filter(|last| last.end == start) {
            last.end = end;
        } else {
            spans.push(start..end);
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distant_edits_preserve_shared_text_and_whole_graphemes() {
        let context = " familiar context ".repeat(300);
        let old = format!("設定\t🧑‍💻{context}e\u{301} end");
        let new = format!("設定\t👩‍🔬{context}雪 end");
        let (deleted, added) = changed_spans(&old, &new, &mut 20_000);
        assert_eq!(span_text(deleted, &old), ["🧑‍💻", "e\u{301}"]);
        assert_eq!(span_text(added, &new), ["👩‍🔬", "雪"]);
    }

    #[test]
    fn keeps_shared_edges_when_comparison_budget_runs_out() {
        let old = "option: enabled;";
        let new = "option: disabled;";
        let (deleted, added) = changed_spans(old, new, &mut 1);
        assert_eq!(span_text(deleted, old), ["en"]);
        assert_eq!(span_text(added, new), ["dis"]);
        assert_eq!(changed_spans("test", "xxxx", &mut 0), (vec![], vec![]));
    }

    #[test]
    fn highlights_insertions_and_deletions_on_the_side_with_text() {
        let (deleted, added) = changed_spans("abef", "abcdef", &mut 100);
        assert!(deleted.is_empty());
        assert_eq!(span_text(added, "abcdef"), ["cd"]);
        let (deleted, added) = changed_spans("abcdef", "abef", &mut 100);
        assert_eq!(span_text(deleted, "abcdef"), ["cd"]);
        assert!(added.is_empty());
    }

    fn span_text(spans: Spans, text: &str) -> Vec<&str> {
        spans.into_iter().map(|span| &text[span]).collect()
    }
}
