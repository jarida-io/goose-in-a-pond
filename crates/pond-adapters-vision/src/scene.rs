//! Finds what someone left behind even when the detector cannot name it.
//!
//! The detector's `package` stands in for a parcel with COCO's backpack, handbag and suitcase,
//! so a cardboard box, a sack or a soft bag is never one of its boxes. This watcher needs no
//! name. It keeps a picture of the scene while nobody is in it (the motion detector's luma
//! grid), and once a person has come and gone and the scene has been still for
//! [`STILL_FOR`](crate::parcel::STILL_FOR), the compact region that differs from the empty scene
//! is a candidate. A change over most of the picture is the light or the camera, not a parcel,
//! and only moves the reference on. A region that later goes back to how it was before is a
//! removed parcel.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use pond_core::user_data::domain::vision::FractionBox;

use crate::parcel::STILL_FOR;

/// Per-cell luma difference from the empty scene that counts the cell as changed.
const CELL_DELTA: u8 = 30;
/// Share of cells changing from one frame to the next under which the scene is still.
const STILL_SHARE: f64 = 0.01;
/// How long an empty, still scene waits before it becomes the reference.
const SETTLE: Duration = Duration::from_secs(5);
/// An empty scene still this long replaces the reference, so the day's light drifts in with it.
const REFRESH_AFTER: Duration = Duration::from_secs(120);
/// Smallest and largest region, as a share of the picture, that can be a parcel left behind.
const MIN_REGION: f64 = 0.002;
const MAX_REGION: f64 = 0.25;
/// A region reaching across this share of the picture's height or width is a curtain, a door or
/// a moved piece of furniture, not something left on the floor.
const SPAN: f32 = 0.9;
/// A region this many cells across or fewer, and at least [`SLIVER_RATIO`] times as long, is a
/// sliver: a door's edge, a shadow's line, a person at the frame's edge. On the Jetson a strip two
/// cells wide down the top-left corner was announced as a second parcel beside the real one
/// (2026-12-16) and "taken away" 21 s later. Something left on the floor is closer to square.
const SLIVER_CELLS: usize = 3;
const SLIVER_RATIO: usize = 3;

/// Whether a region `cells_w` by `cells_h` cells is a sliver rather than a thing.
fn is_sliver(cells_w: usize, cells_h: usize) -> bool {
    let (short, long) = (cells_w.min(cells_h), cells_w.max(cells_h));
    short <= SLIVER_CELLS && long >= SLIVER_RATIO * short
}

/// Candidates taken from one visit at most: each costs a look by the picture model.
const MAX_PER_VISIT: usize = 3;
/// A change over more of the picture than this is the light or the camera.
const WHOLESALE: f64 = 0.35;
/// Share of a left parcel's cells back to how they were before that means it has gone.
const GONE_SHARE: f64 = 0.7;
/// How long a candidate waits for a second look before it is announced. On the Jetson a change
/// beside the thing really left vanished 3 s after the scene settled and was announced and then
/// "taken away" (2026-12-16); a thing left on the floor is still there 10 s later.
const CONFIRM_AFTER: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SceneChange {
    /// A compact region differs from the empty scene after a person came and went.
    Left { id: u64, bbox: FractionBox },
    /// A region announced as left looks as it did before again.
    Removed { id: u64 },
}

#[derive(Debug)]
struct LeftThing {
    id: u64,
    /// Grid cells it covers, with each cell's value before it was left.
    before: Vec<(usize, u8)>,
}

impl LeftThing {
    /// Whether most of its cells look as they did before it was left.
    fn returned(&self, grid: &[u8]) -> bool {
        let back = self
            .before
            .iter()
            .filter(|(cell, was)| grid[*cell].abs_diff(*was) <= CELL_DELTA)
            .count();
        back as f64 >= self.before.len() as f64 * GONE_SHARE
    }
}

/// A candidate waiting for its second look.
#[derive(Debug)]
struct Pending {
    thing: LeftThing,
    bbox: FractionBox,
    found_at: Instant,
}

#[derive(Debug, Default)]
pub struct SceneWatch {
    /// The camera it watches, carried on every line it logs.
    camera: String,
    reference: Option<Vec<u8>>,
    last: Option<Vec<u8>>,
    still_since: Option<Instant>,
    /// A person was in view since the reference was taken: look for what they left.
    visited: bool,
    left: Vec<LeftThing>,
    pending: Vec<Pending>,
    next_id: u64,
}

