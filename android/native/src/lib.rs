//! Android bindings for the production panel logic and audio synthesizer.
#![allow(dead_code)]

mod audio;
mod engine;
mod ha;
#[path = "../../../src/panel_util.rs"]
mod panel_util;

mod util {
    pub use crate::panel_util::*;
    pub fn log(_: &str) {}
}

mod home_assistant {
    pub use crate::engine::link::*;
}

use std::sync::{Mutex, MutexGuard};
use std::time::Instant;

use jni::{JNIEnv, objects::{JClass, JObject, JShortArray, JString}, sys::{jboolean, jint, jlong, jstring}};
use serde_json::{json, Value};

use audio::{AudioCmd, BellPattern, KeypadCue, Pattern, synth::Synth};
use engine::{panel::{HaPanelCmd, Out, Panel, PanelSave}, types::{ArmMode, Key, Led, Model, SirenModel, master_slot, voice_for}};
use home_assistant::{AlarmState, PanelLink};

const RATE: usize = 48000;

struct State {
    panel: Panel,
    synth: Synth,
    frames: Vec<i16>,
    lease: usize,
    pattern: Pattern,
    bell: BellPattern,
    show_siren: bool,
    buzzer: u8,
    voice_level: u8,
    memo: Option<Instant>,
    memo_action: Option<&'static str>,
}

impl State {
    fn new(model: Model, saved: &str, labels: Vec<String>) -> Self {
        let saved = serde_json::from_str(saved).unwrap_or_else(|_| PanelSave::fresh(model));
        let mut panel = Panel::new(model, saved, labels, "You".into(), false, Instant::now());
        panel.inputs.cam_enabled = false;
        let mut synth = Synth::new(RATE as f32);
        synth.apply(AudioCmd::Voice(voice_for(model)));
        synth.apply(AudioCmd::Volumes { master: 0.85, siren: 0.65, keypad: 0.9, line: 0.0 });
        synth.apply(AudioCmd::BuzzerLevel(panel.buzzer));
        synth.apply(AudioCmd::VoiceLevel(panel.vista_voice_level));
        Self { panel, synth, frames: Vec::new(), lease: 0, pattern: Pattern::Off,
            bell: BellPattern::Off, show_siren: false, buzzer: 255, voice_level: 255, memo: None, memo_action: None }
    }

    fn play(&mut self, cmd: AudioCmd) {
        match &cmd {
            AudioCmd::Bell(value) => {
                self.bell = *value;
                if !self.show_siren { return; }
            }
            AudioCmd::Squawk(_) if !self.show_siren => return,
            AudioCmd::Sounder(value) => self.pattern = *value,
            AudioCmd::Silence => {
                self.lease = 0;
                self.pattern = Pattern::Off;
                self.bell = BellPattern::Off;
                self.synth.apply(cmd);
                return;
            }
            _ => {}
        }
        // The audio output can sleep after short tones, speech and siren decay.
        let seconds = if matches!(cmd, AudioCmd::Bell(_)) { 5 } else { 1 };
        self.lease = self.lease.max(seconds * RATE);
        self.synth.apply(cmd);
    }

    fn siren(&mut self, enabled: bool) {
        if self.show_siren == enabled { return; }
        self.show_siren = enabled;
        self.synth.apply(AudioCmd::Bell(if enabled { self.bell } else { BellPattern::Off }));
        self.lease = self.lease.max(RATE);
    }

    fn audio_pending(&self) -> bool {
        self.lease > 0 || self.synth.keypad_audio_pending() || self.pattern != Pattern::Off || (self.show_siren && self.bell != BellPattern::Off)
    }

