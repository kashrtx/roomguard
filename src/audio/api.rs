//! Commands and sound patterns shared by the desktop and mobile audio engines.

use crate::engine::types::SirenModel;
use super::memo;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Pattern {
    Off,
    Steady,
    Beeps { on_ms: u16, off_ms: u16, count: u8, period_ms: u32 },
    /// Continuous alternating two-tone alarm (e.g. 6160V burglary "dee-doo").
    HiLo { hi_hz: u16, lo_hz: u16, step_ms: u16 },
    /// Two short beeps then a long one, over and over: the PowerSeries entry
    /// delay's "pulsing tone" in its last ten seconds, measured from a recording.
    ShortShortLong { short_ms: u16, gap_ms: u16, long_ms: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BellPattern {
    Off,
    Steady,
    Pulsed,
    Temporal3,
    Temporal4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeypadVoice {
    Classic,
    Pk5500,
    Vista6160,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChimeKind {
    Beeps(u8),
    BingBing,
    DingDong,
    AlarmTone,
}

/// One piece of phone line audio: up to two tones at once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToneSeg {
    pub f1: f32,
    pub f2: f32,
    pub ms: u32,
    pub level: f32,
}

#[derive(Clone, Debug)]
pub enum AudioCmd {
    Voice(KeypadVoice),
    BuzzerLevel(u8),
    VoiceLevel(u8),
    Speak(Vec<String>),
    PlayMemo(memo::Clip),
    PlayTest(memo::Clip),
    Sounder(Pattern),
    KeyBeep,
    Beeps { count: u8, on_ms: u16, off_ms: u16 },
    Chime(ChimeKind),
    Bell(BellPattern),
    Squawk(u8),
    Siren { model: SirenModel, warble: bool },
    Volumes { master: f32, siren: f32, keypad: f32, line: f32 },
    Line(Vec<ToneSeg>),
    Ring(bool),
    Click,
    Preview { model: SirenModel, warble: bool, ms: u32 },
    /// One pitched keypad beep, e.g. the Vista's low 1019 Hz confirmation.
    Tone { hz: u16, on_ms: u16, off_ms: u16, delay_ms: u16 },
    /// A run of pitched beeps (hz, on, off) after a pause: the 6160's low
    /// "tu-tu-tu" when it arms STAY, NIGHT-STAY or INSTANT.
    ToneSeq { delay_ms: u16, tones: Vec<(u16, u16, u16)> },
    Silence,
    ClearSiren,
    /// The pointer is near the keypad: make sure the output is awake.
    Wake,
}

/// Transient keypad audio events mirrored by authorized network clients.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum KeypadCue {
    Chime(ChimeKind),
    Speak(Vec<String>),
    Beeps { count: u8, on_ms: u16, off_ms: u16 },
    Tone { hz: u16, on_ms: u16, off_ms: u16, delay_ms: u16 },
    ToneSeq { delay_ms: u16, tones: Vec<(u16, u16, u16)> },
    VoiceLevel(u8),
}

impl KeypadCue {
    pub fn from_cmd(cmd: &AudioCmd) -> Option<Self> {
        Some(match cmd {
            AudioCmd::Chime(kind) => Self::Chime(*kind),
            AudioCmd::Speak(words) => Self::Speak(words.iter().take(20).cloned().collect()),
            AudioCmd::Beeps { count, on_ms, off_ms } => Self::Beeps { count: *count, on_ms: *on_ms, off_ms: *off_ms },
            AudioCmd::Tone { hz, on_ms, off_ms, delay_ms } =>
                Self::Tone { hz: *hz, on_ms: *on_ms, off_ms: *off_ms, delay_ms: *delay_ms },
            AudioCmd::ToneSeq { delay_ms, tones } =>
                Self::ToneSeq { delay_ms: *delay_ms, tones: tones.iter().take(20).copied().collect() },
            AudioCmd::VoiceLevel(level) => Self::VoiceLevel(*level),
            _ => return None,
        })
    }

    pub fn into_cmd(self) -> AudioCmd {
        match self {
            Self::Chime(kind) => AudioCmd::Chime(kind),
            Self::Speak(words) => AudioCmd::Speak(words),
            Self::Beeps { count, on_ms, off_ms } => AudioCmd::Beeps { count, on_ms, off_ms },
            Self::Tone { hz, on_ms, off_ms, delay_ms } => AudioCmd::Tone { hz, on_ms, off_ms, delay_ms },
            Self::ToneSeq { delay_ms, tones } => AudioCmd::ToneSeq { delay_ms, tones },
            Self::VoiceLevel(level) => AudioCmd::VoiceLevel(level),
        }
    }
}