impl SceneWatch {
    /// A watch for `camera`, with no reference yet.
    pub fn new(camera: &str) -> Self {
        Self {
            camera: camera.to_string(),
            ..Self::default()
        }
    }

    /// Fold one frame's luma grid in, `w` cells across, with whether anyone is in view.
    pub fn observe(
        &mut self,
        grid: &[u8],
        w: usize,
        someone_in_view: bool,
        now: Instant,
    ) -> Vec<SceneChange> {
        let mut changes = Vec::new();
        if grid.is_empty() || w == 0 || !grid.len().is_multiple_of(w) {
            return changes;
        }
        let moved = match &self.last {
            Some(last) if last.len() == grid.len() => share_changed(last, grid, CELL_DELTA),
            // A first frame, or one after the grid changed size, has nothing to have moved from.
            _ => 0.0,
        };
        self.last = Some(grid.to_vec());
        if someone_in_view || moved > STILL_SHARE {
            self.still_since = None;
            self.visited |= someone_in_view && self.reference.is_some();
            return changes;
        }
        let still_since = *self.still_since.get_or_insert(now);
        let still = now.duration_since(still_since);

        let Some(mut reference) = self.reference.clone().filter(|r| r.len() == grid.len()) else {
            if still >= SETTLE {
                tracing::info!(
                    camera = %self.camera,
                    kind = "scene_reference",
                    "the empty scene was taken as the reference"
                );
                self.reference = Some(grid.to_vec());
            }
            return changes;
        };
        if still < STILL_FOR {
            return changes;
        }

        // What was left and is gone again.
        self.left.retain(|thing| {
            let gone = thing.returned(grid);
            if gone {
                // The reference held it since it was left; its place is empty again.
                for &(cell, was) in &thing.before {
                    reference[cell] = was;
                }
                changes.push(SceneChange::Removed { id: thing.id });
            }
            !gone
        });

        // Candidates given their second look: still there is announced, gone again is dropped.
        let (due, waiting): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|p| now.duration_since(p.found_at) >= CONFIRM_AFTER);
        self.pending = waiting;
        for Pending { thing, bbox, .. } in due {
            if thing.returned(grid) {
                for &(cell, was) in &thing.before {
                    reference[cell] = was;
                }
                tracing::info!(
                    camera = %self.camera,
                    kind = "scene_checked",
                    outcome = "gone_before_confirmed",
                    x = bbox.x,
                    y = bbox.y,
                    w = bbox.w,
                    h = bbox.h,
                    "a changed region was gone again at its second look"
                );
            } else {
                changes.push(SceneChange::Left { id: thing.id, bbox });
                self.left.push(thing);
            }
        }

        if self.visited {
            self.visited = false;
            let changed: Vec<bool> = grid
                .iter()
                .zip(&reference)
                .map(|(now, was)| now.abs_diff(*was) > CELL_DELTA)
                .collect();
            let share = changed.iter().filter(|c| **c).count() as f64 / grid.len() as f64;
            if share > WHOLESALE {
                tracing::info!(camera = %self.camera,
                    kind = "scene_checked", outcome = "wholesale", share, "the whole scene changed after a visit: light or the camera; the reference moves on");
            } else {
                let mut candidates = 0;
                let mut looked = 0;
                for region in regions(&changed, w) {
                    let area = region.len() as f64 / grid.len() as f64;
                    if area < MIN_REGION {
                        break;
                    }
                    looked += 1;
                    let h = grid.len() / w;
                    let bbox = bounds(&region, w, h);
                    let (cells_w, cells_h) = (
                        (bbox.w * w as f32).round() as usize,
                        (bbox.h * h as f32).round() as usize,
                    );
                    let outcome = if area > MAX_REGION {
                        "too_large"
                    } else if bbox.w >= SPAN || bbox.h >= SPAN {
                        "spans_the_picture"
                    } else if is_sliver(cells_w, cells_h) {
                        "sliver"
                    } else if candidates >= MAX_PER_VISIT {
                        "over_the_limit"
                    } else {
                        "candidate"
                    };
                    tracing::info!(
                        camera = %self.camera,
                    kind = "scene_checked",
                        outcome,
                        share,
                        area,
                        x = bbox.x,
                        y = bbox.y,
                        w = bbox.w,
                        h = bbox.h,
                        "a region changed after a visit"
                    );
                    if outcome == "candidate" {
                        candidates += 1;
                        self.next_id += 1;
                        let id = self.next_id;
                        let before = region.iter().map(|&cell| (cell, reference[cell])).collect();
                        self.pending.push(Pending {
                            thing: LeftThing { id, before },
                            bbox,
                            found_at: now,
                        });
                    }
                }
                if looked == 0 {
                    tracing::info!(
                        camera = %self.camera,
                    kind = "scene_checked",
                        outcome = "unchanged",
                        share,
                        "the scene after a visit is as it was"
                    );
                }
            }
            self.reference = Some(grid.to_vec());
        } else if still >= REFRESH_AFTER {
            tracing::debug!(camera = %self.camera,
                    kind = "scene_reference", "the empty scene was refreshed");
            self.reference = Some(grid.to_vec());
            self.still_since = Some(now);
        } else {
            self.reference = Some(reference);
        }
        changes
    }
}

