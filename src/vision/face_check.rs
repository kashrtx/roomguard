//! One-use head-turn check for a local panel's entry delay.

use std::time::{Duration, Instant};

use super::pose::{Person, KP_SURE};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prompt {
    FaceCamera,
    TurnLeft,
    TurnRight,
    FaceForward,
    UseCode,
}

impl Prompt {
    pub fn text(self) -> &'static str {
        match self {
            Self::FaceCamera => "Look at the camera for face disarm, or enter your code.",
            Self::TurnLeft => "Turn your head to your left.",
            Self::TurnRight => "Turn your head to your right.",
            Self::FaceForward => "Look straight at the camera again.",
            Self::UseCode => "Enter your code to disarm.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Identify,
    Turn,
    Return,
    Complete,
}

pub struct FaceCheck {
    pub entry: Instant,
    left: bool,
    stage: Stage,
    identity: Option<String>,
    baseline: f32,
    count: u8,
    last_at: Option<Instant>,
}

impl FaceCheck {
    pub fn new(entry: Instant, left: bool) -> Self {
        Self { entry, left, stage: Stage::Identify, identity: None, baseline: 0.0, count: 0, last_at: None }
    }

    pub fn prompt(&self) -> Option<Prompt> {
        match self.stage {
            Stage::Identify => Some(Prompt::FaceCamera),
            Stage::Turn => Some(if self.left { Prompt::TurnLeft } else { Prompt::TurnRight }),
            Stage::Return => Some(Prompt::FaceForward),
            Stage::Complete => None,
        }
    }

    pub fn needs_identity(&self) -> bool {
        matches!(self.stage, Stage::Identify | Stage::Return)
    }

    pub fn observe(&mut self, at: Instant, yaw: f32, identity: Option<&str>) -> Option<String> {
        if at < self.entry || self.last_at.is_some_and(|previous| at <= previous) || self.stage == Stage::Complete {
            return None;
        }
        if self.last_at.is_some_and(|previous| at.duration_since(previous) > Duration::from_millis(1500)) {
            self.reset();
        }
        self.last_at = Some(at);

        if identity.zip(self.identity.as_deref()).is_some_and(|(seen, expected)| seen != expected) {
            self.reset();
        }
        match self.stage {
            Stage::Identify => {
                if let Some(name) = identity.filter(|_| yaw.abs() < 0.22) {
                    self.identity.get_or_insert_with(|| name.to_owned());
                    self.baseline = if self.count == 0 { yaw } else { (self.baseline + yaw) * 0.5 };
                    self.count += 1;
                    if self.count >= 3 {
                        self.advance(Stage::Turn);
                    }
                } else {
                    self.count = 0;
                    self.identity = None;
                }
            }
            Stage::Turn => {
                let direction = if self.left { -1.0 } else { 1.0 };
                self.count = if direction * (yaw - self.baseline) > 0.19 { self.count + 1 } else { 0 };
                if self.count >= 2 {
                    self.advance(Stage::Return);
                }
            }
            Stage::Return => {
                self.count = if identity.is_some() && (yaw - self.baseline).abs() < 0.12 { self.count + 1 } else { 0 };
                if self.count >= 2 {
                    self.advance(Stage::Complete);
                    return self.identity.take();
                }
            }
            Stage::Complete => {}
        }
        None
    }

    pub fn reset(&mut self) {
        if self.stage != Stage::Complete {
            self.advance(Stage::Identify);
            self.identity = None;
        }
    }

    fn advance(&mut self, stage: Stage) {
        self.stage = stage;
        self.count = 0;
    }
}

/// Nose position along the axis between the eyes, measured in eye widths.
/// Translation, uniform zoom, and roll of a flat image preserve this ratio.
pub fn yaw(person: &Person, width: usize, height: usize, mirror: bool) -> Option<f32> {
    let [(nx, ny, nc), (ax, ay, ac), (bx, by, bc)] = person.kp[..3].try_into().ok()?;
    if [nc, ac, bc].iter().any(|&confidence| confidence < KP_SURE) {
        return None;
    }
    let (left, right) = if ax < bx { ((ax, ay), (bx, by)) } else { ((bx, by), (ax, ay)) };
    let aspect = width as f32 / height.max(1) as f32;
    let dx = (right.0 - left.0) * aspect;
    let dy = right.1 - left.1;
    let mx = (right.0 + left.0) * 0.5;
    let my = (right.1 + left.1) * 0.5;
    let span = dx * dx + dy * dy;
    if span < (10.0 / height.max(1) as f32).powi(2) {
        return None;
    }
    let shift = ((nx - mx) * aspect * dx + (ny - my) * dy) / span;
    shift.is_finite().then_some(if mirror { shift } else { -shift })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_rolled_and_scaled_face_keeps_the_same_yaw() {
        let mut person = Person { x0: 0.1, y0: 0.1, x1: 0.9, y1: 0.9, score: 1.0, kp: [(0.0, 0.0, 0.0); 17] };
        let landmarks = [(0.52, 0.53), (0.45, 0.50), (0.55, 0.50)];
        for (point, (x, y)) in person.kp.iter_mut().zip(landmarks) {
            *point = (x, y, 1.0);
        }
        let original = yaw(&person, 800, 800, true).unwrap();
        let (sin, cos) = 0.45f32.sin_cos();
        for (point, (x, y)) in person.kp.iter_mut().zip(landmarks) {
            *point = (0.1 + 1.3 * (x * cos - y * sin), -0.12 + 1.3 * (x * sin + y * cos), 1.0);
        }
        assert!((yaw(&person, 800, 800, true).unwrap() - original).abs() < 1e-5);
        person.kp[1].2 = 0.1;
        assert!(yaw(&person, 800, 800, true).is_none());
    }

    #[test]
    fn a_challenge_requires_fresh_turn_samples_and_the_same_returning_face() {
        let entry = Instant::now();
        let mut check = FaceCheck::new(entry, true);
        let at = |sample: u64| entry + Duration::from_millis(sample * 250);
        for sample in 1..=3 {
            assert!(check.observe(at(sample), 0.02, Some("Owner")).is_none());
        }
        assert_eq!(check.prompt(), Some(Prompt::TurnLeft));
        for sample in 4..=7 {
            assert!(check.observe(at(sample), 0.01, Some("Owner")).is_none());
        }
        assert!(check.observe(at(8), 0.28, None).is_none());
        assert!(check.observe(at(9), -0.28, None).is_none());
        assert!(check.observe(at(9), -0.28, None).is_none(), "a duplicate pose cannot satisfy the turn");
        assert_eq!(check.prompt(), Some(Prompt::TurnLeft));
        assert!(check.observe(at(10), -0.29, None).is_none());
        assert_eq!(check.prompt(), Some(Prompt::FaceForward));
        assert!(check.observe(at(11), 0.01, Some("Someone else")).is_none());
        assert_eq!(check.prompt(), Some(Prompt::FaceCamera));

        for sample in 12..=14 {
            check.observe(at(sample), 0.01, Some("Owner"));
        }
        check.observe(at(15), -0.29, None);
        check.observe(at(16), -0.25, None);
        assert!(check.observe(at(17), 0.0, Some("Owner")).is_none());
        assert_eq!(check.observe(at(18), 0.02, Some("Owner")).as_deref(), Some("Owner"));
        assert!(check.observe(at(19), 0.02, Some("Owner")).is_none(), "proof is one-use");
    }
}
