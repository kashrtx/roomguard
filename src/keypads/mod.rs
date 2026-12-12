//! The three keypads, drawn entirely in code with realistic glossy molded
//! plastics, optical LCD depth, recessed LED lenses, and animated flip covers.

pub mod classic;
pub(crate) mod export;
pub mod lcd;
pub mod vista;

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use eframe::egui::{self, Pos2, Rect, Vec2};

use crate::audio::{AudioCmd, AudioHandle};
use crate::engine::types::{Key, Model};
use crate::engine::{EngineHandle, EngineMsg};

/// Maps keypad design units to screen points.
#[derive(Clone, Copy)]
pub struct Xf {
    pub origin: Pos2,
    pub scale: f32,
}

impl Xf {
    pub fn fit(area: Rect, bounds: Rect, margin: f32) -> Xf {
        let s = ((area.width() - margin * 2.0) / bounds.width())
            .min((area.height() - margin * 2.0) / bounds.height())
            .clamp(0.05, 4.5);
        Xf { origin: area.center() - bounds.center().to_vec2() * s, scale: s }
    }
    pub fn p(&self, x: f32, y: f32) -> Pos2 {
        self.origin + Vec2::new(x, y) * self.scale
    }
    pub fn r(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_min_size(self.p(x, y), Vec2::new(w, h) * self.scale)
    }
    pub fn s(&self, v: f32) -> f32 {
        v * self.scale
    }
}

fn key_id(k: Key) -> u32 {
    match k {
        Key::Digit(d) => d as u32,
        Key::Star => 10,
        Key::Hash => 11,
        Key::Fire => 12,
        Key::Aux => 13,
        Key::Panic => 14,
        Key::Left => 15,
        Key::Right => 16,
        Key::Stay => 17,
        Key::Away => 18,
        Key::Chime => 19,
        Key::Reset => 20,
        Key::Exit => 21,
    }
}

