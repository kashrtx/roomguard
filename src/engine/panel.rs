//! The panel engine shared by both models: zones, arming, entry and exit
//! delays, alarms and the bell, troubles, the keypad sounder, codes and the
//! programming framework. Model specific keypad behaviour lives in
//! kp1550.rs and kp1832.rs.
//!
//! The engine is pure logic. It never touches audio, the network or the
//! screen directly; it queues `Out` items that the engine thread routes.

use std::time::{Duration, Instant};

use crate::home_assistant::{AlarmState, PanelLink};

use serde::{Deserialize, Serialize};

use super::eeprom::{self, Eeprom, Kind, ZoneCfg};
use super::kp_vista::VistaKp;
use super::types::*;
use crate::audio::voice;
use crate::audio::{AudioCmd, BellPattern, ChimeKind, Pattern};
use crate::util;

pub const MAX_EVENTS: usize = 500;

pub mod tb {
    pub const LOW_BATT: u32 = 1;
    pub const AC: u32 = 2;
    pub const BELL: u32 = 4;
    pub const FTC: u32 = 8;
    pub const TLM: u32 = 16;
    pub const ZONE_FAULT: u32 = 32;
    pub const ZONE_TAMPER: u32 = 64;
    pub const CLOCK: u32 = 128;
    pub const FIRE_LOOP: u32 = 256;
    pub const HOME_SENSOR: u32 = 512;
    pub const HOME_PANEL: u32 = 1024;
    pub const INPUT_DEVICE: u32 = 2048;
    pub const LAN_SENSOR: u32 = 4096;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ZoneRt {
    pub open: bool,
    pub tamper: bool,
    pub fault: bool,
    pub bypassed: bool,
    pub auto_bypass: bool,
    pub alarm: bool,
    pub trips: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArmHow {
    Code,
    StayKey,
    AwayKey,
    MaxKey,
    NoEntry,
    Quick,
    Auto,
}

#[derive(Clone, Copy, Debug)]
pub struct ExitRt {
    pub started: Instant,
    pub dur: Duration,
    pub how: ArmHow,
    pub user: u8,
    pub delay_seen: bool,
    pub delay_closed: bool,
    pub restarted: bool,
    pub silent: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct ArmedRt {
    pub mode: ArmMode,
    pub no_entry: bool,
    pub user: u8,
    pub since: Instant,
    pub quick_exit: Option<Instant>,
    pub shunt_until: Option<Instant>,
    /// [*][1] in Stay: when the Stay/Away zones come back.
    pub reactivate_at: Option<Instant>,
}

#[derive(Clone, Debug)]
pub struct EntryRt {
    pub started: Instant,
    pub dur: Duration,
    pub zone: u8,
    pub exit_fault: bool,
    pub followers: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
pub struct AlarmRt {
    pub kind: AlarmKind,
    pub zone: u8,
    pub audible: bool,
    pub buzzer: bool,
    pub silenced: bool,
    pub bell_until: Instant,
    pub started: Instant,
    pub report_id: u64,
}

impl AlarmRt {
    fn survives_remote_disarm(&self) -> bool {
        // The linked burglary panel's arming state cannot acknowledge an
        // emergency that originated in RoomGuard.
        !matches!(self.kind, AlarmKind::Burglary | AlarmKind::Tamper)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct HeldKey {
    pub key: Key,
    pub since: Instant,
    pub fired: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeFor {
    UserCodes,
    UserFns,
    Installer,
    Keypad,
    NoEntry,
    Bypass,
    Troubles,
    Memory,
    Download,
    CmdOut,
    Arm(ArmHow),
}

#[derive(Clone, Debug)]
pub struct Prog {
    pub keypad: bool,
    pub section: Option<String>,
    pub sel: String,
    pub pos: usize,
    pub work: Vec<char>,
    pub hex: bool,
    pub sub_for: Option<String>,
    pub reset_stage: u8,
    pub confirm_action: Option<&'static str>,
}

impl Prog {
    pub fn new(keypad: bool) -> Prog {
        Prog {
            keypad,
            section: None,
            sel: String::new(),
            pos: 0,
            work: Vec::new(),
            hex: false,
            sub_for: None,
            reset_stage: 0,
            confirm_action: None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum KpMode {
    Normal,
    Star { idx: usize },
    NeedCode { purpose: CodeFor, buf: String },
    Bypass { buf: String, idx: usize },
    Troubles { idx: usize, sub: u8, mem: bool },
    Memory { level: usize, idx: usize },
    UserCodes { slot: Option<String>, buf: String, idx: usize, attrs: bool },
    UserFn { item: Option<u8>, buf: String, idx: usize },
    Program(Prog),
    Events { idx: usize, detail: bool },
    Level { which: u8 },
    ZoneChime { zone: usize },
    CmdOut { idx: usize },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HaExpect {
    Disarmed,
    ArmingOrArmed,
    Night,
    Away,
}

impl HaExpect {
    pub fn matches(self, state: AlarmState) -> bool {
        use AlarmState::*;
        match self {
            Self::Disarmed => matches!(state, Disarmed),
            Self::ArmingOrArmed => !matches!(state, Disarmed),
            Self::Night => matches!(state, Night | Arming),
            Self::Away => matches!(state, Away | AwayMax | Arming),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HaPanelCmd {
    Arm { mode: ArmMode, night: bool, no_entry: bool, code: Option<String> },
    Disarm { code: Option<String> },
    Trigger,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HaBypassCmd {
    SetZone { zone: u8, bypassed: bool, code: Option<String> },
    QuickBypass { zones: Vec<u8>, code: Option<String> },
    ClearAll { code: Option<String> },
    RecallGroup { code_num: u8, zones: Vec<u8>, code: Option<String> },
}

pub enum Out {
    Audio(AudioCmd),
    Memo(crate::audio::memo::Command),
    Report(Report),
    PhoneReport(Report),
    Snapshot(String),
    Save,
    Disarmed { after_alarm: bool },
    Armed(bool),
    HaPanelCmd(HaPanelCmd),
    HaBypassCmd(HaBypassCmd),
}

#[derive(Clone, Copy, Debug)]
pub struct Inputs {
    pub ac_ok: bool,
    pub battery_low: bool,
    pub audio_ok: bool,
    pub net_ok: bool,
    pub net_watch: bool,
    pub ftc: bool,
    pub cam_enabled: bool,
    pub cam_online: bool,
    pub cam_covered: bool,
    pub input_device_lost: bool,
}

impl Default for Inputs {
    fn default() -> Self {
        Inputs {
            ac_ok: true,
            battery_low: false,
            audio_ok: true,
            net_ok: true,
            net_watch: false,
            ftc: false,
            cam_enabled: true,
            cam_online: true,
            cam_covered: false,
            input_device_lost: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct SavedArm {
    pub mode: ArmMode,
    pub no_entry: bool,
    pub user: u8,
}

/// A VISTA-20P `#64` schedule entry (01-16 end-user, 17-32 installer).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(default)]
pub struct VistaSched {
    /// Schedule number (1..=32).
    pub num: u8,
    /// Event code: 01=Output On, 04=Forced Stay Arm, 05=Forced Away Arm,
    /// 06=Auto Disarm, 07=Display REMINDER, 11=Periodic Test Report.
    pub event: u8,
    /// Output device (01..=18) for event 01, or partition (1).
    pub device: u8,
    /// Start hour (0..=23) and minute (0..=59).
    pub hour: u8,
    pub minute: u8,
    /// Day-of-week mask: bit 0=Sun, 1=Mon, ..., 6=Sat (SMTWTFS).
    pub days: u8,
    /// Repeat option: 0=once, 1=weekly, 2=biweekly, 3=every 3rd week, 4=every 4th week.
    pub repeat: u8,
    pub start_day: Option<i32>,
    pub first_run_week: Option<i32>,
    pub last_run_day: Option<i32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelSave {
    pub ee: Eeprom,
    pub chime: bool,
    pub quick_arm: bool,
    pub auto_arm: bool,
    pub auto_arm_hm: Option<(u8, u8)>,
    pub armed: Option<SavedArm>,
    pub memory: Vec<Vec<u8>>,
    pub memory_flag: bool,
    pub events: Vec<EventRow>,
    pub last_bypass: Vec<u8>,
    pub saved_bypass: Vec<u8>,
    pub clock_offset_ms: i64,
    pub brightness: u8,
    pub contrast: u8,
    pub buzzer: u8,
    pub voice_level: u8,
    pub voice_on: bool,
    pub clean_exit: bool,
    pub vista_macros: [String; 4],
    pub vista_outputs: Vec<bool>,
    pub vista_schedules: Vec<VistaSched>,
    pub vista_night_stay: bool,
    pub vista_armed_bypass: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vista_alarm_memory: Option<(u8, AlarmKind)>,
}

impl Default for PanelSave {
    fn default() -> Self {
        PanelSave {
            ee: Eeprom::default(),
            chime: false,
            quick_arm: true,
            auto_arm: false,
            auto_arm_hm: None,
            armed: None,
            memory: vec![Vec::new(), Vec::new(), Vec::new()],
            memory_flag: false,
            events: Vec::new(),
            last_bypass: Vec::new(),
            saved_bypass: Vec::new(),
            clock_offset_ms: 0,
            brightness: 7,
            contrast: 5,
            buzzer: 12,
            voice_level: 5,
            voice_on: true,
            clean_exit: true,
            vista_macros: Default::default(),
            vista_outputs: Vec::new(),
            vista_schedules: Vec::new(),
            vista_night_stay: false,
            vista_armed_bypass: Vec::new(),
            vista_alarm_memory: None,
        }
    }
}

impl PanelSave {
    pub fn fresh(model: Model) -> PanelSave {
        PanelSave { ee: Eeprom::factory(model), ..Default::default() }
    }
}

pub struct Panel {
    pub model: Model,
    pub ee: Eeprom,
    pub zones: Vec<ZoneRt>,
    pub labels: Vec<String>,
    pub camera_zone: [bool; 8],
    pub home_zone: Vec<bool>,
    pub ha_zone_mirror_only: bool,
    pub ha_external_siren: Option<BellPattern>,
    pub ha_external_siren_label: Option<String>,
    pub quiet_intrusion: bool,
    pub vista_trouble_sound: bool,
    pub home_sensor_unavailable: bool,
    pub lan_sensor_unavailable: bool,
    pub following_panel: bool,
    pub panel_link: PanelLink,
    pub physical_state: Option<AlarmState>,
    pub physical_unavailable_since: Option<Instant>,
    pub ha_outbound_until: Option<Instant>,
    pub(crate) ha_pending_stay: Option<(Instant, HaPanelCmd)>,
    pub ha_expect: Option<HaExpect>,
    pub ha_synced_bypasses: Vec<bool>,
    pub ha_bypass_outbound_until: Option<Instant>,
    pub ha_physical_fire: bool,
    pub ha_physical_alarm_zones: Vec<u8>,
    /// Live timing metadata for lockstep exit/entry countdowns with a linked HA/physical panel.
    pub ha_arming_started: Option<(Instant, bool)>,
    pub ha_arming_expected: Option<Duration>,
    pub ha_arming_next_stay: bool,
    pub ha_pending_started: Option<Instant>,
    pub ha_pending_expected: Option<Duration>,
    pub ha_learned_exit_away: Option<u64>,
    pub ha_learned_exit_stay: Option<u64>,
    pub ha_learned_entry: Option<u64>,
    pub ha_timers_dirty: bool,
    pub last_entered_code: Option<String>,
    pub cross_zone_pending: Option<(u8, Instant)>,
    pub exit: Option<ExitRt>,
    pub armed: Option<ArmedRt>,
    pub entry: Option<EntryRt>,
    pub alarms: Vec<AlarmRt>,
    pub memory: Vec<Vec<u8>>,
    pub memory_flag: bool,
    pub mem_flash_until: Option<Instant>,
    pub troubles: u32,
    pub trouble_ack: u32,
    pub trouble_mem: u32,
    pub kp: KpMode,
    pub pending_kp: Option<KpMode>,
    pub buf: String,
    pub buf_at: Instant,
    pub last_key_at: Instant,
    pub held: Option<HeldKey>,
    pub chime: bool,
    pub quick_arm: bool,
    pub auto_arm: bool,
    pub auto_arm_hm: Option<(u8, u8)>,
    pub auto_pre: Option<Instant>,
    pub auto_last_squawk: Option<Instant>,
    pub auto_done_day: Option<u32>,
    pub walk_test: bool,
    pub walk_burst_until: Option<Instant>,
    pub bad_codes: u8,
    pub lockout_until: Option<Instant>,
    pub events: Vec<EventRow>,
    pub events_seq: u64,
    pub out: Vec<Out>,
    pub sounder_sent: Pattern,
    pub bell_sent: BellPattern,
    pub bell_test_until: Option<Instant>,
    pub util_until: Option<Instant>,
    /// Active PC1832 `[*][7][1..4]` command output window (wire status `0x33`).
    pub cmd_out_active: Option<(u8, Instant)>,
    /// PC1832 `[016]` Opt 3 + 4: waiting for an access code to wake a blanked keypad.
    pub pc1832_blank_wake: bool,
    /// Prevents duplicate Contact ID 459 (Recent Closing) logs in one armed period.
    pub recent_close_logged: bool,
    pub temp_msg: Option<(String, String, Instant)>,
    pub lcd_scroll: i32,
    pub last_bypass: Vec<u8>,
    pub saved_bypass: Vec<u8>,
    pub clock_offset_ms: i64,
    pub brightness: u8,
    pub contrast: u8,
    pub buzzer: u8,
    pub inputs: Inputs,
    pub ac_lost_at: Option<Instant>,
    pub ac_reported: bool,
    pub dirty: bool,
    pub next_report: u64,
    pub fire_reset_until: Option<Instant>,
    pub owner: String,
    pub face_disarm: bool,
    pub vista_mode: VistaKp,
    pub vista_armed_by_inst: bool,
    pub vista_sounder_mute_until: Option<Instant>,
    pub vista_entry_mute_until: Option<Instant>,
    pub vista_last_voice_alarm: Option<Instant>,
    pub vista_exit_voice_done: bool,
    pub vista_fault_idx: usize,
    pub vista_voice_level: u8,
    pub vista_alarm_mem_zone: Option<(u8, AlarmKind)>,
    /// When the last key was pressed, for the 4 to 5 second entry timeout.
    pub vista_prev_key: Instant,
    /// A code entered during entry delay or an alarm disarms about 15
    /// seconds later even without OFF: (when, user, code slot).
    pub vista_code_disarm: Option<(Instant, u8, String)>,
    /// Armed NIGHT-STAY ([Code] + STAY + STAY).
    pub vista_night: bool,
    /// When test mode started; it ends itself after four hours.
    pub vista_test_since: Option<Instant>,
    /// 6160V voice status and voice chime (# + 0 + 2 + 4 turns them on and off).
    pub vista_voice_on: bool,
    /// Deferred 6160V status announcement (evaluated LIVE right when spoken after
    /// the 1.1 s panel answer + confirmation beep, so a closing door/motion zone
    /// never causes a stale "not ready to arm" announcement).
    pub vista_pending_status: Option<Instant>,
    /// Logical relay/trigger outputs 01..=18 ([Code] + # + 7 / # + 8).
    pub vista_outputs: [bool; 18],
    /// Four 16-keystroke macro strings programmed via [Master] + # + 66.
    pub vista_macros: [String; 4],
    /// User (01-16) and Installer (17-32) schedules programmed via # + 64.
    pub vista_schedules: Vec<VistaSched>,
    /// Active 6160V Voice Message Center recording (# + 0 + 1, stop with 1).
    pub vista_msg_recording: Option<Instant>,
    /// True when a recorded 6160V voice message is waiting (# + 0 + 3 plays & clears).
    pub vista_msg_waiting: bool,
    pub vista_msg_saving: Option<Instant>,
    pub vista_memo: Option<crate::audio::memo::Clip>,
    pub vista_msg_play_until: Option<Instant>,
    /// Last voice status press (# + 0 + * or # + *): pressing * again within 10 s speaks up to 3 faults.
    pub vista_status_at: Option<Instant>,
    /// Which user slot armed the system (used for Guest authority level 2 enforcement).
    pub vista_armed_by_slot: Option<String>,
    /// Active Type 07 schedule reminder display ("REMINDER" on Line 2 until acknowledged).
    pub vista_reminder_until: Option<Instant>,
    /// Active partition view (1..=3 via [Code] + * + [0-3] GoTo Partition).
    pub vista_partition: u8,
    /// When GoTo Partition switched away from Partition 1 (returns after 120 s idle).
    pub vista_partition_at: Option<Instant>,
    /// Latest wall-clock ms passed into tick(), used for #63 clock editing & schedules.
    pub vista_wall_ms: i64,
    /// True after a VISTA-20P Exit Error Alarm (`0xEA` on the ECP wire) until disarmed.
    pub vista_exit_alarm: bool,
}

impl Panel {
    pub fn new(model: Model, save: PanelSave, labels: Vec<String>, owner: String, following_panel: bool, now: Instant) -> Panel {
        let mut ee = save.ee;
        let master = match model {
            Model::Pc1550 => "1",
            Model::Pc1832 => "40",
            Model::Vista20p => "02",
        };
        if !ee.has_code(master) {
            ee.set_code(master, "1234");
        }
        if !ee.has_code("inst") {
            ee.set_code("inst", model.installer_default());
        }
        let mut memory = save.memory;
        while memory.len() < 3 {
            memory.push(Vec::new());
        }
        let mut p = Panel {
            model,
            ee,
            zones: vec![ZoneRt::default(); model.zone_count()],
            labels,
            camera_zone: [true, true, false, false, false, false, false, false],
            home_zone: vec![false; model.zone_count()],
            ha_zone_mirror_only: false,
            ha_external_siren: None,
            ha_external_siren_label: None,
            quiet_intrusion: false,
            vista_trouble_sound: false,
            home_sensor_unavailable: false,
            lan_sensor_unavailable: false,
            following_panel,
            panel_link: if following_panel { PanelLink::FollowOnly } else { PanelLink::Independent },
            physical_state: None,
            physical_unavailable_since: following_panel.then_some(now),
            ha_outbound_until: None,
            ha_pending_stay: None,
            ha_expect: None,
            ha_synced_bypasses: vec![false; model.zone_count()],
            ha_bypass_outbound_until: None,
            ha_physical_fire: false,
            ha_physical_alarm_zones: Vec::new(),
            ha_arming_started: None,
            ha_arming_expected: None,
            ha_arming_next_stay: false,
            ha_pending_started: None,
            ha_pending_expected: None,
            ha_learned_exit_away: None,
            ha_learned_exit_stay: None,
            ha_learned_entry: None,
            ha_timers_dirty: false,
            last_entered_code: None,
            cross_zone_pending: None,
            exit: None,
            armed: None,
            entry: None,
            alarms: Vec::new(),
            memory,
            memory_flag: save.memory_flag,
            mem_flash_until: None,
            troubles: 0,
            trouble_ack: 0,
            trouble_mem: 0,
            kp: KpMode::Normal,
            pending_kp: None,
            buf: String::new(),
            buf_at: now,
            last_key_at: now,
            held: None,
            chime: save.chime,
            quick_arm: save.quick_arm,
            auto_arm: save.auto_arm,
            auto_arm_hm: save.auto_arm_hm,
            auto_pre: None,
            auto_last_squawk: None,
            auto_done_day: None,
            walk_test: false,
            walk_burst_until: None,
            bad_codes: 0,
            lockout_until: None,
            events: save.events,
            events_seq: 1,
            out: Vec::new(),
            sounder_sent: Pattern::Off,
            bell_sent: BellPattern::Off,
            bell_test_until: None,
            util_until: None,
            cmd_out_active: None,
            pc1832_blank_wake: false,
            recent_close_logged: false,
            temp_msg: None,
            lcd_scroll: 0,
            last_bypass: save.last_bypass,
            saved_bypass: save.saved_bypass,
            clock_offset_ms: save.clock_offset_ms,
            brightness: save.brightness.min(9),
            contrast: save.contrast.min(9),
            buzzer: save.buzzer.min(20),
            inputs: Inputs::default(),
            ac_lost_at: None,
            ac_reported: false,
            dirty: true,
            next_report: 0,
            fire_reset_until: None,
            owner,
            face_disarm: false,
            vista_mode: VistaKp::Normal,
            vista_armed_by_inst: false,
            vista_sounder_mute_until: None,
            vista_entry_mute_until: None,
            vista_last_voice_alarm: None,
            vista_exit_voice_done: false,
            vista_fault_idx: 0,
            vista_voice_level: save.voice_level.min(7),
            vista_alarm_mem_zone: None,
            vista_prev_key: now,
            vista_code_disarm: None,
            vista_night: false,
            vista_test_since: None,
            vista_voice_on: save.voice_on,
            vista_pending_status: None,
            vista_outputs: {
                let mut arr = [false; 18];
                for (i, &v) in save.vista_outputs.iter().take(18).enumerate() {
                    arr[i] = v;
                }
                arr
            },
            vista_macros: save.vista_macros,
            vista_schedules: save.vista_schedules,
            vista_msg_recording: None,
            vista_msg_waiting: false,
            vista_msg_saving: None,
            vista_memo: None,
            vista_msg_play_until: None,
            vista_status_at: None,
            vista_armed_by_slot: None,
            vista_reminder_until: None,
            vista_partition: 1,
            vista_partition_at: None,
            vista_wall_ms: util::now_ms(),
            vista_exit_alarm: false,
        };
        // Like a real panel after a power cut, come back armed if it was armed.
        let restore_armed = following_panel || model != Model::Vista20p || p.ee.entry_or(model, "39", 0, 1) != 0;
        if let Some(a) = save.armed.filter(|_| restore_armed) {
            p.armed = Some(ArmedRt {
                mode: a.mode,
                no_entry: a.no_entry,
                user: a.user,
                since: now,
                quick_exit: None,
                shunt_until: Some(now + Duration::from_secs(60)),
                reactivate_at: None,
            });
            if model == Model::Vista20p {
                p.vista_night = save.vista_night_stay && a.mode == ArmMode::Stay && !a.no_entry;
                for zone in save.vista_armed_bypass {
                    let zone = usize::from(zone);
                    if (1..=p.n()).contains(&zone) && p.cfg(zone).bypassable {
                        p.zones[zone - 1].bypassed = true;
                    }
                }
            }
            if a.mode == ArmMode::Stay {
                let night_zones = if p.vista_night { p.vista_zone_list(5) } else { 0 };
                for z in 1..=p.zones.len() {
                    let night_zone = night_zones & (1u64 << (z - 1)) != 0;
                    if p.cfg(z).kind.is_stay_away() && !night_zone && !p.zones[z - 1].bypassed {
                        p.zones[z - 1].bypassed = true;
                        p.zones[z - 1].auto_bypass = true;
                    }
                }
            }
            let how = if save.clean_exit { "after a shutdown" } else { "after an unexpected shutdown" };
            p.log(EvKind::Arm, format!("Power restored while armed ({}), still armed", how));
            p.report(ReportKind::PowerUp, 305, 0, format!("System restarted while armed {}", how), 0);
        }
        // Panels saved by an earlier RoomGuard get the manual's real factory
        // defaults for any section that was never changed by hand.
        let fixed = p.ee.migrate(model);
        if !fixed.is_empty() {
            let plural = if fixed.len() == 1 { "" } else { "s" };
            p.log(EvKind::Program, format!("Section{} {} updated to the manual's factory default{}", plural, fixed.join(", "), plural));
            p.out.push(Out::Save);
        }
        if model == Model::Vista20p && p.memory_flag {
            p.vista_alarm_mem_zone = save.vista_alarm_memory.or_else(|| {
                // Earlier builds recorded the zones without the VISTA display state.
                p.memory[0].first().copied().map(|zone| {
                    let kind = match zone {
                        95 => AlarmKind::Fire,
                        96 => AlarmKind::Medical,
                        99 => AlarmKind::Panic,
                        zone if (1..=p.n()).contains(&usize::from(zone)) => p.cfg(usize::from(zone)).kind.alarm_kind(),
                        _ => AlarmKind::Burglary,
                    };
                    (zone, kind)
                })
            });
            for &zone in &p.memory[0] {
                if let Some(state) = usize::from(zone).checked_sub(1).and_then(|index| p.zones.get_mut(index)) {
                    state.alarm = true;
                }
            }
        }
        p
    }

    pub fn to_save(&self, clean_exit: bool) -> PanelSave {
        PanelSave {
            ee: self.ee.clone(),
            chime: self.chime,
            quick_arm: self.quick_arm,
            auto_arm: self.auto_arm,
            auto_arm_hm: self.auto_arm_hm,
            armed: self.armed.map(|a| SavedArm { mode: a.mode, no_entry: a.no_entry, user: a.user }).or_else(|| {
                self.exit.map(|e| SavedArm {
                    mode: if matches!(e.how, ArmHow::StayKey | ArmHow::NoEntry) { ArmMode::Stay } else { ArmMode::Away },
                    no_entry: matches!(e.how, ArmHow::NoEntry | ArmHow::MaxKey),
                    user: e.user,
                })
            }),
            memory: self.memory.clone(),
            memory_flag: self.memory_flag,
            events: self.events.clone(),
            last_bypass: self.last_bypass.clone(),
            saved_bypass: self.saved_bypass.clone(),
            clock_offset_ms: self.clock_offset_ms,
            brightness: self.brightness,
            contrast: self.contrast,
            buzzer: self.buzzer,
            voice_level: self.vista_voice_level,
            voice_on: self.vista_voice_on,
            clean_exit,
            vista_macros: self.vista_macros.clone(),
            vista_outputs: self.vista_outputs.to_vec(),
            vista_schedules: self.vista_schedules.clone(),
            vista_night_stay: self.vista_night,
            vista_alarm_memory: self.vista_alarm_mem_zone,
            vista_armed_bypass: if self.model == Model::Vista20p && (self.armed.is_some() || self.exit.is_some()) {
                self.zones.iter().enumerate()
                    .filter(|(_, zone)| zone.bypassed && !zone.auto_bypass)
                    .map(|(index, _)| (index + 1) as u8)
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    pub fn n(&self) -> usize {
        self.zones.len()
    }

    pub fn cfg(&self, z: usize) -> ZoneCfg {
        self.ee.zone_cfg(self.model, z)
    }

    pub fn label(&self, z: usize) -> String {
        if z == 0 {
            return "Keypad".to_string();
        }
        self.labels.get(z - 1).cloned().unwrap_or_else(|| format!("Zone {}", z))
    }

    pub fn who(&self, user: u8) -> String {
        let master = match self.model {
            Model::Pc1550 => user == 1,
            Model::Pc1832 => user == 40,
            Model::Vista20p => user == 2,
        };
        if user == 0 {
            "quick arm".to_string()
        } else if master {
            format!("master code ({})", self.owner)
        } else {
            format!("user {:02}", user)
        }
    }

    // ----- sounds and records -----

    pub fn audio(&mut self, c: AudioCmd) {
        self.out.push(Out::Audio(c));
    }
    pub fn key_beep(&mut self) {
        self.audio(AudioCmd::KeyBeep);
    }
    /// Quick confirmation beeps, about 80 ms on and 80 ms off like the real
    /// keypads ("beep beep beep" when a code or command is accepted).
    pub fn beeps(&mut self, n: u8) {
        // A real PowerSeries keypad: about 67 ms on and 50 ms off.
        let (on_ms, off_ms) = if self.model == Model::Pc1832 { (67, 50) } else { (80, 80) };
        self.audio(AudioCmd::Beeps { count: n, on_ms, off_ms });
    }
    /// A feature turning off. The PC1832 manual calls it "a steady 2-second
    /// tone"; the PC1550 gives "one long beep".
    pub fn long_beep(&mut self) {
        let ms = match self.model {
            Model::Pc1550 | Model::Vista20p => 1000,
            Model::Pc1832 => 2000,
        };
        self.audio(AudioCmd::Beeps { count: 1, on_ms: ms, off_ms: 0 });
    }
    pub fn error_tone(&mut self) {
        if self.model == Model::Vista20p {
            // The user guide's "one short beep" (as when arming with a zone
            // open): the 6160's low 1019 Hz single beep.
            self.audio(AudioCmd::Tone { hz: 1019, on_ms: 340, off_ms: 60, delay_ms: 0 });
            return;
        }
        let ms = match self.model {
            Model::Pc1550 => 1500,
            Model::Pc1832 => 2000,
            // The Vista has no long error tone. A refused command gets the
            // user guide's "one short beep" (as for arming with a zone open).
            Model::Vista20p => 150,
        };
        self.audio(AudioCmd::Beeps { count: 1, on_ms: ms, off_ms: 0 });
    }
    pub fn squawk(&mut self, n: u8) {
        if !self.quiet_intrusion {
            self.audio(AudioCmd::Squawk(n));
        }
    }

    pub fn log(&mut self, kind: EvKind, text: impl Into<String>) {
        self.log_cid(kind, text, 0, '\0', 0, false);
    }

    pub fn log_cid(&mut self, kind: EvKind, text: impl Into<String>, cid: u16, qual: char, zu: u16, is_user: bool) {
        let text = text.into();
        util::log(&format!("[{}] {}", self.model.panel_name(), text));
        self.events.push(EventRow { ts: util::now_ms(), kind, text, cid, qual, zu, is_user });
        if self.events.len() > MAX_EVENTS {
            let extra = self.events.len() - MAX_EVENTS;
            self.events.drain(0..extra);
        }
        self.events_seq += 1;
        self.dirty = true;
    }

    pub fn comms_enabled(&self) -> bool {
        match self.model {
            Model::Pc1550 => !self.ee.toggle(self.model, "12", 1),
            Model::Pc1832 => self.ee.toggle(self.model, "380", 1),
            Model::Vista20p => !self.ee.raw(self.model, "41").is_empty(),
        }
    }

    pub fn report(&mut self, kind: ReportKind, cid: u16, zu: u16, text: String, delay_s: u32) -> u64 {
        self.next_report += 1;
        let qualifier = if matches!(kind, ReportKind::Restore | ReportKind::Closing) { 'R' } else { 'E' };
        let is_user = matches!(kind, ReportKind::Opening | ReportKind::Closing | ReportKind::Cancel | ReportKind::Alarm(AlarmKind::Duress));
        // Backfill Contact ID metadata on the immediately preceding event log entry if unset
        // so the VISTA-20P #60 event log always displays authentic CID codes.
        if cid > 0 {
            if let Some(last) = self.events.last_mut() {
                if last.cid == 0 {
                    last.cid = cid;
                    last.qual = qualifier;
                    last.zu = zu;
                    last.is_user = is_user;
                }
            }
        }
        let zone_label = if zu > 0 && matches!(kind, ReportKind::Alarm(_) | ReportKind::EntryStarted) {
            self.label(zu as usize)
        } else {
            String::new()
        };
        let report = Report {
            id: self.next_report,
            kind,
            cid,
            qualifier,
            zone_or_user: zu,
            zone_label,
            text,
            delay_s,
            ts: util::now_ms(),
        };
        let physical = matches!(kind, ReportKind::PhysicalEntry | ReportKind::PhysicalAlarm) || cid == 356;
        self.out.push(if !physical && self.comms_enabled() { Out::Report(report) } else { Out::PhoneReport(report) });
        self.next_report
    }

    pub fn temp(&mut self, l1: &str, l2: &str, ms: u64) {
        self.temp_at(l1, l2, ms, Instant::now());
    }

    /// Displays a temporary keypad LCD message anchored to `now` (deterministic in tests).
    pub fn temp_at(&mut self, l1: &str, l2: &str, ms: u64, now: Instant) {
        self.temp_msg = Some((l1.to_string(), l2.to_string(), now + Duration::from_millis(ms)));
        self.dirty = true;
    }

    /// Required access code digit length (6 digits on PC1832 when `[701]` Opt 5 is ON, else 4).
    pub fn code_len(&self) -> usize {
        if self.model == Model::Pc1832 && self.ee.toggle(Model::Pc1832, "701", 5) {
            6
        } else {
            4
        }
    }

    /// Matches an entered code against stored slots. On PC1832 with `[701]` Opt 5
    /// (6-digit access codes), real panels append `"00"` to existing 4-digit codes
    /// so factory/legacy 4-digit codes like `1234` / `5555` continue working as `123400` / `555500`.
    pub fn match_code(&self, code: &str) -> Option<String> {
        if let Some(s) = self.ee.find_code(code) {
            return Some(s);
        }
        if self.code_len() == 6 && code.len() == 6 && code.ends_with("00") {
            return self.ee.find_code(&code[..4]);
        }
        None
    }

    pub(crate) fn verify_installer_master(&mut self, model: Model, code: &str, now: Instant) -> Result<(), &'static str> {
        if self.model != model {
            return Err("The panel changed. Open the prompt again.");
        }
        if self.protection_active(now) {
            return Err("Disarm or clear the active alarm before opening Installer.");
        }
        if self.lockout_until.is_some_and(|until| now < until) {
            return Err("The keypad is locked. Try again after the lockout ends.");
        }
        if code.len() != self.code_len() || !code.bytes().all(|b| b.is_ascii_digit()) {
            return Err(if self.code_len() == 6 { "Enter the six-digit master code." } else { "Enter the four-digit master code." });
        }
        let slot = super::master_slot(model);
        let matches = self.ee.code_matches(slot, code)
            || (code.len() == 6 && code.ends_with("00") && self.ee.code_matches(slot, &code[..4]));
        if matches {
            self.bad_codes = 0;
            Ok(())
        } else {
            self.bad_code(now);
            Err("Incorrect master code.")
        }
    }

    /// PC1832 `[016]` Option 3: keypad blanks after 30 s idle when no delay, alarm, or menu is active
    /// (wire status `0x40` / `0x17` with Trouble flashing).
    pub fn is_blanked_1832(&self, now: Instant) -> bool {
        if self.model != Model::Pc1832 || !self.ee.toggle(Model::Pc1832, "016", 3) {
            return false;
        }
        !self.pc1832_blank_wake
            && now.saturating_duration_since(self.last_key_at).as_secs() >= 30
            && matches!(self.kp, KpMode::Normal)
            && self.buf.is_empty()
            && self.exit.is_none()
            && self.entry.is_none()
            && self.alarms.is_empty()
            && !self.all_on(now)
            && self.auto_pre.is_none()
            && !self.walk_test
            && self.cmd_out_active.map_or(true, |(_, t)| now >= t)
            && self.temp_msg.as_ref().map_or(true, |m| now >= m.2)
    }

    // ----- state queries -----

    pub fn is_programming(&self) -> bool {
        matches!(self.kp, KpMode::Program(_)) || matches!(self.vista_mode, VistaKp::Program { .. } | VistaKp::ZoneList(_))
    }

    pub fn is_home_zone(&self, z: usize) -> bool {
        self.home_zone.get(z.wrapping_sub(1)).copied().unwrap_or(false)
    }

    pub fn violated(&self, z: usize) -> bool {
        self.zones.get(z.wrapping_sub(1)).map_or(false, |r| r.open || r.tamper || r.fault)
    }

    pub fn ready(&self) -> bool {
        for z in 1..=self.n() {
            let c = self.cfg(z);
            if c.kind == ZoneKind::Null || c.kind == ZoneKind::NonAlarm || c.kind.is_24h() || self.zones[z - 1].bypassed {
                continue;
            }
            if c.force_arm && self.zones[z - 1].open && !self.zones[z - 1].fault {
                continue;
            }
            if self.violated(z) {
                return false;
            }
        }
        true
    }

    pub fn open_zones(&self) -> Vec<u8> {
        (1..=self.n())
            .filter(|&z| self.violated(z) && self.cfg(z).kind != ZoneKind::Null && !self.zones[z - 1].bypassed)
            .map(|z| z as u8)
            .collect()
    }

    pub fn bypass_any(&self) -> bool {
        self.zones.iter().any(|z| z.bypassed)
    }

    /// True only when at least one zone was explicitly bypassed by the user
    /// (excludes interior zones automatically made inactive by Stay mode).
    pub fn manual_bypass_any(&self) -> bool {
        self.zones.iter().any(|z| z.bypassed && !z.auto_bypass)
    }

    pub fn live_alarms(&self, now: Instant) -> impl Iterator<Item = &AlarmRt> {
        self.alarms.iter().filter(move |a| !a.silenced && now < a.bell_until)
    }

    pub fn alarm_sounding(&self, now: Instant) -> bool {
        self.live_alarms(now).any(|a| a.audible || a.buzzer)
    }

    // ----- programmed times and options -----

    pub fn entry_secs(&self, kind: ZoneKind) -> u64 {
        let m = self.model;
        let v = match m {
            Model::Pc1550 => {
                if kind == ZoneKind::Delay2 {
                    self.ee.entry_or(m, "18", 0, 45)
                } else {
                    self.ee.entry_or(m, "17", 0, 30)
                }
            }
            Model::Pc1832 => {
                if kind == ZoneKind::Delay2 {
                    self.ee.entry_or(m, "005.01", 1, 45)
                } else {
                    self.ee.entry_or(m, "005.01", 0, 30)
                }
            }
            Model::Vista20p => {
                let raw = if kind == ZoneKind::Delay2 {
                    self.ee.entry_or(m, "36", 0, 30)
                } else {
                    self.ee.entry_or(m, "35", 0, 30)
                };
                match raw {
                    97 => 120,
                    98 => 180,
                    99 => 240,
                    other => other,
                }
            }
        };
        v.max(1) as u64
    }

    pub fn exit_secs(&self) -> u64 {
        let m = self.model;
        let v = match m {
            Model::Pc1550 => self.ee.entry_or(m, "17", 1, 120),
            Model::Pc1832 => self.ee.entry_or(m, "005.01", 2, 120),
            Model::Vista20p => match self.ee.entry_or(m, "34", 0, 60) {
                97 => 120,
                other => other,
            },
        };
        v.max(1) as u64
    }

    pub fn bell_minutes(&self) -> u64 {
        let m = self.model;
        let v = match m {
            Model::Pc1550 => self.ee.entry_or(m, "17", 2, 4),
            Model::Pc1832 => self.ee.entry_or(m, "005.09", 0, 4),
            Model::Vista20p => match self.ee.entry_or(m, "33", 0, 1) {
                0 => 60,
                n => n * 4,
            },
        };
        v.max(1) as u64
    }

    pub fn swinger_limit(&self) -> u8 {
        match self.model {
            Model::Pc1550 => self.ee.entry_or(self.model, "15", 0, 3).min(99) as u8,
            Model::Pc1832 => self.ee.entry_or(self.model, "377", 0, 3).min(99) as u8,
            // *93: report pairs per zone in an armed period, 1 from the factory.
            Model::Vista20p => self.ee.entry_or(self.model, "93", 0, 1).min(99) as u8,
        }
    }

    pub fn tx_delay(&self) -> u32 {
        match self.model {
            Model::Pc1550 => self.ee.entry_or(self.model, "15", 1, 0),
            Model::Pc1832 => self.ee.entry_or(self.model, "377", 3, 30),
            // *50 burglary dialer delay: 0 none, 1 15 s, 2 30 s (factory), 3 45 s.
            Model::Vista20p => match self.ee.entry_or(self.model, "50", 0, 2) {
                0 => 0,
                1 => 15,
                3 => 45,
                _ => 30,
            },
        }
    }

    pub fn ac_delay_mins(&self) -> u64 {
        match self.model {
            Model::Pc1550 => self.ee.entry_or(self.model, "17", 3, 30) as u64,
            Model::Pc1832 => self.ee.entry_or(self.model, "377", 4, 30) as u64,
            Model::Vista20p => 15,
        }
    }

    pub fn lockout_params(&self) -> (u32, u32) {
        let m = self.model;
        match m {
            Model::Pc1550 => (self.ee.entry_or(m, "36", 0, 0), self.ee.entry_or(m, "36", 1, 0)),
            Model::Pc1832 => (self.ee.entry_or(m, "012", 0, 0), self.ee.entry_or(m, "012", 1, 0)),
            Model::Vista20p => (0, 0),
        }
    }

    pub fn squawk_on(&self) -> bool {
        match self.model {
            Model::Pc1550 => self.ee.toggle(self.model, "13", 3),
            Model::Pc1832 => self.ee.toggle(self.model, "014", 1),
            Model::Vista20p => self.ee.entry_or(self.model, "38", 0, 0) != 0,
        }
    }

    pub fn quick_arm_enabled(&self) -> bool {
        match self.model {
            Model::Pc1550 => self.quick_arm,
            Model::Pc1832 => self.ee.toggle(self.model, "015", 4),
            Model::Vista20p => self.ee.entry_or(self.model, "21", 0, 0) != 0,
        }
    }

    pub fn quick_exit_enabled(&self) -> bool {
        match self.model {
            Model::Pc1550 => self.ee.toggle(self.model, "32", 4),
            Model::Pc1832 => self.ee.toggle(self.model, "015", 3),
            Model::Vista20p => false,
        }
    }

    // ----- arming -----

    pub fn is_on(&self) -> bool {
        self.armed.is_some()
            || self.exit.is_some()
            || matches!(
                self.physical_state,
                Some(AlarmState::Arming | AlarmState::Pending | AlarmState::Triggered | AlarmState::Disarming)
            )
    }

    pub fn protection_active(&self, now: Instant) -> bool {
        self.is_on() || self.ha_external_siren.is_some() || self.live_alarms(now).next().is_some()
    }

    pub fn set_following_panel(&mut self, following: bool, now: Instant) {
        self.set_panel_link(if following { PanelLink::FollowOnly } else { PanelLink::Independent }, now);
    }

    pub fn set_panel_link(&mut self, link: PanelLink, now: Instant) {
        if self.panel_link != link {
            if link == PanelLink::FollowOnly && self.is_programming() {
                self.exit_programming();
            }
            self.panel_link = link;
            self.following_panel = link == PanelLink::FollowOnly;
            self.physical_state = None;
            self.physical_unavailable_since = (link != PanelLink::Independent).then_some(now);
            self.ha_outbound_until = None;
            self.ha_pending_stay = None;
            self.ha_expect = None;
            self.ha_bypass_outbound_until = None;
            self.ha_physical_fire = false;
            self.ha_physical_alarm_zones.clear();
            self.ha_synced_bypasses.fill(false);
            self.ha_arming_started = None;
            self.ha_arming_expected = None;
            self.ha_arming_next_stay = false;
            self.ha_pending_started = None;
            self.ha_pending_expected = None;
            if link == PanelLink::FollowOnly {
                self.auto_pre = None;
                self.buf.clear();
                self.held = None;
                self.kp = KpMode::Normal;
                self.vista_mode = VistaKp::Normal;
                self.vista_code_disarm = None;
                self.temp_msg = None;
            }
            self.dirty = true;
        }
    }

    pub fn sync_physical_panel(&mut self, state: Option<AlarmState>, live: bool, now: Instant) {
        self.sync_physical_panel_meta(state, None, None, None, live, now);
    }

    pub fn sync_physical_panel_meta(
        &mut self,
        state: Option<AlarmState>,
        next_state: Option<AlarmState>,
        delay_secs: Option<u64>,
        elapsed_secs: Option<u64>,
        live: bool,
        now: Instant,
    ) {
        use AlarmState::*;
        if self.panel_link == PanelLink::Independent {
            return;
        }
        let Some(state) = state else {
            if self.physical_unavailable_since.is_none() {
                self.physical_unavailable_since = Some(now);
                self.dirty = true;
            }
            return;
        };
        self.dirty |= self.physical_unavailable_since.take().is_some();
        // Two-way echo / race guard: while an outbound RoomGuard -> HA command is
        // in flight (up to 3.5 s), ignore the stale opposite HA state until HA moves
        // into the expected target (preventing accidental self-disarm or echo loops).
        if self.panel_link == PanelLink::TwoWay {
            if let (Some(until), Some(expect)) = (self.ha_outbound_until, self.ha_expect) {
                if now < until {
                    if !expect.matches(state) {
                        return;
                    }
                    self.ha_outbound_until = None;
                    self.ha_expect = None;
                } else {
                    self.ha_outbound_until = None;
                    self.ha_expect = None;
                }
            }
        }
        let previous = self.physical_state;
        // Reconcile against ACTUAL local panel state (not just `previous == Some(state)`)
        // so RoomGuard never stays Armed when HA is Disarmed (or vice versa).
        let already_synced = previous == Some(state)
            && match state {
                Disarmed => self.armed.is_none() && self.exit.is_none() && self.entry.is_none()
                    && self.alarms.iter().all(|a| a.survives_remote_disarm()),
                Stay => self.armed.is_some_and(|a| a.mode == ArmMode::Stay && !a.no_entry) && !self.vista_night && self.exit.is_none(),
                StayInstant => self.armed.is_some_and(|a| a.mode == ArmMode::Stay && a.no_entry) && !self.vista_night && self.exit.is_none(),
                Night => {
                    self.armed.is_some_and(|a| a.mode == ArmMode::Stay)
                        && (self.model != Model::Vista20p || self.vista_night)
                        && self.exit.is_none()
                }
                Away | Vacation | CustomBypass => {
                    self.armed.is_some_and(|a| a.mode == ArmMode::Away && !a.no_entry) && self.exit.is_none()
                }
                AwayMax => {
                    self.armed.is_some_and(|a| a.mode == ArmMode::Away && a.no_entry) && self.exit.is_none()
                }
                Arming => self.exit.is_some() || self.armed.is_none(),
                Pending => self.armed.is_some(),
                Triggered => true,
                Disarming => true,
            };
        if already_synced {
            // Even while staying in `Arming`, update `next_state` or explicit HA `delay` if changed.
            if state == Arming {
                if let Some(ns) = next_state {
                    self.ha_arming_next_stay = matches!(ns, Stay | StayInstant | Night);
                }
                if let Some(d) = delay_secs.filter(|&d| d > 0) {
                    let dur = Duration::from_secs(d);
                    if self.ha_arming_expected != Some(dur) {
                        self.ha_arming_expected = Some(dur);
                        if let Some(ex) = self.exit.as_mut() {
                            ex.dur = dur;
                        }
                        self.dirty = true;
                    }
                }
            } else if state == Pending {
                if let Some(d) = delay_secs.filter(|&d| d > 0) {
                    let dur = Duration::from_secs(d);
                    if self.ha_pending_expected != Some(dur) {
                        self.ha_pending_expected = Some(dur);
                        if let Some(e) = self.entry.as_mut() {
                            e.dur = dur;
                        }
                        self.dirty = true;
                    }
                }
            }
            return;
        }
        self.dirty = true;
        let was_on = self.is_on();

        // In Two-Way active-zone mode (e.g. Home Assistant Test Lab or standalone Zigbee/Z-Wave
        // sensors), block incoming HA arming when a non-bypassed, non-force-arm zone is open
        // and immediately disarm HA back so doors/windows cannot be armed while open!
        if live
            && self.panel_link == PanelLink::TwoWay
            && !self.ha_zone_mirror_only
            && self.armed.is_none()
            && self.exit.is_none()
            && matches!(state, Arming | Stay | StayInstant | Night | Away | AwayMax | Vacation | CustomBypass)
            && !self.ready()
        {
            let blocking_zone = (1..=self.n()).find(|&z| {
                let c = self.cfg(z);
                if c.kind == ZoneKind::Null || c.kind == ZoneKind::NonAlarm || c.kind.is_24h() || self.zones[z - 1].bypassed {
                    return false;
                }
                if c.force_arm && self.zones[z - 1].open && !self.zones[z - 1].fault {
                    return false;
                }
                self.violated(z)
            });
            self.physical_state = Some(Disarmed);
            self.ha_arming_started = None;
            self.ha_arming_expected = None;
            self.error_tone();
            if let Some(z) = blocking_zone {
                let lbl = self.label(z);
                self.log(EvKind::Info, format!("Home Assistant arm blocked: Zone {:02} ({}) is open", z, lbl));
                match self.model {
                    Model::Vista20p => {
                        let up = lbl.to_ascii_uppercase();
                        let l1 = format!("FAULT {:02}", z);
                        self.temp_at(&l1, &up, 4000, now);
                        self.vista_speak_if_on(vec!["not_ready_to_arm".into()]);
                    }
                    Model::Pc1832 => {
                        self.temp_at("Secure System", "Before Arming <>", 2500, now);
                    }
                    Model::Pc1550 => {}
                }
            } else {
                self.log(EvKind::Info, "Home Assistant arm blocked because a zone is open");
            }
            self.ha_outbound_until = Some(now + Duration::from_millis(3500));
            self.ha_expect = Some(HaExpect::Disarmed);
            self.out.push(Out::HaPanelCmd(HaPanelCmd::Disarm { code: None }));
            if was_on {
                self.out.push(Out::Armed(false));
            }
            return;
        }

        // Measure exact linked-panel exit and entry delay durations on clean live transitions
        // so future countdowns stay in exact second-by-second lockstep without skipping!
        if live && previous == Some(Arming) && matches!(state, Stay | StayInstant | Night | Away | AwayMax | Vacation | CustomBypass) {
            if let Some((started, _)) = self.ha_arming_started.take() {
                let measured = now.saturating_duration_since(started).as_secs_f32().round() as u64;
                if (2..=300).contains(&measured) {
                    let is_stay = matches!(state, Stay | StayInstant | Night);
                    let slot = if is_stay {
                        &mut self.ha_learned_exit_stay
                    } else {
                        &mut self.ha_learned_exit_away
                    };
                    if *slot != Some(measured) {
                        *slot = Some(measured);
                        self.ha_timers_dirty = true;
                        self.log(
                            EvKind::Info,
                            format!(
                                "Synced linked panel {} exit delay: {} s",
                                if is_stay { "Stay" } else { "Away" },
                                measured
                            ),
                        );
                    }
                }
            }
            self.ha_arming_expected = None;
        } else if !matches!(state, Arming) {
            self.ha_arming_started = None;
            self.ha_arming_expected = None;
        }

        if live && previous == Some(Pending) && state == Triggered {
            if let Some(started) = self.ha_pending_started.take() {
                let measured = now.saturating_duration_since(started).as_secs_f32().round() as u64;
                if (2..=300).contains(&measured) && self.ha_learned_entry != Some(measured) {
                    self.ha_learned_entry = Some(measured);
                    self.ha_timers_dirty = true;
                    self.log(EvKind::Info, format!("Synced linked panel entry delay: {} s", measured));
                }
            }
            self.ha_pending_expected = None;
        } else if !matches!(state, Pending) {
            self.ha_pending_started = None;
            self.ha_pending_expected = None;
        }

        self.physical_state = Some(state);
        match state {
            Disarmed => {
                self.ha_physical_fire = false;
                self.ha_physical_alarm_zones.clear();
                if self.armed.is_some() || self.exit.is_some() || self.entry.is_some()
                    || self.alarms.iter().any(|a| !a.survives_remote_disarm())
                {
                    self.disarm_internal(None, now);
                    if self.model == Model::Vista20p && live {
                        self.vista_speak_if_on(vec!["disarmed".into()]);
                    }
                    return;
                }
                if was_on {
                    self.log(EvKind::Disarm, "Physical panel disarmed");
                }
            }
            Arming => {
                let is_stay = next_state
                    .map(|ns| matches!(ns, Stay | StayInstant | Night))
                    .or_else(|| self.exit.map(|e| matches!(e.how, ArmHow::StayKey | ArmHow::NoEntry)))
                    .unwrap_or(false);
                self.ha_arming_next_stay = is_stay;
                let expected = delay_secs
                    .filter(|&d| d > 0)
                    .or(if is_stay { self.ha_learned_exit_stay } else { self.ha_learned_exit_away });
                if live && previous != Some(Arming) {
                    self.ha_arming_started = Some((now, is_stay));
                } else if !live {
                    // Connected mid-countdown: anchor display clock from HA `last_changed` without learning.
                    let back = Duration::from_secs(elapsed_secs.unwrap_or(0));
                    self.ha_arming_started = now.checked_sub(back).map(|t| (t, is_stay));
                }
                self.ha_arming_expected = expected.map(Duration::from_secs);
                // Re-anchor an active RoomGuard exit countdown right when HA enters `arming`
                // so network round-trip latency and mismatched HA timers never cause early skips!
                if let Some(ex) = self.exit.as_mut() {
                    if let Some(exp) = expected {
                        ex.dur = Duration::from_secs(exp);
                    }
                    if live && previous != Some(Arming) {
                        ex.started = now;
                    }
                }
            }
            Stay | StayInstant | Night => {
                let force_no_entry = state == StayInstant;
                let already_stay = self.armed.is_some_and(|a| a.mode == ArmMode::Stay && (!force_no_entry || a.no_entry))
                    && self.vista_night == (state == Night && self.model == Model::Vista20p);
                self.arm_from_physical(ArmMode::Stay, state == Night, force_no_entry, live, now);
                if self.model == Model::Vista20p && live && !already_stay && self.entry.is_none() && self.alarms.is_empty() {
                    let no_entry = self.armed.map_or(false, |a| a.no_entry);
                    self.vista_speak_armed(ArmMode::Stay, no_entry);
                }
            }
            Away | AwayMax | Vacation | CustomBypass => {
                let force_no_entry = state == AwayMax;
                let already_away = self.armed.is_some_and(|a| a.mode == ArmMode::Away && (!force_no_entry || a.no_entry));
                self.arm_from_physical(ArmMode::Away, false, force_no_entry, live, now);
                if self.model == Model::Vista20p && live && !already_away && self.entry.is_none() && self.alarms.is_empty() {
                    let no_entry = self.armed.map_or(false, |a| a.no_entry);
                    self.vista_speak_armed(ArmMode::Away, no_entry);
                }
            }
            Pending => {
                if self.armed.is_none() {
                    self.arm_from_physical(ArmMode::Away, false, false, false, now);
                }
                let expected = delay_secs.filter(|&d| d > 0).or(self.ha_learned_entry);
                if live && previous != Some(Pending) {
                    self.ha_pending_started = Some(now);
                } else if !live {
                    let back = Duration::from_secs(elapsed_secs.unwrap_or(0));
                    self.ha_pending_started = now.checked_sub(back);
                }
                self.ha_pending_expected = expected.map(Duration::from_secs);
                if let Some(e) = self.entry.as_mut() {
                    if let Some(exp) = expected {
                        e.dur = Duration::from_secs(exp);
                    }
                    if live && previous != Some(Pending) {
                        e.started = now;
                    }
                }
                if live && self.entry.is_none() {
                    self.log(EvKind::Alarm, "Physical panel reported entry delay");
                    self.report(ReportKind::PhysicalEntry, 0, 0, "Physical panel reported entry delay".into(), 0);
                }
            }
            Triggered => {
                // If RoomGuard was counting down entry delay in lockstep with the real panel,
                // immediately fire the local zone alarm for the exact violated zone(s)!
                if let Some(e) = self.entry.take() {
                    let audible = self.cfg(e.zone as usize).audible;
                    self.trigger(AlarmKind::Burglary, e.zone, audible, false, now);
                    for f in e.followers {
                        let a = self.cfg(f as usize).audible;
                        self.trigger(AlarmKind::Burglary, f, a, false, now);
                    }
                } else if live && self.alarms.is_empty() {
                    let msg = if self.ha_physical_fire {
                        "Physical panel reported a fire alarm".to_string()
                    } else if let Some(&z) = self.ha_physical_alarm_zones.first() {
                        format!("Physical panel alarm: Zone {:02} ({})", z, self.label(z as usize))
                    } else {
                        "Physical panel reported an alarm".to_string()
                    };
                    self.log(EvKind::Alarm, msg.clone());
                    self.report(ReportKind::PhysicalAlarm, 0, self.ha_physical_alarm_zones.first().copied().unwrap_or(0) as u16, msg, 0);
                }
            }
            Disarming => {}
        }
        if was_on != self.is_on() {
            self.out.push(Out::Armed(self.is_on()));
        }
    }

    /// Mirrors real-panel bypassed zones, alarmed zones (`AL:<n>`), and fire status (`fa_1`/`fire_1`)
    /// reported by ESPHome DSC Keybus / Vista ECP or the Home Assistant Test Lab.
    pub fn sync_ha_bypasses(
        &mut self,
        remote_bypasses: &[u8],
        remote_alarms: &[u8],
        fire_active: bool,
        has_bypass_source: bool,
        now: Instant,
    ) {
        if self.panel_link == PanelLink::Independent {
            return;
        }
        let n = self.n();
        if self.ha_synced_bypasses.len() != n {
            self.ha_synced_bypasses.resize(n, false);
        }
        if self.ha_physical_fire != fire_active {
            self.ha_physical_fire = fire_active;
            self.dirty = true;
        }
        let clean_alarms: Vec<u8> = remote_alarms.iter().copied().filter(|&z| z >= 1 && usize::from(z) <= n).collect();
        if self.ha_physical_alarm_zones != clean_alarms {
            for &z in &clean_alarms {
                let zi = usize::from(z) - 1;
                if !self.zones[zi].alarm {
                    self.zones[zi].alarm = true;
                }
                if !self.memory[0].contains(&z) {
                    self.memory[0].push(z);
                }
                if self.model == Model::Vista20p && self.vista_alarm_mem_zone.is_none() {
                    let kind = if fire_active || self.cfg(usize::from(z)).kind.is_fire() {
                        AlarmKind::Fire
                    } else {
                        AlarmKind::Burglary
                    };
                    self.vista_alarm_mem_zone = Some((z, kind));
                }
            }
            self.ha_physical_alarm_zones = clean_alarms;
            self.dirty = true;
        }
        if !has_bypass_source {
            return;
        }
        // Respect short echo guard while an outbound bypass command from RoomGuard is in flight.
        if let Some(until) = self.ha_bypass_outbound_until {
            if now < until {
                let local_manual: Vec<u8> = (1..=n)
                    .filter(|&z| self.zones[z - 1].bypassed && !self.zones[z - 1].auto_bypass)
                    .map(|z| z as u8)
                    .collect();
                let mut remote_sorted: Vec<u8> = remote_bypasses.iter().copied().filter(|&z| z >= 1 && usize::from(z) <= n).collect();
                remote_sorted.sort();
                remote_sorted.dedup();
                if local_manual == remote_sorted {
                    self.ha_bypass_outbound_until = None;
                    for z in 1..=n {
                        self.ha_synced_bypasses[z - 1] = remote_sorted.contains(&(z as u8));
                    }
                }
                return;
            }
            self.ha_bypass_outbound_until = None;
        }
        for z in 1..=n {
            let want = remote_bypasses.contains(&(z as u8));
            if want {
                if !self.zones[z - 1].bypassed {
                    self.zones[z - 1].bypassed = true;
                    self.zones[z - 1].auto_bypass = false;
                    self.log(EvKind::Info, format!("Zone {:02} ({}) bypassed on physical panel", z, self.label(z)));
                    self.dirty = true;
                }
                self.ha_synced_bypasses[z - 1] = true;
            } else if self.ha_synced_bypasses[z - 1] {
                self.ha_synced_bypasses[z - 1] = false;
                if self.zones[z - 1].bypassed && !self.zones[z - 1].auto_bypass {
                    self.zones[z - 1].bypassed = false;
                    self.log(EvKind::Info, format!("Zone {:02} ({}) unbypassed on physical panel", z, self.label(z)));
                    self.dirty = true;
                }
            }
        }
    }

    pub(crate) fn emit_ha_bypass(&mut self, cmd: HaBypassCmd, now: Instant) {
        if self.panel_link == PanelLink::TwoWay {
            self.ha_bypass_outbound_until = Some(now + Duration::from_secs(3));
            for z in 1..=self.n() {
                if self.zones[z - 1].bypassed && !self.zones[z - 1].auto_bypass {
                    if let Some(slot) = self.ha_synced_bypasses.get_mut(z - 1) {
                        *slot = true;
                    }
                }
            }
            self.out.push(Out::HaBypassCmd(cmd));
        }
    }

    fn arm_from_physical(&mut self, mode: ArmMode, night: bool, force_no_entry: bool, live: bool, now: Instant) {
        let night = night && self.model == Model::Vista20p;
        // Preserve local no_entry (Instant / Maximum) when Two-Way HA confirms Stay/Away,
        // or honor explicit Instant / Maximum reported by ESPHome Vista/DSC.
        let keep_no_entry = force_no_entry
            || (self.panel_link == PanelLink::TwoWay
                && (self.armed.is_some_and(|a| a.mode == mode && a.no_entry)
                    || self.exit.is_some_and(|e| matches!(e.how, ArmHow::NoEntry | ArmHow::MaxKey))));
        if self.armed.is_some_and(|a| a.mode == mode && a.no_entry == keep_no_entry) && self.vista_night == night && self.exit.is_none() {
            return;
        }
        self.cross_zone_pending = None;
        if self.armed.is_none() && self.alarms.is_empty() {
            self.shift_memory();
            self.mem_flash_until = None;
            self.memory_flag = false;
            self.recent_close_logged = false;
            self.vista_alarm_mem_zone = None;
            for zone in &mut self.zones {
                zone.alarm = false;
                zone.trips = 0;
            }
        }
        let night_zones = if night { self.vista_zone_list(5) } else { 0 };
        for z in 1..=self.n() {
            let auto_bypass = mode == ArmMode::Stay
                && self.cfg(z).kind.is_stay_away()
                && night_zones & (1u64 << (z - 1)) == 0;
            let zone = &mut self.zones[z - 1];
            if !zone.bypassed || zone.auto_bypass {
                zone.bypassed = auto_bypass;
                zone.auto_bypass = auto_bypass;
            }
        }
        let prev_user = self.exit.map_or(0, |e| e.user);
        let had_exit = self.exit.is_some();
        self.exit = None;
        self.vista_night = night;
        self.armed = Some(ArmedRt {
            mode,
            no_entry: keep_no_entry,
            user: prev_user,
            since: now,
            quick_exit: None,
            shunt_until: None,
            reactivate_at: None,
        });
        if live && had_exit && self.model == Model::Vista20p && self.squawk_on() {
            self.squawk(1);
        }
        let state = self.physical_state.map_or("Armed", AlarmState::label);
        self.log(EvKind::Arm, format!("Synced with Home Assistant panel: {state}"));
        self.out.push(Out::Save);
        // If a door or zone was left open at the end of a live arming countdown,
        // handle exit-fault / entry delay / alarm just like finish_exit().
        if live {
            for z in 1..=self.n() {
                let zr = self.zones[z - 1];
                if !self.violated(z) || zr.bypassed || (zr.fault && !zr.open && !zr.tamper) {
                    continue;
                }
                if self.ha_zone_mirror_only && self.is_home_zone(z) {
                    continue;
                }
                let c = self.cfg(z);
                if c.kind.is_24h() || c.kind == ZoneKind::Null || c.kind == ZoneKind::NonAlarm {
                    continue;
                }
                if c.force_arm && !c.kind.is_delay() && !zr.tamper && !zr.fault {
                    continue;
                }
                if !zr.tamper && (c.kind.is_delay() || (self.model == Model::Vista20p && c.kind.is_stay_away())) && self.entry.is_none() {
                    self.start_entry(z as u8, now, true);
                } else {
                    self.zone_tripped(z, now);
                }
            }
        }
    }

    pub fn exit_deadline(&self) -> Option<Instant> {
        self.exit.map(|exit| exit.started + exit.dur)
    }

    pub(crate) fn display_exit_deadline(&self) -> Option<Instant> {
        self.exit_deadline().or_else(|| {
            self.ha_arming_started.zip(self.ha_arming_expected).map(|((start, _), dur)| start + dur)
        })
    }

    pub fn exit_waits_for_physical_panel(&self) -> bool {
        self.panel_link == PanelLink::TwoWay
            && self.physical_unavailable_since.is_none()
            && (self.physical_state == Some(AlarmState::Arming)
                || matches!(self.ha_expect, Some(HaExpect::ArmingOrArmed | HaExpect::Night | HaExpect::Away)))
    }

    pub fn physical_phase(&self) -> Option<(StatusKind, &'static str)> {
        use AlarmState::*;
        match self.physical_state? {
            Arming if self.exit.is_none() && self.armed.is_none() => Some((StatusKind::Exit, "Physical panel arming")),
            Pending if self.entry.is_none() => Some((StatusKind::Entry, "Physical panel entry delay")),
            Triggered => Some((StatusKind::Alarm, "Physical panel alarm")),
            Disarming => Some((StatusKind::Armed, "Physical panel disarming")),
            _ => None,
        }
    }

    pub fn physical_lcd(&self) -> Option<(String, String)> {
        use AlarmState::*;
        let two_way = self.panel_link == PanelLink::TwoWay;
        match self.physical_state? {
            Arming if self.exit.is_none() && self.armed.is_none() => Some(("EXIT DELAY".into(), "PHYSICAL PANEL".into())),
            Pending if self.entry.is_none() => Some(("ENTRY DELAY".into(), if two_way { "ENTER YOUR CODE".into() } else { "DISARM AT PANEL".into() })),
            Triggered => {
                if let Some(&z) = self.ha_physical_alarm_zones.first() {
                    let lbl = self.label(z as usize);
                    let top = if self.ha_physical_fire || self.cfg(z as usize).kind.is_fire() {
                        if self.model == Model::Vista20p { format!("FIRE {:02}", z) } else { "Fire Zone".into() }
                    } else if self.model == Model::Vista20p {
                        format!("ALARM {:02}", z)
                    } else {
                        "In Alarm".into()
                    };
                    let bot = if self.model == Model::Vista20p { lbl.to_ascii_uppercase() } else { lbl };
                    return Some((top, bot));
                }
                if self.ha_physical_fire {
                    return Some(("FIRE ALARM".into(), if two_way { "ENTER CODE OFF".into() } else { "CHECK REAL PANEL".into() }));
                }
                Some(("PANEL ALARM".into(), if two_way { "ENTER CODE OFF".into() } else { "CHECK REAL PANEL".into() }))
            }
            Disarming => Some(("DISARMING".into(), "PHYSICAL PANEL".into())),
            _ => None,
        }
    }

    pub fn arm(&mut self, how: ArmHow, user: u8, now: Instant) -> bool {
        if self.following_panel || self.armed.is_some() || self.exit.is_some() {
            return false;
        }
        if self.ha_external_siren.is_some() || self.live_alarms(now).any(|alarm| alarm.kind != AlarmKind::Duress) {
            self.error_tone();
            return false;
        }
        if !self.ready() {
            self.error_tone();
            if self.model == Model::Pc1832 {
                self.temp_at("Secure System", "Before Arming <>", 2500, now);
            }
            self.log(EvKind::Info, "Arming failed because a zone is open");
            return false;
        }
        let audible_stay = self.model == Model::Pc1832 && self.ee.toggle(self.model, "022", 8);
        let silent = match self.model {
            Model::Pc1832 => !audible_stay && matches!(how, ArmHow::StayKey | ArmHow::NoEntry),
            // The Vista's exit warning is for AWAY and MAXIMUM only. "Arming in
            // the Stay mode still provides an exit delay period, but there is
            // no audible warning."
            Model::Vista20p => matches!(how, ArmHow::StayKey | ArmHow::NoEntry),
            Model::Pc1550 => false,
        };
        let mut secs = self.exit_secs();
        // PC1832 manual: "If the Exit Delay is silent (Section 14, Option 6 or
        // Stay Function Key Arming), the exit delay must be twice the
        // programmed value. It cannot, however, exceed 255 seconds."
        let silent_exit = self.model == Model::Pc1832 && (silent || !self.ee.toggle(self.model, "014", 6));
        if silent_exit {
            secs = (secs * 2).min(255);
        }
        // In Two-Way panel sync, align the exit countdown to the linked panel's observed
        // exit duration so both keypads count down second-for-second without skipping!
        if self.panel_link == PanelLink::TwoWay && how != ArmHow::Auto {
            let is_stay = matches!(how, ArmHow::StayKey | ArmHow::NoEntry);
            let synced = if is_stay {
                self.ha_learned_exit_stay
            } else {
                self.ha_learned_exit_away
            };
            if let Some(s) = synced {
                secs = s.max(1);
            }
        }
        if how == ArmHow::Auto {
            secs = 0;
        }
        self.vista_pending_status = None;
        self.vista_exit_alarm = false;
        self.recent_close_logged = false;
        self.shift_memory();
        self.mem_flash_until = None;
        self.memory_flag = false;
        self.vista_alarm_mem_zone = None;
        for z in self.zones.iter_mut() {
            z.alarm = false;
            z.trips = 0;
        }
        self.alarms.clear();
        self.entry = None;
        self.cross_zone_pending = None;
        self.kp = KpMode::Normal;
        let already_open_delay = (1..=self.n()).any(|z| self.cfg(z).kind.is_delay() && self.zones[z - 1].open);
        self.exit = Some(ExitRt {
            started: now,
            dur: Duration::from_secs(secs),
            how,
            user,
            delay_seen: already_open_delay,
            delay_closed: false,
            restarted: false,
            silent,
        });
        if self.model == Model::Pc1550 && how != ArmHow::Auto {
            self.beeps(6);
        } else if self.model == Model::Pc1832 && how != ArmHow::Auto {
            if self.ee.toggle(self.model, "381", 4) {
                self.beeps(8);
            } else {
                // Six quick beeps when a code arms it, as recorded on a real
                // PowerSeries keypad (and as the PC1550 manual says too).
                self.beeps(6);
            }
        }
        let user_squawk = self.model == Model::Pc1832
            && user > 0
            && (self.ee.attrs(&format!("{:02}", user)) & (1 << 6)) != 0;
        let pc1550_exit_squawk = self.model == Model::Pc1550 && self.ee.toggle(self.model, "34", 2);
        if self.squawk_on() || user_squawk || pc1550_exit_squawk {
            self.squawk(1);
        }
        let what = match how {
            ArmHow::StayKey => "Stay arming",
            ArmHow::AwayKey => "Away arming",
            ArmHow::MaxKey => "Maximum arming (no entry delay)",
            ArmHow::NoEntry => "Arming with no entry delay",
            ArmHow::Auto => "Auto arming",
            _ => "Arming",
        };
        let closing_cid = match how {
            ArmHow::Auto => 403,
            ArmHow::Quick => 408,
            ArmHow::StayKey | ArmHow::NoEntry => 441,
            _ => 401,
        };
        self.log(EvKind::Arm, format!("{} by {}", what, self.who(user)));
        self.report(ReportKind::Closing, closing_cid, user as u16, format!("Closing by {}", self.who(user)), 0);
        if self.panel_link == PanelLink::TwoWay {
            let mode = match how {
                ArmHow::StayKey | ArmHow::NoEntry => ArmMode::Stay,
                _ => ArmMode::Away,
            };
            let no_entry = matches!(how, ArmHow::NoEntry | ArmHow::MaxKey);
            self.ha_outbound_until = Some(now + Duration::from_millis(3500));
            self.ha_expect = Some(HaExpect::ArmingOrArmed);
            let command = HaPanelCmd::Arm {
                mode,
                night: false,
                no_entry,
                code: self.last_entered_code.take(),
            };
            if self.model == Model::Vista20p && how == ArmHow::StayKey {
                // Allow the second STAY tap to select NIGHT before sending an
                // arm service. Some HA panels will reject a change mid-arming.
                self.ha_pending_stay = Some((now + Duration::from_millis(450), command));
            } else {
                self.out.push(Out::HaPanelCmd(command));
            }
        }
        self.out.push(Out::Armed(true));
        self.out.push(Out::Save);
        self.dirty = true;
        if secs == 0 && !self.exit_waits_for_physical_panel() {
            self.finish_exit(now);
        }
        true
    }

    fn finish_exit(&mut self, now: Instant) {
        let Some(ex) = self.exit.take() else {
            return;
        };
        let no_entry = matches!(ex.how, ArmHow::NoEntry | ArmHow::MaxKey);
        let mode = match ex.how {
            ArmHow::AwayKey | ArmHow::MaxKey => {
                // VISTA-20P Auto-Stay (*84): if armed AWAY or MAXIMUM from keypad
                // and no Entry/Exit door opened during exit delay, auto-convert to
                // STAY (for AWAY) or INSTANT (for MAXIMUM, keeping no_entry = true).
                if self.model == Model::Vista20p
                    && self.ee.entry_or(Model::Vista20p, "84", 0, 1) != 0
                    && !ex.delay_seen
                {
                    ArmMode::Stay
                } else {
                    ArmMode::Away
                }
            }
            ArmHow::Auto => ArmMode::Away,
            ArmHow::StayKey | ArmHow::NoEntry => ArmMode::Stay,
            _ => {
                if ex.delay_seen {
                    ArmMode::Away
                } else {
                    ArmMode::Stay
                }
            }
        };
        if mode == ArmMode::Stay {
            for z in 1..=self.n() {
                if self.cfg(z).kind.is_stay_away() && !self.zones[z - 1].bypassed {
                    self.zones[z - 1].bypassed = true;
                    self.zones[z - 1].auto_bypass = true;
                }
            }
        }
        self.armed = Some(ArmedRt {
            mode,
            no_entry,
            user: ex.user,
            since: now,
            quick_exit: None,
            shunt_until: None,
            reactivate_at: None,
        });
        let auto_stayed = mode == ArmMode::Stay && !matches!(ex.how, ArmHow::StayKey | ArmHow::NoEntry);
        let text = match (mode, no_entry) {
            (ArmMode::Stay, true) if auto_stayed => "Auto-Stay (*84): armed instant (no exit door opened during exit delay)",
            (ArmMode::Stay, true) => "Armed instant, no entry delay",
            (ArmMode::Away, true) => "Armed maximum, no entry delay",
            (ArmMode::Stay, false) if auto_stayed && self.model == Model::Vista20p => {
                "Auto-Stay (*84): armed stay (no exit door opened during exit delay)"
            }
            (ArmMode::Stay, false) if auto_stayed => "Auto-Stay: armed stay (no exit door opened during exit delay)",
            (ArmMode::Stay, false) if self.vista_night => "Armed night-stay (perimeter + night zones active)",
            (ArmMode::Stay, false) => "Armed stay (interior zones inactive)",
            (ArmMode::Away, false) => "Armed away",
        };
        self.log(EvKind::Arm, text);
        self.out.push(Out::Save);
        self.dirty = true;
        let exit_fault = match self.model {
            Model::Pc1550 => self.ee.toggle(self.model, "34", 3),
            Model::Pc1832 => self.ee.toggle(self.model, "013", 6),
            // Always active on the VISTA-20P; field *59 is only its report code.
            Model::Vista20p => true,
        };
        if self.model == Model::Vista20p && self.squawk_on() {
            self.squawk(1);
        }
        for z in 1..=self.n() {
            let zr = self.zones[z - 1];
            if !self.violated(z) || zr.bypassed {
                continue;
            }
            // A lost zone may still have an open reading from before the
            // disconnect. Only a fresh sensor can initiate an exit fault.
            if zr.fault {
                continue;
            }
            // When mirroring zones from a linked real panel, the real panel handles
            // exit-fault and burglary alarms for those zones to avoid duplicate alarms.
            if self.ha_zone_mirror_only && self.is_home_zone(z) {
                continue;
            }
            let c = self.cfg(z);
            let kind = c.kind;
            if kind.is_24h() || kind == ZoneKind::Null {
                continue;
            }
            // A force armed zone that's still open is left out until it
            // closes, then it works normally.
            if c.force_arm && !kind.is_delay() && !zr.tamper && !zr.fault {
                continue;
            }
            if !zr.tamper && (kind.is_delay() || (self.model == Model::Vista20p && kind.is_stay_away())) && self.entry.is_none() {
                if exit_fault {
                    if self.model == Model::Vista20p {
                        self.vista_exit_alarm = true;
                    }
                    self.log_cid(
                        EvKind::Alarm,
                        format!("Audible exit fault, {} left open", self.label(z)),
                        374,
                        'E',
                        z as u16,
                        false,
                    );
                }
                self.start_entry(z as u8, now, exit_fault);
            } else {
                self.zone_tripped(z, now);
            }
        }
        // Announce final armed mode on the 6160V once the exit delay finishes
        // (unless an exit-error entry delay or alarm is already speaking).
        if self.model == Model::Vista20p && self.entry.is_none() && self.alarms.is_empty() {
            self.vista_speak_armed(mode, no_entry);
        }
    }

    pub fn disarm(&mut self, user: u8, now: Instant) {
        if !self.following_panel {
            self.disarm_internal(Some(user), now);
        }
    }

    fn disarm_internal(&mut self, user: Option<u8>, now: Instant) {
        let was_on = self.is_on();
        let local_disarm = user.is_some();
        self.ha_pending_stay = None;
        let had_alarm = self.alarms.iter().any(|a| {
            a.kind != AlarmKind::Duress && (local_disarm || !a.survives_remote_disarm())
        }) || (local_disarm && self.zones.iter().any(|z| z.alarm));
        self.exit = None;
        self.armed = None;
        self.entry = None;
        self.alarms.retain(|a| !local_disarm && a.survives_remote_disarm());
        self.cross_zone_pending = None;
        self.ha_physical_fire = false;
        self.ha_physical_alarm_zones.clear();
        self.ha_synced_bypasses.fill(false);
        self.ha_arming_started = None;
        self.ha_arming_expected = None;
        self.ha_pending_started = None;
        self.ha_pending_expected = None;
        self.auto_pre = None;
        self.vista_night = false;
        self.vista_sounder_mute_until = None;
        self.vista_entry_mute_until = None;
        self.vista_exit_alarm = false;
        self.recent_close_logged = false;
        for z in self.zones.iter_mut() {
            z.bypassed = false;
            z.auto_bypass = false;
            z.trips = 0;
        }
        if had_alarm {
            self.memory_flag = true;
            match self.model {
                Model::Pc1550 => self.mem_flash_until = Some(now + Duration::from_secs(120)),
                Model::Pc1832 => {
                    self.temp_at("Alarm Occurred", "While Armed  <>", 4000, now);
                    self.pending_kp = Some(KpMode::Memory { level: 0, idx: 0 });
                }
                Model::Vista20p => {}
            }
        }
        if let Some(user) = user {
            let user_squawk = self.model == Model::Pc1832
                && user > 0
                && (self.ee.attrs(&format!("{:02}", user)) & (1 << 6)) != 0;
            if was_on && (self.squawk_on() || user_squawk) {
                self.squawk(2);
            }
            if had_alarm && self.model == Model::Pc1832 && self.ee.toggle(self.model, "381", 1) {
                self.beeps(8);
            } else if was_on && self.model != Model::Vista20p {
                // Vista has its own confirmation and deferred status voice.
                self.beeps(3);
            }
            self.log(EvKind::Disarm, format!("Disarmed by {}", self.who(user)));
            self.report(ReportKind::Opening, 401, user as u16, format!("Opening by {}", self.who(user)), 0);
            self.request_ha_disarm(now);
        } else {
            self.log(EvKind::Disarm, "Physical panel disarmed");
        }
        // Disarmed also cancels pending notifications and stops HA siren
        // outputs. Leave those active for an unacknowledged local emergency.
        if local_disarm || self.alarms.iter().all(|a| a.silenced) {
            self.out.push(Out::Disarmed { after_alarm: had_alarm });
        }
        self.out.push(Out::Armed(false));
        self.out.push(Out::Save);
        self.dirty = true;
    }

    fn start_entry(&mut self, zone: u8, now: Instant, exit_fault: bool) {
        if self.entry.is_some() {
            return;
        }
        self.vista_pending_status = None;
        self.vista_entry_mute_until = None;
        let kind = self.cfg(zone as usize).kind;
        let mut secs = self.entry_secs(kind);
        if self.panel_link == PanelLink::TwoWay {
            if let Some(s) = self.ha_learned_entry {
                secs = s.max(1);
            }
        }
        self.entry = Some(EntryRt { started: now, dur: Duration::from_secs(secs), zone, exit_fault, followers: Vec::new() });
        self.log(EvKind::Alarm, format!("Entry delay started by zone {} ({})", zone, self.label(zone as usize)));
        self.out.push(Out::Snapshot("entry".to_string()));
        self.report(ReportKind::EntryStarted, 0, zone as u16, format!("Entry delay, zone {}", zone), 0);
        if self.model == Model::Pc1550 && self.ee.toggle(self.model, "34", 5) {
            self.squawk(1);
        }
        if self.model == Model::Vista20p {
            self.vista_speak(vec!["disarm_system_now".into()]);
        }
        self.dirty = true;
    }

    pub fn trigger(&mut self, kind: AlarmKind, zone: u8, mut audible: bool, buzzer: bool, now: Instant) {
        self.vista_pending_status = None;
        if zone > 0 && (zone as usize) <= self.n() {
            let limit = self.swinger_limit();
            let swinger_enabled = self.model != Model::Pc1832
                || self.ee.toggle(Model::Pc1832, &format!("{:03}", 100 + zone as usize), 6);
            let r = &mut self.zones[zone as usize - 1];
            if swinger_enabled && limit > 0 && r.trips >= limit && !matches!(kind, AlarmKind::Fire) {
                return;
            }
            // VISTA-20P *31 Single Alarm Sounding Per Zone: when enabled (1), repeat burglary
            // alarms on the same zone within one armed period stay silent on the external bell.
            if self.model == Model::Vista20p
                && self.ee.entry_or(Model::Vista20p, "31", 0, 0) != 0
                && r.trips >= 1
                && !matches!(kind, AlarmKind::Fire)
            {
                audible = false;
            }
            r.trips = r.trips.saturating_add(1);
            r.alarm = true;
            if swinger_enabled && r.trips == limit && limit > 0 {
                let label = self.label(zone as usize);
                self.log(EvKind::Info, format!("Zone {} ({}) shut down after {} alarms (swinger)", zone, label, limit));
            }
        }
        if self.live_alarms(now).any(|a| a.kind == kind && a.zone == zone) {
            return;
        }
        let mut bell = Duration::from_secs(self.bell_minutes() * 60);
        // PC1832 [014] option 8 ("Residential Fire Bell is Continuous") and
        // VISTA-20P *32 ("Fire Sounder Timeout" = 1 no timeout): fire rings until silenced.
        if kind.pulsed()
            && ((self.model == Model::Pc1832 && self.ee.toggle(self.model, "014", 8))
                || (self.model == Model::Vista20p && self.ee.entry_or(self.model, "32", 0, 0) != 0))
        {
            bell = Duration::from_secs(24 * 3600);
        }
        let delay = if matches!(kind, AlarmKind::Burglary | AlarmKind::Tamper) && zone > 0 { self.tx_delay() } else { 0 };
        let where_ = if zone == 0 { "keypad".to_string() } else { format!("zone {} ({})", zone, self.label(zone as usize)) };
        let text = format!("{} alarm, {}", kind.label(), where_);
        let report_id = self.report(ReportKind::Alarm(kind), kind.cid(), zone as u16, text.clone(), delay);
        self.alarms.push(AlarmRt { kind, zone, audible, buzzer, silenced: false, bell_until: now + bell, started: now, report_id });
        if zone > 0 && !self.memory[0].contains(&zone) {
            self.memory[0].push(zone);
        }
        if kind != AlarmKind::Duress {
            self.memory_flag = true;
            self.out.push(Out::Snapshot(kind.label().to_lowercase()));
            if self.panel_link == PanelLink::TwoWay
                && audible
                && !self.mute_alarm_kind(kind)
                && self.physical_state != Some(AlarmState::Triggered)
            {
                self.out.push(Out::HaPanelCmd(HaPanelCmd::Trigger));
            }
        }
        self.log(EvKind::Alarm, text);
        // Authentic wire event 0x4B (PC1832) & Contact ID 459 (VISTA-20P): Recent Closing
        // when a burglary alarm trips within 2 minutes (120 s) of arming.
        if kind == AlarmKind::Burglary && zone > 0 && !self.recent_close_logged {
            if let Some(a) = self.armed {
                if now.saturating_duration_since(a.since).as_secs() <= 120 {
                    self.recent_close_logged = true;
                    self.log_cid(
                        EvKind::Alarm,
                        "Recent closing alarm (within 2 min of arming)",
                        459,
                        'E',
                        a.user as u16,
                        true,
                    );
                }
            }
        }
        if self.model == Model::Vista20p && kind != AlarmKind::Duress {
            self.vista_last_voice_alarm = Some(now);
            self.vista_speak_alarm(kind, zone);
        }
        self.out.push(Out::Save);
        self.dirty = true;
    }

    fn request_ha_disarm(&mut self, now: Instant) {
        if self.panel_link == PanelLink::TwoWay {
            self.physical_state = Some(AlarmState::Disarmed);
            self.ha_outbound_until = Some(now + Duration::from_millis(3500));
            self.ha_expect = Some(HaExpect::Disarmed);
            self.out.push(Out::HaPanelCmd(HaPanelCmd::Disarm { code: self.last_entered_code.take() }));
        }
    }

    /// Entering a code while a 24 hour alarm sounds on a disarmed system.
    pub fn silence(&mut self, user: u8, now: Instant) {
        let may_have_triggered_ha = self.alarms.iter().any(|a| !a.silenced && a.audible && !self.mute_alarm_kind(a.kind));
        for a in self.alarms.iter_mut() {
            a.silenced = true;
        }
        if self.model != Model::Vista20p {
            self.beeps(3);
        }
        self.log(EvKind::Disarm, format!("Alarm silenced by {}", self.who(user)));
        if may_have_triggered_ha {
            self.request_ha_disarm(now);
        }
        self.out.push(Out::Disarmed { after_alarm: true });
        self.dirty = true;
    }

    fn shift_memory(&mut self) {
        match self.model {
            Model::Pc1550 => {
                if !self.memory[0].is_empty() {
                    self.memory.insert(0, Vec::new());
                    self.memory.truncate(3);
                }
            }
            Model::Pc1832 | Model::Vista20p => self.memory[0].clear(),
        }
    }

    /// [*][1] while armed stay. The PC1832 switches to Away and "will add the
    /// Stay/Away zones back into the system after the exit delay time
    /// expires." The PC1550 does the same when its Home-Away zones have delay
    /// (section [32] light 3, on from the factory: "the Bypass light will go
    /// out after the delay"), and right away otherwise. Night zones and zones
    /// you bypassed by hand stay bypassed.
    pub fn reactivate_stay(&mut self, now: Instant) {
        let any = (1..=self.n()).any(|z| self.zones[z - 1].auto_bypass && self.cfg(z).kind != ZoneKind::NightZone);
        let delayed = match self.model {
            Model::Pc1832 | Model::Vista20p => true,
            Model::Pc1550 => self.ee.toggle(self.model, "32", 3),
        };
        let secs = self.exit_secs();
        if let Some(a) = self.armed.as_mut() {
            a.mode = ArmMode::Away;
            if any && delayed {
                a.reactivate_at = Some(now + Duration::from_secs(secs));
            }
        }
        if !any {
            self.key_beep();
        } else if delayed {
            self.beeps(3);
            if self.model == Model::Pc1832 {
                self.temp_at("Activate", "Stay/Away Zones", 2500, now);
            }
            self.log(EvKind::Arm, format!("Interior zones come back in {} seconds (night arming)", secs));
        } else {
            self.beeps(3);
            self.finish_reactivate(now);
        }
        if self.panel_link == PanelLink::TwoWay {
            self.ha_outbound_until = Some(now + Duration::from_millis(3500));
            self.ha_expect = Some(HaExpect::Away);
            self.out.push(Out::HaPanelCmd(HaPanelCmd::Arm {
                mode: ArmMode::Away,
                night: false,
                no_entry: false,
                code: None,
            }));
        }
        self.dirty = true;
    }

    fn finish_reactivate(&mut self, now: Instant) {
        let mut back = Vec::new();
        for z in 1..=self.n() {
            if self.zones[z - 1].auto_bypass && self.cfg(z).kind != ZoneKind::NightZone {
                self.zones[z - 1].bypassed = false;
                self.zones[z - 1].auto_bypass = false;
                back.push(z);
            }
        }
        if let Some(a) = self.armed.as_mut() {
            a.reactivate_at = None;
        }
        self.log(EvKind::Arm, "Interior zones active (night arming)");
        self.dirty = true;
        // A zone that's already open when it comes back counts right away.
        for z in back {
            if self.violated(z) {
                self.zone_tripped(z, now);
            }
        }
    }

    /// How long a zone has to stay open or closed before the panel believes
    /// it. PC1550: zone definition digit 1 slow (section [17], 500 ms from
    /// the factory) or fast (10 ms). PC1832: section [030], 400 ms normal or
    /// 36 ms fast.
    pub fn loop_response_ms(&self, z: usize) -> u64 {
        match self.model {
            Model::Pc1550 => {
                let raw: Vec<char> = self.ee.raw(self.model, "11").chars().collect();
                let d1 = raw.get(z.saturating_sub(1) * 2).and_then(|c| c.to_digit(16)).unwrap_or(0);
                if d1 == 2 || d1 == 3 {
                    10
                } else {
                    self.ee.entry_or(self.model, "17", 4, 50).max(1) as u64 * 10
                }
            }
            Model::Pc1832 => {
                if z <= 8 && self.ee.toggle(self.model, "030", z as u8) {
                    36
                } else {
                    400
                }
            }
            Model::Vista20p => {
                let raw = self.ee.raw(self.model, "resp");
                let ch = raw.chars().nth(z.saturating_sub(1)).unwrap_or('1');
                match ch {
                    '0' => 10,
                    '2' => 700,
                    '3' => 1200,
                    _ => 350,
                }
            }
        }
    }

    /// One line of plain help about what the keypad is waiting for, shown
    /// under it. Empty when there's nothing to explain.
    pub fn hint(&self) -> String {
        if self.model == Model::Vista20p {
            let text: &str = match &self.vista_mode {
                VistaKp::Command { quick: true, .. } => {
                    "Quick prefix #: press * for voice status, 0+1 record memo, 0+2 voice volume, 0+3 play memo, or 2/3/4/7 quick arm (*21)."
                }
                VistaKp::Command { quick: false, .. } => {
                    "Code accepted: 1 OFF, 2 AWAY, 3 STAY, 4 MAX, 5 TEST, 6 BYPASS, 7 INSTANT, 8 CODE, 9 CHIME, # advanced (#60/#63/#64/#66/#7/#8), * partition, 0 global."
                }
                VistaKp::HashCmd { buf, .. } => {
                    if buf == "6" {
                        "Master command #6: press 0 Event Log (#60), 3 Time/Date (#63), 4 Schedules (#64), or 6 Macros (#66)."
                    } else if buf == "0" {
                        "Periodic test (#0): press 0 for 24h, 1 for 7 days, or 2 for 28 days."
                    } else {
                        "Advanced command #: press 60 Event Log, 63 Time/Date, 64 Schedules, 66 Macros, 7 Output On, or 8 Output Off."
                    }
                }
                VistaKp::Bypass { buf, .. } => {
                    if buf.is_empty() {
                        "Zone bypass: enter a 2-digit zone (01-48), or press # for quick bypass (*23). Wait 5 s to view bypassed zones."
                    } else {
                        "Zone bypass: enter the second digit of the zone number."
                    }
                }
                VistaKp::TestWait { .. } => "Test mode: press 0 for Walk Test (Code + 1 ends it), or 1 for Dialer Test.",
                VistaKp::UserCode { slot, buf, first, .. } => {
                    if slot.len() < 2 {
                        "User codes: enter a 2-digit user number (02 = master, 03-49 = users)."
                    } else if buf == "#" {
                        "User attributes: 0 delete, 1 authority (0-4), 2 access group, 3 partition, 5 pager."
                    } else if buf == "#1" {
                        "Authority level: 0 Standard, 1 Arm-Only, 2 Guest, 3 Duress (CID 121), 4 Partition Master, 5 One-Time Maid/Guest."
                    } else if buf.starts_with('#') {
                        "Enter attribute value digit(s) to save."
                    } else if !first.is_empty() {
                        "User codes: re-enter the new 4-digit master code to confirm."
                    } else {
                        "User codes: enter the new 4-digit code, or press # for delete/attributes (#0, #1, #2, #3, #5)."
                    }
                }
                VistaKp::Program { field, review, .. } => match (field, *review) {
                    (None, _) => "Installer programming: press *XX to edit a field, #XX to review, *97 factory reset, *99 to exit.",
                    (Some(_), true) => "Reviewing field: press *XX to edit another field, #XX to view another, or *99 to exit.",
                    (Some(_), false) => "Editing field: enter the new value digits (press # to finish a phone number), or *99 to exit.",
                },
                VistaKp::ZoneList(_) => "Zone lists (*81): enter a two-digit list or zone number, then *. Enter 00* to finish that step.",
                VistaKp::Volume => "Voice volume: press 3 louder, 6 quieter, 4 toggle voice status/chime on or off, # when done.",
                VistaKp::NightWait { .. } => "Armed STAY: press 3 (STAY) again within 5 seconds for NIGHT-STAY.",
                VistaKp::TimeDate { can_edit, editing, .. } => {
                    if *editing {
                        "Set Time/Date: type HHMM, 1=PM/2=AM, YYMMDD (* advances/saves at last digit, # moves back)."
                    } else if *can_edit {
                        "Time/Date display: press * to edit clock (while disarmed), or any other key to exit."
                    } else {
                        "Time/Date display: press any key to exit (auto-clears after 30 s)."
                    }
                }
                VistaKp::EventLog { .. } => "Event Log (#60): press * for older events, # for newer events, or any other key to exit.",
                VistaKp::Schedule { .. } => "Scheduling (#64): enter schedule 01-16 (00=quit), event (00/01/04/05/06/07), time, days SMTWTFS, repeat 0-4.",
                VistaKp::MacroPgm { slot, viewing, .. } => {
                    if slot.is_none() {
                        "Macro programming (#66): press 1-4 to select macro, or 0 to exit."
                    } else if *viewing {
                        "Macro display: press * to edit this macro, or # / 0 to exit."
                    } else {
                        "Macro edit: enter keystrokes (up to 16), press AWAY (D) for command separator 'F', press AWAY (D) again to save."
                    }
                }
                VistaKp::MacroCode { .. } => "Macro key activated: enter your 4-digit user code within 30 s to run the macro.",
                VistaKp::OutputCmd { activate, .. } => {
                    if *activate {
                        "Activate output (#7): enter 2-digit device number (01-18)."
                    } else {
                        "Deactivate output (#8): enter 2-digit device number (01-18)."
                    }
                }
                VistaKp::GoToPart => "GoTo Partition: enter partition number 1-3 (0 returns to Partition 1).",
                VistaKp::MultiPart { .. } => "Multi-Partition command: press 1 OFF, 2 AWAY, 3 STAY, 4 MAX, or 7 INSTANT.",
                VistaKp::Normal => {
                    if self.vista_msg_recording.is_some() {
                        "Recording 6160V voice memo: press 1 to stop and save."
                    } else if self.entry.is_some() {
                        "Entry delay: enter your 4-digit code + 1 (OFF) to disarm."
                    } else if self.exit.map_or(false, |e| matches!(e.how, ArmHow::StayKey | ArmHow::NoEntry)) {
                        "Exit delay: arming Stay / Instant."
                    } else if self.exit.map_or(false, |e| e.how == ArmHow::MaxKey) {
                        if self.ee.entry_or(Model::Vista20p, "84", 0, 1) == 0 || self.exit.map_or(false, |e| e.delay_seen) {
                            "Exit delay: arming Maximum (no entry delay)."
                        } else {
                            "Exit delay: leave through the doorway for Maximum, or stay inside for Auto-Stay Instant (*84)."
                        }
                    } else if self.exit.is_some() {
                        if self.ee.entry_or(Model::Vista20p, "84", 0, 1) == 0 || self.exit.map_or(false, |e| e.delay_seen) {
                            "Exit delay: arming Away."
                        } else {
                            "Exit delay: leave through the doorway to arm Away, or stay inside for Auto-Stay (*84)."
                        }
                    } else if self.vista_waiting_for_alarm_clear() {
                        "Alarm memory displayed: enter [Code] + 1 (OFF) a second time to clear."
                    } else {
                        ""
                    }
                }
            };
            return text.to_string();
        }
        let lcd = self.model == Model::Pc1832;
        let text: &str = match &self.kp {
            KpMode::Bypass { buf, .. } => {
                if !lcd {
                    "Zone bypass: press a zone number from 1 to 6. Its light turns on while it's bypassed. 9 brings back the last group, # when you're done."
                } else if buf.is_empty() {
                    "Zone bypass: type the zone as two digits, 02 for zone 2, or scroll with < > and press *. B means bypassed. # when you're done."
                } else {
                    "Zone bypass: now type the second digit of the zone number."
                }
            }
            KpMode::Troubles { .. } => {
                if lcd {
                    "Trouble display: scroll with < > and press the number to see details. # goes back."
                } else {
                    "Trouble display: steady lights are troubles (1 battery, 2 AC power, 3 bell, 4 communication, 5 fire loop, 6 clock). A flashing light is a zone whose camera is blocked or offline. # goes back."
                }
            }
            KpMode::Memory { .. } => {
                if lcd {
                    "Alarm memory: scroll with < > to see which zones went into alarm. # goes back."
                } else {
                    "Alarm memory: flashing zone lights went into alarm. Any digit shows older history, # goes back."
                }
            }
            KpMode::NeedCode { .. } => "Enter your 4 digit code. # cancels.",
            KpMode::UserCodes { .. } => {
                if lcd {
                    "Access codes: type the user number as two digits (40 is the master), then the new 4 digit code. * erases. # when you're done."
                } else {
                    "Access codes: press 1 to 6 for the code, then the new 4 digit code. **** erases it (not the master). # when you're done."
                }
            }
            KpMode::UserFn { .. } => {
                if lcd {
                    "User functions: scroll with < > and press *, or press the number. # goes back."
                } else {
                    "User functions: 1 clock, 2 auto arm time, 4 quick arm, 5 auto arm, 6 door chime, 8 bell test, 0 installer test. # goes back."
                }
            }
            KpMode::Program(_) => {
                if lcd {
                    "Installer programming: type a 3 digit section. # backs out. Settings has a plain English list of every section."
                } else {
                    "Installer programming: type a 2 digit section. Zone lights 1 to 4 show each digit in binary. # backs out. Settings lists every section."
                }
            }
            KpMode::Star { .. } => {
                if lcd {
                    "Star menu: scroll with < > and press *, or press the command number. # goes back."
                } else {
                    "Star command: 1 bypass, 2 troubles, 3 memory, 5 codes, 6 user functions, 7 sensor reset, 8 installer, 9 no entry, 0 quick arm or exit."
                }
            }
            KpMode::Normal => {
                if self.entry.is_some() {
                    "Entry delay: enter your code to disarm."
                } else if self.exit.map_or(false, |e| e.how == ArmHow::StayKey || e.how == ArmHow::NoEntry) {
                    "Exit delay: arming in Stay mode."
                } else if self.exit.map_or(false, |e| e.how == ArmHow::AwayKey || e.delay_seen) {
                    "Exit delay: arming in Away mode."
                } else if self.exit.is_some() {
                    "Exit delay: leave through the doorway to arm Away, or stay in the room and it arms in Stay mode."
                } else {
                    ""
                }
            }
            KpMode::ZoneChime { .. } => "Zone chime: scroll zones with < >, press * to cycle tones (or 0=Off, 1-4 tone), # saves.",
            _ => "Scroll with < >, # goes back.",
        };
        text.to_string()
    }

    pub(crate) fn quick_arm_or_exit(&mut self, now: Instant) {
        if self.armed.is_some() {
            self.quick_exit(now);
        } else if self.exit.is_none() && self.quick_arm_enabled() {
            self.arm(ArmHow::Quick, 0, now);
        } else {
            self.error_tone();
            if self.model == Model::Pc1832 {
                self.temp_at("Function Not", "Available", 2000, now);
            }
        }
    }

    pub fn quick_exit(&mut self, now: Instant) {
        if self.armed.is_some() && self.quick_exit_enabled() {
            if let Some(a) = self.armed.as_mut() {
                a.quick_exit = Some(now + Duration::from_secs(120));
            }
            self.beeps(3);
            self.log(EvKind::Info, "Quick exit, two minutes to leave");
            if self.model == Model::Pc1832 {
                self.temp_at("Quick Exit in", "Progress", 2500, now);
            }
        } else {
            self.error_tone();
            if self.model == Model::Pc1832 {
                self.temp_at("Function Not", "Available", 2000, now);
            }
        }
    }

    pub fn toggle_chime_at(&mut self, now: Instant) {
        self.chime = !self.chime;
        if self.chime {
            self.beeps(3);
        } else {
            self.long_beep();
        }
        if self.model == Model::Pc1832 {
            let (a, b) = if self.chime { ("Door Chime", "Feature ON") } else { ("Door Chime", "Feature OFF") };
            self.temp_at(a, b, 2000, now);
        }
        self.log(EvKind::Info, if self.chime { "Door chime on" } else { "Door chime off" });
        self.out.push(Out::Save);
    }

    pub fn sensor_reset(&mut self, now: Instant) {
        self.fire_reset_until = Some(now + Duration::from_secs(5));
        let fire_zones_clear = (1..=self.n()).all(|z| !(self.cfg(z).kind.is_fire() && self.violated(z)));
        if fire_zones_clear {
            self.alarms.retain(|a| !a.kind.pulsed());
        }
        self.beeps(1);
        self.log(EvKind::Info, "Sensor reset");
        self.dirty = true;
    }

    pub fn system_test(&mut self, now: Instant) {
        self.bell_test_until = Some(now + Duration::from_secs(2));
        self.log(EvKind::Info, "System test: bell, sounder and lights");
        self.dirty = true;
    }

    pub fn all_on(&self, now: Instant) -> bool {
        self.bell_test_until.map_or(false, |t| now < t)
    }

    pub fn ack_troubles(&mut self) {
        self.trouble_ack = self.troubles;
    }

    pub fn factory_reset(&mut self) {
        let keep_installer = if self.ee.installer_lockout { self.ee.codes.get("inst").cloned() } else { None };
        self.ee = Eeprom::factory(self.model);
        if let Some(c) = keep_installer {
            self.ee.codes.insert("inst".to_string(), c);
            self.ee.installer_lockout = true;
        }
        self.beeps(8);
        self.log(EvKind::Program, "EEPROM reset to factory defaults");
        self.out.push(Out::Save);
        self.dirty = true;
    }

    // ----- codes -----

    pub fn is_duress(&self, slot: &str) -> bool {
        match self.model {
            Model::Pc1832 => (self.ee.attrs(slot) & 2) != 0,
            Model::Vista20p => (self.ee.attrs(slot) & 0x07) == 3,
            Model::Pc1550 => false,
        }
    }

    pub(crate) fn network_action(&mut self, action: super::NetworkAction, now: Instant) {
        if self.following_panel || self.is_programming() || !self.buf.is_empty() {
            return;
        }
        match action {
            super::NetworkAction::Code(code, Some(command)) if self.model == Model::Vista20p => {
                self.vista_network_command(&code, command, now);
            }
            super::NetworkAction::VistaNightStay
                if self.model == Model::Vista20p && matches!(self.vista_mode, VistaKp::NightWait { .. }) =>
            {
                self.press_vista(Key::Digit(3), now);
            }
            super::NetworkAction::Code(code, None) if self.model != Model::Vista20p && matches!(self.kp, KpMode::Normal) => {
                self.normal_code(&code, now);
            }
            super::NetworkAction::NoEntry(code) if self.model != Model::Vista20p && matches!(self.kp, KpMode::Normal) => {
                if !self.protection_active(now) {
                    self.code_for(CodeFor::NoEntry, &code, now);
                } else {
                    self.error_tone();
                }
            }
            super::NetworkAction::QuickArmOrExit if self.model != Model::Vista20p && matches!(self.kp, KpMode::Normal) => {
                self.quick_arm_or_exit(now);
            }
            super::NetworkAction::ReactivateInterior if self.model != Model::Vista20p && matches!(self.kp, KpMode::Normal) => {
                if self.armed.is_some() {
                    self.reactivate_stay(now);
                } else {
                    self.error_tone();
                }
            }
            super::NetworkAction::Quick(key) if self.model != Model::Vista20p && self.quick_arm_enabled()
                && matches!(self.kp, KpMode::Normal) => {
                let expected = if key == Key::Stay { 3 } else { 4 };
                if self.model != Model::Pc1832 || self.dsc_function_code(key) == Some(expected) {
                    self.fn_arm(if key == Key::Stay { ArmHow::StayKey } else { ArmHow::AwayKey }, now);
                }
            }
            super::NetworkAction::Shortcut(key) if self.model == Model::Pc1832 && matches!(self.kp, KpMode::Normal) => {
                self.last_key_at = now;
                match key {
                    Key::Left => self.lcd_scroll = self.lcd_scroll.saturating_sub(1),
                    Key::Right => self.lcd_scroll = self.lcd_scroll.saturating_add(1),
                    Key::Chime if self.ee.entry_or(self.model, "000.3", 0, 6) == 6 => self.toggle_chime_at(now),
                    Key::Reset if !self.is_on() && self.ee.entry_or(self.model, "000.4", 0, 14) == 14 => self.sensor_reset(now),
                    Key::Exit if self.ee.entry_or(self.model, "000.5", 0, 16) == 16 => self.quick_exit(now),
                    _ => {}
                }
                self.dirty = true;
            }
            super::NetworkAction::Status if self.model == Model::Vista20p && matches!(self.vista_mode, VistaKp::Normal) => {
                self.press_vista(Key::Star, now);
            }
            super::NetworkAction::VoiceStatus if self.model == Model::Vista20p && matches!(self.vista_mode, VistaKp::Normal) => {
                self.vista_status_key(now);
            }
            _ => {}
        }
    }

    /// A 4- or 6-digit code typed in normal mode: disarm, silence or arm.
    pub fn normal_code(&mut self, code: &str, now: Instant) {
        let Some(slot) = self.match_code(code) else {
            self.bad_code(now);
            return;
        };
        if slot == "inst" {
            self.bad_code(now);
            return;
        }
        // PC1832 [021] Opt 1: Access code blocked during entry delay (unless disarmed or no entry)
        if self.model == Model::Pc1832
            && self.entry.is_some()
            && self.ee.toggle(self.model, "021", 1)
            && !eeprom::is_master(self.model, &self.ee, &slot)
        {
            self.error_tone();
            return;
        }
        self.bad_codes = 0;
        let user = eeprom::slot_user(&slot);
        if self.is_duress(&slot) {
            self.trigger(AlarmKind::Duress, 0, false, false, now);
        }
        if self.auto_pre.is_some() && self.model == Model::Pc1832 {
            self.auto_pre = None;
            self.beeps(3);
            self.log(EvKind::Info, format!("Auto arm cancelled by {}", self.who(user)));
            return;
        }
        if self.exit.is_some()
            || self.armed.is_some()
            || (self.panel_link == PanelLink::TwoWay
                && (self.is_on() || self.physical_state.is_some_and(|s| !matches!(s, AlarmState::Disarmed))))
        {
            // PC1832 [008] Maintenance code can arm, but cannot disarm unless in alarm.
            if self.model == Model::Pc1832 && slot == "maint" && !self.alarm_sounding(now) {
                self.error_tone();
                self.temp("Code Not Valid", "To Disarm", 2000);
                return;
            }
            let one_time = self.model == Model::Pc1832 && (self.ee.attrs(&slot) & (1 << 7)) != 0;
            self.last_entered_code = Some(code.to_string());
            self.disarm(user, now);
            self.last_entered_code = None;
            if one_time {
                self.ee.clear_code(&slot);
                self.log(EvKind::Program, format!("One-time code {} used and cleared", slot));
                self.out.push(Out::Save);
            }
        } else if self.alarms.iter().any(|a| !a.silenced) {
            self.last_entered_code = Some(code.to_string());
            self.silence(user, now);
            self.last_entered_code = None;
        } else {
            self.last_entered_code = Some(code.to_string());
            let armed = self.arm(ArmHow::Code, user, now);
            self.last_entered_code = None;
            // PC1550 [13] Light 5: 6th user code is Maid's (one-time) code, erased after arming.
            if armed && self.model == Model::Pc1550 && slot == "6" && self.ee.toggle(self.model, "13", 5) {
                self.ee.clear_code("6");
                self.log(EvKind::Program, "One-time code 6 used to arm and cleared");
                self.out.push(Out::Save);
            }
        }
    }

    pub fn bad_code(&mut self, now: Instant) {
        // On the Vista a wrong code just does nothing (its key beeps only).
        if self.model != Model::Vista20p {
            self.error_tone();
        }
        self.bad_codes = self.bad_codes.saturating_add(1);
        let (count, minutes) = self.lockout_params();
        if count > 0 && self.bad_codes as u32 >= count {
            self.bad_codes = 0;
            if minutes > 0 {
                self.lockout_until = Some(now + Duration::from_secs(minutes as u64 * 60));
            }
            self.log(EvKind::Alarm, format!("Keypad lockout after {} wrong codes", count));
            self.report(ReportKind::Lockout, 461, 0, format!("{} wrong codes entered at the keypad", count), 0);
            self.out.push(Out::Snapshot("keypad-lockout".to_string()));
        } else {
            if self.model == Model::Pc1832 {
                // Authentic PK5500 wire status 0x8F ("Invalid Access Code")
                self.temp_at("Invalid", "Access Code", 2000, now);
            }
            if self.bad_codes == 3 {
                // RoomGuard's own touch, not the panel's: a photo of whoever is
                // guessing, even with the keypad lockout off the way it ships.
                self.out.push(Out::Snapshot("wrong-codes".to_string()));
            }
        }
        self.dirty = true;
    }

    pub fn k_need_code(&mut self, purpose: CodeFor, mut buf: String, key: Key, now: Instant) -> KpMode {
        let need = self.code_len();
        match key {
            Key::Digit(d) => {
                self.key_beep();
                buf.push(char::from(b'0' + d));
                if buf.len() < need {
                    return KpMode::NeedCode { purpose, buf };
                }
                self.code_for(purpose, &buf, now)
            }
            Key::Star => {
                self.key_beep();
                KpMode::NeedCode { purpose, buf: String::new() }
            }
            Key::Hash => {
                self.key_beep();
                KpMode::Normal
            }
            _ => KpMode::NeedCode { purpose, buf },
        }
    }

    fn code_for(&mut self, purpose: CodeFor, code: &str, now: Instant) -> KpMode {
        let slot = self.match_code(code);
        match purpose {
            CodeFor::Installer | CodeFor::Keypad => {
                if slot.as_deref() == Some("inst") {
                    self.bad_codes = 0;
                    self.enter_programming(purpose == CodeFor::Keypad, now)
                } else {
                    self.bad_code(now);
                    KpMode::Normal
                }
            }
            CodeFor::UserCodes => match slot {
                Some(s) if eeprom::is_master(self.model, &self.ee, &s) => {
                    self.bad_codes = 0;
                    self.beeps(2);
                    KpMode::UserCodes { slot: None, buf: String::new(), idx: 0, attrs: false }
                }
                _ => {
                    self.bad_code(now);
                    KpMode::Normal
                }
            },
            CodeFor::UserFns => {
                let allow_all = self.model == Model::Pc1832 && self.ee.toggle(self.model, "019", 7);
                match slot {
                    Some(s) if s != "inst" && (allow_all || eeprom::is_master(self.model, &self.ee, &s)) => {
                        self.bad_codes = 0;
                        self.beeps(2);
                        KpMode::UserFn { item: None, buf: String::new(), idx: 0 }
                    }
                    _ => {
                        self.bad_code(now);
                        KpMode::Normal
                    }
                }
            }
            CodeFor::NoEntry | CodeFor::Bypass | CodeFor::Troubles | CodeFor::Memory | CodeFor::Download | CodeFor::CmdOut | CodeFor::Arm(_) => match slot {
                Some(s) if s != "inst" => {
                    self.bad_codes = 0;
                    let user = eeprom::slot_user(&s);
                    match purpose {
                        CodeFor::Bypass => {
                            let allowed = self.model != Model::Pc1832
                                || eeprom::is_master(self.model, &self.ee, &s)
                                || (self.ee.attrs(&s) & (1 << 2)) != 0
                                || self.ee.attrs(&s) == 0;
                            if allowed {
                                self.last_entered_code = Some(code.to_string());
                                KpMode::Bypass { buf: String::new(), idx: 0 }
                            } else {
                                self.error_tone();
                                KpMode::Normal
                            }
                        }
                        CodeFor::Troubles => {
                            self.ack_troubles();
                            KpMode::Troubles { idx: 0, sub: 0, mem: false }
                        }
                        CodeFor::Memory => KpMode::Memory { level: 0, idx: 0 },
                        CodeFor::Download => {
                            self.beeps(3);
                            self.log(EvKind::Info, "Downloading call requested, but no computer is set up to answer");
                            KpMode::Normal
                        }
                        CodeFor::CmdOut => {
                            self.classic_utility_output(now);
                            KpMode::Normal
                        }
                        CodeFor::NoEntry => {
                            self.last_entered_code = Some(code.to_string());
                            self.arm(ArmHow::NoEntry, user, now);
                            self.last_entered_code = None;
                            KpMode::Normal
                        }
                        CodeFor::Arm(how) => {
                            self.last_entered_code = Some(code.to_string());
                            self.arm(how, user, now);
                            self.last_entered_code = None;
                            KpMode::Normal
                        }
                        _ => KpMode::Normal,
                    }
                }
                _ => {
                    self.bad_code(now);
                    KpMode::Normal
                }
            },
        }
    }

    // ----- installer programming (shared by both keypads) -----

    pub fn enter_programming(&mut self, keypad: bool, _now: Instant) -> KpMode {
        if self.armed.is_some() || self.exit.is_some() {
            self.error_tone();
            return KpMode::Normal;
        }
        self.beeps(2);
        self.log(EvKind::Program, if keypad { "Keypad programming entered" } else { "Installer programming entered" });
        KpMode::Program(Prog::new(keypad))
    }

    fn exit_programming(&mut self) {
        self.key_beep();
        self.log(EvKind::Program, "Installer programming exited");
        self.out.push(Out::Save);
        self.dirty = true;
    }

    pub fn k_program(&mut self, mut p: Prog, key: Key, now: Instant) -> KpMode {
        if p.section.is_some() {
            return self.k_section(p, key);
        }
        let digits = match self.model {
            Model::Pc1550 | Model::Vista20p => 2,
            Model::Pc1832 => 3,
        };
        match key {
            Key::Digit(d) => {
                self.key_beep();
                p.sel.push(char::from(b'0' + d));
                if p.reset_stage == 1 {
                    let need = self.code_len();
                    if p.sel.len() < need {
                        return KpMode::Program(p);
                    }
                    let code = std::mem::take(&mut p.sel);
                    if self.match_code(&code).as_deref() == Some("inst") {
                        if p.confirm_action == Some("989") {
                            p.reset_stage = 0;
                            p.confirm_action = None;
                            self.ee.set_code("40", "1234");
                            self.beeps(6);
                            self.temp_at("Master Code", "Reset to 1234", 2500, now);
                            self.log(EvKind::Program, "Master code defaulted to 1234 ([989])");
                            self.out.push(Out::Save);
                        } else {
                            p.reset_stage = 2;
                        }
                    } else {
                        self.error_tone();
                        p.reset_stage = 0;
                        p.confirm_action = None;
                    }
                    return KpMode::Program(p);
                }
                if p.reset_stage == 2 {
                    if p.sel.len() < 3 {
                        return KpMode::Program(p);
                    }
                    let confirm = std::mem::take(&mut p.sel);
                    let act = p.confirm_action.take();
                    p.reset_stage = 0;
                    if act == Some(confirm.as_str()) {
                        match confirm.as_str() {
                            "999" => {
                                self.factory_reset();
                                return KpMode::Normal;
                            }
                            "990" => {
                                self.ee.installer_lockout = true;
                                self.beeps(6);
                                self.temp("Inst Lockout", "Enabled", 2500);
                                self.log(EvKind::Program, "Installer's lockout enabled ([990])");
                                self.out.push(Out::Save);
                                return KpMode::Program(p);
                            }
                            "991" => {
                                self.ee.installer_lockout = false;
                                self.beeps(6);
                                self.temp("Inst Lockout", "Disabled", 2500);
                                self.log(EvKind::Program, "Installer's lockout disabled ([991])");
                                self.out.push(Out::Save);
                                return KpMode::Program(p);
                            }
                            _ => {}
                        }
                    }
                    self.error_tone();
                    return KpMode::Program(p);
                }
                if let Some(parent) = p.sub_for.clone() {
                    let need = if parent == "000" { 1 } else { 2 };
                    if p.sel.len() < need {
                        return KpMode::Program(p);
                    }
                    let key = format!("{}.{}", parent, p.sel);
                    p.sel.clear();
                    p.sub_for = None;
                    return self.open_section(p, key, now);
                }
                if p.sel.len() < digits {
                    return KpMode::Program(p);
                }
                let sel = std::mem::take(&mut p.sel);
                let key = if p.keypad { format!("kp{}", sel) } else { sel };
                self.open_section(p, key, now)
            }
            Key::Hash => {
                self.key_beep();
                if !p.sel.is_empty() || p.sub_for.is_some() || p.reset_stage > 0 {
                    p.sel.clear();
                    p.sub_for = None;
                    p.reset_stage = 0;
                    p.confirm_action = None;
                    return KpMode::Program(p);
                }
                self.exit_programming();
                KpMode::Normal
            }
            Key::Star if self.model == Model::Pc1832 && p.sel.is_empty() && p.sub_for.is_none() && p.reset_stage == 0 => {
                // [*][8][installer code][*] switches to PK5500 keypad programming.
                self.beeps(2);
                p.keypad = !p.keypad;
                KpMode::Program(p)
            }
            _ => KpMode::Program(p),
        }
    }

    fn open_section(&mut self, mut p: Prog, key: String, now: Instant) -> KpMode {
        let Some(sp) = eeprom::spec(self.model, &key) else {
            self.error_tone();
            return KpMode::Program(p);
        };
        match sp.kind {
            Kind::Sub => {
                self.beeps(2);
                p.sub_for = Some(key);
                KpMode::Program(p)
            }
            Kind::Action => {
                match key.as_str() {
                    "30" => {
                        self.factory_reset();
                        return KpMode::Normal;
                    }
                    "900" => {
                        self.beeps(3);
                        self.temp_at("Panel Version", "0460 (v4.60)", 3500, now);
                        self.log(EvKind::Program, "Panel version displayed: 0460 (v4.60)");
                    }
                    "901" => {
                        self.walk_test = !self.walk_test;
                        if self.walk_test {
                            self.beeps(3);
                            self.temp_at("Installer Walk", "Test Enabled", 2500, now);
                            self.log(EvKind::Program, "Installer walk test enabled ([901])");
                        } else {
                            self.long_beep();
                            self.temp_at("Installer Walk", "Test Disabled", 2500, now);
                            self.log(EvKind::Program, "Installer walk test disabled ([901])");
                        }
                    }
                    "902" => {
                        self.beeps(3);
                        self.temp_at("Module Superv.", "Reset Complete", 2500, now);
                        self.log(EvKind::Program, "Module supervision reset ([902])");
                    }
                    "903" => {
                        self.beeps(3);
                        let assignment = self.ee.raw(self.model, "000.0");
                        let slot = assignment.get(1..2).and_then(|slot| slot.parse::<u8>().ok()).filter(|slot| (1..=8).contains(slot)).unwrap_or(1);
                        self.temp_at("Supervision", &format!("{:02} PK5500 Keypad", slot), 3500, now);
                        self.log(EvKind::Program, format!("Supervision field viewed: Slot {:02} PK5500", slot));
                    }
                    "989" => {
                        self.beeps(2);
                        p.reset_stage = 1;
                        p.confirm_action = Some("989");
                    }
                    "990" => {
                        self.beeps(2);
                        p.reset_stage = 1;
                        p.confirm_action = Some("990");
                    }
                    "991" => {
                        self.beeps(2);
                        p.reset_stage = 1;
                        p.confirm_action = Some("991");
                    }
                    "999" => {
                        self.beeps(2);
                        p.reset_stage = 1;
                        p.confirm_action = Some("999");
                    }
                    "90" => {
                        self.ee.installer_lockout = true;
                        self.beeps(3);
                        self.log(EvKind::Program, "Installer's lockout enabled");
                    }
                    "91" => {
                        self.ee.installer_lockout = false;
                        self.beeps(3);
                        self.log(EvKind::Program, "Installer's lockout disabled");
                    }
                    _ => self.error_tone(),
                }
                KpMode::Program(p)
            }
            kind => {
                self.beeps(3);
                let raw = self.ee.raw(self.model, &key);
                p.work = match kind {
                    Kind::Data { .. } => {
                        let len = eeprom::data_len(kind);
                        let mut v: Vec<char> = raw.chars().take(len).collect();
                        while v.len() < len {
                            v.push('0');
                        }
                        v
                    }
                    Kind::Toggle(_) => raw.chars().collect(),
                    _ => Vec::new(),
                };
                p.pos = 0;
                p.hex = false;
                p.section = Some(key);
                KpMode::Program(p)
            }
        }
    }

    fn commit(&mut self, key: &str, work: &[char], kind: Kind) {
        if self.model == Model::Pc1832 {
            self.ee.default_changed_pc1832_zone_attrs(key, &work.iter().collect::<String>());
        }
        match kind {
            Kind::Toggle(_) => {
                let mut v: Vec<char> = work.to_vec();
                v.sort();
                v.dedup();
                self.ee.sections.insert(key.to_string(), v.into_iter().collect());
            }
            Kind::Data { .. } | Kind::Phone(_) => {
                self.ee.sections.insert(key.to_string(), work.iter().collect());
            }
            _ => {}
        }
        self.log(EvKind::Program, format!("Section [{}] programmed", key.trim_start_matches("kp")));
        self.dirty = true;
    }

    fn k_section(&mut self, mut p: Prog, key: Key) -> KpMode {
        let sec = p.section.clone().unwrap_or_default();
        let Some(sp) = eeprom::spec(self.model, &sec) else {
            p.section = None;
            return KpMode::Program(p);
        };
        let kind = sp.kind;
        let is_1550 = self.model == Model::Pc1550;
        let hex_digit = |d: u8, hex: bool| -> Option<char> {
            if hex {
                if is_1550 {
                    // Authentic PC1550 Hex Mode: [*] + 0..=5 enters A..=F.
                    if d <= 5 {
                        Some((b'A' + d) as char)
                    } else {
                        None
                    }
                } else if (1..=6).contains(&d) {
                    // Authentic PC1832 Hex Mode: [*] + 1..=6 enters A..=F.
                    Some((b'A' + d - 1) as char)
                } else {
                    None
                }
            } else {
                Some(char::from(b'0' + d))
            }
        };
        match kind {
            Kind::Toggle(n) => match key {
                Key::Digit(0) => {
                    self.key_beep();
                    p.work.clear();
                    KpMode::Program(p)
                }
                Key::Digit(d) if d <= n => {
                    self.key_beep();
                    let c = char::from(b'0' + d);
                    if let Some(i) = p.work.iter().position(|&x| x == c) {
                        p.work.remove(i);
                    } else {
                        p.work.push(c);
                    }
                    KpMode::Program(p)
                }
                Key::Hash => {
                    let work = p.work.clone();
                    self.commit(&sec, &work, kind);
                    self.beeps(3);
                    p.section = None;
                    KpMode::Program(p)
                }
                _ => {
                    self.error_tone();
                    KpMode::Program(p)
                }
            },
            Kind::Data { width, .. } => {
                let len = eeprom::data_len(kind);
                let w = width.max(1) as usize;
                match key {
                    Key::Digit(d) => {
                        let Some(c) = hex_digit(d, p.hex) else {
                            self.error_tone();
                            return KpMode::Program(p);
                        };
                        if p.pos < len {
                            p.work[p.pos] = c;
                            p.pos += 1;
                            self.key_beep();
                        }
                        if p.pos >= len {
                            let work = p.work.clone();
                            self.commit(&sec, &work, kind);
                            self.beeps(6);
                            p.section = None;
                        } else if p.pos % w == 0 {
                            self.beeps(2);
                        }
                        KpMode::Program(p)
                    }
                    Key::Fire | Key::Right => {
                        p.pos += 1;
                        if p.pos >= len {
                            let work = p.work.clone();
                            self.commit(&sec, &work, kind);
                            self.beeps(6);
                            p.section = None;
                        }
                        KpMode::Program(p)
                    }
                    Key::Left => {
                        p.pos = p.pos.saturating_sub(1);
                        KpMode::Program(p)
                    }
                    Key::Star => {
                        p.hex = !p.hex;
                        self.key_beep();
                        KpMode::Program(p)
                    }
                    Key::Hash => {
                        // Keep completed entries, put back a half typed one.
                        let keep = p.pos - p.pos % w;
                        let old: Vec<char> = self.ee.raw(self.model, &sec).chars().collect();
                        for i in keep..len {
                            if let Some(c) = old.get(i) {
                                p.work[i] = *c;
                            }
                        }
                        let work = p.work.clone();
                        if keep > 0 {
                            self.commit(&sec, &work, kind);
                        }
                        self.key_beep();
                        p.section = None;
                        KpMode::Program(p)
                    }
                    _ => KpMode::Program(p),
                }
            }
            Kind::Phone(max) => match key {
                Key::Digit(d) => {
                    if let Some(c) = hex_digit(d, p.hex) {
                        if p.work.len() < max as usize {
                            p.work.push(c);
                        }
                        self.key_beep();
                    } else {
                        self.error_tone();
                    }
                    KpMode::Program(p)
                }
                Key::Star => {
                    p.hex = !p.hex;
                    self.key_beep();
                    KpMode::Program(p)
                }
                Key::Hash => {
                    let work = p.work.clone();
                    self.commit(&sec, &work, kind);
                    self.beeps(3);
                    p.section = None;
                    KpMode::Program(p)
                }
                _ => KpMode::Program(p),
            },
            Kind::Code(slot) => match key {
                Key::Digit(d) => {
                    let need = self.code_len();
                    self.key_beep();
                    p.work.push(char::from(b'0' + d));
                    if p.work.len() >= need {
                        let code: String = p.work.iter().collect();
                        p.work.clear();
                        p.section = None;
                        let taken = self.match_code(&code).map_or(false, |s| s != slot);
                        if taken {
                            self.error_tone();
                        } else {
                            self.ee.set_code(slot, &code);
                            self.beeps(3);
                            self.log(EvKind::Program, format!("Section [{}] code changed", sec));
                            self.out.push(Out::Save);
                        }
                    }
                    KpMode::Program(p)
                }
                Key::Hash => {
                    p.work.clear();
                    p.section = None;
                    self.key_beep();
                    KpMode::Program(p)
                }
                _ => KpMode::Program(p),
            },
            _ => {
                p.section = None;
                KpMode::Program(p)
            }
        }
    }

    // ----- zones -----

    pub fn set_zone(&mut self, z: usize, open: bool, tamper: bool, fault: bool, now: Instant) {
        if z == 0 || z > self.n() {
            return;
        }
        let before = self.violated(z);
        let was_open = self.zones[z - 1].open;
        let was_tamper = self.zones[z - 1].tamper;
        {
            let r = &mut self.zones[z - 1];
            r.open = open;
            r.tamper = tamper;
            r.fault = fault;
        }
        let after = self.violated(z);
        self.dirty = true;
        if !fault && open != was_open {
            self.chime_check(z, open);
        }
        // A lost sensor is a supervisory trouble. Only changes from an
        // available sensor can create a new alarm or start an entry delay.
        if !fault && ((open && !was_open && !was_tamper) || (tamper && !was_tamper)) {
            self.zone_tripped(z, now);
        }
        if !after && before {
            self.zone_restored(z, now);
        }
    }

    fn chime_check(&mut self, z: usize, opened: bool) {
        if !self.chime || self.armed.is_some() || self.exit.is_some() || self.is_programming() {
            return;
        }
        let c = self.cfg(z);
        let chime_allowed = if self.model == Model::Vista20p && self.ee.entry_or(Model::Vista20p, "26", 0, 0) != 0 {
            self.vista_zone_list(3) & (1u64 << z.saturating_sub(1)) != 0
        } else {
            c.chime
        };
        if !chime_allowed || self.zones[z - 1].bypassed {
            return;
        }
        if !opened && self.camera_zone.get(z - 1).copied().unwrap_or(false) {
            return;
        }
        match self.model {
            Model::Pc1550 => self.audio(AudioCmd::Chime(ChimeKind::Beeps(5))),
            Model::Pc1832 => {
                let openings = self.ee.toggle(Model::Pc1832, "kp077", 1);
                let closings = self.ee.toggle(Model::Pc1832, "kp077", 2);
                if (opened && !openings) || (!opened && !closings) {
                    return;
                }
                let kind = match self.ee.chime_sound(z) {
                    2 => ChimeKind::BingBing,
                    3 => ChimeKind::DingDong,
                    4 => ChimeKind::AlarmTone,
                    _ => ChimeKind::Beeps(6),
                };
                self.audio(AudioCmd::Chime(kind));
            }
            Model::Vista20p => {
                if !opened {
                    return;
                }
                // "Three tones sound at the keypad whenever a perimeter door or
                // window is opened", and voice chime (if on) says which one.
                self.beeps(3);
                if self.vista_voice_on {
                    let words = voice::filter_zone_words(&self.label(z));
                    if words.is_empty() {
                        self.vista_speak(vec!["fault".into()]);
                    } else {
                        self.vista_speak(words);
                    }
                }
            }
        }
    }

    fn zone_tripped(&mut self, z: usize, now: Instant) {
        let c = self.cfg(z);
        if c.kind == ZoneKind::Null {
            return;
        }
        let zr = self.zones[z - 1];
        if self.walk_test && self.armed.is_none() && self.exit.is_none() {
            self.log(EvKind::Info, format!("Walk test: zone {} ({})", z, self.label(z)));
            if self.model == Model::Vista20p {
                // "Open each protected door and window in turn and listen for
                // three beeps from the keypad", with the zone on the display.
                self.beeps(3);
                let lbl = self.label(z).to_ascii_uppercase();
                self.vista_test_fault(z as u8, &lbl);
            } else {
                self.walk_burst_until = Some(now + Duration::from_secs(2));
            }
            return;
        }
        if c.kind == ZoneKind::NonAlarm {
            return;
        }
        if self.ha_zone_mirror_only && self.is_home_zone(z) {
            // Mirrored real-panel zones still chime (handled in chime_check), show live
            // open/closed status on the keypad, and support walk test, while letting the
            // real physical panel drive entry delays and alarms without duplicate sirens.
            return;
        }
        if c.kind == ZoneKind::DayZone && self.armed.is_none() && self.exit.is_none() {
            if self.model != Model::Vista20p || self.vista_trouble_sound {
                self.beeps(3);
            }
            self.log(EvKind::Trouble, format!("Day zone {} ({}) opened while disarmed", z, self.label(z)));
            return;
        }
        if c.kind.is_24h() {
            if zr.bypassed || (c.kind.is_fire() && self.fire_reset_until.map_or(false, |t| now < t)) {
                return;
            }
            let armed = self.armed.is_some();
            let (audible, buzzer) = match c.kind {
                ZoneKind::H24(H24::BellBuzzer) => (armed && c.audible, !armed),
                ZoneKind::H24(H24::Buzzer) | ZoneKind::H24(H24::SupervisoryBuzzer) => (false, true),
                ZoneKind::H24(H24::Supervisory) | ZoneKind::H24(H24::FireSupervisory) => (false, false),
                _ => (c.audible, false),
            };
            self.trigger(c.kind.alarm_kind(), z as u8, audible, buzzer, now);
            return;
        }
        if zr.bypassed {
            return;
        }
        if let Some(ex) = self.exit.as_mut() {
            if c.kind.is_delay() {
                let restart_on = match self.model {
                    Model::Pc1832 => self.ee.toggle(self.model, "018", 7),
                    // *91 option 8, on from the factory: "reopening and closing the
                    // entry/exit door before exit delay time expires will reset the
                    // exit delay time once."
                    Model::Vista20p => (self.ee.entry_or(self.model, "91", 0, 8) & 8) != 0,
                    Model::Pc1550 => false,
                };
                if restart_on && ex.delay_closed && !ex.restarted {
                    let secs = self.exit_secs();
                    if let Some(ex2) = self.exit.as_mut() {
                        ex2.started = now;
                        ex2.dur = Duration::from_secs(secs);
                        ex2.restarted = true;
                        ex2.delay_closed = false;
                    }
                    self.log(EvKind::Arm, "Exit delay restarted");
                } else {
                    ex.delay_seen = true;
                }
            }
            return;
        }
        let Some(a) = self.armed else {
            return;
        };
        if a.shunt_until.map_or(false, |t| now < t) {
            return;
        }
        if c.kind.is_delay() && a.quick_exit.map_or(false, |t| now < t) {
            if let Some(am) = self.armed.as_mut() {
                am.quick_exit = None;
            }
            return;
        }
        if zr.tamper {
            self.trigger(AlarmKind::Tamper, z as u8, c.audible, false, now);
            return;
        }
        // A supervisory zone fault (e.g. brief camera disconnect) reports as a
        // trouble on the panel rather than firing an instant burglary alarm.
        if zr.fault && !zr.open {
            return;
        }
        let home_away_delay = self.model == Model::Pc1550 && c.kind == ZoneKind::StayAway && self.ee.toggle(self.model, "32", 3);
        let interior_delay_stay = c.kind == ZoneKind::InteriorDelay && a.mode == ArmMode::Stay;
        if c.kind.is_delay() || home_away_delay || interior_delay_stay {
            if a.no_entry {
                self.trigger(AlarmKind::Burglary, z as u8, c.audible, false, now);
            } else if let Some(e) = self.entry.as_mut() {
                if e.zone != z as u8 && !e.followers.contains(&(z as u8)) {
                    e.followers.push(z as u8);
                }
            } else if !self.live_alarms(now).any(|al| al.kind == AlarmKind::Burglary) {
                self.start_entry(z as u8, now, false);
            } else {
                self.trigger(AlarmKind::Burglary, z as u8, c.audible, false, now);
            }
            return;
        }
        // Cross-zoning verification per installer configuration:
        // - PC1832: [018] Opt 6 ON + zone attr [101]-[132] Opt 9 ON + timer [176] (and [017] Opt 4 Double Hit)
        // - VISTA-20P: Zone List 04 (*81) for zone types 03/04/05 + timer *85
        if self.is_cross_zoned(z) && self.entry.is_none() && !self.live_alarms(now).any(|al| al.kind == AlarmKind::Burglary) {
            let window = Duration::from_secs(self.cross_zone_secs());
            let double_hit = match self.model {
                Model::Pc1832 => self.ee.toggle(Model::Pc1832, "017", 4),
                Model::Vista20p => true,
                Model::Pc1550 => false,
            };
            if let Some((first_z, started)) = self.cross_zone_pending {
                if now < started + window && (first_z != z as u8 || double_hit) {
                    self.cross_zone_pending = None;
                    self.log(
                        EvKind::Alarm,
                        format!("Cross-zone verified: Zone {:02} ({}) + Zone {:02} ({})", first_z, self.label(first_z as usize), z, self.label(z)),
                    );
                    if first_z != z as u8 {
                        let first_aud = self.cfg(first_z as usize).audible;
                        self.trigger(AlarmKind::Burglary, first_z, first_aud, false, now);
                    }
                    self.trigger(AlarmKind::Burglary, z as u8, c.audible, false, now);
                    return;
                }
            }
            self.cross_zone_pending = Some((z as u8, now));
            self.log(
                EvKind::Info,
                format!(
                    "Cross-zone wait: Zone {:02} ({}) opened, waiting {} s for second violation",
                    z,
                    self.label(z),
                    self.cross_zone_secs()
                ),
            );
            return;
        }
        match c.kind {
            ZoneKind::Instant | ZoneKind::InstantStayAway | ZoneKind::DayZone => {
                self.trigger(AlarmKind::Burglary, z as u8, c.audible, false, now);
            }
            ZoneKind::Interior | ZoneKind::StayAway | ZoneKind::InteriorDelay | ZoneKind::NightZone => {
                if let Some(e) = self.entry.as_mut() {
                    if !e.followers.contains(&(z as u8)) {
                        e.followers.push(z as u8);
                    }
                } else {
                    self.trigger(AlarmKind::Burglary, z as u8, c.audible, false, now);
                }
            }
            _ => {}
        }
    }

    pub fn is_cross_zoned(&self, z: usize) -> bool {
        if z == 0 || z > self.n() {
            return false;
        }
        match self.model {
            Model::Pc1832 => {
                self.ee.toggle(Model::Pc1832, "018", 6)
                    && self.ee.toggle(Model::Pc1832, &format!("{:03}", 100 + z), 9)
            }
            Model::Vista20p => {
                let kind = self.cfg(z).kind;
                // VISTA-20P Programming Guide *85 / Zone List 04: applies to ZT 03, 04, 05 only.
                matches!(kind, ZoneKind::Instant | ZoneKind::StayAway | ZoneKind::Interior | ZoneKind::DayZone)
                    && (self.vista_zone_list(4) & (1u64 << (z - 1))) != 0
            }
            Model::Pc1550 => false,
        }
    }

    pub fn cross_zone_secs(&self) -> u64 {
        match self.model {
            Model::Pc1832 => self.ee.entry_or(Model::Pc1832, "176", 0, 60).max(1) as u64,
            Model::Vista20p => match self.ee.entry_or(Model::Vista20p, "85", 0, 0) {
                0 => 15,
                1 => 30,
                2 => 45,
                3 => 60,
                4 => 75,
                5 => 90,
                6 => 105,
                7 => 120,
                8 => 150,
                9 => 180,
                10 => 210,
                11 => 240,
                12 => 300,
                13 => 360,
                14 => 600,
                _ => 900,
            },
            Model::Pc1550 => 60,
        }
    }

    fn zone_restored(&mut self, z: usize, now: Instant) {
        let is_delay = self.cfg(z).kind.is_delay();
        if let Some(ex) = self.exit.as_mut() {
            if is_delay && ex.delay_seen {
                ex.delay_closed = true;
            }
        }
        // GuardSeries exit delay termination: once you're out and the door
        // closes, the remaining exit time drops to five seconds.
        if self.model == Model::Pc1832 && self.ee.toggle(self.model, "014", 7) {
            if let Some(ex) = self.exit.as_mut() {
                if ex.delay_seen && ex.how != ArmHow::StayKey && is_delay {
                    let left = (ex.started + ex.dur).saturating_duration_since(now);
                    if left > Duration::from_secs(5) {
                        ex.dur = now.saturating_duration_since(ex.started) + Duration::from_secs(5);
                    }
                }
            }
        }
    }

    // ----- keys -----

    fn needs_hold(&self, key: Key) -> bool {
        if self.model == Model::Vista20p
            && key == Key::Away
            && matches!(self.vista_mode, VistaKp::MacroPgm { slot: Some(_), viewing: false, .. })
        {
            return false;
        }
        if key.is_emergency() {
            return !(self.model == Model::Pc1550 && key == Key::Fire && self.is_programming());
        }
        key.is_function()
    }

    pub fn key(&mut self, key: Key, down: bool, now: Instant) {
        self.dirty = true;
        if self.following_panel {
            if down {
                self.last_key_at = now;
                if self.model == Model::Vista20p && key == Key::Star && !self.is_on() {
                    self.press_vista(key, now);
                }
            }
            return;
        }
        if !down {
            if let Some(h) = self.held {
                if h.key == key {
                    self.held = None;
                }
            }
            return;
        }
        let was_blanked = self.is_blanked_1832(now);
        self.last_key_at = now;
        if let Some(until) = self.lockout_until {
            if now < until {
                if !key.is_emergency() {
                    self.error_tone();
                    return;
                }
            } else {
                self.lockout_until = None;
            }
        }
        // PC1832 [016] Option 3 & Option 4: Keypad Blanking wake handling (0x40 / 0x17).
        // Emergency keys ALWAYS bypass blanking immediately.
        if was_blanked && !key.is_emergency() {
            self.key_beep();
            if self.ee.toggle(Model::Pc1832, "016", 4) {
                self.pc1832_blank_wake = true;
                self.buf.clear();
                if let Key::Digit(d) = key {
                    self.buf.push(char::from(b'0' + d));
                }
            }
            return;
        }
        if self.pc1832_blank_wake && !key.is_emergency() {
            match key {
                Key::Digit(d) => {
                    self.key_beep();
                    self.buf.push(char::from(b'0' + d));
                    if self.buf.len() >= self.code_len() {
                        let code = std::mem::take(&mut self.buf);
                        if self.match_code(&code).map_or(false, |s| s != "inst") {
                            self.bad_codes = 0;
                            self.pc1832_blank_wake = false;
                            self.beeps(2);
                        } else {
                            self.bad_code(now);
                        }
                    }
                }
                Key::Hash => {
                    self.key_beep();
                    self.buf.clear();
                }
                _ => {
                    self.error_tone();
                }
            }
            return;
        }
        if key.is_emergency() {
            self.pc1832_blank_wake = false;
        }
        if self.needs_hold(key) {
            self.held = Some(HeldKey { key, since: now, fired: false });
            self.key_beep();
            return;
        }
        match self.model {
            Model::Pc1550 => self.press_1550(key, now),
            Model::Pc1832 => self.press_1832(key, now),
            Model::Vista20p => self.press_vista(key, now),
        }
        // PowerSeries keypads: holding [1]..=[5] for 2 seconds triggers function
        // keys 1..=5, and holding [0] for 2 seconds triggers Quick Exit (or Quick Arm).
        if self.model == Model::Pc1832 && matches!(key, Key::Digit(0..=5)) && matches!(self.kp, KpMode::Normal) && self.buf.len() == 1 {
            self.held = Some(HeldKey { key, since: now, fired: false });
        }
    }

    pub fn keyboard_emergency(&mut self, key: Key, held_for: Option<Duration>, now: Instant) {
        if self.following_panel || !key.is_emergency() {
            return;
        }
        match held_for {
            None if self.needs_hold(key) => {
                self.last_key_at = now;
                self.key_beep();
                self.dirty = true;
            }
            None => self.key(key, true, now),
            Some(elapsed) if self.needs_hold(key) && elapsed.as_millis() >= self.model.hold_ms() => {
                self.pc1832_blank_wake = false;
                self.hold_complete(key, now);
                self.dirty = true;
            }
            Some(_) => {}
        }
    }

    fn hold_complete(&mut self, key: Key, now: Instant) {
        if self.model == Model::Vista20p {
            // Vista Function Keys A (Fire), B (Panic), C (Aux), D (Away): check *57 entries 0..=3.
            let fn_idx = match key {
                Key::Fire => Some(0usize),
                Key::Panic => Some(1usize),
                Key::Aux => Some(2usize),
                Key::Away => Some(3usize),
                _ => None,
            };
            if let Some(idx) = fn_idx {
                let code = self.ee.entry_or(Model::Vista20p, "57", idx, 0);
                match code {
                    0 => match idx {
                        0 => {
                            if !self.is_programming() {
                                self.vista_mode = VistaKp::Normal;
                                self.buf.clear();
                            }
                            self.emergency(Key::Fire, now);
                        }
                        1 => {
                            if !self.is_programming() {
                                self.vista_mode = VistaKp::Normal;
                                self.buf.clear();
                            }
                            self.emergency(Key::Panic, now);
                        }
                        2 => {
                            if !self.is_programming() {
                                self.vista_mode = VistaKp::Normal;
                                self.buf.clear();
                            }
                            self.emergency(Key::Aux, now);
                        }
                        _ => self.vista_page(),
                    },
                    1 => self.vista_page(),
                    // *57 code 02: Display Time & Date (30 s, no user code needed)
                    2 => self.vista_open_time_date(false, now),
                    3 => self.vista_arm_key(2, now),
                    4 => self.vista_arm_key(3, now),
                    5 => {
                        self.vista_arm_key(3, now);
                        if self.exit.is_some() || self.armed.is_some() {
                            self.vista_set_night(now);
                        }
                    }
                    6 => {
                        // Step arming: STAY, then NIGHT-STAY, then AWAY.
                        if self.armed.is_none() && self.exit.is_none() {
                            self.vista_arm_key(3, now);
                        } else if !self.vista_night {
                            self.vista_set_night(now);
                        } else {
                            self.vista_step_to_away(now);
                        }
                    }
                    // *57 code 07: Output Device Command
                    7 => self.vista_fn_output_toggle(now),
                    8 => self.vista_comm_test(),
                    // *57 codes 09..=12: Macro Keys 1..=4
                    9..=12 => self.vista_start_macro((code - 9) as usize, now),
                    _ => self.vista_page(),
                }
                return;
            }
        }
        if key.is_emergency() {
            self.emergency(key, now);
            // An emergency key cancels whatever menu was open.
            if !self.is_programming() {
                self.kp = KpMode::Normal;
                self.buf.clear();
            }
            return;
        }
        if self.model == Model::Vista20p {
            return;
        }
        // Holding [0] for 2 seconds on GuardSeries PC1832 triggers Quick Exit (when armed)
        // or Quick Arm (when disarmed & quick arm enabled).
        if self.model == Model::Pc1832 && key == Key::Digit(0) {
            self.buf.clear();
            if !matches!(self.kp, KpMode::Normal) {
                self.error_tone();
                self.temp_at("Function Not", "Available", 2000, now);
                return;
            }
            self.quick_arm_or_exit(now);
            return;
        }
        // A held 1 to 5 on the PowerSeries is function key 1 to 5.
        let key = match key {
            Key::Digit(d) if self.model == Model::Pc1832 && (1..=5).contains(&d) => {
                self.buf.clear();
                match d {
                    1 => Key::Stay,
                    2 => Key::Away,
                    3 => Key::Chime,
                    4 => Key::Reset,
                    _ => Key::Exit,
                }
            }
            other => other,
        };
        // Function keys don't work inside a [*] menu; the keypad says so (wire 0x0E).
        if !matches!(self.kp, KpMode::Normal) {
            self.error_tone();
            if self.model == Model::Pc1832 {
                self.temp_at("Function Not", "Available", 2000, now);
            }
            return;
        }
        let Some(code) = self.dsc_function_code(key) else { return };
        match code {
            0 => {} // Null function key
            3 => self.fn_arm(ArmHow::StayKey, now),
            4 => self.fn_arm(ArmHow::AwayKey, now),
            5 => self.kp = self.star_function(9, now),
            6 => self.kp = self.star_function(4, now),
            7 => self.system_test(now),
            8 if self.armed.is_none() && self.exit.is_none() => self.kp = self.star_function(1, now),
            9 => self.kp = self.star_function(2, now),
            10 => self.kp = self.star_function(3, now),
            11 => self.kp = self.star_function(5, now),
            12 => self.kp = self.star_function(6, now),
            13 | 14 | 19 | 21 => {
                let output = match code {
                    13 => 1,
                    14 => 2,
                    19 => 3,
                    _ => 4,
                };
                self.kp = self.command_output(output, now);
            }
            16 => self.quick_exit(now),
            17 => {
                if self.armed.is_some() {
                    self.reactivate_stay(now);
                } else {
                    self.error_tone();
                }
            }
            26 => {
                let clock = util::local(util::now_ms() + self.clock_offset_ms);
                self.temp_at(&clock.format("%I:%M %p").to_string(), &clock.format("%m/%d/%Y").to_string(), 4000, now);
            }
            _ => self.error_tone(),
        }
    }

    fn dsc_function_code(&self, key: Key) -> Option<u32> {
        let (fn_idx, default_code) = match key {
            Key::Stay => (1u8, 3u32),
            Key::Away => (2, 4),
            Key::Chime => (3, 6),
            Key::Reset => (4, 14),
            Key::Exit => (5, 16),
            _ => return None,
        };
        Some(if self.model == Model::Pc1832 {
            self.ee.entry_or(Model::Pc1832, &format!("000.{}", fn_idx), 0, default_code)
        } else {
            default_code
        })
    }

    fn fn_arm(&mut self, how: ArmHow, now: Instant) {
        if self.armed.is_some() || self.exit.is_some() {
            self.error_tone();
            return;
        }
        if self.quick_arm_enabled() {
            self.arm(how, 0, now);
        } else {
            self.kp = KpMode::NeedCode { purpose: CodeFor::Arm(how), buf: String::new() };
        }
    }

    fn vista_panic_trigger(&mut self, idx: usize, zone: u8, default_zt: u32, now: Instant) {
        let zt = self.ee.entry_or(Model::Vista20p, "panic", idx, default_zt);
        match zt {
            0 => {
                // *56 zone type 00 = disabled panic key.
            }
            6 => {
                // 24-Hr Silent Alarm (no keypad beeps, no bell).
                self.trigger(AlarmKind::Panic, zone, false, false, now);
            }
            7 => {
                // 24-Hr Audible Alarm (bell + keypad).
                self.beeps(2);
                self.trigger(AlarmKind::Panic, zone, true, false, now);
            }
            8 => {
                // 24-Hr Auxiliary / Medical (keypad alarm, external bell silent).
                self.beeps(2);
                self.trigger(AlarmKind::Medical, zone, false, true, now);
            }
            9 => {
                // 24-Hr Fire (pulsed Temporal-3 bell + keypad fire sounder).
                self.beeps(2);
                self.trigger(AlarmKind::Fire, zone, true, false, now);
            }
            _ => {
                self.beeps(2);
                self.trigger(AlarmKind::Panic, zone, true, false, now);
            }
        }
    }

    fn emergency(&mut self, key: Key, now: Instant) {
        if self.is_programming() {
            return;
        }
        let m = self.model;
        match key {
            Key::Fire => {
                if m == Model::Vista20p {
                    // Authentic VISTA-20P keypad Fire panic is fixed pseudo-zone 95 (*56 ZT 09 by default).
                    self.vista_panic_trigger(0, 95, 9, now);
                    return;
                }
                let enabled = match m {
                    Model::Pc1550 => !self.ee.toggle(m, "34", 6),
                    Model::Pc1832 => self.ee.toggle(m, "015", 1) && self.ee.toggle(m, "kp074", 1),
                    Model::Vista20p => true,
                };
                if !enabled {
                    self.error_tone();
                    return;
                }
                let beeps_only = m == Model::Pc1832 && self.ee.toggle(m, "023", 1);
                if beeps_only {
                    self.beeps(3);
                } else {
                    self.audio(AudioCmd::Beeps { count: 10, on_ms: 50, off_ms: 50 });
                }
                self.trigger(AlarmKind::Fire, 0, true, false, now);
            }
            Key::Aux => {
                if m == Model::Vista20p {
                    // Authentic VISTA-20P keypad Aux/Medical panic is fixed pseudo-zone 96 (*56 ZT 08 by default).
                    self.vista_panic_trigger(1, 96, 8, now);
                    return;
                }
                if m == Model::Pc1832 && !self.ee.toggle(m, "kp074", 2) {
                    self.error_tone();
                    return;
                }
                self.audio(AudioCmd::Beeps { count: 10, on_ms: 50, off_ms: 50 });
                self.trigger(AlarmKind::Medical, 0, false, false, now);
            }
            Key::Panic => {
                if m == Model::Vista20p {
                    // Authentic VISTA-20P keypad Police panic is fixed pseudo-zone 99 (*56 ZT 07 audible by default).
                    self.vista_panic_trigger(2, 99, 7, now);
                    return;
                }
                if m == Model::Pc1832 && !self.ee.toggle(m, "kp074", 3) {
                    self.error_tone();
                    return;
                }
                let audible = match m {
                    Model::Pc1550 => self.ee.toggle(m, "12", 6),
                    Model::Pc1832 | Model::Vista20p => self.ee.toggle(m, "015", 2),
                };
                let feedback = match m {
                    Model::Pc1550 => self.ee.toggle(m, "14", 5),
                    Model::Pc1832 | Model::Vista20p => audible,
                };
                if feedback {
                    self.beeps(3);
                }
                self.trigger(AlarmKind::Panic, 0, audible, false, now);
            }
            _ => {}
        }
    }

    pub fn face_check_entry(&self, now: Instant) -> Option<Instant> {
        if self.panel_link != PanelLink::Independent || !self.face_disarm || self.armed.is_none()
            || self.alarms.iter().any(|alarm| !alarm.silenced)
        {
            return None;
        }
        self.entry.as_ref()
            .filter(|entry| !entry.exit_fault && now < entry.started + entry.dur)
            .map(|entry| entry.started)
    }

    /// A matched face completed this entry delay's head-turn check.
    pub fn face_verified(&mut self, name: &str, entry: Instant, now: Instant) -> bool {
        if self.face_check_entry(now) != Some(entry) {
            return false;
        }
        let master = match self.model {
            Model::Pc1550 => 1,
            Model::Pc1832 => 40,
            Model::Vista20p => 2,
        };
        self.log(EvKind::Disarm, format!("Disarmed after a head-turn check for {}", name));
        if self.model == Model::Vista20p {
            self.vista_mode = VistaKp::Normal;
            self.buf.clear();
            self.vista_off("02", master, now);
        } else {
            self.disarm(master, now);
        }
        true
    }

    // ----- the clock tick -----

    pub fn tick(&mut self, now: Instant, wall_ms: i64) {
        if self.ha_pending_stay.as_ref().is_some_and(|(at, _)| now >= *at) {
            if let Some((_, command)) = self.ha_pending_stay.take() {
                self.out.push(Out::HaPanelCmd(command));
            }
        }
        self.vista_wall_ms = wall_ms;
        self.tick_vista(now, wall_ms);
        if self.armed.map_or(false, |a| a.reactivate_at.map_or(false, |t| now >= t)) {
            self.finish_reactivate(now);
        }
        if let Some(h) = self.held {
            if !h.fired && now.saturating_duration_since(h.since).as_millis() >= self.model.hold_ms() {
                self.held = Some(HeldKey { fired: true, ..h });
                self.hold_complete(h.key, now);
                self.dirty = true;
            }
        }
        // Lockstep Exit & Entry Delay with linked Two-Way Home Assistant panel:
        // while the real panel is actively in `arming` (exit delay) or `pending` (entry delay)
        // and reachable, hold RoomGuard in exit/entry delay until the real panel transitions,
        // preventing premature arming or early alarms when panel timers differ.
        let exit_done = !self.exit_waits_for_physical_panel()
            && self.exit_deadline().is_some_and(|deadline| now >= deadline);
        if exit_done {
            self.finish_exit(now);
        }
        let ha_holding_entry = self.panel_link == PanelLink::TwoWay
            && self.physical_state == Some(AlarmState::Pending)
            && self.physical_unavailable_since.is_none();
        let entry_done = if ha_holding_entry {
            None
        } else {
            self.entry.as_ref().map(|e| (now >= e.started + e.dur, e.zone, e.followers.clone()))
        };
        if let Some((true, zone, followers)) = entry_done {
            self.entry = None;
            let audible = self.cfg(zone as usize).audible;
            self.trigger(AlarmKind::Burglary, zone, audible, false, now);
            for f in followers {
                let a = self.cfg(f as usize).audible;
                self.trigger(AlarmKind::Burglary, f, a, false, now);
            }
        }
        if let Some((_, started)) = self.cross_zone_pending {
            if now >= started + Duration::from_secs(self.cross_zone_secs()) {
                self.cross_zone_pending = None;
            }
        }
        if self.mem_flash_until.map_or(false, |t| now >= t) {
            self.mem_flash_until = None;
            self.dirty = true;
        }
        if self.temp_msg.as_ref().map_or(false, |m| now >= m.2) {
            self.temp_msg = None;
            self.dirty = true;
        }
        if self.cmd_out_active.map_or(false, |(_, t)| now >= t) {
            self.cmd_out_active = None;
            self.dirty = true;
        }
        if self.pc1832_blank_wake && now.saturating_duration_since(self.last_key_at).as_secs() >= 30 {
            self.pc1832_blank_wake = false;
            self.buf.clear();
            self.dirty = true;
        }
        if !self.buf.is_empty() && now.saturating_duration_since(self.last_key_at).as_secs() >= 10 {
            self.buf.clear();
            self.dirty = true;
        }
        let idle = now.saturating_duration_since(self.last_key_at).as_secs();
        if idle >= 120 && !matches!(self.kp, KpMode::Normal) {
            if self.is_programming() {
                self.exit_programming();
            }
            self.kp = KpMode::Normal;
        }
        self.update_troubles(now);
        self.auto_arm_tick(now, wall_ms);
        if self.walk_test && self.armed.is_some() {
            self.walk_test = false;
        }
        let s = self.sounder_wanted(now);
        if s != self.sounder_sent {
            self.sounder_sent = s;
            self.audio(AudioCmd::Sounder(s));
        }
        let b = self.bell_wanted(now);
        if b != self.bell_sent {
            self.bell_sent = b;
            self.audio(AudioCmd::Bell(b));
            self.dirty = true;
        }
    }

    fn update_troubles(&mut self, now: Instant) {
        let i = self.inputs;
        let mut t = 0u32;
        if i.battery_low {
            t |= tb::LOW_BATT;
        }
        if !i.ac_ok && !(self.model == Model::Pc1550 && self.ee.toggle(self.model, "32", 1)) {
            t |= tb::AC;
        }
        if !i.audio_ok {
            t |= tb::BELL;
        }
        if i.ftc {
            t |= tb::FTC;
        }
        if self.model == Model::Pc1550 {
            let fire_trouble = (1..=self.n()).any(|z| {
                self.cfg(z).kind.is_fire() && (self.zones[z - 1].fault || self.zones[z - 1].tamper)
            });
            if fire_trouble {
                t |= tb::FIRE_LOOP;
            }
        }
        if self.model == Model::Pc1832 && i.net_watch && !i.net_ok {
            t |= tb::TLM;
        }
        // Both panels report a camera that's offline or covered. On the
        // PowerSeries these are its real zone fault and tamper troubles. The
        // PC1550 has no such troubles, so RoomGuard adds them: the Trouble
        // light, the trouble beeps, and in [*][2] the camera's zone light
        // flashes while the six real trouble lights keep their meanings.
        if i.cam_enabled {
            if !i.cam_online {
                t |= tb::ZONE_FAULT;
            }
            if i.cam_covered {
                t |= tb::ZONE_TAMPER;
            }
        }
        if self.home_sensor_unavailable {
            t |= tb::HOME_SENSOR;
        }
        if self.lan_sensor_unavailable {
            t |= tb::LAN_SENSOR;
        }
        if i.input_device_lost {
            t |= tb::INPUT_DEVICE;
        }
        // Same supervision window as the sensors: a Home Assistant restart
        // isn't a trouble, an outage that outlasts it is.
        if self.physical_unavailable_since.is_some_and(|since| now.saturating_duration_since(since) >= crate::home_assistant::SUPERVISION_GRACE) {
            t |= tb::HOME_PANEL;
        }
        if t == self.troubles {
            if t & tb::AC != 0 && !self.ac_reported {
                let delay_min = self.ac_delay_mins();
                if self.ac_lost_at.map_or(false, |at| now.saturating_duration_since(at).as_secs() >= delay_min * 60) {
                    self.ac_reported = true;
                    self.report(ReportKind::Trouble, 301, 0, "AC power failure".to_string(), 0);
                }
            }
            return;
        }
        let new = t & !self.troubles;
        let gone = self.troubles & !t;
        for (bit, name) in trouble_names(self.model) {
            if new & bit != 0 {
                self.log(EvKind::Trouble, format!("Trouble: {}", name));
                if !matches!(bit, tb::AC | tb::INPUT_DEVICE) {
                    self.report(ReportKind::Trouble, trouble_cid(bit), 0, name.to_string(), 0);
                }
            }
            if gone & bit != 0 {
                self.log(EvKind::Restore, format!("Trouble restored: {}", name));
                if matches!(bit, tb::ZONE_FAULT | tb::ZONE_TAMPER | tb::BELL | tb::HOME_SENSOR | tb::HOME_PANEL | tb::LAN_SENSOR) {
                    self.report(ReportKind::Restore, trouble_cid(bit), 0, format!("{} cleared", name), 0);
                }
            }
        }
        if new & tb::AC != 0 {
            self.ac_lost_at = Some(now);
            self.ac_reported = false;
        }
        if gone & tb::AC != 0 {
            if self.ac_reported {
                self.report(ReportKind::Restore, 301, 0, "AC power restored".to_string(), 0);
            }
            self.ac_lost_at = None;
            self.ac_reported = false;
        }
        // New troubles start the trouble beeps again. AC loss stays quiet unless
        // PC1832 [018] Opt 8 (AC Trouble Beeps) is enabled.
        let ac_beeps = self.model == Model::Pc1832 && self.ee.toggle(self.model, "018", 8);
        if ac_beeps {
            self.trouble_ack &= !new;
        } else {
            self.trouble_ack &= !(new & !tb::AC);
            self.trouble_ack |= new & tb::AC;
        }
        // A computer peripheral is a local UI trouble, never a bell or
        // repeating keypad sound. Real sensor faults keep their normal sound.
        self.trouble_ack |= new & tb::INPUT_DEVICE;
        self.trouble_ack &= t;
        self.troubles = t;
        self.trouble_mem |= t;
        self.dirty = true;
    }

    pub fn trouble_list(&self) -> Vec<String> {
        trouble_names(self.model)
            .into_iter()
            .filter(|(bit, _)| self.troubles & bit != 0)
            .map(|(_, n)| n.to_string())
            .collect()
    }

    pub fn vista_trouble_details(&self) -> Vec<String> {
        if self.model != Model::Vista20p {
            return Vec::new();
        }
        let mut details = self.trouble_list();
        if self.armed.is_none() && self.exit.is_none() {
            for z in 1..=self.n() {
                let zone = self.zones[z - 1];
                if self.cfg(z).kind == ZoneKind::DayZone && zone.open && !zone.bypassed {
                    details.push(format!("Zone {:02} · {}", z, self.label(z)));
                }
            }
        }
        details
    }

    pub(crate) fn mute_alarm_kind(&self, kind: AlarmKind) -> bool {
        self.quiet_intrusion && matches!(kind, AlarmKind::Burglary | AlarmKind::Tamper)
    }

    fn sounder_wanted(&self, now: Instant) -> Pattern {
        if self.lockout_until.map_or(false, |t| now < t) {
            return Pattern::Off;
        }
        if self.all_on(now) || self.util_until.map_or(false, |t| now < t) {
            return Pattern::Steady;
        }
        let mut fire = false;
        let mut buzzer_alarm = false;
        for a in self.live_alarms(now).filter(|a| !self.mute_alarm_kind(a.kind)) {
            if a.kind.pulsed() && (a.audible || a.buzzer) {
                fire = true;
            } else if a.buzzer {
                buzzer_alarm = true;
            }
        }
        if fire || (self.physical_state == Some(AlarmState::Triggered) && self.ha_physical_fire) {
            if self.model == Model::Vista20p {
                // 6160V Fire alarm: loud pulsing Temporal-3 on keypad speaker.
                return Pattern::Beeps { on_ms: 500, off_ms: 500, count: 3, period_ms: 4000 };
            }
            return Pattern::Beeps { on_ms: 500, off_ms: 500, count: 1, period_ms: 1000 };
        }
        // Vista 6160V burglary alarm speaker: continuous slow alternating
        // two-tone hi-lo "dee-doo dee-doo" (~1960 Hz <-> ~1040 Hz, ~420 ms per tone),
        // muted for 10s if any key is pressed while external bell keeps ringing.
        if self.model == Model::Vista20p {
            // "LOUD, CONTINUOUS" in the user guide means it never pauses. A
            // recording of a real 6160 shows the sound itself: 1360 Hz and
            // 1019 Hz taking turns every 505 ms with no gap. Entering a code
            // quiets the keypad.
            let muted = self.vista_sounder_mute_until.map_or(false, |t| now < t);
            let burg = self
                .live_alarms(now)
                .any(|a| (a.audible || a.buzzer) && !a.kind.pulsed() && !self.mute_alarm_kind(a.kind))
                || (!self.quiet_intrusion && self.physical_state == Some(AlarmState::Triggered));
            if burg {
                return if muted { Pattern::Off } else { Pattern::HiLo { hi_hz: 1360, lo_hz: 1019, step_ms: 505 } };
            }
        }
        if buzzer_alarm {
            return Pattern::Steady;
        }
        if self.model == Model::Pc1832
            && self.ee.toggle(self.model, "018", 5)
            && self.bell_wanted(now) != BellPattern::Off
        {
            return Pattern::Steady;
        }
        if let Some(e) = &self.entry {
            let left = (e.started + e.dur).saturating_duration_since(now).as_secs_f32();
            if self.model == Model::Vista20p {
                // Slow beeping, then rapid beeping for the last ten seconds, as
                // a video of a real 6160 shows (the user guide only lists the
                // slow part). Coming home after an alarm beeps rapidly all the
                // way. The beeps stop once a code is in.
                if self.vista_entry_mute_until.is_some_and(|t| now < t) {
                    return Pattern::Off;
                }
                if self.memory_flag || left <= 10.0 {
                    // Measured: 90 ms on, 70 ms off.
                    return Pattern::Beeps { on_ms: 90, off_ms: 70, count: 1, period_ms: 160 };
                }
                // The same slow beeping as the exit warning: 500 ms on, 510 off.
                return Pattern::Beeps { on_ms: 500, off_ms: 0, count: 1, period_ms: 1010 };
            }
            let urgency = match self.model {
                Model::Pc1550 => self.ee.toggle(self.model, "34", 4),
                Model::Pc1832 | Model::Vista20p => true,
            };
            // On PC1832, wire status 0x0D (Entry Delay After Alarm) pulses the entry tone
            // immediately to warn the user that an alarm occurred while armed.
            let after_alarm = self.model == Model::Pc1832 && self.memory_flag;
            if after_alarm || (urgency && left <= 10.0) {
                // Both PC1550 (v4.1 [34] light 4) and PC1832 emit the pulsing
                // double-beep tone during the last 10 seconds (or opening after alarm): beep, beep, beeeep.
                return Pattern::ShortShortLong { short_ms: 94, gap_ms: 26, long_ms: 731 };
            }
            return Pattern::Steady;
        }
        if self.physical_state == Some(AlarmState::Pending) {
            let left = self
                .ha_pending_started
                .zip(self.ha_pending_expected)
                .map(|(st, dur)| (st + dur).saturating_duration_since(now).as_secs_f32());
            if self.model == Model::Vista20p {
                if self.vista_entry_mute_until.is_some_and(|t| now < t) {
                    return Pattern::Off;
                }
                if self.memory_flag || left.is_some_and(|l| l <= 10.0) {
                    return Pattern::Beeps { on_ms: 90, off_ms: 70, count: 1, period_ms: 160 };
                }
                return Pattern::Beeps { on_ms: 500, off_ms: 0, count: 1, period_ms: 1010 };
            }
            let urgency = match self.model {
                Model::Pc1550 => self.ee.toggle(self.model, "34", 4),
                Model::Pc1832 | Model::Vista20p => true,
            };
            if urgency && left.is_some_and(|l| l <= 10.0) {
                return Pattern::ShortShortLong { short_ms: 94, gap_ms: 26, long_ms: 731 };
            }
            return Pattern::Steady;
        }
        if let Some(ex) = &self.exit {
            let left = (ex.started + ex.dur).saturating_duration_since(now).as_secs_f32();
            match self.model {
                Model::Pc1550 => {
                    if self.ee.toggle(self.model, "34", 1) {
                        return if left <= 10.0 {
                            Pattern::Beeps { on_ms: 70, off_ms: 50, count: 3, period_ms: 996 }
                        } else {
                            Pattern::Beeps { on_ms: 70, off_ms: 0, count: 1, period_ms: 996 }
                        };
                    }
                }
                Model::Pc1832 => {
                    // [014] option 6 "Audible Exit with Urgency" (on from the
                    // factory): once a second, then three times a second for
                    // the last ten. Off is "Silent Exit Delay". Stay key arming
                    // stays silent unless [022] option 8 is on.
                    if !ex.silent && self.ee.toggle(self.model, "014", 6) {
                        // As recorded on a real PowerSeries keypad: one 70 ms beep
                        // every 996 ms, and for the last ten seconds a burst of
                        // three quick beeps each second ("3 times a second").
                        if left <= 10.0 {
                            return Pattern::Beeps { on_ms: 70, off_ms: 50, count: 3, period_ms: 996 };
                        }
                        return Pattern::Beeps { on_ms: 70, off_ms: 0, count: 1, period_ms: 996 };
                    }
                }
                Model::Vista20p => {
                    // Vista *37 Audible Exit Warning: 1 Hz single beeps (150ms ON / 850ms OFF),
                    // ramping to ~4 Hz urgency (100ms ON / 150ms OFF) in final 10s.
                    if !ex.silent && self.ee.entry_or(self.model, "37", 0, 1) != 0 {
                        if left <= 10.0 {
                            // The same rapid beeping as the end of the entry delay.
                            return Pattern::Beeps { on_ms: 90, off_ms: 70, count: 1, period_ms: 160 };
                        }
                        // Measured from a real 6160: 500 ms on, 510 ms off.
                        return Pattern::Beeps { on_ms: 500, off_ms: 0, count: 1, period_ms: 1010 };
                    }
                }
            }
        } else if self.physical_state == Some(AlarmState::Arming) && self.armed.is_none() {
            // Physical or Home Assistant panel is counting down exit delay.
            let left = self
                .ha_arming_started
                .zip(self.ha_arming_expected)
                .map(|((st, _), dur)| (st + dur).saturating_duration_since(now).as_secs_f32());
            let urgent = left.is_some_and(|l| l <= 10.0);
            match self.model {
                Model::Pc1550 => {
                    if self.ee.toggle(self.model, "34", 1) {
                        return if urgent {
                            Pattern::Beeps { on_ms: 70, off_ms: 50, count: 3, period_ms: 996 }
                        } else {
                            Pattern::Beeps { on_ms: 70, off_ms: 0, count: 1, period_ms: 996 }
                        };
                    }
                }
                Model::Pc1832 => {
                    let silent_stay = self.ha_arming_next_stay && !self.ee.toggle(self.model, "022", 8);
                    if !silent_stay && self.ee.toggle(self.model, "014", 6) {
                        return if urgent {
                            Pattern::Beeps { on_ms: 70, off_ms: 50, count: 3, period_ms: 996 }
                        } else {
                            Pattern::Beeps { on_ms: 70, off_ms: 0, count: 1, period_ms: 996 }
                        };
                    }
                }
                Model::Vista20p => {
                    if !self.ha_arming_next_stay && self.ee.entry_or(self.model, "37", 0, 1) != 0 {
                        return if urgent {
                            Pattern::Beeps { on_ms: 90, off_ms: 70, count: 1, period_ms: 160 }
                        } else {
                            Pattern::Beeps { on_ms: 500, off_ms: 0, count: 1, period_ms: 1010 }
                        };
                    }
                }
            }
        }
        if self.auto_pre.is_some() {
            return Pattern::Steady;
        }
        if self.model == Model::Vista20p && self.walk_test {
            // Test mode: "ONE SHORT BEEP about every 30 seconds", then a double
            // beep every 30 seconds for the last five minutes before it ends
            // itself at four hours.
            let late = self.vista_test_since.map_or(false, |t| now.saturating_duration_since(t).as_secs() >= 4 * 3600 - 300);
            return Pattern::Beeps { on_ms: 100, off_ms: 120, count: if late { 2 } else { 1 }, period_ms: 30_000 };
        }
        let unacked = self.troubles & !self.trouble_ack;
        let silent_troubles = match self.model {
            Model::Vista20p => !self.vista_trouble_sound,
            Model::Pc1832 => self.ee.toggle(self.model, "023", 7),
            Model::Pc1550 => false,
        };
        if unacked != 0 && !silent_troubles && self.armed.is_none() && !self.is_programming() {
            if self.model == Model::Vista20p {
                // "RAPID BEEPING: trouble (CHECK), system low battery, bell
                // failure." Any key silences it; the display stays.
                return Pattern::Beeps { on_ms: 90, off_ms: 70, count: 1, period_ms: 160 };
            }
            return Pattern::Beeps { on_ms: 100, off_ms: 120, count: 2, period_ms: 10_000 };
        }
        Pattern::Off
    }

    /// True only when RoomGuard's OWN local panel alarms/bell-test/exit-fault want the bell
    /// (excludes `ha_external_siren` so two-way HA siren sync never loops on itself).
    pub fn local_bell_active(&self, now: Instant) -> bool {
        if self.all_on(now) || self.walk_burst_until.map_or(false, |t| now < t) {
            return true;
        }
        if self
            .live_alarms(now)
            .any(|a| a.audible && !self.mute_alarm_kind(a.kind))
        {
            return true;
        }
        !self.quiet_intrusion && self.entry.as_ref().map_or(false, |e| e.exit_fault)
    }

    fn bell_wanted(&self, now: Instant) -> BellPattern {
        if self.all_on(now) || self.walk_burst_until.map_or(false, |t| now < t) {
            return BellPattern::Steady;
        }
        let mut fire = false;
        let mut co = false;
        let mut burg = false;
        for a in self.live_alarms(now) {
            if !a.audible || self.mute_alarm_kind(a.kind) {
                continue;
            }
            if a.kind.pulsed() {
                fire = true;
            } else if a.kind.is_co() {
                co = true;
            } else {
                burg = true;
            }
        }
        if fire {
            return match self.model {
                Model::Pc1832 => {
                    // [013] option 8: Temporal Three, otherwise standard pulsed.
                    if self.ee.toggle(self.model, "013", 8) {
                        BellPattern::Temporal3
                    } else {
                        BellPattern::Pulsed
                    }
                }
                Model::Pc1550 => {
                    // PC1550 [32] Light 6 ON = Standard Pulsed Fire, OFF = Temporal 3 Fire.
                    if self.ee.toggle(self.model, "32", 6) {
                        BellPattern::Pulsed
                    } else {
                        BellPattern::Temporal3
                    }
                }
                Model::Vista20p => BellPattern::Temporal3,
            };
        }
        if co {
            return BellPattern::Temporal4;
        }
        if burg {
            return BellPattern::Steady;
        }
        if !self.quiet_intrusion && self.entry.as_ref().map_or(false, |e| e.exit_fault) {
            return BellPattern::Steady;
        }
        if let Some(ext) = self.ha_external_siren {
            return ext;
        }
        if !self.quiet_intrusion
            && self.panel_link == PanelLink::TwoWay
            && self.physical_state == Some(AlarmState::Triggered)
        {
            if self.ha_physical_fire {
                return match self.model {
                    Model::Pc1832 => {
                        if self.ee.toggle(self.model, "013", 8) { BellPattern::Temporal3 } else { BellPattern::Pulsed }
                    }
                    Model::Pc1550 => {
                        if self.ee.toggle(self.model, "32", 6) { BellPattern::Pulsed } else { BellPattern::Temporal3 }
                    }
                    Model::Vista20p => BellPattern::Temporal3,
                };
            }
            return BellPattern::Steady;
        }
        BellPattern::Off
    }

    fn auto_arm_tick(&mut self, now: Instant, wall_ms: i64) {
        if self.following_panel {
            return;
        }
        if self.armed.is_some() || self.exit.is_some() {
            self.auto_pre = None;
            return;
        }
        let time = match self.model {
            Model::Pc1550 => {
                let v = self.ee.entry_or(self.model, "19", 0, 9999);
                if v >= 2400 || v % 100 >= 60 {
                    None
                } else {
                    Some(((v / 100) as u8, (v % 100) as u8))
                }
            }
            Model::Pc1832 | Model::Vista20p => self.auto_arm_hm,
        };
        let Some((hh, mm)) = time else {
            return;
        };
        if !self.auto_arm {
            return;
        }
        if let Some(pre) = self.auto_pre {
            let elapsed = now.saturating_duration_since(pre).as_secs();
            let bell_bursts = match self.model {
                Model::Pc1550 => !self.ee.toggle(self.model, "32", 2),
                Model::Pc1832 => self.ee.toggle(self.model, "014", 2),
                Model::Vista20p => false,
            };
            if bell_bursts && self.auto_last_squawk.map_or(true, |t| now.saturating_duration_since(t).as_secs() >= 10) {
                self.auto_last_squawk = Some(now);
                self.squawk(1);
            }
            if elapsed >= 60 {
                self.auto_pre = None;
                if self.ready() {
                    self.arm(ArmHow::Auto, 0, now);
                } else {
                    self.log(EvKind::Info, "Auto arm cancelled because a zone is open");
                    if self.model == Model::Pc1832 {
                        self.temp("System Has", "Failed to Arm", 4000);
                    }
                }
            }
            return;
        }
        let lp = util::parts(wall_ms + self.clock_offset_ms);
        if lp.hour == hh as u32 && lp.minute == mm as u32 && self.auto_done_day != Some(lp.ordinal) {
            self.auto_done_day = Some(lp.ordinal);
            self.auto_pre = Some(now);
            self.auto_last_squawk = None;
            self.log(EvKind::Info, "Auto arm in one minute");
            self.dirty = true;
        }
    }

    // ----- what the interface shows -----

    pub fn hold_progress(&self, now: Instant) -> Option<(Key, f32)> {
        self.held.filter(|h| !h.fired).map(|h| {
            let p = now.saturating_duration_since(h.since).as_millis() as f32 / self.model.hold_ms() as f32;
            (h.key, p.min(1.0))
        })
    }

    /// When a camera zone is open because of the camera itself. A real PC1550
    /// has no zone tamper or fault trouble, so a covered camera shows on its
    /// keypad as an open zone, exactly like a cut wire. This says why.
    pub fn camera_note(&self, z: usize) -> &'static str {
        let cam = self.camera_zone.get(z.wrapping_sub(1)).copied().unwrap_or(false);
        if !cam || !self.inputs.cam_enabled {
            ""
        } else if self.inputs.cam_covered {
            "Camera blocked"
        } else if !self.inputs.cam_online {
            "Camera offline"
        } else {
            ""
        }
    }

    pub fn zone_views(&self) -> Vec<ZoneView> {
        (1..=self.n())
            .map(|z| {
                let r = self.zones[z - 1];
                ZoneView {
                    num: z as u8,
                    label: self.label(z),
                    kind: self.cfg(z).kind,
                    open: r.open,
                    bypassed: r.bypassed,
                    auto_bypass: r.auto_bypass,
                    alarm: r.alarm,
                    tamper: r.tamper,
                    fault: r.fault,
                    camera: self.camera_zone.get(z - 1).copied().unwrap_or(false),
                    note: self.camera_note(z).to_string(),
                }
            })
            .collect()
    }

    pub fn status(&self, now: Instant) -> (StatusKind, String, String) {
        if self.lockout_until.map_or(false, |t| now < t) {
            let left = self.lockout_until.map(|t| t.saturating_duration_since(now).as_secs()).unwrap_or(0);
            return (StatusKind::Lockout, "Keypad locked".into(), format!("Too many wrong codes. {} min left", left / 60 + 1));
        }
        if let KpMode::Program(p) = &self.kp {
            let what = match &p.section {
                Some(s) => format!("Section [{}]", s.trim_start_matches("kp")),
                None => "Waiting for a section number".to_string(),
            };
            return (StatusKind::Program, "Installer programming".into(), what);
        }
        if matches!(self.vista_mode, VistaKp::ZoneList(_)) {
            return (StatusKind::Program, "Installer programming".into(), "Zone lists (*81)".into());
        }
        if let VistaKp::Program { field, .. } = &self.vista_mode {
            let what = match field {
                Some(f) => format!("Field *{}", f),
                None => "Enter *field or *99 to exit".to_string(),
            };
            return (StatusKind::Program, "Installer programming".into(), what);
        }
        if let Some(a) = self.live_alarms(now).next() {
            let where_ = if a.zone == 0 { "Keypad".to_string() } else { format!("Zone {} {}", a.zone, self.label(a.zone as usize)) };
            return (StatusKind::Alarm, format!("{} alarm", a.kind.label()), where_);
        }
        if let Some((status, title)) = self.physical_phase() {
            if status == StatusKind::Alarm {
                if let Some(&z) = self.ha_physical_alarm_zones.first() {
                    let more = if self.ha_physical_alarm_zones.len() > 1 {
                        format!(" (+{} more)", self.ha_physical_alarm_zones.len() - 1)
                    } else {
                        String::new()
                    };
                    let kind_lbl = if self.ha_physical_fire || self.cfg(z as usize).kind.is_fire() {
                        "Fire alarm"
                    } else {
                        title
                    };
                    return (status, kind_lbl.into(), format!("Zone {:02} {}{}", z, self.label(z as usize), more));
                }
            }
            if status == StatusKind::Exit {
                if let Some(((st, _), dur)) = self.ha_arming_started.zip(self.ha_arming_expected) {
                    let rem = (st + dur).saturating_duration_since(now);
                    let left = (rem.as_millis().saturating_add(999) / 1000) as u64;
                    let detail = if left == 0 {
                        "Waiting for Home Assistant to confirm arming".to_string()
                    } else {
                        format!("{}:{:02} to leave (synced)", left / 60, left % 60)
                    };
                    return (status, "Exit delay".into(), detail);
                }
            }
            if status == StatusKind::Entry {
                if let Some((st, dur)) = self.ha_pending_started.zip(self.ha_pending_expected) {
                    let rem = (st + dur).saturating_duration_since(now);
                    let left = (rem.as_millis().saturating_add(999) / 1000) as u64;
                    let detail = if left == 0 {
                        "Waiting for linked panel".to_string()
                    } else {
                        format!("{} s to enter a code (synced)", left)
                    };
                    return (status, "Entry delay".into(), detail);
                }
            }
            return (status, title.into(), "Check the physical keypad".into());
        }
        if self.ha_external_siren.is_some() {
            let who = self
                .ha_external_siren_label
                .as_deref()
                .map(|n| format!("{n} (Home Assistant)"))
                .unwrap_or_else(|| "Triggered from Home Assistant".to_string());
            return (StatusKind::Alarm, "External siren active".into(), who);
        }
        if let Some(e) = &self.entry {
            let rem = (e.started + e.dur).saturating_duration_since(now);
            let left = (rem.as_millis().saturating_add(999) / 1000) as u64;
            return (StatusKind::Entry, "Entry delay".into(), format!("{} s to enter a code. Zone {} {}", left, e.zone, self.label(e.zone as usize)));
        }
        if let Some(deadline) = self.exit_deadline() {
            let remaining = deadline.saturating_duration_since(now);
            let detail = if remaining.is_zero() {
                if self.exit_waits_for_physical_panel() {
                    "Waiting for Home Assistant to confirm arming".to_string()
                } else {
                    "Finishing arming…".to_string()
                }
            } else {
                let left = remaining.as_nanos().div_ceil(1_000_000_000);
                format!("{}:{:02} to leave", left / 60, left % 60)
            };
            return (StatusKind::Exit, "Exit delay".into(), detail);
        }
        if let Some(a) = &self.armed {
            let title = match (self.physical_state, a.mode, a.no_entry) {
                (Some(state @ (AlarmState::Stay | AlarmState::StayInstant | AlarmState::Away | AlarmState::AwayMax | AlarmState::Night | AlarmState::Vacation | AlarmState::CustomBypass)), _, _) =>
                    state.label(),
                (_, _, true) => "Armed, no entry delay",
                (_, ArmMode::Stay, false) => "Armed stay",
                (_, ArmMode::Away, false) => "Armed away",
            };
            let detail = if self.memory_flag {
                "An alarm happened while armed"
            } else if self.inputs.cam_enabled && self.inputs.cam_covered {
                "The camera's view is blocked"
            } else if self.inputs.cam_enabled && !self.inputs.cam_online {
                "The camera stopped sending pictures"
            } else if a.mode == ArmMode::Stay && self.zones.iter().any(|z| z.auto_bypass) {
                "Perimeter armed, interior zones off"
            } else {
                "Watching the room"
            };
            return (StatusKind::Armed, title.into(), detail.into());
        }
        if self.vista_waiting_for_alarm_clear() {
            let status = if self.ready() { StatusKind::Ready } else { StatusKind::NotReady };
            return (status, "Disarmed · Alarm memory".into(), "Enter code + OFF (1) again to clear".into());
        }
        let open = self.open_zones();
        if !open.is_empty() {
            let z = open[0] as usize;
            let more = if open.len() > 1 { format!(" and {} more", open.len() - 1) } else { String::new() };
            let why = match self.camera_note(z) {
                "Camera blocked" => " because the camera's view is blocked",
                "Camera offline" => " because the camera stopped sending pictures",
                _ => "",
            };
            if self.ready() {
                return (
                    StatusKind::Ready,
                    "Ready (Force Arm)".into(),
                    format!("Zone {} {} is open (force-armable){}", z, self.label(z), more),
                );
            }
            return (StatusKind::NotReady, "Not ready".into(), format!("Zone {} {} is open{}{}", z, self.label(z), why, more));
        }
        let troubles = self.trouble_list();
        let detail = if !troubles.is_empty() {
            format!("Trouble: {}", troubles.join(", "))
        } else if self.memory_flag {
            "Alarm in memory".to_string()
        } else {
            "All zones closed".to_string()
        };
        (StatusKind::Ready, "Ready to arm".into(), detail)
    }
}

/// The trouble types, in the order each keypad numbers them.
pub fn trouble_names(model: Model) -> Vec<(u32, &'static str)> {
    match model {
        Model::Pc1550 => vec![
            (tb::LOW_BATT, "Low battery"),
            (tb::AC, "AC failure"),
            (tb::BELL, "Bell circuit fuse"),
            (tb::FTC, "Failure to communicate"),
            (tb::FIRE_LOOP, "Fire circuit trouble"),
            (tb::CLOCK, "Loss of time"),
            (tb::ZONE_FAULT, "Camera offline"),
            (tb::ZONE_TAMPER, "Camera view blocked"),
            (tb::HOME_SENSOR, "Home Assistant sensor unavailable"),
            (tb::LAN_SENSOR, "Network camera unavailable"),
            (tb::HOME_PANEL, "Physical panel link unavailable"),
            (tb::INPUT_DEVICE, "Keyboard or mouse disconnected"),
        ],
        Model::Pc1832 | Model::Vista20p => vec![
            (tb::LOW_BATT, "Low battery"),
            (tb::BELL, "Bell circuit"),
            (tb::AC, "AC failure"),
            (tb::TLM, "Telephone line"),
            (tb::FTC, "Failure to communicate"),
            (tb::ZONE_FAULT, "Zone fault"),
            (tb::ZONE_TAMPER, "Zone tamper"),
            (tb::HOME_SENSOR, "Home Assistant sensor unavailable"),
            (tb::LAN_SENSOR, "Network camera unavailable"),
            (tb::HOME_PANEL, "Physical panel link unavailable"),
            (tb::INPUT_DEVICE, "Keyboard or mouse disconnected"),
            (tb::CLOCK, "Loss of time"),
        ],
    }
}

fn trouble_cid(bit: u32) -> u16 {
    match bit {
        tb::LOW_BATT => 302,
        tb::AC => 301,
        tb::BELL => 321,
        tb::FTC => 354,
        tb::TLM => 351,
        tb::FIRE_LOOP => 373,
        tb::ZONE_FAULT | tb::HOME_SENSOR | tb::LAN_SENSOR => 380,
        tb::HOME_PANEL => 356,
        tb::ZONE_TAMPER => 383,
        _ => 300,
    }
}
