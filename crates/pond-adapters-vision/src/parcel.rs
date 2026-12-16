//! Tells a parcel left on the step from a bag carried past it.
//!
//! The detector's `package` label is a proxy (COCO has no parcel class: backpacks, handbags and
//! suitcases stand in), so a box labelled `package` on one look says little. A parcel is
//! something that *stays*: it keeps its place, nobody is holding it, and somebody was there
//! shortly before. This watcher follows `package` boxes across looks and counts one only when
//! all three hold, once per parcel, and says when a counted parcel has gone.

use std::time::{Duration, Instant};

use pond_core::user_data::domain::vision::FractionBox;

/// How long a parcel must keep its place, out of anyone's hands, before it counts.
pub const STILL_FOR: Duration = Duration::from_secs(20);
/// A parcel counts only if a person was in view this long before it first appeared, or while
/// it waited: things on a doorstep are left by someone.
pub const LEFT_BY_WITHIN: Duration = Duration::from_secs(10);
/// A parcel not yet counted outlives a missed sighting this long, so someone walking in front
/// of it does not restart its wait.
pub const HIDDEN_GRACE: Duration = Duration::from_secs(5);
/// A counted parcel unseen this long has been taken.
pub const REMOVED_AFTER: Duration = Duration::from_secs(60);
/// How often the detector looks while a parcel waits to be counted.
pub const LOOK_WHILE_WAITING: Duration = Duration::from_secs(1);
/// How often the detector looks while a counted parcel sits there, to notice it go.
pub const LOOK_WHILE_LEFT: Duration = Duration::from_secs(10);

/// Overlap a sighting needs with a parcel's last box to be the same parcel.
const MATCH_IOU: f32 = 0.3;
/// Overlap with the box where its wait began that still counts as the same place.
const SAME_PLACE_IOU: f32 = 0.6;
/// Furthest its centre may drift from there, as a fraction of the frame.
const MAX_DRIFT: f32 = 0.03;
/// Share of a parcel's box a person's box must cover for the parcel to be in their hands.
const HELD_SHARE: f32 = 0.3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParcelChange {
    /// A parcel kept its place, out of anyone's hands, for [`STILL_FOR`].
    Left {
        id: u64,
        bbox: FractionBox,
        confidence: f64,
    },
    /// A counted parcel not seen for [`REMOVED_AFTER`].
    Removed { id: u64 },
}

#[derive(Debug, Clone)]
struct Parcel {
    id: u64,
    bbox: FractionBox,
    confidence: f64,
    /// Where its current wait began.
    anchor: FractionBox,
    still_since: Instant,
    last_seen: Instant,
    left_by_person: bool,
    counted: bool,
}

#[derive(Debug, Default)]
pub struct ParcelWatch {
    parcels: Vec<Parcel>,
    next_id: u64,
    last_person_at: Option<Instant>,
}

fn centre(b: &FractionBox) -> (f32, f32) {
    (b.x + b.w / 2.0, b.y + b.h / 2.0)
}

/// Share of `parcel` that `person` covers.
fn covered_share(parcel: &FractionBox, person: &FractionBox) -> f32 {
    let w = (parcel.x + parcel.w).min(person.x + person.w) - parcel.x.max(person.x);
    let h = (parcel.y + parcel.h).min(person.y + person.h) - parcel.y.max(person.y);
    if w <= 0.0 || h <= 0.0 || parcel.area() <= 0.0 {
        return 0.0;
    }
    (w * h) / parcel.area()
}

fn in_place(anchor: &FractionBox, bbox: &FractionBox) -> bool {
    let (ax, ay) = centre(anchor);
    let (bx, by) = centre(bbox);
    anchor.iou(bbox) >= SAME_PLACE_IOU
        && (ax - bx).abs() <= MAX_DRIFT
        && (ay - by).abs() <= MAX_DRIFT
}

