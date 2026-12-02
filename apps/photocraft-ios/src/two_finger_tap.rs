//! Detect a two-finger tap on the canvas and turn it into an Undo.
//!
//! Procreate-style "two-finger tap to undo" has no UIKit gesture that maps cleanly onto egui's
//! touch stream, so this tracks touches directly. A tap is two fingers that land on the canvas at
//! nearly the same time, barely move, and lift within a short window. That must not collide with
//! the existing two-finger pan/zoom: a pan moves, a pinch changes the distance between fingers,
//! and both lift after a longer hold. Only a quick, still, two-finger contact raises the undo
//! flag.
#[cfg(target_os = "ios")]
use eframe::egui;

/// Movement below this many logical points still counts as a tap (not a pan).
const TAP_MOVE_EPSILON: f32 = 14.0;
/// The two fingers must land within this many seconds of each other.
const TAP_ARRIVE_WINDOW_SECS: f64 = 0.15;
/// A contact held longer than this is a hold, not a tap.
const TAP_MAX_HOLD_SECS: f64 = 0.35;

#[derive(Default)]
pub struct TwoFingerTap {
    /// One entry per active finger: `(device, id, start position, start time, moved-too-far)`.
    active: Vec<(egui::TouchDeviceId, egui::TouchId, egui::Pos2, f64, bool)>,
    /// The most recent Start time, used to reject fingers that arrived too far apart.
    first_start: Option<f64>,
    /// Whether every finger so far lifted cleanly (a still, brief contact). Reset on any
    /// cancellation (move, late arrival, or hold-too-long) that disqualifies the gesture.
    clean_so_far: bool,
    /// The most fingers seen active at once during this gesture. A tap needs at least two.
    saw_two_fingers: bool,
    /// Set when a valid two-finger tap completes; consumed by the caller.
    undo_requested: bool,
}

impl TwoFingerTap {
    /// Whether a two-finger tap completed and is waiting to be consumed.
    pub fn consume(&mut self) -> bool {
        let fired = self.undo_requested;
        self.undo_requested = false;
        fired
    }

    /// Feed one frame's touch events and the canvas rect.
    pub fn feed(&mut self, input: &egui::RawInput, canvas: egui::Rect) {
        let now = input.time.unwrap_or(0.0);

        // Expire fingers held too long.
        if self.active.iter().any(|(_, _, _, start, _)| now - *start > TAP_MAX_HOLD_SECS) {
            self.clean_so_far = false;
        }
        self.active.retain(|(_, _, _, start, _)| now - *start <= TAP_MAX_HOLD_SECS);

        for event in &input.events {
            let egui::Event::Touch { device_id, id, phase, pos, force } = event else { continue };
            let key = (*device_id, *id);

            match phase {
                egui::TouchPhase::Start => {
                    // Fingers only: a Pencil contact carries calibrated force and must not tap.
                    if force.is_some() || !canvas.contains(*pos) {
                        continue;
                    }
                    // A finger arriving long after the first is a different gesture.
                    if self.first_start.is_some_and(|f| now - f > TAP_ARRIVE_WINDOW_SECS) {
                        self.clean_so_far = false;
                    }
                    if self.first_start.is_none() {
                        self.first_start = Some(now);
                        self.clean_so_far = true;
                    }
                    if !self.active.iter().any(|(d, i, ..)| (*d, *i) == key) {
                        self.active.push((*device_id, *id, *pos, now, false));
                    }
                    if self.active.len() >= 2 {
                        self.saw_two_fingers = true;
                    }
                }
                egui::TouchPhase::Move => {
                    if let Some(entry) = self.active.iter_mut().find(|(d, i, ..)| (*d, *i) == key)
                        && entry.2.distance(*pos) > TAP_MOVE_EPSILON
                    {
                        entry.4 = true;
                        self.clean_so_far = false;
                    }
                }
                egui::TouchPhase::End | egui::TouchPhase::Cancel => {
                    if let Some(idx) = self.active.iter().position(|(d, i, ..)| (*d, *i) == key) {
                        let (_, _, start_pos, start_time, moved) = self.active.remove(idx);
                        let held = now - start_time;
                        let still = !moved && held >= 0.02 && held <= TAP_MAX_HOLD_SECS;
                        if !still {
                            self.clean_so_far = false;
                        }
                        let _ = start_pos;
                    }
                    // The gesture completes when the last finger lifts. A tap needs exactly two
                    // fingers, both clean, landing within the arrive window.
                    if self.active.is_empty() {
                        if self.clean_so_far && self.saw_two_fingers {
                            self.undo_requested = true;
                        }
                        self.first_start = None;
                        self.clean_so_far = false;
                        self.saw_two_fingers = false;
                    }
                }
            }
        }

        if self.undo_requested {
            self.reset();
        }
    }

