use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelLink {
    #[default]
    Independent,
    FollowOnly,
    TwoWay,
}

/// How long a Home Assistant sensor, or the link itself, may be gone before
/// RoomGuard calls it a supervision trouble. Real wireless panels wait out a
/// missed check-in window too, so a Home Assistant restart or an ESPHome
/// reboot never sets the keypads beeping.
pub const SUPERVISION_GRACE: Duration = Duration::from_secs(180);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlarmState {
    Disarmed,
    Arming,
    Stay,
    Away,
    Night,
    StayInstant,
    AwayMax,
    Vacation,
    CustomBypass,
    Pending,
    Triggered,
    Disarming,
}

impl AlarmState {
    pub fn parse(state: &str) -> Option<Self> {
        Some(match state.trim().to_ascii_lowercase().as_str() {
            "disarmed" | "ready" | "not_ready" => Self::Disarmed,
            "arming" | "exit_delay" => Self::Arming,
            "armed_home" | "armed_stay" => Self::Stay,
            "armed_instant" => Self::StayInstant,
            "armed_away" => Self::Away,
            "armed_max" | "armed_maximum" => Self::AwayMax,
            "armed_night" => Self::Night,
            "armed_vacation" => Self::Vacation,
            "armed_custom_bypass" => Self::CustomBypass,
            "pending" | "entry_delay" => Self::Pending,
            "triggered" | "alarm" => Self::Triggered,
            "disarming" => Self::Disarming,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Disarmed => "Disarmed",
            Self::Arming => "Exit delay",
            Self::Stay => "Armed stay",
            Self::StayInstant => "Armed instant",
            Self::Away => "Armed away",
            Self::AwayMax => "Armed maximum",
            Self::Night => "Armed night",
            Self::Vacation => "Armed vacation",
            Self::CustomBypass => "Armed with custom bypass",
            Self::Pending => "Entry delay",
            Self::Triggered => "Alarm triggered",
            Self::Disarming => "Disarming",
        }
    }
}