impl ParcelWatch {
    /// Fold one detector look in: the `package` boxes it found with their confidence, and the
    /// boxes of the people in view.
    pub fn update(
        &mut self,
        parcels: &[(FractionBox, f64)],
        people: &[FractionBox],
        now: Instant,
    ) -> Vec<ParcelChange> {
        if !people.is_empty() {
            self.last_person_at = Some(now);
        }
        let person_lately = self
            .last_person_at
            .is_some_and(|at| now.duration_since(at) <= LEFT_BY_WITHIN);
        let held = |bbox: &FractionBox| people.iter().any(|p| covered_share(bbox, p) >= HELD_SHARE);

        // Greedy on overlap, as the person tracker does: closest pair first, each used once.
        let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
        for (pi, parcel) in self.parcels.iter().enumerate() {
            for (si, (bbox, _)) in parcels.iter().enumerate() {
                let iou = parcel.bbox.iou(bbox);
                if iou >= MATCH_IOU {
                    pairs.push((iou, pi, si));
                }
            }
        }
        pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut parcel_taken = vec![false; self.parcels.len()];
        let mut sighting_taken = vec![false; parcels.len()];
        for (_, pi, si) in pairs {
            if parcel_taken[pi] || sighting_taken[si] {
                continue;
            }
            parcel_taken[pi] = true;
            sighting_taken[si] = true;
            let parcel = &mut self.parcels[pi];
            (parcel.bbox, parcel.confidence) = parcels[si];
            parcel.last_seen = now;
            // Moved, or in someone's hands: its wait starts again from here.
            if !in_place(&parcel.anchor, &parcel.bbox) || held(&parcel.bbox) {
                parcel.anchor = parcel.bbox;
                parcel.still_since = now;
            }
            parcel.left_by_person |= person_lately;
        }

        let mut changes = Vec::new();
        self.parcels.retain(|parcel| {
            let unseen = now.duration_since(parcel.last_seen);
            if parcel.counted {
                if unseen >= REMOVED_AFTER {
                    changes.push(ParcelChange::Removed { id: parcel.id });
                    return false;
                }
                true
            } else {
                unseen <= HIDDEN_GRACE
            }
        });

        for (si, &(bbox, confidence)) in parcels.iter().enumerate() {
            if !sighting_taken[si] {
                self.next_id += 1;
                self.parcels.push(Parcel {
                    id: self.next_id,
                    bbox,
                    confidence,
                    anchor: bbox,
                    still_since: now,
                    last_seen: now,
                    left_by_person: person_lately,
                    counted: false,
                });
            }
        }

        for parcel in &mut self.parcels {
            let waited = now.duration_since(parcel.still_since) >= STILL_FOR;
            if !parcel.counted && parcel.left_by_person && waited && parcel.last_seen == now {
                parcel.counted = true;
                changes.push(ParcelChange::Left {
                    id: parcel.id,
                    bbox: parcel.bbox,
                    confidence: parcel.confidence,
                });
            }
        }
        changes
    }