    fn tick(&mut self) -> Value {
        let now = Instant::now();
        let wall = util::now_ms();
        self.panel.tick(now, wall);
        let mut home_commands = Vec::new();
        for effect in std::mem::take(&mut self.panel.out) {
            match effect {
                Out::Audio(cmd) => self.play(cmd),
                Out::Memo(audio::memo::Command::Record(id)) => {
                    self.memo = Some(id);
                    self.memo_action = Some("record");
                }
                Out::Memo(audio::memo::Command::Stop(id)) if self.memo == Some(id) => self.memo_action = Some("stop"),
                Out::Memo(audio::memo::Command::Cancel) => {
                    self.memo = None;
                    self.memo_action = Some("cancel");
                }
                Out::HaPanelCmd(HaPanelCmd::Disarm { code }) =>
                    home_commands.push(json!({"service":"alarm_disarm", "code":code})),
                Out::HaPanelCmd(HaPanelCmd::Arm { mode, night, no_entry, code }) => {
                    let service = if night { "alarm_arm_night" } else if mode == ArmMode::Stay { "alarm_arm_home" } else { "alarm_arm_away" };
                    home_commands.push(json!({"service":service, "code":code, "unsupported":no_entry && !night}));
                }
                _ => {}
            }
        }
        if self.buzzer != self.panel.buzzer {
            self.buzzer = self.panel.buzzer;
            self.synth.apply(AudioCmd::BuzzerLevel(self.buzzer));
        }
        if self.voice_level != self.panel.vista_voice_level {
            self.voice_level = self.panel.vista_voice_level;
            self.synth.apply(AudioCmd::VoiceLevel(self.voice_level));
        }
        if self.pattern != self.panel.sounder_sent { self.play(AudioCmd::Sounder(self.panel.sounder_sent)); }
        if self.bell != self.panel.bell_sent { self.play(AudioCmd::Bell(self.panel.bell_sent)); }
        let panel = &self.panel;
        let (status, title, detail) = panel.status(now);
        let (lcd, cursor, lights) = match panel.model {
            Model::Pc1550 => ([String::new(), String::new()], None, [Led::Off; 4]),
            Model::Pc1832 => {
                let lcd = panel.lcd_1832(now, wall);
                (lcd.lines, lcd.cursor, panel.leds_5500(now))
            }
            Model::Vista20p => {
                let lcd = panel.lcd_vista(now, wall);
                (lcd.lines, lcd.cursor, panel.leds_vista())
            }
        };
        let backlight = match panel.model {
            Model::Pc1832 if !panel.ee.toggle(Model::Pc1832, "016", 5) || panel.is_blanked_1832(now) => 0.0,
            Model::Vista20p if !panel.vista_backlight(now) => 0.30,
            _ => panel.brightness as f32 / 9.0,
        };
        let deadline = panel.entry.as_ref().map(|e| e.started + e.dur)
            .or_else(|| panel.display_exit_deadline());
        json!({
            "model": panel.model, "status": status, "title": title, "detail": detail, "armed": panel.is_on(),
            "protection_active": panel.protection_active(now),
            "lcd": lcd, "lcd_cursor": cursor, "lcd_leds": lights,
            "leds": if panel.model == Model::Pc1550 { panel.leds_1550(now) } else { [Led::Off; 11] },
            "all_on": panel.all_on(now), "backlight": backlight, "contrast": panel.contrast as f32 / 9.0,
            "remaining_ms": deadline.map(|end| end.saturating_duration_since(now).as_millis() as u64),
            "zones": panel.zone_views(), "hint": panel.hint(), "memo_action": self.memo_action.take(),
            "home_commands": home_commands,
            "hold": panel.hold_progress(now).map(|(key, fraction)| (key_number(key), fraction))
        })
    }
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_startHome(mut env: JNIEnv, _: JClass, url: JString, token: JString) -> jlong {
    let link = ha::Link::start(read(&mut env, &url), read(&mut env, &token));
    Box::into_raw(Box::new(link)) as jlong
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_stopHome(_: JNIEnv, _: JClass, handle: jlong) {
    unsafe { drop(Box::from_raw(handle as *mut ha::Link)) };
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_homeSnapshot(mut env: JNIEnv, _: JClass, handle: jlong,
    revision: jlong, selected: JString, sensors: JString, inventory: jboolean) -> jstring {
    let link = unsafe { &*(handle as *const ha::Link) };
    let selected = read(&mut env, &selected);
    let sensors = read(&mut env, &sensors);
    let value = link.snapshot(revision as u64, inventory != 0, &selected, &sensors)
        .map(|v| v.to_string()).unwrap_or_default();
    string(&env, value)
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_homeCommand(mut env: JNIEnv, _: JClass, handle: jlong,
    entity: JString, service: JString, code: JString) -> jboolean {
    let link = unsafe { &*(handle as *const ha::Link) };
    u8::from(link.command(read(&mut env, &entity), read(&mut env, &service), read(&mut env, &code)))
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_applyHome(mut env: JNIEnv, _: JClass, handle: jlong,
    online: jboolean, controls: jboolean, declined: jboolean, update: JString) {
    let now = Instant::now();
    let mut state = state(handle);
    let panel = &mut state.panel;
    let remote: Value = parsed(&mut env, &update).unwrap_or_default();
    panel.set_panel_link(if controls != 0 { PanelLink::TwoWay } else { PanelLink::FollowOnly }, now);
    panel.ha_zone_mirror_only = true;
    if declined != 0 {
        panel.ha_outbound_until = None;
        panel.ha_expect = None;
    }
    let alarm = (online != 0).then(|| remote["state"].as_str().and_then(AlarmState::parse)).flatten();
    let next = remote["next_state"].as_str().and_then(AlarmState::parse);
    panel.sync_physical_panel_meta(alarm, next, remote["delay"].as_u64(), remote["elapsed"].as_u64(), online != 0, now);
}

fn model(value: i32) -> Model {
    match value { 0 => Model::Pc1550, 1 => Model::Pc1832, _ => Model::Vista20p }
}

fn key_number(key: Key) -> u8 {
    match key {
        Key::Digit(n) => n, Key::Star => 10, Key::Hash => 11, Key::Fire => 12, Key::Aux => 13, Key::Panic => 14,
        Key::Left => 15, Key::Right => 16, Key::Stay => 17, Key::Away => 18, Key::Chime => 19, Key::Reset => 20, Key::Exit => 21,
    }
}

fn key(value: i32) -> Option<Key> {
    Some(match value {
        0..=9 => Key::Digit(value as u8), 10 => Key::Star, 11 => Key::Hash, 12 => Key::Fire, 13 => Key::Aux,
        14 => Key::Panic, 15 => Key::Left, 16 => Key::Right, 17 => Key::Stay, 18 => Key::Away,
        19 => Key::Chime, 20 => Key::Reset, 21 => Key::Exit, _ => return None,
    })
}

fn read(env: &mut JNIEnv, value: &JString) -> String {
    env.get_string(value).map(|s| s.into()).unwrap_or_default()
}
fn parsed<T: serde::de::DeserializeOwned>(env: &mut JNIEnv, value: &JString) -> Option<T> {
    serde_json::from_str(&read(env, value)).ok()
}
fn string(env: &JNIEnv, value: String) -> jstring {
    env.new_string(value).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut())
}
fn state<'a>(handle: jlong) -> MutexGuard<'a, State> {
    // Java owns the handle and joins its audio worker before destroying it.
    let state = unsafe { &*(handle as *const Mutex<State>) };
    state.lock().unwrap_or_else(|e| e.into_inner())
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_create(mut env: JNIEnv, _: JClass, which: jint, saved: JString, labels: JString) -> jlong {
    let saved = read(&mut env, &saved);
    let labels = parsed(&mut env, &labels).unwrap_or_default();
    Box::into_raw(Box::new(Mutex::new(State::new(model(which), &saved, labels)))) as jlong
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_destroy(_: JNIEnv, _: JClass, handle: jlong) {
    unsafe { drop(Box::from_raw(handle as *mut Mutex<State>)) };
}

// A status check must not advance the panel or drain pending Home Assistant commands.
#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_active(_: JNIEnv, _: JClass, handle: jlong) -> jboolean {
    u8::from(state(handle).panel.protection_active(Instant::now()))
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_snapshot(env: JNIEnv, _: JClass, handle: jlong) -> jstring {
    string(&env, state(handle).tick().to_string())
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_save(env: JNIEnv, _: JClass, handle: jlong) -> jstring {
    let value = serde_json::to_string(&state(handle).panel.to_save(true)).unwrap_or_default();
    string(&env, value)
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_key(_: JNIEnv, _: JClass, handle: jlong, value: jint, down: jboolean) {
    if let Some(key) = key(value) { state(handle).panel.key(key, down != 0, Instant::now()); }
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_toggleZone(_: JNIEnv, _: JClass, handle: jlong, value: jint) {
    let mut state = state(handle);
    if let Ok(index) = usize::try_from(value) {
        if index < state.panel.n() {
            let open = state.panel.zones[index].open;
            state.panel.set_zone(index + 1, !open, false, false, Instant::now());
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_configure(mut env: JNIEnv, _: JClass, handle: jlong, labels: JString) {
    if let Some(labels) = parsed(&mut env, &labels) { state(handle).panel.labels = labels; }
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_changeCode(mut env: JNIEnv, _: JClass, handle: jlong, old: JString, next: JString) -> jboolean {
    let mut state = state(handle);
    let slot = master_slot(state.panel.model);
    let old = read(&mut env, &old);
    let next = read(&mut env, &next);
    if state.panel.protection_active(Instant::now()) || next.len() != state.panel.code_len() || !next.bytes().all(|b| b.is_ascii_digit())
        || state.panel.match_code(&old).as_deref() != Some(slot) { return 0; }
    state.panel.ee.set_code(slot, &next);
    1
}

fn remote_voice_level(packet: &Value) -> u8 {
    packet["voice_level"].as_u64().unwrap_or(3).min(7) as u8
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_audioRemote(mut env: JNIEnv, _: JClass, handle: jlong, which: jint,
    level: jint, siren_enabled: jboolean, remote: JString) {
    let mut state = state(handle);
    let packet: Value = parsed(&mut env, &remote).unwrap_or_default();
    state.siren(siren_enabled != 0);
    let panel_model = model(which);
    state.synth.apply(AudioCmd::Voice(voice_for(panel_model)));
    state.synth.apply(AudioCmd::BuzzerLevel(level.clamp(0, 20) as u8));
    state.synth.apply(AudioCmd::VoiceLevel(remote_voice_level(&packet)));
    if let Ok(siren) = serde_json::from_value::<SirenModel>(packet["siren"].clone()) {
        state.synth.apply(AudioCmd::Siren { model: siren, warble: true });
    }
    if let Ok(pattern) = serde_json::from_value::<Pattern>(packet["sounder"].clone()) {
        if state.pattern != pattern { state.play(AudioCmd::Sounder(pattern)); }
    }
    if let Ok(bell) = serde_json::from_value::<BellPattern>(packet["bell"].clone()) {
        if state.bell != bell { state.play(AudioCmd::Bell(bell)); }
    }
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_siren(_: JNIEnv, _: JClass, handle: jlong, enabled: jboolean) -> jboolean {
    let mut state = state(handle);
    state.siren(enabled != 0);
    u8::from(state.audio_pending())
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_audioEvent(mut env: JNIEnv, _: JClass, handle: jlong, message: JString) {
    let Some(event) = parsed::<Value>(&mut env, &message) else { return; };
    let mut state = state(handle);
    let cmd = if event == "Key" { Some(AudioCmd::KeyBeep) }
    else if event == "Silence" { Some(AudioCmd::Silence) }
    else if let Ok(cue) = serde_json::from_value::<KeypadCue>(event) { Some(cue.into_cmd()) }
    else { None };
    if let Some(cmd) = cmd { state.play(cmd); }
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_render(env: JNIEnv, _: JClass, handle: jlong, target: JShortArray) -> jint {
    let Ok(length) = env.get_array_length(&target) else { return 0; };
    let mut state = state(handle);
    if length <= 0 || !state.audio_pending() {
        return 0;
    }
    let length = (length as usize).min(4096);
    // Let the last buffered samples reach the speaker before releasing AudioTrack.
    if state.synth.keypad_audio_pending() {
        state.lease = state.lease.max(RATE / 5);
    }
    state.lease = state.lease.saturating_sub(length);
    state.frames.clear();
    for _ in 0..length {
        let sample = state.synth.next();
        state.frames.push((sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
    }
    if env.set_short_array_region(&target, 0, &state.frames).is_ok() { length as jint } else { 0 }
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_releaseKey(_: JNIEnv, _: JObject, handle: jlong) {
    state(handle).panel.held = None;
}

#[no_mangle]
pub extern "system" fn Java_org_roomguard_keypad_PanelCore_memoResult(env: JNIEnv, _: JClass, handle: jlong,
    samples: JShortArray, rate: jint) {
    let mut state = state(handle);
    let Some(id) = state.memo.take() else { return; };
    let clip = (|| {
        if samples.is_null() || !(8000..=48000).contains(&rate) { return None; }
        let length = env.get_array_length(&samples).ok()?;
        if length <= 0 || length > rate * 150 { return None; }
        let mut pcm = vec![0i16; length as usize];
        env.get_short_array_region(&samples, 0, &mut pcm).ok()?;
        let samples = pcm.into_iter().map(|sample| sample as f32 / 32768.0).collect();
        Some(audio::memo::Clip { samples, rate: rate as u32 })
    })();
    state.panel.vista_memo_result(id, clip.ok_or_else(|| "Microphone unavailable or recording canceled".into()), Instant::now());
}

#[cfg(test)]
mod android_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn paired_voice_volume_preserves_all_host_levels() {
        for level in 0u8..=7 {
            assert_eq!(remote_voice_level(&json!({"voice_level": level})), level);
        }
        assert_eq!(remote_voice_level(&json!({})), 3);
        assert_eq!(remote_voice_level(&json!({"voice_level": 256})), 7);
    }

    #[test]
    fn audio_sleeps_only_after_memo_finishes() {
        let mut state = State::new(Model::Vista20p, "", Vec::new());
        state.play(AudioCmd::PlayMemo(audio::memo::Clip { samples: vec![0.35; 32000].into(), rate: 16000 }));
        for _ in 0..RATE {
            state.synth.next();
        }
        state.lease = state.lease.saturating_sub(RATE);
        assert!(state.audio_pending());
        assert!((0..RATE / 10).any(|_| state.synth.next().abs() > 0.01));
        for _ in 0..RATE + 10 {
            state.synth.next();
        }
        assert!(!state.audio_pending());
    }

    #[test]
    fn practice_input_and_audio_use_each_real_panel() {
        for model in [Model::Pc1550, Model::Pc1832, Model::Vista20p] {
            let mut state = State::new(model, "", Vec::new());
            let now = Instant::now();
            let code: &[u8] = if model == Model::Vista20p { &[1, 2, 3, 4, 2] } else { &[1, 2, 3, 4] };
            for (i, &digit) in code.iter().enumerate() {
                let start = now + Duration::from_millis(40 * i as u64);
                state.panel.key(Key::Digit(digit), true, start);
                state.panel.key(Key::Digit(digit), false, start + Duration::from_millis(20));
            }
            assert!(state.panel.exit.is_some() || state.panel.armed.is_some(), "{model:?}");
            state.tick();
            assert!((0..(RATE / 4)).map(|_| state.synth.next()).any(|sample| sample.abs() > 0.01), "{model:?}");
        }
    }
}