    fn reset(&mut self) {
        self.active.clear();
        self.first_start = None;
        self.clean_so_far = false;
        self.saw_two_fingers = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(id: u64, phase: egui::TouchPhase, pos: egui::Pos2) -> egui::Event {
        egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(id),
            phase,
            pos,
            force: None,
        }
    }

    fn raw(time: f64, events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput { time: Some(time), events, ..Default::default() }
    }

    #[test]
    fn still_two_finger_tap_fires_once() {
        let canvas = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1000.0, 1000.0));
        let mut tap = TwoFingerTap::default();
        tap.feed(&raw(0.0, vec![touch(1, egui::TouchPhase::Start, egui::pos2(100.0, 100.0))]), canvas);
        tap.feed(&raw(0.05, vec![touch(2, egui::TouchPhase::Start, egui::pos2(140.0, 100.0))]), canvas);
        tap.feed(&raw(0.1, vec![touch(1, egui::TouchPhase::End, egui::pos2(100.0, 100.0))]), canvas);
        tap.feed(&raw(0.12, vec![touch(2, egui::TouchPhase::End, egui::pos2(140.0, 100.0))]), canvas);
        assert!(tap.consume(), "two-finger tap must request an undo");
        // It must not re-fire on the next frame.
        assert!(!tap.consume());
    }

    #[test]
    fn a_pan_that_moves_does_not_fire() {
        let canvas = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1000.0, 1000.0));
        let mut tap = TwoFingerTap::default();
        tap.feed(&raw(0.0, vec![touch(1, egui::TouchPhase::Start, egui::pos2(100.0, 100.0))]), canvas);
        tap.feed(&raw(0.05, vec![touch(2, egui::TouchPhase::Start, egui::pos2(140.0, 100.0))]), canvas);
        // Move far enough to be a pan.
        tap.feed(&raw(0.1, vec![touch(1, egui::TouchPhase::Move, egui::pos2(200.0, 100.0))]), canvas);
        tap.feed(&raw(0.2, vec![touch(1, egui::TouchPhase::End, egui::pos2(200.0, 100.0))]), canvas);
        tap.feed(&raw(0.25, vec![touch(2, egui::TouchPhase::End, egui::pos2(240.0, 100.0))]), canvas);
        assert!(!tap.consume());
    }

    #[test]
    fn single_finger_tap_does_not_fire() {
        let canvas = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1000.0, 1000.0));
        let mut tap = TwoFingerTap::default();
        tap.feed(&raw(0.0, vec![touch(1, egui::TouchPhase::Start, egui::pos2(100.0, 100.0))]), canvas);
        tap.feed(&raw(0.1, vec![touch(1, egui::TouchPhase::End, egui::pos2(100.0, 100.0))]), canvas);
        assert!(!tap.consume());
    }

    #[test]
    fn pencil_contact_is_ignored() {
        let canvas = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1000.0, 1000.0));
        let mut tap = TwoFingerTap::default();
        let pencil = egui::Event::Touch {
            device_id: egui::TouchDeviceId(0),
            id: egui::TouchId(9),
            phase: egui::TouchPhase::Start,
            pos: egui::pos2(100.0, 100.0),
            force: Some(0.5),
        };
        tap.feed(&raw(0.0, vec![pencil]), canvas);
        assert!(tap.active.is_empty());
    }
}