/// Clicking the keypad takes focus away from any text box so the computer
/// keyboard drives the keypad straight away.
fn surrender_text_focus(ui: &egui::Ui) {
    ui.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

/// Mouse, keyboard, and flip-cover animation state for the keypads.
pub struct KeyInput {
    geometry: Option<export::Geometry>,
    down: HashSet<Key>,
    kb_down: HashMap<Key, f64>,
    input_baseline: [u32; 2],
    input_lost: bool,
    input_poll_at: f64,
    last_model: Option<Model>,
    wait_for_pointer_release: bool,
    flash: Vec<(Key, f64)>,
    /// 0.0 = closed (right, over keys), 1.0 = open (swung left).
    pub door_anim_1550: f32,
    /// 0.0 = closed (up, over keys), 1.0 = open (flipped down).
    pub door_anim_5500: f32,
    /// 0.0 = closed (up, over numeric keys), 1.0 = open (flipped down).
    pub door_anim_6160: f32,
    doors_init: bool,
    /// When the sound output was last nudged awake.
    last_wake: f64,
}

impl Default for KeyInput {
    fn default() -> Self {
        KeyInput {
            geometry: None,
            down: HashSet::new(),
            kb_down: HashMap::new(),
            input_baseline: [0, 0],
            input_lost: false,
            input_poll_at: -1.0,
            last_model: None,
            wait_for_pointer_release: false,
            flash: Vec::new(),
            door_anim_1550: 1.0,
            door_anim_5500: 1.0,
            door_anim_6160: 1.0,
            doors_init: false,
            last_wake: -10.0,
        }
    }
}

impl KeyInput {
    /// Smoothly advances the open/close cover animations toward the saved config.
    pub fn sync_doors(&mut self, ctx: &egui::Context, open_1550: bool, open_5500: bool, open_6160: bool) {
        let t1550 = if open_1550 { 1.0 } else { 0.0 };
        let t5500 = if open_5500 { 1.0 } else { 0.0 };
        let t6160 = if open_6160 { 1.0 } else { 0.0 };
        if !self.doors_init {
            self.door_anim_1550 = t1550;
            self.door_anim_5500 = t5500;
            self.door_anim_6160 = t6160;
            self.doors_init = true;
            return;
        }
        let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
        let speed = 1.0 - (-dt * 11.0).exp();
        let mut moving = false;
        for (cur, tgt) in [
            (&mut self.door_anim_1550, t1550),
            (&mut self.door_anim_5500, t5500),
            (&mut self.door_anim_6160, t6160),
        ] {
            if (*cur - tgt).abs() > 0.002 {
                *cur += (tgt - *cur) * speed;
                moving = true;
            } else {
                *cur = tgt;
            }
        }
        if moving {
            ctx.request_repaint();
        }
    }

    /// One on screen key. Returns true while it's held down.
    pub fn key(&mut self, ui: &mut egui::Ui, rect: Rect, key: Key, engine: &EngineHandle, audio: &AudioHandle) -> bool {
        if let Some(export) = self.geometry.as_mut() {
            export.keys.push((key_id(key), export::rect_box(rect)));
            return false;
        }
        let id = egui::Id::new(("roomguard-key", key_id(key)));
        let resp = ui
            .interact(rect, id, egui::Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let down = !self.wait_for_pointer_release && resp.is_pointer_button_down_on();
        // The pointer reaching a key wakes the sound output before the click,
        // so even the first press after a quiet spell beeps.
        let now = ui.input(|i| i.time);
        if (resp.hovered() || down) && now - self.last_wake > 1.5 {
            self.last_wake = now;
            audio.send(AudioCmd::Wake);
        }
        // A quick tap, or the click that also focuses the window, can deliver
        // press and release in the same frame. Then `clicked()` is true but
        // the button is never seen held, so handle that case explicitly.
        let tapped = !self.wait_for_pointer_release && resp.clicked();
        let was = self.down.contains(&key);
        if down && !was {
            self.down.insert(key);
            engine.send(EngineMsg::Key { key, down: true });
            audio.send(AudioCmd::Click);
            surrender_text_focus(ui);
            ui.ctx().request_repaint();
        } else if !down && was {
            self.down.remove(&key);
            engine.send(EngineMsg::Key { key, down: false });
            ui.ctx().request_repaint();
        } else if tapped && !down && !was {
            engine.send(EngineMsg::Key { key, down: true });
            engine.send(EngineMsg::Key { key, down: false });
            audio.send(AudioCmd::Click);
            self.flash.push((key, now));
            surrender_text_focus(ui);
            ui.ctx().request_repaint();
        }
        down || self.kb_down.contains_key(&key) || self.flash.iter().any(|(k, _)| *k == key)
    }

    pub fn supervise(&mut self, ctx: &egui::Context, engine: &EngineHandle, model: Model, modal: bool) {
        let (now, focused, pointer_down) = ctx.input(|i| (i.time, i.focused, i.pointer.any_down()));
        self.flash.retain(|(_, t)| now - *t < 0.12);
        if let Some((_, time)) = self.flash.first() {
            ctx.request_repaint_after(Duration::from_secs_f64((time + 0.12 - now).max(0.0)));
        }
        if !pointer_down {
            self.wait_for_pointer_release = false;
        }
        let mut lost = self.input_lost;
        if now >= self.input_poll_at {
            self.input_poll_at = now + 0.25;
            if let Some(devices) = crate::util::input_devices() {
                lost = devices.iter().zip(self.input_baseline).any(|(&count, previous)| count < previous);
                for (previous, count) in self.input_baseline.iter_mut().zip(devices) {
                    *previous = (*previous).max(count);
                }
            }
            #[cfg(windows)]
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        let model_changed = self.last_model != Some(model);
        if lost != self.input_lost || model_changed {
            engine.send(EngineMsg::InputDeviceLost(lost));
        }
        if model_changed || !focused || modal || (lost && !self.input_lost) {
            for key in self.down.drain() {
                engine.send(EngineMsg::Key { key, down: false });
            }
            for (key, _) in self.kb_down.drain() {
                if !key.is_emergency() {
                    engine.send(EngineMsg::Key { key, down: false });
                }
            }
            self.wait_for_pointer_release = pointer_down;
        }
        self.input_lost = lost;
        self.last_model = Some(model);
    }

    /// Typing on the computer keyboard presses keypad keys, as long as no
    /// text box has focus. Returns true if any keypad key was pressed.
    pub fn keyboard(&mut self, ctx: &egui::Context, engine: &EngineHandle, audio: &AudioHandle, model: Model) -> bool {
        if !ctx.input(|i| i.focused) || ctx.memory(|m| m.focused().is_some()) {
            return false;
        }
        let mut any = false;
        // Borrow the event list. It can also contain full screenshots and paste data.
        let now = ctx.input(|input| {
            let now = input.time;
            for ev in &input.events {
                match ev {
                    egui::Event::Text(t) => {
                        for ch in t.chars() {
                            let k = match ch {
                                '0'..='9' => Some(Key::Digit(ch as u8 - b'0')),
                                '*' => Some(Key::Star),
                                '#' => Some(Key::Hash),
                                _ => None,
                            };
                            if let Some(k) = k {
                                self.kb_down.retain(|key, _| !key.is_emergency());
                                engine.send(EngineMsg::Key { key: k, down: true });
                                engine.send(EngineMsg::Key { key: k, down: false });
                                self.flash.push((k, now));
                                any = true;
                            }
                        }
                    }
                    egui::Event::Key { key, pressed, repeat, .. } => {
                        if *repeat {
                            continue;
                        }
                        let lcd = model == Model::Pc1832;
                        let k = match key {
                            egui::Key::F => Some(Key::Fire),
                            egui::Key::A => Some(Key::Aux),
                            egui::Key::P => Some(Key::Panic),
                            egui::Key::Enter | egui::Key::Escape => Some(Key::Hash),
                            egui::Key::ArrowLeft if lcd => Some(Key::Left),
                            egui::Key::ArrowRight if lcd => Some(Key::Right),
                            egui::Key::F1 if lcd => Some(Key::Stay),
                            egui::Key::F2 if lcd => Some(Key::Away),
                            egui::Key::F3 if lcd => Some(Key::Chime),
                            egui::Key::F4 if lcd => Some(Key::Reset),
                            egui::Key::F5 if lcd => Some(Key::Exit),
                            _ => None,
                        };
                        if let Some(k) = k {
                            if *pressed {
                                self.kb_down.retain(|key, _| !key.is_emergency());
                                self.kb_down.insert(k, now);
                                any = true;
                                if k.is_emergency() {
                                    engine.send(EngineMsg::KeyboardEmergency { model, key: k, held_for: None });
                                } else {
                                    engine.send(EngineMsg::Key { key: k, down: true });
                                }
                            } else if let Some(started) = self.kb_down.remove(&k) {
                                if k.is_emergency() {
                                    // Without a release, a lost keyboard cannot
                                    // leave an emergency shortcut held forever.
                                    let held_for = Some(Duration::from_secs_f64((now - started).max(0.0)));
                                    engine.send(EngineMsg::KeyboardEmergency { model, key: k, held_for });
                                } else {
                                    engine.send(EngineMsg::Key { key: k, down: false });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            now
        });
        if any { ctx.request_repaint_after(Duration::from_millis(120)); }
        if any && now - self.last_wake > 1.5 {
            self.last_wake = now;
            audio.send(AudioCmd::Wake);
        }
        any
    }
}