fn share_changed(a: &[u8], b: &[u8], delta: u8) -> f64 {
    a.iter()
        .zip(b)
        .filter(|(x, y)| x.abs_diff(**y) > delta)
        .count() as f64
        / a.len() as f64
}

/// Every 4-connected region of changed cells, largest first.
fn regions(changed: &[bool], w: usize) -> Vec<Vec<usize>> {
    let h = changed.len() / w;
    let mut seen = vec![false; changed.len()];
    let mut found = Vec::new();
    for start in 0..changed.len() {
        if !changed[start] || seen[start] {
            continue;
        }
        let mut region = Vec::new();
        let mut queue = VecDeque::from([start]);
        seen[start] = true;
        while let Some(cell) = queue.pop_front() {
            region.push(cell);
            let (x, y) = (cell % w, cell / w);
            let neighbours = [
                (x > 0).then(|| cell - 1),
                (x + 1 < w).then(|| cell + 1),
                (y > 0).then(|| cell - w),
                (y + 1 < h).then(|| cell + w),
            ];
            for next in neighbours.into_iter().flatten() {
                if changed[next] && !seen[next] {
                    seen[next] = true;
                    queue.push_back(next);
                }
            }
        }
        found.push(region);
    }
    found.sort_by_key(|region| std::cmp::Reverse(region.len()));
    found
}