    /// Whether the detector should look now for this watcher's sake, given when it last looked.
    pub fn wants_look(&self, last_check: Option<Instant>, now: Instant) -> bool {
        let every = if self.parcels.iter().any(|p| !p.counted) {
            LOOK_WHILE_WAITING
        } else if !self.parcels.is_empty() {
            LOOK_WHILE_LEFT
        } else {
            return false;
        };
        last_check.is_none_or(|at| now.duration_since(at) >= every)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(x: f32, y: f32, w: f32, h: f32) -> FractionBox {
        FractionBox { x, y, w, h }
    }

    fn parcel_at(x: f32) -> (FractionBox, f64) {
        (bx(x, 0.7, 0.1, 0.1), 0.6)
    }

    fn person_at(x: f32) -> FractionBox {
        bx(x, 0.2, 0.2, 0.7)
    }

    /// One look a second from `from` for `secs`, each seeing `parcels` and `people`.
    fn looks(
        watch: &mut ParcelWatch,
        from: Instant,
        secs: u64,
        parcels: &[(FractionBox, f64)],
        people: &[FractionBox],
    ) -> Vec<ParcelChange> {
        (0..secs)
            .flat_map(|s| watch.update(parcels, people, from + Duration::from_secs(s)))
            .collect()
    }

    #[test]
    fn a_parcel_put_down_and_left_counts_once_after_its_wait() {
        let mut watch = ParcelWatch::default();
        let t0 = Instant::now();
        // The courier holds it, then sets it down beside them and leaves.
        assert!(looks(&mut watch, t0, 3, &[parcel_at(0.42)], &[person_at(0.38)]).is_empty());
        let gone = t0 + Duration::from_secs(3);
        let early = looks(&mut watch, gone, 19, &[parcel_at(0.6)], &[]);
        assert!(early.is_empty(), "not before it has waited: {early:?}");
        let changes = looks(
            &mut watch,
            gone + Duration::from_secs(19),
            30,
            &[parcel_at(0.6)],
            &[],
        );
        assert_eq!(changes.len(), 1, "{changes:?}");
        assert!(matches!(changes[0], ParcelChange::Left { id: 2, .. }));
    }

    #[test]
    fn a_bag_carried_past_never_counts() {
        let mut watch = ParcelWatch::default();
        let t0 = Instant::now();
        for s in 0..40u64 {
            let x = 0.05 + s as f32 * 0.02;
            let now = t0 + Duration::from_secs(s);
            let changes = watch.update(&[(bx(x + 0.05, 0.6, 0.1, 0.1), 0.7)], &[person_at(x)], now);
            assert!(changes.is_empty(), "at {s}s: {changes:?}");
        }
    }

    #[test]
    fn someone_standing_with_a_bag_in_hand_never_counts_it() {
        let mut watch = ParcelWatch::default();
        let changes = looks(
            &mut watch,
            Instant::now(),
            90,
            &[parcel_at(0.45)],
            &[person_at(0.4)],
        );
        assert!(changes.is_empty(), "{changes:?}");
    }

    #[test]
    fn a_bag_that_was_already_there_with_nobody_about_never_counts() {
        let mut watch = ParcelWatch::default();
        let changes = looks(&mut watch, Instant::now(), 120, &[parcel_at(0.5)], &[]);
        assert!(changes.is_empty(), "nobody left it: {changes:?}");
    }

    #[test]
    fn someone_walking_in_front_of_a_waiting_parcel_does_not_restart_its_wait() {
        let mut watch = ParcelWatch::default();
        let t0 = Instant::now();
        looks(&mut watch, t0, 10, &[parcel_at(0.6)], &[person_at(0.2)]);
        // Hidden for three looks: inside the grace, so the wait that began at t0 goes on.
        looks(&mut watch, t0 + Duration::from_secs(10), 3, &[], &[]);
        let changes = looks(
            &mut watch,
            t0 + Duration::from_secs(13),
            8,
            &[parcel_at(0.6)],
            &[],
        );
        assert_eq!(changes.len(), 1, "counted at 20 s from t0: {changes:?}");
    }

    #[test]
    fn a_parcel_that_shifts_waits_again_from_where_it_stopped() {
        let mut watch = ParcelWatch::default();
        let t0 = Instant::now();
        looks(&mut watch, t0, 1, &[parcel_at(0.5)], &[person_at(0.1)]);
        looks(
            &mut watch,
            t0 + Duration::from_secs(1),
            14,
            &[parcel_at(0.5)],
            &[],
        );
        // Nudged by the wind or a foot: same parcel, new place, new wait.
        let t1 = t0 + Duration::from_secs(15);
        let changes = looks(&mut watch, t1, 19, &[parcel_at(0.54)], &[]);
        assert!(changes.is_empty(), "{changes:?}");
        let changes = looks(
            &mut watch,
            t1 + Duration::from_secs(19),
            3,
            &[parcel_at(0.54)],
            &[],
        );
        assert_eq!(changes.len(), 1, "{changes:?}");
    }

    #[test]
    fn a_counted_parcel_taken_away_is_removed_after_its_grace() {
        let mut watch = ParcelWatch::default();
        let t0 = Instant::now();
        looks(&mut watch, t0, 1, &[parcel_at(0.5)], &[person_at(0.1)]);
        let counted = looks(
            &mut watch,
            t0 + Duration::from_secs(1),
            25,
            &[parcel_at(0.5)],
            &[],
        );
        assert_eq!(counted.len(), 1);
        let taken = t0 + Duration::from_secs(26);
        assert!(watch.update(&[], &[], taken + REMOVED_AFTER / 2).is_empty());
        assert_eq!(
            watch.update(&[], &[], taken + REMOVED_AFTER),
            vec![ParcelChange::Removed { id: 1 }]
        );
        assert!(
            !watch.wants_look(None, taken + REMOVED_AFTER),
            "nothing left to watch"
        );
    }

    #[test]
    fn the_detector_looks_often_while_a_parcel_waits_and_seldom_once_it_counts() {
        let mut watch = ParcelWatch::default();
        let t0 = Instant::now();
        assert!(!watch.wants_look(None, t0), "nothing to watch");
        watch.update(&[parcel_at(0.5)], &[person_at(0.1)], t0);
        let t1 = t0 + LOOK_WHILE_WAITING;
        assert!(watch.wants_look(Some(t0), t1));
        assert!(!watch.wants_look(Some(t1), t1 + LOOK_WHILE_WAITING / 2));
        looks(
            &mut watch,
            t0 + Duration::from_secs(1),
            25,
            &[parcel_at(0.5)],
            &[],
        );
        let t2 = t0 + Duration::from_secs(26);
        assert!(!watch.wants_look(Some(t2), t2 + LOOK_WHILE_WAITING));
        assert!(watch.wants_look(Some(t2), t2 + LOOK_WHILE_LEFT));
    }
}
