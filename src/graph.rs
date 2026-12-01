use crate::git::Commit;
use std::collections::{HashMap, HashSet};

pub const COLORS: [u32; 7] = [
    0x25b6c7, 0x288cff, 0xb650ec, 0xe43cbe, 0xef4561, 0xf28b68, 0xf1cd58,
];
pub const LANE_SPACING: f32 = 24.;
pub const LANE_ORIGIN: f32 = 176.;
const MAX_GRAPH_LANES: usize = 64;
const MAX_GRAPH_EDGES: usize = 256_000;
pub fn color(lane: usize) -> u32 {
    COLORS[lane % COLORS.len()]
}

#[derive(Clone, Debug)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub color: usize,
}
#[derive(Clone, Debug, Default)]
pub struct Row {
    pub lane: usize,
    pub color: usize,
    pub incoming: Vec<Edge>,
    pub outgoing: Vec<Edge>,
    pub width: usize,
}

/// Prefer the leftmost available lane for the main branch's first-parent history.
/// Without a conventional main ref, use the first visible tip as the spine.
fn spine(commits: &[Commit]) -> HashSet<&str> {
    let by_oid: HashMap<_, _> = commits.iter().map(|c| (c.oid.as_str(), c)).collect();
    let tip = ["main", "master", "trunk", "origin/main", "origin/master"]
        .iter()
        .find_map(|name| {
            commits.iter().find(|c| {
                c.refs
                    .iter()
                    .any(|r| r.trim_start_matches("HEAD -> ") == *name)
            })
        })
        .or_else(|| commits.iter().find(|commit| commit.stash.is_none()));
    let mut result = HashSet::new();
    let mut next = tip;
    while let Some(commit) = next {
        if !result.insert(commit.oid.as_str()) {
            break;
        }
        next = commit
            .parents
            .first()
            .and_then(|p| by_oid.get(p.as_str()).copied());
    }
    result
}
fn free_lane(lanes: &mut Vec<Option<&str>>) -> usize {
    if let Some(i) = lanes
        .iter()
        .enumerate()
        .find_map(|(i, v)| v.is_none().then_some(i))
    {
        i
    } else {
        lanes.push(None);
        lanes.len() - 1
    }
}
/// Sparse, stable lanes: a branch stays in its column until its actual parent
/// node is reached. Multiple lanes may wait for the same parent; they join at
/// that parent's row, rather than moving every intervening branch sideways.
pub fn layout(commits: &[Commit]) -> Option<Vec<Row>> {
    let spine = spine(commits);
    let mut lanes: Vec<Option<&str>> = vec![None];
    let mut rows = Vec::with_capacity(commits.len());
    let mut remaining_edges = MAX_GRAPH_EDGES;
    for commit in commits {
        let parents = if commit.stash.is_some() {
            &commit.parents[..commit.parents.len().min(1)]
        } else {
            &commit.parents[..]
        };
        if parents.len() > MAX_GRAPH_LANES {
            return None;
        }
        let matching: Vec<_> = lanes
            .iter()
            .enumerate()
            .filter_map(|(i, target)| (*target == Some(commit.oid.as_str())).then_some(i))
            .collect();
        // Do not reserve an empty column above the main tip, or displace a live
        // branch when the main history first appears. It can join lane zero
        // once that lane is free or is already waiting for this commit.
        let lane = if spine.contains(commit.oid.as_str())
            && (lanes[0].is_none() || matching.contains(&0))
        {
            0
        } else if let Some(i) = matching.first() {
            *i
        } else {
            free_lane(&mut lanes)
        };
        if lane >= MAX_GRAPH_LANES {
            return None;
        }
        let mut row = Row {
            lane,
            color: lane,
            ..Default::default()
        };
        for (i, target) in lanes.iter().enumerate() {
            if target.is_none() {
                continue;
            }
            let joins = *target == Some(commit.oid.as_str());
            row.incoming.push(Edge {
                from: i,
                to: if joins { lane } else { i },
                color: i,
            });
            if !joins {
                row.outgoing.push(Edge {
                    from: i,
                    to: i,
                    color: i,
                });
            }
        }
        for i in matching {
            lanes[i] = None;
        }
        if let Some(parent) = parents.first() {
            lanes[lane] = Some(parent);
            row.outgoing.push(Edge {
                from: lane,
                to: lane,
                color: lane,
            });
        }
        for parent in parents.iter().skip(1) {
            let target = lanes
                .iter()
                .position(|p| *p == Some(parent.as_str()))
                .unwrap_or_else(|| free_lane(&mut lanes));
            if target >= MAX_GRAPH_LANES {
                return None;
            }
            lanes[target] = Some(parent);
            row.outgoing.push(Edge {
                from: lane,
                to: target,
                color: target,
            });
        }
        row.width = row
            .incoming
            .iter()
            .chain(&row.outgoing)
            .map(|e| e.from.max(e.to) + 1)
            .max()
            .unwrap_or(lane + 1)
            .max(lane + 1);
        remaining_edges = remaining_edges.checked_sub(row.incoming.len() + row.outgoing.len())?;
        rows.push(row);
    }
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn c(id: &str, parents: &[&str]) -> Commit {
        Commit {
            oid: id.into(),
            parents: parents.iter().map(|s| (*s).into()).collect(),
            ..Default::default()
        }
    }
    fn assert_continuous(rows: &[Row]) {
        for pair in rows.windows(2) {
            for e in &pair[0].outgoing {
                assert!(
                    pair[1]
                        .incoming
                        .iter()
                        .any(|n| n.from == e.to && n.color == e.color)
                );
            }
        }
    }
    #[test]
    fn stash_is_a_leaf_connected_only_to_saved_head() {
        let mut stash = c("stash", &["base", "index", "untracked"]);
        stash.stash = Some("stash@{0}".into());
        let mut main = c("main", &["base"]);
        main.refs = vec!["main".into()];
        let rows = layout(&[stash, main, c("base", &[])]).unwrap();
        assert_eq!(rows[0].outgoing.len(), 1);
        assert_eq!(rows[0].width, 1);
        assert!(
            rows[2].outgoing.is_empty(),
            "No lanes wait for hidden index/untracked snapshots"
        );
        assert_continuous(&rows);
    }
    #[test]
    fn branches_join_at_the_parent_and_do_not_shift_neighboring_lanes() {
        let rows = layout(&[
            c("merge", &["main", "a", "b"]),
            c("a", &["base"]),
            c("b", &["b2"]),
            c("main", &["base"]),
            c("b2", &["base"]),
            c("base", &[]),
        ])
        .unwrap();
        assert_eq!(
            rows.iter().map(|r| r.lane).collect::<Vec<_>>(),
            [0, 1, 2, 0, 2, 0]
        );
        assert_eq!(rows[0].color, rows[5].color);
        assert!(rows[5].incoming.iter().any(|e| e.from == 1 && e.to == 0));
        assert!(rows[5].incoming.iter().any(|e| e.from == 2 && e.to == 0));
        assert!(rows[5].outgoing.is_empty());
        assert_continuous(&rows);
    }
    #[test]
    fn newer_feature_uses_the_leftmost_lane_before_main_appears() {
        let mut main = c("main", &["base"]);
        main.refs = vec!["main".into()];
        let rows = layout(&[
            c("feature", &["f2"]),
            c("f2", &["base"]),
            main,
            c("base", &[]),
        ])
        .unwrap();
        assert_eq!(
            rows.iter().map(|r| r.lane).collect::<Vec<_>>(),
            [0, 0, 1, 0]
        );
        assert!(
            rows[0].incoming.is_empty(),
            "A tip has no invented edge above it"
        );
        assert!(rows[2].incoming.iter().any(|e| e.from == 0 && e.to == 0));
        assert!(rows[3].incoming.iter().any(|e| e.from == 1 && e.to == 0));
        assert_continuous(&rows);
    }
    #[test]
    fn parallel_tips_fill_available_lanes_without_reserving_a_main_column() {
        let mut main = c("main", &["base"]);
        main.refs = vec!["origin/main".into()];
        let rows = layout(&[
            c("feature", &["base"]),
            c("other", &["base"]),
            main,
            c("base", &[]),
        ])
        .unwrap();
        assert_eq!(
            rows.iter().map(|r| r.lane).collect::<Vec<_>>(),
            [0, 1, 2, 0]
        );
        assert_eq!(rows[0].width, 1);
        assert_eq!(rows[1].width, 2);
        assert_eq!(rows[2].width, 3);
        assert!(rows[3].incoming.iter().any(|e| e.from == 2 && e.to == 0));
        assert_continuous(&rows);
    }
    #[test]
    fn a_closed_lane_is_reused_without_moving_a_live_lane() {
        let rows = layout(&[
            c("merge", &["main", "short", "long"]),
            c("short", &[]),
            c("new", &["new2"]),
            c("long", &["base"]),
            c("new2", &["base"]),
            c("main", &["base"]),
            c("base", &[]),
        ])
        .unwrap();
        assert_eq!(rows[1].lane, rows[2].lane);
        assert_eq!(rows[3].lane, 2);
        assert_continuous(&rows);
    }
    #[test]
    fn linear_history_and_empty_input() {
        let rows = layout(&[c("a", &["b"]), c("b", &[])]).unwrap();
        assert_eq!(rows[0].lane, rows[1].lane);
        assert!(rows[0].incoming.is_empty());
        assert!(rows[1].outgoing.is_empty());
        assert!(layout(&[]).unwrap().is_empty());
    }

    #[test]
    fn excessive_graph_width_falls_back_to_the_history_list() {
        let merge = Commit {
            parents: (0..=MAX_GRAPH_LANES).map(|i| i.to_string()).collect(),
            ..Default::default()
        };
        assert!(layout(&[merge]).is_none());
        let tips: Vec<_> = (0..=MAX_GRAPH_LANES)
            .map(|i| c(&i.to_string(), &["base"]))
            .collect();
        assert!(layout(&tips).is_none());
    }
}