/// The box around `cells`, as fractions of a `w`×`h` grid.
fn bounds(cells: &[usize], w: usize, h: usize) -> FractionBox {
    let xs = cells.iter().map(|c| c % w);
    let ys = cells.iter().map(|c| c / w);
    let (x0, x1) = (xs.clone().min().unwrap_or(0), xs.max().unwrap_or(0));
    let (y0, y1) = (ys.clone().min().unwrap_or(0), ys.max().unwrap_or(0));
    FractionBox {
        x: x0 as f32 / w as f32,
        y: y0 as f32 / h as f32,
        w: (x1 - x0 + 1) as f32 / w as f32,
        h: (y1 - y0 + 1) as f32 / h as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 64;
    const H: usize = 36;

    fn scene(base: u8) -> Vec<u8> {
        vec![base; W * H]
    }

    /// `base` with a `cw`×`ch` block of `value` at cell (`x`, `y`).
    fn with_block(base: u8, x: usize, y: usize, cw: usize, ch: usize, value: u8) -> Vec<u8> {
        let mut g = scene(base);
        for row in y..y + ch {
            for col in x..x + cw {
                g[row * W + col] = value;
            }
        }
        g
    }

    /// One frame a second from `from` for `secs`.
    fn frames(
        watch: &mut SceneWatch,
        from: Instant,
        secs: u64,
        grid: &[u8],
        person: bool,
    ) -> Vec<SceneChange> {
        (0..secs)
            .flat_map(|s| watch.observe(grid, W, person, from + Duration::from_secs(s)))
            .collect()
    }

    #[test]
    fn something_left_after_a_visit_is_found_once_the_scene_is_still() {
        let mut watch = SceneWatch::default();
        let t0 = Instant::now();
        frames(&mut watch, t0, 6, &scene(100), false); // the empty scene settles
        frames(
            &mut watch,
            t0 + Duration::from_secs(6),
            4,
            &scene(100),
            true,
        ); // a visit
        let box_left = with_block(100, 50, 28, 6, 5, 180);
        let t1 = t0 + Duration::from_secs(10);
        let early = frames(&mut watch, t1, 20, &box_left, false);
        assert!(early.is_empty(), "not before it has been still: {early:?}");
        let unconfirmed = frames(
            &mut watch,
            t1 + Duration::from_secs(20),
            9,
            &box_left,
            false,
        );
        assert!(
            unconfirmed.is_empty(),
            "not before its second look: {unconfirmed:?}"
        );
        let found = frames(
            &mut watch,
            t1 + Duration::from_secs(29),
            3,
            &box_left,
            false,
        );
        assert_eq!(found.len(), 1, "{found:?}");
        let SceneChange::Left { bbox, .. } = found[0] else {
            panic!("{found:?}")
        };
        assert!(
            (bbox.x - 50.0 / 64.0).abs() < 1e-6 && (bbox.w - 6.0 / 64.0).abs() < 1e-6,
            "{bbox:?}"
        );
    }

    #[test]
    fn nothing_is_found_without_a_visit_or_when_nothing_was_left() {
        let mut watch = SceneWatch::default();
        let t0 = Instant::now();
        let quiet = frames(&mut watch, t0, 200, &scene(100), false);
        assert!(quiet.is_empty(), "{quiet:?}");
        frames(
            &mut watch,
            t0 + Duration::from_secs(200),
            3,
            &scene(100),
            true,
        );
        let after = frames(
            &mut watch,
            t0 + Duration::from_secs(203),
            40,
            &scene(100),
            false,
        );
        assert!(after.is_empty(), "a visit that left nothing: {after:?}");
    }

    #[test]
    fn a_change_of_light_over_the_whole_scene_is_not_a_parcel() {
        let mut watch = SceneWatch::default();
        let t0 = Instant::now();
        frames(&mut watch, t0, 6, &scene(100), false);
        frames(
            &mut watch,
            t0 + Duration::from_secs(6),
            2,
            &scene(100),
            true,
        );
        let brighter = frames(
            &mut watch,
            t0 + Duration::from_secs(8),
            40,
            &scene(170),
            false,
        );
        assert!(brighter.is_empty(), "{brighter:?}");
    }

    #[test]
    fn a_left_thing_that_is_taken_away_is_removed() {
        let mut watch = SceneWatch::default();
        let t0 = Instant::now();
        frames(&mut watch, t0, 6, &scene(100), false);
        frames(
            &mut watch,
            t0 + Duration::from_secs(6),
            2,
            &scene(100),
            true,
        );
        let box_left = with_block(100, 10, 30, 4, 4, 20);
        let left = frames(
            &mut watch,
            t0 + Duration::from_secs(8),
            35,
            &box_left,
            false,
        );
        let id = match left.as_slice() {
            [SceneChange::Left { id, .. }] => *id,
            other => panic!("{other:?}"),
        };
        frames(&mut watch, t0 + Duration::from_secs(43), 2, &box_left, true); // collected
        let taken = frames(
            &mut watch,
            t0 + Duration::from_secs(45),
            25,
            &scene(100),
            false,
        );
        assert_eq!(taken, vec![SceneChange::Removed { id }]);
    }

    #[test]
    fn a_change_too_small_or_too_large_is_left_alone() {
        let mut watch = SceneWatch::default();
        let t0 = Instant::now();
        frames(&mut watch, t0, 6, &scene(100), false);
        frames(
            &mut watch,
            t0 + Duration::from_secs(6),
            2,
            &scene(100),
            true,
        );
        let speck = frames(
            &mut watch,
            t0 + Duration::from_secs(8),
            25,
            &with_block(100, 5, 5, 1, 1, 200),
            false,
        );
        assert!(speck.is_empty(), "one cell is noise: {speck:?}");
        frames(
            &mut watch,
            t0 + Duration::from_secs(33),
            2,
            &scene(100),
            true,
        );
        let wall = frames(
            &mut watch,
            t0 + Duration::from_secs(35),
            25,
            &with_block(100, 0, 0, 40, 30, 200),
            false,
        );
        assert!(
            wall.is_empty(),
            "half the picture is not a parcel: {wall:?}"
        );
    }

    #[test]
    fn a_thin_strip_is_a_sliver_and_a_compact_thing_beside_it_is_still_found() {
        let mut watch = SceneWatch::default();
        let t0 = Instant::now();
        frames(&mut watch, t0, 6, &scene(100), false);
        frames(
            &mut watch,
            t0 + Duration::from_secs(6),
            2,
            &scene(100),
            true,
        );
        // The Jetson's case: two cells wide, eight tall, down the top-left corner, with a
        // parcel-sized block left on the floor.
        let mut grid = with_block(100, 0, 0, 2, 8, 200);
        for row in 26..31 {
            for col in 30..36 {
                grid[row * W + col] = 200;
            }
        }
        let found = frames(&mut watch, t0 + Duration::from_secs(8), 35, &grid, false);
        assert_eq!(found.len(), 1, "only the block: {found:?}");
        let SceneChange::Left { bbox, .. } = found[0] else {
            panic!("{found:?}")
        };
        assert!((bbox.x - 30.0 / 64.0).abs() < 1e-6, "{bbox:?}");
    }

    #[test]
    fn a_change_gone_again_before_its_second_look_is_never_announced() {
        let mut watch = SceneWatch::default();
        let t0 = Instant::now();
        frames(&mut watch, t0, 6, &scene(100), false);
        frames(
            &mut watch,
            t0 + Duration::from_secs(6),
            2,
            &scene(100),
            true,
        );
        // The Jetson's case: a shadow where the person went out, still for 20 s, gone 3 s later.
        let shadow = with_block(100, 14, 22, 5, 13, 40);
        let settled = frames(&mut watch, t0 + Duration::from_secs(8), 23, &shadow, false);
        assert!(settled.is_empty(), "{settled:?}");
        let after = frames(
            &mut watch,
            t0 + Duration::from_secs(31),
            30,
            &scene(100),
            false,
        );
        assert!(after.is_empty(), "neither left nor taken: {after:?}");
    }

    #[test]
    fn slivers_are_thin_and_long_and_small_squares_are_not() {
        assert!(is_sliver(2, 8));
        assert!(is_sliver(1, 3));
        assert!(is_sliver(12, 3));
        assert!(!is_sliver(3, 3));
        assert!(!is_sliver(4, 14), "wider than a sliver");
        assert!(!is_sliver(2, 5), "not three times as long");
    }

    #[test]
    fn two_things_left_in_one_visit_are_two_candidates() {
        let mut watch = SceneWatch::default();
        let t0 = Instant::now();
        frames(&mut watch, t0, 6, &scene(100), false);
        frames(
            &mut watch,
            t0 + Duration::from_secs(6),
            2,
            &scene(100),
            true,
        );
        let mut both = with_block(100, 5, 28, 5, 5, 200);
        for row in 20..25 {
            for col in 50..56 {
                both[row * W + col] = 20;
            }
        }
        let found = frames(&mut watch, t0 + Duration::from_secs(8), 35, &both, false);
        let lefts = found
            .iter()
            .filter(|c| matches!(c, SceneChange::Left { .. }))
            .count();
        assert_eq!(lefts, 2, "{found:?}");
    }

    #[test]
    fn a_curtain_moved_beside_a_parcel_does_not_hide_the_parcel() {
        let mut watch = SceneWatch::default();
        let t0 = Instant::now();
        frames(&mut watch, t0, 6, &scene(100), false);
        frames(
            &mut watch,
            t0 + Duration::from_secs(6),
            2,
            &scene(100),
            true,
        );
        // A strip the whole height of the picture (bigger than the parcel), and a parcel.
        let mut moved = with_block(100, 12, 0, 6, H, 30);
        for row in 30..34 {
            for col in 40..44 {
                moved[row * W + col] = 200;
            }
        }
        let found = frames(&mut watch, t0 + Duration::from_secs(8), 35, &moved, false);
        let boxes: Vec<FractionBox> = found
            .iter()
            .filter_map(|c| match c {
                SceneChange::Left { bbox, .. } => Some(*bbox),
                _ => None,
            })
            .collect();
        assert_eq!(boxes.len(), 1, "only the parcel: {found:?}");
        assert!((boxes[0].x - 40.0 / 64.0).abs() < 1e-6, "{boxes:?}");
    }
}
